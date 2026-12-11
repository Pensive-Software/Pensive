//! A changed file open in the main view: its text, the committed text it's compared with, and,
//! for an uncommitted file, editing with undo and saving it back to the worktree.

mod diff;
mod history;
mod semantic;
mod syntax;
pub use diff::LinesStamp;
pub use syntax::SyntaxViewport;

use std::{
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use futures::channel::oneshot;
use gpui::{Context, EventEmitter, Task};
use language::{Comment, Registry, Selection};
use text::{Rope, SourceId, SourceStamp, TextChange, TextEdit, TextSnapshot};

use crate::{
    Backend, FileKey, FileSource, FileVersions, GitBackend, LineDiff, Notice, Notices, Origin,
    Severity, Source, Ticket, Version, diff::line_ranges, generation::Generation, queue::Queue,
};
use diff::DocumentDiff;
use history::{Edit, History};

pub enum DocumentEvent {
    /// One ordered text transaction; consumers must match its `before` stamp.
    Changed(TextChange),
    /// The text on disk now matches the document.
    Saved,
}

pub struct Document {
    worktree: PathBuf,
    key: FileKey,
    base_file: SideFile,
    new_file: SideFile,
    languages: Arc<Registry>,
    base: BaseText,
    text: Rope,
    text_source: SourceId,
    /// The file as last read or written, so a save can tell whether something else changed it.
    on_disk: Version,
    /// Counts edits, so a save knows which text it was for.
    revision: usize,
    saved_revision: usize,
    disk_versions: Generation<DiskVersion>,
    reloads: Generation<Reload>,
    refreshes: Generation<Refresh>,
    /// Set when the file changed on disk since it was read, which stops saving until the
    /// document is reloaded or the file is overwritten.
    conflict: Option<Version>,
    diff: DocumentDiff,
    syntax: syntax::DocumentSyntax,
    semantic: semantic::DocumentSemantic,
    history: History,
    /// Writes of the text, one at a time.
    saves: Queue,
    save_timer: Option<Task<()>>,
    git: Backend<dyn GitBackend>,
}

/// What a save wrote, or the file as it was on disk when it changed since it was read, so nothing
/// was written.
type Written = anyhow::Result<Result<String, Version>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocumentSide {
    Base,
    New,
}

/// One immutable input for language work. Validate the text stamp, original source
/// context, presence and whole selection before publishing a result.
#[derive(Clone, Debug)]
pub struct DocumentSnapshot {
    pub text: TextSnapshot,
    pub source: FileSource,
    pub present: bool,
    pub language: Selection,
}

impl DocumentSnapshot {
    pub fn same_input(&self, other: &Self) -> bool {
        self.text.stamp() == other.text.stamp() && self.same_context(other)
    }
}

/// The file one side shows: where its text came from, and whether the file exists there.
struct SideFile {
    source: FileSource,
    present: bool,
}

impl SideFile {
    fn new(source: FileSource, version: &Version) -> Self {
        Self {
            source,
            present: *version != Version::Missing,
        }
    }
}

/// The committed text the diff compares with.
struct BaseText {
    text: Arc<str>,
    /// Immutable old side, with an identity independent of the editable side.
    snapshot: TextSnapshot,
    /// Where each line of `text` sits, for showing removed lines.
    lines: Vec<Range<usize>>,
}

impl BaseText {
    fn new(stamp: SourceStamp, text: String) -> Self {
        Self {
            snapshot: TextSnapshot::new(stamp, &Rope::from_str(&text)),
            lines: line_ranges(&text),
            text: text.into(),
        }
    }
}

/// An update to `on_disk`.
enum DiskVersion {}
enum Reload {}
enum Refresh {}

#[derive(PartialEq, Eq)]
struct ReloadStamp {
    revision: usize,
    disk: Ticket<DiskVersion>,
    reload: Ticket<Reload>,
}

/// The file on disk and the refresh request a read started at. Unlike text stamps, this also
/// distinguishes overlapping reads of identical bytes and metadata.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RefreshStamp {
    disk: Ticket<DiskVersion>,
    request: Ticket<Refresh>,
}

impl EventEmitter<DocumentEvent> for Document {}

/// A file's text and diff, prepared off the UI thread for a [`Document`] to open with.
pub(crate) struct Contents {
    base_file: SideFile,
    new_file: SideFile,
    base: BaseText,
    text: Rope,
    on_disk: Version,
    diff: LineDiff,
}

impl Contents {
    /// The file read as `versions`, or `None` when either version is binary, since there are no
    /// lines to show. A deleted file is empty. Diffs the whole file, so it's slow on a big one.
    pub(crate) fn new(versions: FileVersions) -> Option<Self> {
        let base_file = SideFile::new(versions.old_source, &versions.old);
        let new_file = SideFile::new(versions.new_source, &versions.new);
        let base = match versions.old {
            Version::Text(text) => text,
            Version::Missing => String::new(),
            Version::Binary => return None,
        };
        let (text, deleted) = match versions.new {
            Version::Text(text) => (text, false),
            Version::Missing => (String::new(), true),
            Version::Binary => return None,
        };
        Some(Self {
            base_file,
            new_file,
            diff: LineDiff::new(&base, &text),
            text: Rope::from_str(&text),
            on_disk: if deleted {
                Version::Missing
            } else {
                Version::Text(text)
            },
            base: BaseText::new(
                SourceStamp {
                    source: SourceId::default(),
                    revision: 0,
                },
                base,
            ),
        })
    }
}

impl Document {
    pub(crate) fn new(
        worktree: PathBuf,
        key: FileKey,
        contents: Contents,
        git: Backend<dyn GitBackend>,
    ) -> Self {
        Self {
            worktree,
            key,
            base_file: contents.base_file,
            new_file: contents.new_file,
            languages: Arc::new(Registry::default()),
            base: contents.base,
            on_disk: contents.on_disk,
            text: contents.text,
            text_source: SourceId::default(),
            revision: 0,
            saved_revision: 0,
            disk_versions: Generation::default(),
            reloads: Generation::default(),
            refreshes: Generation::default(),
            conflict: None,
            diff: DocumentDiff::new(contents.diff),
            syntax: syntax::DocumentSyntax::default(),
            semantic: semantic::DocumentSemantic::default(),
            history: History::default(),
            saves: Queue::default(),
            save_timer: None,
            git,
        }
    }

    pub fn key(&self) -> &FileKey {
        &self.key
    }

    pub fn path(&self) -> &Path {
        &self.key.path
    }

    /// Whether it can change: an uncommitted file can, unless it's deleted, and a commit's can't.
    pub fn is_editable(&self) -> bool {
        self.key.source == Source::Uncommitted && self.on_disk != Version::Missing
    }

    pub fn text(&self) -> &Rope {
        &self.text
    }

    /// Lines in the text. A deleted file has none, though its rope holds one empty line.
    pub fn line_count(&self) -> usize {
        if !self.is_editable() && self.text.len_bytes() == 0 {
            0
        } else {
            self.text.len_lines()
        }
    }

    /// A cheap immutable view of the existing editable/new rope, without a second buffer.
    pub fn snapshot(&self) -> TextSnapshot {
        TextSnapshot::new(self.text_stamp(), &self.text)
    }

    /// The immutable committed/old side. Base refreshes advance only this source's revision.
    pub fn base_snapshot(&self) -> TextSnapshot {
        self.base.snapshot.clone()
    }

    /// Resolves each original path independently, including missing/empty sides.
    /// No selection is reused solely because the text revision stayed unchanged.
    pub fn source_snapshot(&self, side: DocumentSide) -> DocumentSnapshot {
        let (text, file) = match side {
            DocumentSide::Base => (self.base_snapshot(), &self.base_file),
            DocumentSide::New => (self.snapshot(), &self.new_file),
        };
        DocumentSnapshot {
            text,
            language: self.languages.resolve(&file.source.path.to_string_lossy()),
            source: file.source.clone(),
            present: file.present,
        }
    }

    /// How the file's language writes a comment, if it has a way.
    pub fn comment(&self) -> Option<Comment> {
        let path = self.new_file.source.path.to_string_lossy();
        self.languages
            .comment(&self.languages.resolve(&path).language)
    }

    pub(crate) fn set_languages(&mut self, languages: Arc<Registry>, cx: &mut Context<Self>) {
        self.languages = languages;
        self.invalidate_syntax(DocumentSide::Base);
        self.invalidate_syntax(DocumentSide::New);
        self.check_language_server(cx);
        cx.notify();
    }

    fn text_stamp(&self) -> SourceStamp {
        SourceStamp {
            source: self.text_source.clone(),
            revision: self.revision,
        }
    }

    /// The source bytes of a committed line, without its line ending.
    pub fn base_line_range(&self, index: usize) -> Option<Range<usize>> {
        self.base.lines.get(index).cloned()
    }

    /// The `index`th line of the committed text, without its line ending.
    pub fn base_line(&self, index: usize) -> &str {
        self.base_line_range(index)
            .map_or("", |range| &self.base.text[range])
    }

    /// Whether it has edits that aren't on disk yet.
    pub fn is_dirty(&self) -> bool {
        self.revision != self.saved_revision
    }

    /// Whether the file changed on disk while it had edits, so saving would overwrite someone
    /// else's change.
    pub fn has_conflict(&self) -> bool {
        self.conflict.is_some()
    }

    /// Replaces the bytes in `range` with `text`. Typing or deleting next to the last edit joins
    /// its undo step until [`Self::break_undo_group`].
    ///
    /// Panics for reversed, out-of-bounds or non-UTF-8-boundary ranges. Validate untrusted
    /// ranges with `text::validate_range` before calling this editing boundary.
    pub fn edit(&mut self, range: Range<usize>, text: &str, cx: &mut Context<Self>) {
        if !self.is_editable() {
            return;
        }
        self.replace(range, text, cx);
    }

    fn replace(&mut self, range: Range<usize>, text: &str, cx: &mut Context<Self>) {
        text::validate_range(&self.text, &range).expect("edits use valid UTF-8 byte ranges");
        if range.is_empty() && text.is_empty() {
            return;
        }
        let (edit, change) = Edit::apply(&mut self.text, range, text);
        self.history.record(edit);
        self.changed(vec![change], cx);
    }

    /// Replaces each range with its text, as one undo step and one revision. The ranges are in
    /// the text as it is before the call, in order and apart, and as valid as [`Self::edit`]'s.
    pub fn edit_all(&mut self, edits: &[(Range<usize>, &str)], cx: &mut Context<Self>) {
        if !self.is_editable() {
            return;
        }
        let (mut step, mut changes) = (Vec::new(), Vec::new());
        // How far the edits so far moved the text after them.
        let (mut added, mut removed) = (0, 0);
        for (range, text) in edits {
            if range.is_empty() && text.is_empty() {
                continue;
            }
            let moved = range.start + added - removed..range.end + added - removed;
            text::validate_range(&self.text, &moved).expect("edits use valid UTF-8 byte ranges");
            let (edit, change) = Edit::apply(&mut self.text, moved, text);
            step.push(edit);
            changes.push(change);
            added += text.len();
            removed += range.len();
        }
        if !step.is_empty() {
            self.history.record_step(step);
            self.changed(changes, cx);
        }
    }

    /// Starts a new undo step with the next edit, as moving the cursor does.
    pub fn break_undo_group(&mut self) {
        self.history.break_group();
    }

    /// Reverts the last undo step. Returns where the cursor goes: the end of what it restored.
    pub fn undo(&mut self, cx: &mut Context<Self>) -> Option<usize> {
        let step = self.history.undo()?;
        let mut cursor: Option<usize> = None;
        let mut changes = Vec::with_capacity(step.len());
        for edit in step.iter().rev() {
            let range = edit.start..edit.start + edit.new.len();
            let (_, change) = Edit::apply(&mut self.text, range, &edit.old);
            changes.push(change);
            let end = edit.start + edit.old.len();
            // Text restored at or before the cursor moves it along.
            let moved = cursor.map(|cursor| {
                if edit.start <= cursor {
                    (cursor + edit.old.len()).saturating_sub(edit.new.len())
                } else {
                    cursor
                }
            });
            cursor = Some(moved.map_or(end, |moved| moved.max(end)));
        }
        let cursor = cursor.unwrap_or(0);
        self.changed(changes, cx);
        Some(cursor)
    }

    /// Applies the last step undone again. Returns where the cursor goes.
    pub fn redo(&mut self, cx: &mut Context<Self>) -> Option<usize> {
        let step = self.history.redo()?;
        let mut cursor = 0;
        let mut changes = Vec::with_capacity(step.len());
        for edit in step {
            let range = edit.start..edit.start + edit.old.len();
            let (_, change) = Edit::apply(&mut self.text, range, &edit.new);
            changes.push(change);
            cursor = edit.start + edit.new.len();
        }
        self.changed(changes, cx);
        Some(cursor)
    }

    /// Bumps the revision and diffs the new text.
    fn changed(&mut self, edits: Vec<TextEdit>, cx: &mut Context<Self>) {
        let before = self.text_stamp();
        let after = before.next();
        self.revision = after.revision;
        let change = TextChange {
            before,
            after,
            edits,
        };
        self.record_syntax_change(&change);
        self.follow_syntax(&change);
        self.semantic_changed(&change, cx);
        cx.emit(DocumentEvent::Changed(change));
        self.rediff(cx);
    }

    /// Saves once `delay` passes without another call, as auto-save does while typing.
    pub fn save_after(&mut self, delay: Duration, cx: &mut Context<Self>) {
        self.save_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            this.update(cx, |this, cx| this.save(cx)).ok();
        }));
    }

    /// Writes the text to the worktree, off the UI thread, unless the file changed on disk since
    /// it was read. One write runs at a time, and a save asked for meanwhile follows it.
    pub fn save(&mut self, cx: &mut Context<Self>) {
        self.save_timer = None;
        if !self.is_dirty() || self.conflict.is_some() {
            return;
        }
        // A save checks again when it starts, so the ones queued behind a save that wrote
        // everything find nothing to do.
        self.saves.push(
            async move |this, cx| {
                let Ok(Some((revision, write))) = this.update(cx, |this, cx| this.write(cx)) else {
                    return;
                };
                let result = write.await;
                this.update(cx, |this, cx| this.written(revision, result, cx))
                    .ok();
            },
            cx,
        );
    }

    /// [`Self::save`], then whether every edit is on disk once that's done. It isn't when the
    /// file changed on disk, the write failed, or more was typed meanwhile.
    pub fn saved(&mut self, cx: &mut Context<Self>) -> Task<bool> {
        self.save(cx);
        let (done, saved) = oneshot::channel();
        self.saves.push(
            async move |this, cx| {
                let clean = this.read_with(cx, |this, _| !this.is_dirty());
                done.send(clean.unwrap_or(false)).ok();
            },
            cx,
        );
        cx.background_executor()
            .spawn(async move { saved.await.unwrap_or(false) })
    }

    /// Starts writing the text, unless it's saved or the file changed on disk. Returns the
    /// revision it writes.
    fn write(&mut self, cx: &mut Context<Self>) -> Option<(usize, Task<Written>)> {
        if !self.is_dirty() || self.conflict.is_some() {
            return None;
        }
        let text = self.text.to_string();
        let expected = self.on_disk.clone();
        let (worktree, path) = (self.worktree.clone(), self.key.path.clone());
        let title = format!("Couldn't save {}", self.key.path.display());
        let write = self.git.call(
            title,
            move |git| {
                let current = git.read_file(&worktree, &path)?;
                if current != expected {
                    return Ok(Err(current));
                }
                git.write_file(&worktree, &path, &text)?;
                Ok(Ok(text))
            },
            cx,
        );
        Some((self.revision, write))
    }

    /// Follows a finished write of `revision`.
    fn written(&mut self, revision: usize, result: Written, cx: &mut Context<Self>) {
        match result {
            Ok(Ok(text)) => {
                self.set_on_disk(Version::Text(text));
                self.saved_revision = revision;
                self.semantic_saved();
                cx.emit(DocumentEvent::Saved);
            }
            Ok(Err(current)) => {
                self.conflict = Some(current);
                Notices::post(self.conflict_notice(), cx);
            }
            // The backend reported it.
            Err(_) => {}
        }
        cx.notify();
    }

    fn conflict_notice(&self) -> Notice {
        Notice {
            severity: Severity::Error,
            origin: Origin::Git,
            title: format!(
                "{} changed on disk, so your edits weren't saved",
                self.key.path.display()
            )
            .into(),
            detail: None,
        }
    }

    /// Reloads an uncommitted file from disk as one undo step and clears its conflict.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        if self.key.source != Source::Uncommitted {
            return;
        }
        self.reloads.advance();
        let stamp = self.reload_stamp();
        let (worktree, path) = (self.worktree.clone(), self.key.path.clone());
        let title = format!("Couldn't read {}", self.key.path.display());
        let read = self
            .git
            .call(title, move |git| git.read_file(&worktree, &path), cx);
        cx.spawn(async move |this, cx| {
            let Ok(on_disk) = read.await else {
                return;
            };
            this.update(cx, |this, cx| this.finish_reload(stamp, on_disk, cx))
                .ok();
        })
        .detach();
    }

    fn reload_stamp(&self) -> ReloadStamp {
        ReloadStamp {
            revision: self.revision,
            disk: self.disk_versions.current(),
            reload: self.reloads.current(),
        }
    }

    fn finish_reload(&mut self, stamp: ReloadStamp, on_disk: Version, cx: &mut Context<Self>) {
        if stamp == self.reload_stamp() && !self.saves.is_busy() {
            self.take_disk_text(on_disk, cx);
        }
    }

    /// Writes the text even though the file changed on disk.
    pub fn overwrite(&mut self, cx: &mut Context<Self>) {
        if let Some(current) = self.conflict.take() {
            self.set_on_disk(current);
            self.save(cx);
        }
    }

    /// Marks the newest requested versions read. An older read must not restore
    /// its paths/commit origins even when all text revisions remain equal.
    pub(crate) fn start_refresh(&mut self) -> RefreshStamp {
        self.refreshes.advance();
        self.refresh_stamp()
    }

    fn refresh_stamp(&self) -> RefreshStamp {
        RefreshStamp {
            disk: self.disk_versions.current(),
            request: self.refreshes.current(),
        }
    }

    /// Follows a new committed text and the file on disk, as after the changes are read again.
    /// Edits that aren't saved are kept. `stamp` is [`Self::start_refresh`] from before the read, so
    /// a read that a save or another read overtook doesn't roll the text back.
    pub(crate) fn refresh(
        &mut self,
        stamp: RefreshStamp,
        versions: FileVersions,
        cx: &mut Context<Self>,
    ) {
        // A superseded read cannot restore old source metadata or base contents.
        if stamp != self.refresh_stamp() || self.saves.is_busy() {
            return;
        }
        self.base_file = SideFile::new(versions.old_source, &versions.old);
        self.new_file = SideFile::new(versions.new_source, &versions.new);
        let base = match versions.old {
            Version::Text(text) => text,
            _ => String::new(),
        };
        let on_disk = versions.new;
        if *self.base.text != *base {
            self.base = BaseText::new(self.base.snapshot.stamp().next(), base);
            self.rediff(cx);
        }
        if !self.is_dirty() && on_disk != self.on_disk {
            self.take_disk_text(on_disk, cx);
        }
        self.invalidate_syntax(DocumentSide::Base);
        self.invalidate_syntax(DocumentSide::New);
        self.check_language_server(cx);
        // Retire the request even when it only updated base or source metadata.
        self.refreshes.advance();
        cx.notify();
    }

    fn set_on_disk(&mut self, on_disk: Version) {
        let was_present = self.new_file.present;
        self.new_file.present = on_disk != Version::Missing;
        if self.new_file.present != was_present {
            self.invalidate_syntax(DocumentSide::New);
        }
        self.on_disk = on_disk;
        self.disk_versions.advance();
    }

    fn take_disk_text(&mut self, on_disk: Version, cx: &mut Context<Self>) {
        let text = match &on_disk {
            Version::Text(text) => text.as_str(),
            Version::Missing => "",
            Version::Binary => return,
        };
        self.conflict = None;
        if self.text != text {
            // One precise replacement, leaving shared prefix/suffix bytes untouched. Compare
            // scalars so a shared leading UTF-8 byte cannot split a multibyte character.
            let start: usize = self
                .text
                .chars()
                .zip(text.chars())
                .take_while(|(old, new)| old == new)
                .map(|(char, _)| char.len_utf8())
                .sum();
            let tail = self.text.byte_slice(start..);
            let suffix: usize = tail
                .chars_at(tail.len_chars())
                .reversed()
                .zip(text[start..].chars().rev())
                .take_while(|(old, new)| old == new)
                .map(|(char, _)| char.len_utf8())
                .sum();
            self.history.break_group();
            self.replace(
                start..self.text.len_bytes() - suffix,
                &text[start..text.len() - suffix],
                cx,
            );
            self.history.break_group();
        }
        self.set_on_disk(on_disk);
        self.saved_revision = self.revision;
        self.check_language_server(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc, sync::Arc};

    use gpui::{AppContext as _, Entity, TestAppContext};

    use super::*;
    use crate::{
        Notices, Projects,
        fixtures::{FakeGit, TARKKA_ROOT},
    };

    const PATH: &str = "crates/theme/src/colors.rs";

    fn versions(old: Version, new: Version) -> FileVersions {
        FileVersions {
            old,
            new,
            old_source: FileSource {
                path: PATH.into(),
                origin: crate::FileOrigin::Commit(Some("fixture-head".into())),
            },
            new_source: FileSource {
                path: PATH.into(),
                origin: crate::FileOrigin::Worktree,
            },
        }
    }

    /// The sample's colors file, open over a `FakeGit` the test can also read.
    async fn open(cx: &mut TestAppContext) -> (Entity<Document>, Arc<FakeGit>) {
        let git = Arc::new(FakeGit::default());
        let projects = cx.new(|_| Projects::new(git.clone()));
        let key = FileKey {
            source: Source::Uncommitted,
            path: PATH.into(),
        };
        let open = projects.update(cx, |projects, cx| {
            projects.open_document(TARKKA_ROOT.into(), key.clone(), cx)
        });
        open.await.unwrap();
        let document = projects.read_with(cx, |projects, _| {
            projects
                .document(Path::new(TARKKA_ROOT), &key)
                .unwrap()
                .clone()
        });
        (document, git)
    }

    fn on_disk(git: &FakeGit) -> String {
        match git
            .read_file(Path::new(TARKKA_ROOT), Path::new(PATH))
            .unwrap()
        {
            Version::Text(text) => text,
            version => panic!("expected text, found {version:?}"),
        }
    }

    fn text(document: &Entity<Document>, cx: &mut TestAppContext) -> String {
        document.read_with(cx, |document, _| document.text().to_string())
    }

    fn sample(text: &str, cx: &mut TestAppContext) -> (Entity<Document>, Arc<FakeGit>) {
        sample_with_source(text, Source::Uncommitted, cx)
    }

    fn sample_with_source(
        text: &str,
        source: Source,
        cx: &mut TestAppContext,
    ) -> (Entity<Document>, Arc<FakeGit>) {
        let git = Arc::new(FakeGit::default());
        git.write_file(Path::new(TARKKA_ROOT), Path::new(PATH), text)
            .unwrap();
        let contents = Contents::new(versions(
            Version::Text(text.into()),
            Version::Text(text.into()),
        ))
        .unwrap();
        let document = cx.new(|_| {
            Document::new(
                TARKKA_ROOT.into(),
                FileKey {
                    source,
                    path: PATH.into(),
                },
                contents,
                Backend::new(git.clone(), Origin::Git),
            )
        });
        (document, git)
    }

    fn changes(
        document: &Entity<Document>,
        cx: &mut TestAppContext,
    ) -> Rc<RefCell<Vec<TextChange>>> {
        let changes = Rc::new(RefCell::new(Vec::new()));
        cx.update(|cx| {
            let changes = changes.clone();
            cx.subscribe(document, move |_, event: &DocumentEvent, _| {
                if let DocumentEvent::Changed(change) = event {
                    changes.borrow_mut().push(change.clone());
                }
            })
            .detach();
        });
        changes
    }

    #[gpui::test]
    fn missing_sides_retain_paths_and_committed_documents_stay_read_only(cx: &mut TestAppContext) {
        for (old, new, old_present, new_present) in [
            (Version::Missing, Version::Text(String::new()), false, true),
            (Version::Text("old".into()), Version::Missing, true, false),
        ] {
            for committed in [false, true] {
                let mut versions = versions(old.clone(), new.clone());
                versions.old_source.path = "file.js".into();
                versions.new_source.path = "file.ts".into();
                if committed {
                    versions.new_source.origin =
                        crate::FileOrigin::Commit(Some("new-commit".into()));
                }
                let document = cx.new(|_| {
                    Document::new(
                        TARKKA_ROOT.into(),
                        FileKey {
                            source: if committed {
                                Source::Commit("new-commit".into())
                            } else {
                                Source::Uncommitted
                            },
                            path: "file.ts".into(),
                        },
                        Contents::new(versions).unwrap(),
                        Backend::new(Arc::new(FakeGit::default()), Origin::Git),
                    )
                });
                document.read_with(cx, |document, _| {
                    let old = document.source_snapshot(DocumentSide::Base);
                    let new = document.source_snapshot(DocumentSide::New);
                    assert_eq!(old.present, old_present);
                    assert_eq!(new.present, new_present);
                    assert_eq!(old.language.language.as_str(), "javascript");
                    assert_eq!(new.language.language.as_str(), "typescript");
                    assert_eq!(document.is_editable(), !committed && new_present);
                });
            }
        }
    }

    #[gpui::test]
    fn syntax_uses_both_languages_in_a_cross_extension_rename(cx: &mut TestAppContext) {
        let text = "interface Box { value: string }";
        let range = 0.."interface".len();
        let mut versions = versions(Version::Text(text.into()), Version::Text(text.into()));
        versions.old_source.path = "old.js".into();
        versions.new_source.path = "new.ts".into();
        let document = cx.new(|_| {
            Document::new(
                TARKKA_ROOT.into(),
                FileKey {
                    source: Source::Uncommitted,
                    path: "new.ts".into(),
                },
                Contents::new(versions).unwrap(),
                Backend::new(Arc::new(FakeGit::default()), Origin::Git),
            )
        });
        document.update(cx, |document, cx| {
            document
                .request_syntax(DocumentSide::Base, range.clone(), cx)
                .unwrap();
            document
                .request_syntax(DocumentSide::New, range.clone(), cx)
                .unwrap();
        });
        cx.run_until_parked();
        document.read_with(cx, |document, _| {
            let keyword = |side| {
                document
                    .syntax_tokens(side, range.clone())
                    .unwrap()
                    .iter()
                    .any(|span| span.role() == crate::TokenRole::Keyword)
            };
            assert!(!keyword(DocumentSide::Base));
            assert!(keyword(DocumentSide::New));
        });
    }

    #[gpui::test]
    fn syntax_discards_requests_overtaken_by_edits_and_configuration(cx: &mut TestAppContext) {
        let (document, _) = sample("fn main() {}\r\n", cx);
        document.update(cx, |document, cx| {
            document
                .request_syntax(DocumentSide::New, 0..2, cx)
                .unwrap();
            document.edit(0..2, "//", cx);
            document.edit(2..2, " 🦀", cx);
            document
                .request_syntax(DocumentSide::New, 0..2, cx)
                .unwrap();
        });
        cx.run_until_parked();
        document.update(cx, |document, cx| {
            let spans = document.syntax_tokens(DocumentSide::New, 0..2).unwrap();
            assert_eq!(spans[0].role(), crate::TokenRole::Comment);
            document
                .request_syntax(DocumentSide::New, 0..7, cx)
                .unwrap();
            let mut registry = Registry::default();
            registry
                .associate(language::Association::Extension("rs".into()), "text")
                .unwrap();
            document.set_languages(Arc::new(registry), cx);
            assert!(document.syntax_tokens(DocumentSide::New, 0..7).is_none());
            document
                .request_syntax(DocumentSide::New, 0..7, cx)
                .unwrap();
        });
        cx.run_until_parked();
        document.read_with(cx, |document, _| {
            assert_eq!(
                document.syntax_tokens(DocumentSide::New, 0..7),
                Some([].as_slice())
            );
        });
    }

    #[gpui::test]
    fn viewport_spans_follow_an_edit_until_the_new_ones_arrive(cx: &mut TestAppContext) {
        let (document, _) = sample("fn main() {}\n", cx);
        let viewport = SyntaxViewport::default();
        let side = DocumentSide::New;
        let request = |document: &mut Document, cx: &mut Context<Document>| {
            let whole = 0..document.text().len_bytes();
            document
                .request_viewport_syntax(&viewport, side, vec![whole], cx)
                .unwrap()
        };
        let keywords = |document: &Document| -> Vec<Range<usize>> {
            let spans = document.syntax_spans(&viewport, side).iter();
            spans
                .filter(|span| span.role() == crate::TokenRole::Keyword)
                .map(crate::TokenSpan::bytes)
                .collect()
        };
        document.update(cx, |document, cx| request(document, cx));
        cx.run_until_parked();

        document.update(cx, |document, cx| {
            document.edit(0..0, "pub ", cx);
            assert_eq!(keywords(document), vec![4..6]);
            let whole = 0..document.text().len_bytes();
            assert!(document.syntax_viewport_needs(&viewport, side, &[whole]));
            request(document, cx);
        });
        cx.run_until_parked();
        document.read_with(cx, |document, _| {
            assert_eq!(keywords(document), [0..3, 4..6]);
        });
    }

    #[gpui::test]
    fn syntax_viewports_keep_separate_budgets_and_release_pending_work(cx: &mut TestAppContext) {
        // Either range fits on its own, but together they exceed the provider's span budget.
        const TOKENS: usize = 33_000;
        let values = vec!["0"; TOKENS].join(",");
        let text = format!("[{values},\n{values}\n]");
        let (document, _) = sample(&text, cx);
        let first = SyntaxViewport::default();
        let second = SyntaxViewport::default();
        let side = DocumentSide::New;
        let first_range = 1..1 + values.len();
        let second_start = first_range.end + 2;
        let second_range = second_start..second_start + values.len();
        document.update(cx, |document, cx| {
            let mut registry = Registry::default();
            registry
                .associate(language::Association::Extension("rs".into()), "json")
                .unwrap();
            document.set_languages(Arc::new(registry), cx);
            document
                .request_viewport_syntax(&first, side, vec![first_range.clone()], cx)
                .unwrap();
            document
                .request_viewport_syntax(&second, side, vec![second_range.clone()], cx)
                .unwrap();
        });
        cx.run_until_parked();
        let assert_coverage =
            |document: &Document, viewport: &SyntaxViewport, range: &Range<usize>| {
                let spans = document.syntax_spans(viewport, side);
                assert_eq!(spans.len(), TOKENS);
                assert_eq!(spans.first().unwrap().bytes().start, range.start);
                assert_eq!(spans.last().unwrap().bytes().end, range.end);
            };
        document.read_with(cx, |document, _| {
            assert_coverage(document, &first, &first_range);
            assert_coverage(document, &second, &second_range);
        });

        document.update(cx, |document, cx| {
            let replacement = 1..2;
            document
                .request_viewport_syntax(&first, side, vec![replacement], cx)
                .unwrap();
            document.release_syntax_viewport(&first);
            assert!(document.syntax_spans(&first, side).is_empty());
            assert_coverage(document, &second, &second_range);
        });
        cx.run_until_parked();
        document.read_with(cx, |document, _| {
            assert!(document.syntax_spans(&first, side).is_empty());
            assert!(!document.syntax_viewport_needs(
                &second,
                side,
                std::slice::from_ref(&second_range)
            ));
            assert_coverage(document, &second, &second_range);
        });
    }

    #[gpui::test]
    fn deleted_side_is_plain_even_when_the_document_retains_dirty_text(cx: &mut TestAppContext) {
        let (document, _) = sample("class Example {}\r\n", cx);
        document.update(cx, |document, cx| {
            document.edit(0..0, " ", cx);
            let mut incoming = versions(
                Version::Text("class Example {}\r\n".into()),
                Version::Missing,
            );
            incoming.old_source.path = "Example.java".into();
            incoming.new_source.path = "Example.java".into();
            let stamp = document.start_refresh();
            document.refresh(stamp, incoming, cx);
            assert!(document.is_dirty());
            document
                .request_syntax(DocumentSide::Base, 0..5, cx)
                .unwrap();
            document
                .request_syntax(DocumentSide::New, 1..6, cx)
                .unwrap();
        });
        cx.run_until_parked();
        document.read_with(cx, |document, _| {
            assert_eq!(
                document.syntax_tokens(DocumentSide::Base, 0..5).unwrap()[0].role(),
                crate::TokenRole::Keyword
            );
            assert_eq!(
                document.syntax_tokens(DocumentSide::New, 1..6),
                Some([].as_slice())
            );
        });
    }

    #[gpui::test]
    fn metadata_and_registration_changes_invalidate_equal_revision_inputs(cx: &mut TestAppContext) {
        let (document, _) = sample("unchanged", cx);
        document.update(cx, |document, cx| {
            let old = document.source_snapshot(DocumentSide::Base);
            let new = document.source_snapshot(DocumentSide::New);
            let stale_read = document.start_refresh();
            let mut incoming = versions(
                Version::Text("unchanged".into()),
                Version::Text("unchanged".into()),
            );
            incoming.old_source.path = "original.js".into();
            incoming.old_source.origin = crate::FileOrigin::Commit(Some("next-head".into()));
            document.refresh(stale_read, incoming, cx);
            let refreshed = document.source_snapshot(DocumentSide::Base);
            assert_eq!(refreshed.text.stamp(), old.text.stamp());
            assert_eq!(refreshed.language.language.as_str(), "javascript");
            assert!(!old.same_input(&refreshed));
            assert!(new.same_input(&document.source_snapshot(DocumentSide::New)));

            document.refresh(
                stale_read,
                versions(Version::Text("stale".into()), Version::Text("stale".into())),
                cx,
            );
            assert!(refreshed.same_input(&document.source_snapshot(DocumentSide::Base)));
            let mut registry = Registry::default();
            registry
                .associate(language::Association::Extension("rs".into()), "text")
                .unwrap();
            document.set_languages(Arc::new(registry), cx);
            let reassociated = document.source_snapshot(DocumentSide::New);
            assert_eq!(reassociated.text.stamp(), new.text.stamp());
            assert_eq!(reassociated.language.language.as_str(), "text");
            assert!(!new.same_input(&reassociated));
            let mut registry = Registry::default();
            let mut registration = language::LanguageRegistration::new("rust");
            registration.extensions = vec!["rs".into()];
            registration.providers.push(language::ProviderRegistration {
                id: "test-syntax".into(),
                capabilities: vec![language::Capability::Syntax],
                priority: 0,
            });
            registry.register(registration).unwrap();
            document.set_languages(Arc::new(registry), cx);
            let provider_changed = document.source_snapshot(DocumentSide::New);
            assert_eq!(provider_changed.text.stamp(), new.text.stamp());
            assert_eq!(
                provider_changed.language.syntax.as_deref(),
                Some("test-syntax")
            );
            assert!(!provider_changed.same_input(&new));
        });
    }

    #[gpui::test]
    fn newer_refresh_requests_win_and_presence_changes_keep_source_identity(
        cx: &mut TestAppContext,
    ) {
        let (document, _) = sample("original", cx);
        document.update(cx, |document, cx| {
            let before = document.source_snapshot(DocumentSide::New);
            let older = document.start_refresh();
            let newer = document.start_refresh();
            let mut stale = versions(Version::Text("stale".into()), Version::Text("stale".into()));
            stale.old_source.path = "stale.js".into();
            document.refresh(older, stale, cx);
            assert!(
                document
                    .source_snapshot(DocumentSide::New)
                    .same_input(&before)
            );
            document.refresh(
                newer,
                versions(Version::Text("original".into()), Version::Missing),
                cx,
            );
            let deleted = document.source_snapshot(DocumentSide::New);
            assert!(!deleted.present);
            assert_eq!(deleted.text.rope().len_bytes(), 0);
            assert_eq!(deleted.text.stamp().source, before.text.stamp().source);
            assert_ne!(deleted.text.stamp(), before.text.stamp());
            assert!(!document.is_editable());
            assert!(!document.is_dirty());
            assert_eq!(before.text.rope().to_string(), "original");
            let stamp = document.start_refresh();
            document.refresh(
                stamp,
                versions(
                    Version::Text("original".into()),
                    Version::Text(String::new()),
                ),
                cx,
            );
            let added = document.source_snapshot(DocumentSide::New);
            assert!(added.present);
            assert_eq!(added.text.stamp(), deleted.text.stamp());
            assert!(!added.same_input(&deleted));
            assert!(document.is_editable());
            assert!(added.same_input(&document.source_snapshot(DocumentSide::New)));
        });
    }

    #[gpui::test]
    fn metadata_refresh_keeps_dirty_text_and_source_identity(cx: &mut TestAppContext) {
        let (document, _) = sample("original", cx);
        document.update(cx, |document, cx| {
            document.edit(0..0, "edited ", cx);
            let new = document.source_snapshot(DocumentSide::New);
            let mut incoming = versions(
                Version::Text("new base".into()),
                Version::Text("disk changes".into()),
            );
            incoming.old_source.path = "original.js".into();
            let stamp = document.start_refresh();
            document.refresh(stamp, incoming, cx);
            let after = document.source_snapshot(DocumentSide::New);
            assert_eq!(after.text.rope().to_string(), "edited original");
            assert!(after.same_input(&new));
            assert!(document.is_dirty());
            assert_eq!(
                document
                    .source_snapshot(DocumentSide::Base)
                    .language
                    .language
                    .as_str(),
                "javascript"
            );
        });
    }

    #[gpui::test]
    fn snapshots_distinguish_documents_and_sides_and_survive_edits(cx: &mut TestAppContext) {
        let (document, _) = sample("é\r\n😀", cx);
        let (other, _) = sample("é\r\n😀", cx);
        let before = document.read_with(cx, |document, _| document.snapshot());
        let base = document.read_with(cx, |document, _| document.base_snapshot());
        let independent = other.read_with(cx, |document, _| document.snapshot());
        assert_ne!(before.stamp(), independent.stamp());
        assert_ne!(before.stamp(), base.stamp());
        assert_eq!(before.stamp().revision, 0);
        assert_eq!(independent.stamp().revision, 0);
        document.update(cx, |document, cx| document.edit(0..2, "中", cx));
        let after = document.read_with(cx, |document, _| document.snapshot());
        assert_eq!(after.stamp(), &before.stamp().next());
        assert_eq!(before.rope().to_string(), "é\r\n😀");
        assert_eq!(base.rope().to_string(), "é\r\n😀");
        assert_eq!(after.rope().to_string(), "中\r\n😀");
    }

    #[gpui::test]
    fn grouped_undo_and_redo_publish_ordered_byte_edits_with_one_revision(cx: &mut TestAppContext) {
        let (document, _) = sample("start\r\nend", cx);
        let changes = changes(&document, cx);
        document.update(cx, |document, cx| {
            document.edit(7..7, "é", cx);
            document.edit(9..9, "😀", cx);
            assert_eq!(document.undo(cx), Some(7));
            assert_eq!(document.text.to_string(), "start\r\nend");
            // Keep the existing revision-based dirty semantics even when undo restores bytes.
            assert!(document.is_dirty());
            assert_eq!(document.redo(cx), Some(13));
        });
        let changes = changes.borrow();
        assert_eq!(changes.len(), 4);
        for (index, change) in changes.iter().enumerate() {
            assert_eq!(change.before.revision, index);
            assert_eq!(change.after, change.before.next());
            assert_eq!(change.first_changed_line(), 1);
            if index > 0 {
                assert_eq!(changes[index - 1].after, change.before);
            }
        }
        let ranges = |change: &TextChange| {
            change
                .edits
                .iter()
                .map(|edit| (edit.old.clone(), edit.new.clone()))
                .collect::<Vec<_>>()
        };
        assert_eq!(ranges(&changes[0]), [(7..7, 7..9)]);
        assert_eq!(ranges(&changes[1]), [(9..9, 9..13)]);
        assert_eq!(ranges(&changes[2]), [(9..13, 9..9), (7..9, 7..7)]);
        assert_eq!(ranges(&changes[3]), [(7..7, 7..9), (9..9, 9..13)]);
        assert_eq!(
            changes[2].edits[0].old_points.end,
            text::BytePoint { line: 1, column: 6 }
        );
        assert_eq!(
            changes[2].edits[1].new_points.end,
            text::BytePoint { line: 1, column: 0 }
        );
        assert_eq!(text(&document, cx), "start\r\né😀end");
    }

    #[gpui::test]
    fn several_edits_at_once_are_one_revision_and_one_undo_step(cx: &mut TestAppContext) {
        let (document, _) = sample("    a\n\tb\nc", cx);
        let changes = changes(&document, cx);
        document.update(cx, |document, cx| {
            document.edit(10..10, "!", cx);
            document.edit_all(&[(0..4, ""), (6..7, "    "), (9..9, "é")], cx);
            assert_eq!(document.text.to_string(), "a\n    b\néc!");
            // Typing next to the last of them starts a step of its own.
            document.edit(10..10, "?", cx);
            document.undo(cx);
            assert_eq!(document.text.to_string(), "a\n    b\néc!");
            document.undo(cx);
            assert_eq!(document.text.to_string(), "    a\n\tb\nc!");
            document.redo(cx);
            assert_eq!(document.text.to_string(), "a\n    b\néc!");
        });
        let changes = changes.borrow();
        let edits = &changes[1].edits;
        assert_eq!(changes[1].after, changes[1].before.next());
        let old = edits.iter().map(|edit| edit.old.clone());
        // Each range is in the text the edits before it left.
        assert_eq!(old.collect::<Vec<_>>(), [0..4, 2..3, 8..8]);
    }

    #[gpui::test]
    fn replacement_deletion_and_inverse_records_track_line_changes(cx: &mut TestAppContext) {
        let (document, _) = sample("é\r\n😀x\nlast", cx);
        let changes = changes(&document, cx);
        document.update(cx, |document, cx| {
            document.edit(4..9, "中\r\n🙂", cx);
            document.undo(cx);
            document.redo(cx);
            document.break_undo_group();
            document.edit(2..4, "", cx);
        });
        let changes = changes.borrow();
        assert_eq!(changes.len(), 4);
        let replacement = &changes[0].edits[0];
        let undo = &changes[1].edits[0];
        assert_eq!(replacement.old, 4..9);
        assert_eq!(replacement.new, 4..13);
        assert_eq!(undo.old, replacement.new);
        assert_eq!(undo.new, replacement.old);
        assert_eq!(undo.old_points, replacement.new_points);
        assert_eq!(undo.new_points, replacement.old_points);
        assert_eq!(changes[2].edits[0], *replacement);
        assert_eq!(changes[3].edits[0].old, 2..4);
        assert_eq!(changes[3].edits[0].new, 2..2);
        assert_eq!(changes[3].first_changed_line(), 0);
        assert_eq!(text(&document, cx), "é中\r\n🙂\nlast");
    }

    #[gpui::test]
    async fn reload_is_a_precise_transaction_and_can_be_undone(cx: &mut TestAppContext) {
        let (document, git) = sample("same\r\né tail\r\n", cx);
        let changes = changes(&document, cx);
        document.update(cx, |document, cx| document.edit(8..13, " mine", cx));
        git.write_file(
            Path::new(TARKKA_ROOT),
            Path::new(PATH),
            "same\r\nê changed\r\n",
        )
        .unwrap();
        document.update(cx, |document, cx| document.reload(cx));
        cx.run_until_parked();
        assert_eq!(text(&document, cx), "same\r\nê changed\r\n");
        assert!(!document.read_with(cx, |document, _| document.is_dirty()));
        {
            let changes = changes.borrow();
            assert_eq!(changes.len(), 2);
            let reload = &changes[1];
            assert_eq!(reload.before.revision, 1);
            assert_eq!(reload.after.revision, 2);
            assert_eq!(reload.first_changed_line(), 1);
            assert_eq!(reload.edits[0].old, 6..13);
            assert_eq!(reload.edits[0].new, 6..16);
            assert_eq!(
                reload.edits[0].new_points.end,
                text::BytePoint {
                    line: 1,
                    column: 10
                }
            );
        }
        document.update(cx, |document, cx| document.undo(cx));
        assert_eq!(text(&document, cx), "same\r\né mine\r\n");
        document.update(cx, |document, cx| document.redo(cx));
        assert_eq!(text(&document, cx), "same\r\nê changed\r\n");
        document.update(cx, |document, cx| document.reload(cx));
        cx.run_until_parked();
        assert_eq!(
            changes.borrow().len(),
            4,
            "unchanged reload publishes no edit"
        );
        assert!(!document.read_with(cx, |document, _| document.is_dirty()));
    }

    #[gpui::test]
    fn base_only_refresh_invalidates_old_source_and_diff_without_editing(cx: &mut TestAppContext) {
        let (document, _) = sample("same\r\n", cx);
        let changes = changes(&document, cx);
        document.update(cx, |document, cx| {
            let base = document.base_snapshot();
            let text = document.snapshot();
            let diff = document.diff_stamp();
            let versions = versions(
                Version::Text("new base\r\n".into()),
                document.on_disk.clone(),
            );
            let stamp = document.start_refresh();
            document.refresh(stamp, versions.clone(), cx);
            assert_eq!(document.base.snapshot.stamp(), &base.stamp().next());
            assert_eq!(document.snapshot().stamp(), text.stamp());
            assert_eq!(base.rope().to_string(), "same\r\n");
            assert_eq!(document.base.snapshot.rope().to_string(), "new base\r\n");
            assert!(!document.accept_diff(&diff, LineDiff::default()));
            assert!(!document.is_dirty());
            let refreshed = document.diff_stamp();
            let stamp = document.start_refresh();
            document.refresh(stamp, versions, cx);
            assert_eq!(
                document.diff_stamp(),
                refreshed,
                "unchanged base retains its stamp"
            );
        });
        cx.run_until_parked();
        assert!(changes.borrow().is_empty());
        document.read_with(cx, |document, _| {
            assert_eq!(*document.diff(), LineDiff::new("new base\r\n", "same\r\n"));
        });
    }

    #[gpui::test]
    fn diff_publication_rejects_other_sources_revisions_and_generations(cx: &mut TestAppContext) {
        let (document, _) = sample("text\n", cx);
        let (other, _) = sample("text\n", cx);
        let unrelated = other.read_with(cx, |document, _| document.diff_stamp());
        document.update(cx, |document, cx| {
            assert!(!document.accept_diff(&unrelated, LineDiff::default()));
            let before_edit = document.diff_stamp();
            document.edit(0..0, "!", cx);
            let current = document.diff_stamp();
            let mut stale = current.clone();
            stale.text = before_edit.text.clone();
            assert!(!document.accept_diff(&stale, LineDiff::default()));
            let mut stale = current.clone();
            stale.base.source = SourceId::default();
            assert!(!document.accept_diff(&stale, LineDiff::default()));
            document.rediff(cx);
            assert!(
                !document.accept_diff(&current, LineDiff::default()),
                "same inputs, superseded request"
            );
            let expected = LineDiff::new("text\n", "!text\n");
            assert!(document.accept_diff(&document.diff_stamp(), expected.clone()));
            assert_eq!(*document.diff(), expected);
            assert!(!document.accept_diff(&before_edit, LineDiff::default()));
            assert_eq!(
                *document.diff(),
                expected,
                "rejection preserves the published result"
            );
        });
    }

    #[gpui::test]
    fn a_refresh_that_keeps_dirty_text_does_not_cancel_reload(cx: &mut TestAppContext) {
        let (document, git) = sample("original", cx);
        git.write_file(Path::new(TARKKA_ROOT), Path::new(PATH), "changed on disk")
            .unwrap();

        document.update(cx, |document, cx| {
            document.edit(0..0, "unsaved ", cx);
            document.reload(cx);
            let stamp = document.start_refresh();
            let refreshed = versions(
                Version::Text("original".into()),
                Version::Text("changed on disk".into()),
            );
            document.refresh(stamp, refreshed, cx);
            assert_eq!(document.text().to_string(), "unsaved original");
        });

        cx.run_until_parked();
        assert_eq!(text(&document, cx), "changed on disk");
        assert!(!document.read_with(cx, |document, _| document.is_dirty()));
    }

    #[gpui::test]
    fn edits_overtake_a_pending_reload(cx: &mut TestAppContext) {
        let (document, git) = sample("original\n", cx);
        git.write_file(Path::new(TARKKA_ROOT), Path::new(PATH), "disk\n")
            .unwrap();
        document.update(cx, |document, cx| {
            document.reload(cx);
            document.edit(0..0, "new edit\n", cx);
        });
        cx.run_until_parked();
        assert_eq!(text(&document, cx), "new edit\noriginal\n");
        assert!(document.read_with(cx, |document, _| document.is_dirty()));
    }

    #[gpui::test]
    fn reloading_a_commit_keeps_its_snapshot_and_history(cx: &mut TestAppContext) {
        let (document, git) = sample_with_source("committed\n", Source::Commit("abc".into()), cx);
        let before = document.read_with(cx, |document, _| document.snapshot());
        git.write_file(Path::new(TARKKA_ROOT), Path::new(PATH), "worktree\n")
            .unwrap();
        document.update(cx, |document, cx| document.reload(cx));
        cx.run_until_parked();

        document.update(cx, |document, cx| {
            assert_eq!(document.snapshot().stamp(), before.stamp());
            assert_eq!(document.text().to_string(), "committed\n");
            assert!(document.undo(cx).is_none());
        });
    }

    #[gpui::test]
    fn reloading_a_recreated_file_makes_it_editable(cx: &mut TestAppContext) {
        let (document, git) = sample("", cx);
        document.update(cx, |document, _| document.set_on_disk(Version::Missing));
        assert!(!document.read_with(cx, |document, _| document.is_editable()));
        git.write_file(Path::new(TARKKA_ROOT), Path::new(PATH), "recreated\n")
            .unwrap();
        document.update(cx, |document, cx| document.reload(cx));
        cx.run_until_parked();

        assert_eq!(text(&document, cx), "recreated\n");
        assert!(document.read_with(cx, |document, _| document.is_editable()));
    }

    #[gpui::test]
    fn an_older_reload_cannot_publish_while_the_latest_is_pending(cx: &mut TestAppContext) {
        let (document, git) = sample("original\n", cx);
        git.write_file(Path::new(TARKKA_ROOT), Path::new(PATH), "latest\n")
            .unwrap();

        document.update(cx, |document, cx| {
            document.reload(cx);
            let older = document.reload_stamp();
            document.reload(cx);
            // Deliver the older result first without depending on executor scheduling.
            document.finish_reload(older, Version::Text("older\n".into()), cx);
            assert_eq!(document.text().to_string(), "original\n");
        });
        cx.run_until_parked();

        assert_eq!(text(&document, cx), "latest\n");
    }

    #[gpui::test]
    fn saving_keeps_original_unicode_and_crlf_bytes_and_snapshot_stamp(cx: &mut TestAppContext) {
        let (document, git) = sample("é\r\n😀\r\n", cx);
        document.update(cx, |document, cx| {
            document.edit(4..8, "中", cx);
            document.save(cx);
        });
        let snapshot = document.read_with(cx, |document, _| document.snapshot());
        cx.run_until_parked();
        assert_eq!(on_disk(&git).as_bytes(), "é\r\n中\r\n".as_bytes());
        document.read_with(cx, |document, _| {
            assert_eq!(document.snapshot().stamp(), snapshot.stamp());
            assert!(!document.is_dirty());
        });
    }

    #[gpui::test]
    async fn typing_undoes_as_one_step(cx: &mut TestAppContext) {
        let (document, _) = open(cx).await;
        let original = text(&document, cx);
        document.update(cx, |document, cx| {
            for (offset, letter) in ["a", "b", "c"].into_iter().enumerate() {
                document.edit(offset..offset, letter, cx);
            }
            document.break_undo_group();
            document.edit(0..0, "!", cx);
        });
        assert!(text(&document, cx).starts_with("!abc"));
        let cursor = document.update(cx, |document, cx| {
            document.undo(cx);
            document.undo(cx)
        });
        assert_eq!(cursor, Some(0));
        assert_eq!(text(&document, cx), original);
        document.update(cx, |document, cx| document.redo(cx));
        assert!(text(&document, cx).starts_with("abc"));
    }

    #[gpui::test]
    async fn undoing_a_forward_delete_puts_the_cursor_after_it(cx: &mut TestAppContext) {
        let (document, _) = open(cx).await;
        let cursor = document.update(cx, |document, cx| {
            document.edit(0..1, "", cx);
            document.edit(0..1, "", cx);
            document.undo(cx)
        });
        assert_eq!(cursor, Some(2));
    }

    #[gpui::test]
    async fn a_new_committed_text_leaves_the_document_clean(cx: &mut TestAppContext) {
        let (document, git) = open(cx).await;
        let disk = on_disk(&git);
        document.update(cx, |document, cx| {
            let stamp = document.start_refresh();
            let versions = versions(Version::Missing, Version::Text(disk));
            document.refresh(stamp, versions, cx)
        });
        cx.run_until_parked();
        document.read_with(cx, |document, _| {
            assert!(!document.is_dirty());
            assert_eq!(document.diff().changes.len(), 1);
        });
    }

    #[gpui::test]
    async fn a_read_from_before_a_save_doesnt_roll_the_text_back(cx: &mut TestAppContext) {
        let (document, _) = open(cx).await;
        let stamp = document.update(cx, |document, _| document.start_refresh());
        let before = text(&document, cx);
        document.update(cx, |document, cx| {
            document.edit(0..0, "saved\n", cx);
            document.save(cx);
        });
        cx.run_until_parked();
        document.update(cx, |document, cx| {
            let versions = versions(Version::Missing, Version::Text(before));
            document.refresh(stamp, versions, cx)
        });
        assert!(text(&document, cx).starts_with("saved\n"));
    }

    #[gpui::test]
    async fn the_diff_follows_edits(cx: &mut TestAppContext) {
        let (document, _) = open(cx).await;
        let before = document.read_with(cx, |document, _| document.diff().changes.len());
        document.update(cx, |document, cx| document.edit(0..0, "// new\n", cx));
        cx.run_until_parked();
        let changes = document.read_with(cx, |document, _| document.diff().changes.clone());
        assert_eq!(changes.len(), before + 1);
        assert_eq!(changes[0].new, 0..1);
    }

    #[gpui::test]
    async fn saving_writes_the_text_and_cleans_the_document(cx: &mut TestAppContext) {
        let (document, git) = open(cx).await;
        document.update(cx, |document, cx| {
            document.edit(0..0, "// first\n", cx);
            document.save(cx);
            // Asked for while the first save runs, so it follows.
            document.edit(0..0, "// second\n", cx);
            document.save(cx);
        });
        cx.run_until_parked();
        assert!(on_disk(&git).starts_with("// second\n// first\n"));
        assert!(!document.read_with(cx, |document, _| document.is_dirty()));
    }

    #[gpui::test]
    async fn a_file_changed_on_disk_isnt_overwritten(cx: &mut TestAppContext) {
        let (document, git) = open(cx).await;
        git.write_file(Path::new(TARKKA_ROOT), Path::new(PATH), "theirs\n")
            .unwrap();
        document.update(cx, |document, cx| {
            document.edit(0..0, "mine\n", cx);
            document.save(cx);
        });
        cx.run_until_parked();
        assert_eq!(on_disk(&git), "theirs\n");
        assert!(document.read_with(cx, |document, _| document.has_conflict()));
        let notices = cx.update(Notices::global);
        notices.read_with(cx, |notices, _| {
            assert_eq!(notices.held().len(), 1);
        });

        document.update(cx, |document, cx| document.reload(cx));
        cx.run_until_parked();
        assert_eq!(text(&document, cx), "theirs\n");
        assert!(!document.read_with(cx, |document, _| document.is_dirty()));
        // Reloading is one undo step, so the dropped edit can come back.
        document.update(cx, |document, cx| document.undo(cx));
        assert!(text(&document, cx).starts_with("mine\n"));
    }

    #[gpui::test]
    async fn auto_save_waits_for_typing_to_stop(cx: &mut TestAppContext) {
        let (document, git) = open(cx).await;
        let delay = Duration::from_secs(1);
        document.update(cx, |document, cx| {
            document.edit(0..0, "a", cx);
            document.save_after(delay, cx);
        });
        cx.executor().advance_clock(delay / 2);
        document.update(cx, |document, cx| {
            document.edit(1..1, "b", cx);
            document.save_after(delay, cx);
        });
        cx.executor().advance_clock(delay / 2);
        cx.run_until_parked();
        assert!(!on_disk(&git).starts_with("ab"));
        cx.executor().advance_clock(delay);
        cx.run_until_parked();
        assert!(on_disk(&git).starts_with("ab"));
    }
}

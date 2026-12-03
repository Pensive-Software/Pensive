//! What a language server reports about a document's new side: its diagnostics, the inlay hints
//! each editor shows, hovers and definitions. Only an uncommitted file that's on disk is analyzed,
//! since the server reads the worktree.
//!
//! Results follow edits made while they were on their way, and diagnostics and hints already
//! shown follow typing, so nothing jumps or blinks while the server catches up.

use std::{collections::VecDeque, ops::Range, sync::Arc};

use futures::StreamExt;
use gpui::{Context, Task};
use text::{Bias, SourceStamp, TextChange};

use super::{Document, DocumentSide, syntax::QueryOwner};
use crate::{
    Definition, Diagnostic, FileEvent, Hover, InlayHint, LanguageSession, Notice, Notices, Origin,
    Reply, SessionFile, Source, Stamped, SyntaxViewport,
};

/// Edits kept for results that arrive late. Older results are dropped and asked for again.
const CHANGE_HISTORY: usize = 64;

#[derive(Default)]
pub(super) struct DocumentSemantic {
    attached: Option<Attached>,
    /// In the current text, ordered by where they start.
    diagnostics: Vec<Diagnostic>,
    /// The latest edits, oldest first, so a result for an earlier revision can follow them.
    changes: VecDeque<TextChange>,
    hints: Vec<HintQuery>,
}

struct Attached {
    provider: String,
    file: Box<dyn SessionFile>,
    _events: Task<()>,
}

/// One editor's inlay hints.
struct HintQuery {
    owner: QueryOwner,
    /// The bytes last asked for and the revision they were asked at, whether or not that
    /// request succeeded, so a failure isn't asked again until something changes.
    requested: Option<(Range<usize>, SourceStamp)>,
    /// In the current text, ordered by offset.
    hints: Vec<InlayHint>,
    pending: Option<Task<()>>,
}

impl Document {
    /// The language server that should analyze this document, if one should.
    pub(crate) fn wanted_language_server(&self) -> Option<String> {
        if self.key.source != Source::Uncommitted || !self.new_present {
            return None;
        }
        self.source_snapshot(DocumentSide::New).language.semantic
    }

    /// The server analyzing it, by provider ID.
    pub fn language_server(&self) -> Option<&str> {
        self.semantic
            .attached
            .as_ref()
            .map(|attached| attached.provider.as_str())
    }

    /// Opens the document in `session`, the running server that `provider` names, unless it
    /// already is or shouldn't be.
    pub(crate) fn attach_language_server(
        &mut self,
        provider: &str,
        session: &Arc<dyn LanguageSession>,
        cx: &mut Context<Self>,
    ) {
        if self.wanted_language_server().as_deref() != Some(provider)
            || self.language_server() == Some(provider)
        {
            return;
        }
        self.detach_language_server(cx);
        let input = self.source_snapshot(DocumentSide::New);
        let opened = session.open(&self.key.path, input.language.language.as_str(), input.text);
        let (file, mut events) = match opened {
            Ok(opened) => opened,
            Err(error) => {
                let title = format!("Couldn't open {} in {provider}", self.key.path.display());
                Notices::post(Notice::failed(title, Origin::Language, &error), cx);
                return;
            }
        };
        let events = cx.spawn(async move |this, cx| {
            while let Some(event) = events.next().await {
                let delivered = this.update(cx, |this, cx| this.language_server_event(event, cx));
                if delivered.is_err() {
                    break;
                }
            }
        });
        self.semantic.attached = Some(Attached {
            provider: provider.into(),
            file,
            _events: events,
        });
        cx.notify();
    }

    /// Closes the document in its server, and forgets what the server said about it.
    pub(super) fn detach_language_server(&mut self, cx: &mut Context<Self>) {
        let semantic = &mut self.semantic;
        if semantic.attached.take().is_none() {
            return;
        }
        semantic.diagnostics.clear();
        for query in &mut semantic.hints {
            query.requested = None;
            query.hints.clear();
            query.pending = None;
        }
        cx.notify();
    }

    /// Detaches from a server it should no longer be in, such as after the file was deleted or
    /// its language changed.
    pub(super) fn check_language_server(&mut self, cx: &mut Context<Self>) {
        if self.language_server().is_some()
            && self.wanted_language_server().as_deref() != self.language_server()
        {
            self.detach_language_server(cx);
        }
    }

    /// Follows an edit: what's shown moves with the text, and the server gets the new text.
    pub(super) fn semantic_changed(&mut self, change: &TextChange, cx: &mut Context<Self>) {
        let semantic = &mut self.semantic;
        follow_diagnostics(&mut semantic.diagnostics, std::slice::from_ref(change));
        for query in &mut semantic.hints {
            follow_hints(&mut query.hints, std::slice::from_ref(change));
        }
        semantic.changes.push_back(change.clone());
        if semantic.changes.len() > CHANGE_HISTORY {
            semantic.changes.pop_front();
        }
        let snapshot = self.snapshot();
        if let Some(attached) = &mut self.semantic.attached
            && let Err(error) = attached.file.change(snapshot)
        {
            let title = format!(
                "{} lost track of {}",
                attached.provider,
                self.key.path.display()
            );
            Notices::post(Notice::failed(title, Origin::Language, &error), cx);
            self.detach_language_server(cx);
        }
    }

    pub(super) fn semantic_saved(&mut self) {
        if let Some(attached) = &mut self.semantic.attached {
            // A server that missed this checks the file again on the next edit.
            attached.file.saved().ok();
        }
    }

    fn language_server_event(&mut self, event: FileEvent, cx: &mut Context<Self>) {
        match event {
            FileEvent::Diagnostics(Stamped { stamp, value }) => {
                let Some(changes) = self.changes_since(&stamp) else {
                    return;
                };
                let mut diagnostics = value;
                follow_diagnostics(&mut diagnostics, &changes);
                diagnostics.sort_by_key(|diagnostic| (diagnostic.range.start, diagnostic.severity));
                self.semantic.diagnostics = diagnostics;
            }
            FileEvent::Refresh => {
                for query in &mut self.semantic.hints {
                    query.requested = None;
                }
            }
            // The session reports why it stopped once, for every file.
            FileEvent::Stopped(_) => self.detach_language_server(cx),
        }
        cx.notify();
    }

    /// The edits from `stamp` to the current text, when they're all still known.
    fn changes_since(&self, stamp: &SourceStamp) -> Option<Vec<TextChange>> {
        let current = self.text_stamp();
        if *stamp == current {
            return Some(Vec::new());
        }
        let changes = &self.semantic.changes;
        let first = changes.iter().position(|change| change.before == *stamp)?;
        Some(changes.range(first..).cloned().collect())
    }

    /// Every problem the server reports in the current text, ordered by where they start.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.semantic.diagnostics
    }

    /// Asks the server about the symbol at `offset`. Resolves to nothing when there's no server,
    /// it has nothing to say, or the text changed meanwhile.
    pub fn hover(&self, offset: usize, cx: &mut Context<Self>) -> Task<Option<Hover>> {
        self.ask(|file| file.hover(offset), cx)
    }

    /// Where the symbol at `offset` is defined, when the server finds it in the worktree.
    pub fn definition(&self, offset: usize, cx: &mut Context<Self>) -> Task<Option<Definition>> {
        self.ask(|file| file.definition(offset), cx)
    }

    /// The server's answer to `request`, unless the text changed while it was on its way.
    fn ask<T: 'static>(
        &self,
        request: impl FnOnce(&dyn SessionFile) -> Reply<Option<T>>,
        cx: &mut Context<Self>,
    ) -> Task<Option<T>> {
        let Some(attached) = &self.semantic.attached else {
            return Task::ready(None);
        };
        let reply = request(attached.file.as_ref());
        cx.spawn(async move |this, cx| {
            let Stamped { stamp, value } = reply.await.ok()?;
            let current = this.read_with(cx, |this, _| this.text_stamp()).ok()?;
            value.filter(|_| stamp == current)
        })
    }

    /// Whether this viewport's hints for `range` are missing or out of date.
    pub fn inlay_hints_needed(&self, viewport: &SyntaxViewport, range: &Range<usize>) -> bool {
        if self.semantic.attached.is_none() {
            return false;
        }
        let owner = QueryOwner::from(viewport);
        let current = self.text_stamp();
        self.semantic
            .hints
            .iter()
            .find(|query| query.owner == owner)
            .is_none_or(|query| {
                query.pending.is_none()
                    && !query.requested.as_ref().is_some_and(|(asked, stamp)| {
                        *stamp == current && asked.start <= range.start && range.end <= asked.end
                    })
            })
    }

    /// Asks for the hints in `range`, which replace this viewport's hints when they arrive. One
    /// request runs at a time for each viewport; ask again once it lands.
    pub fn request_viewport_inlay_hints(
        &mut self,
        viewport: &SyntaxViewport,
        range: Range<usize>,
        cx: &mut Context<Self>,
    ) {
        if !self.inlay_hints_needed(viewport, &range) {
            return;
        }
        let Some(attached) = &self.semantic.attached else {
            return;
        };
        let reply = attached.file.inlay_hints(range.clone());
        let owner = QueryOwner::from(viewport);
        let stamp = self.text_stamp();
        let hints = &mut self.semantic.hints;
        hints.retain(|query| query.owner.is_live());
        let index = match hints.iter().position(|query| query.owner == owner) {
            Some(index) => index,
            None => {
                hints.push(HintQuery {
                    owner: owner.clone(),
                    requested: None,
                    hints: Vec::new(),
                    pending: None,
                });
                hints.len() - 1
            }
        };
        let query = &mut hints[index];
        query.requested = Some((range, stamp));
        query.pending = Some(cx.spawn(async move |this, cx| {
            let result = reply.await;
            this.update(cx, |this, cx| {
                let changes = match &result {
                    Ok(Stamped { stamp, .. }) => this.changes_since(stamp),
                    Err(_) => None,
                };
                let Some(query) = this
                    .semantic
                    .hints
                    .iter_mut()
                    .find(|query| query.owner == owner)
                else {
                    return;
                };
                query.pending = None;
                match (result, changes) {
                    (Ok(Stamped { value, .. }), Some(changes)) => {
                        let mut hints = value;
                        follow_hints(&mut hints, &changes);
                        query.hints = hints;
                    }
                    // Too old to follow, so ask again.
                    (Ok(_), None) => query.requested = None,
                    // Keep the hints there are. It's asked again after the next edit.
                    (Err(_), _) => {}
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// This viewport's hints, ordered by offset, including its last ones while newer are on
    /// their way.
    pub fn inlay_hints(&self, viewport: &SyntaxViewport) -> &[InlayHint] {
        let owner = QueryOwner::from(viewport);
        self.semantic
            .hints
            .iter()
            .find(|query| query.owner == owner)
            .map_or(&[], |query| &query.hints)
    }

    pub(super) fn release_inlay_hints(&mut self, owner: &QueryOwner) {
        self.semantic.hints.retain(|query| query.owner != *owner);
    }
}

fn follow_diagnostics(diagnostics: &mut [Diagnostic], changes: &[TextChange]) {
    for change in changes {
        for diagnostic in diagnostics.iter_mut() {
            diagnostic.range = change.map_range(&diagnostic.range);
        }
    }
}

/// A hint whose surroundings were replaced has nothing left to describe, so it goes.
fn follow_hints(hints: &mut Vec<InlayHint>, changes: &[TextChange]) {
    for change in changes {
        hints.retain_mut(|hint| match change.map_point(hint.offset, Bias::After) {
            Some(offset) => {
                hint.offset = offset;
                true
            }
            None => false,
        });
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use gpui::{AppContext as _, Entity, TestAppContext};

    use super::*;
    use crate::{
        DiagnosticSeverity, FileKey, InlayHintKind, Projects,
        fixtures::{
            FAKE_SERVER, FakeGit, FakeLanguageServers, LANGUAGE_SAMPLE, PENSIVE_ROOT, SYNTAX_SAMPLE,
        },
    };

    async fn open(source: Source, path: &str, cx: &mut TestAppContext) -> Entity<Document> {
        let projects = cx.new(|_| Projects::new(Arc::new(FakeGit::default())));
        projects.update(cx, |projects, cx| {
            projects.set_language_servers(Arc::new(FakeLanguageServers), cx)
        });
        let key = FileKey {
            source,
            path: path.into(),
        };
        projects
            .update(cx, |projects, cx| {
                projects.open_document(PENSIVE_ROOT.into(), key.clone(), cx)
            })
            .await
            .unwrap();
        cx.run_until_parked();
        projects.read_with(cx, |projects, _| {
            projects
                .document(Path::new(PENSIVE_ROOT), &key)
                .unwrap()
                .clone()
        })
    }

    fn text(document: &Document) -> String {
        document.text().to_string()
    }

    #[gpui::test]
    async fn only_an_uncommitted_file_in_a_servers_language_is_analyzed(cx: &mut TestAppContext) {
        let rust = open(Source::Uncommitted, LANGUAGE_SAMPLE, cx).await;
        let java = open(Source::Uncommitted, SYNTAX_SAMPLE, cx).await;
        let commit = open(Source::Commit("5e35ea9".into()), SYNTAX_SAMPLE, cx).await;
        rust.read_with(cx, |document, _| {
            assert_eq!(document.language_server(), Some(FAKE_SERVER));
            let severities: Vec<_> = document
                .diagnostics()
                .iter()
                .map(|diagnostic| diagnostic.severity)
                .collect();
            assert_eq!(
                severities,
                [DiagnosticSeverity::Warning, DiagnosticSeverity::Error]
            );
        });
        for document in [java, commit] {
            document.read_with(cx, |document, _| {
                assert_eq!(document.language_server(), None);
                assert!(document.diagnostics().is_empty());
            });
        }
    }

    #[gpui::test]
    async fn diagnostics_and_hints_follow_typing_until_the_server_answers(cx: &mut TestAppContext) {
        let document = open(Source::Uncommitted, LANGUAGE_SAMPLE, cx).await;
        let viewport = SyntaxViewport::default();
        let (unresolved, binding) = document.update(cx, |document, cx| {
            let len = document.text().len_bytes();
            assert!(document.inlay_hints_needed(&viewport, &(0..len)));
            document.request_viewport_inlay_hints(&viewport, 0..len, cx);
            let text = text(document);
            (text.find("nme").unwrap(), text.find("greeting =").unwrap())
        });
        cx.run_until_parked();
        let (len, before) = document.read_with(cx, |document, _| {
            let hints = document.inlay_hints(&viewport);
            let hint = hints
                .iter()
                .find(|hint| hint.kind == InlayHintKind::Type)
                .unwrap();
            assert_eq!(hint.offset, binding + "greeting".len());
            assert_eq!(hint.label, ": String");
            assert!(!document.inlay_hints_needed(&viewport, &(0..10)));
            (document.text().len_bytes(), hints.to_vec())
        });

        document.update(cx, |document, cx| {
            // Ask again, then type at the start before the answer lands. The answer is for the
            // text before the typing, and follows it.
            document.edit(0..0, "// ", cx);
            document.request_viewport_inlay_hints(&viewport, 0..len + 3, cx);
            document.edit(0..0, "é", cx);
            let error = document.diagnostics().last().unwrap();
            assert_eq!(error.range, unresolved + 5..unresolved + 8);
            assert_eq!(&text(document)[error.range.clone()], "nme");
        });
        cx.run_until_parked();
        document.read_with(cx, |document, _| {
            // Both edits came before every hint: three bytes of `// ` and two of `é`.
            let moved: Vec<_> = before
                .iter()
                .map(|hint| InlayHint {
                    offset: hint.offset + 5,
                    ..hint.clone()
                })
                .collect();
            assert_eq!(document.inlay_hints(&viewport), moved);
            // The answer was for the text before `é`, so the hints are asked for again.
            assert!(document.inlay_hints_needed(&viewport, &(0..10)));
            let error = document.diagnostics().last().unwrap();
            assert_eq!(&text(document)[error.range.clone()], "nme");
        });
    }

    #[gpui::test]
    async fn a_hover_is_dropped_when_the_text_changes_first(cx: &mut TestAppContext) {
        let document = open(Source::Uncommitted, LANGUAGE_SAMPLE, cx).await;
        let call = document.read_with(cx, |document, _| text(document).rfind("greet(").unwrap());
        let hover = document.update(cx, |document, cx| document.hover(call + 1, cx));
        let hover = hover.await.unwrap();
        assert!(
            hover
                .markdown
                .starts_with("```rust\npub fn greet(name: &str) -> String\n```")
        );
        assert!(
            hover
                .markdown
                .ends_with("Greets `name`, shortened to fit the limit.")
        );
        let stale = document.update(cx, |document, cx| {
            let stale = document.hover(call + 1, cx);
            document.edit(0..0, " ", cx);
            stale
        });
        assert_eq!(stale.await, None);
    }

    #[gpui::test]
    async fn a_deleted_file_leaves_its_server(cx: &mut TestAppContext) {
        let document = open(Source::Uncommitted, LANGUAGE_SAMPLE, cx).await;
        document.update(cx, |document, cx| {
            let mut versions = crate::FileVersions {
                old: crate::Version::Text(text(document)),
                new: crate::Version::Missing,
                old_source: document.base_source.clone(),
                new_source: document.new_source.clone(),
            };
            versions.new_source.path = LANGUAGE_SAMPLE.into();
            let stamp = document.start_refresh();
            document.refresh(stamp, versions, cx);
            assert_eq!(document.language_server(), None);
            assert!(document.diagnostics().is_empty());
        });
    }
}

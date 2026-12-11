//! Discarding uncommitted files from the Changes panel: the line that offers Undo where they
//! were, and where the selection goes.

use std::path::{Path, PathBuf};

use components::{Button, ButtonStyle, FadeText, Icon, IconName, ListRow};
use gpui::{AnyElement, App, Context, ElementId, SharedString, div, prelude::*};
use model::{Discarded, FileChange, FileKey, Source};
use theme::{ActiveTheme, IconSize, Typeset};

use super::{Panel, ProjectView};
use crate::view_callback;

/// What discarding a file's changes does to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DiscardVerb {
    /// Puts it back as the last commit has it.
    Discard,
    /// Deletes it, since no commit has it.
    Delete,
}

impl DiscardVerb {
    pub fn of(file: &FileChange) -> Self {
        Self::deleting(file.is_new())
    }

    fn deleting(deleted: bool) -> Self {
        if deleted { Self::Delete } else { Self::Discard }
    }

    pub fn icon(self) -> IconName {
        match self {
            Self::Discard => IconName::RotateCcw,
            Self::Delete => IconName::Trash2,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Discard => "Discard changes",
            Self::Delete => "Delete file",
        }
    }

    /// What the palette calls it for the file named `name`.
    pub fn command(self, name: &str) -> String {
        match self {
            Self::Discard => format!("Discard changes to {name}"),
            Self::Delete => format!("Delete {name}"),
        }
    }

    fn done(self) -> &'static str {
        match self {
            Self::Discard => "Discarded",
            Self::Delete => "Deleted",
        }
    }
}

impl ProjectView {
    /// Discards the uncommitted changes to the files at `paths`, and shows the Changes panel
    /// with its files unfolded, where the line that offers Undo takes their place. The file
    /// after them is shown when one of them was.
    pub(crate) fn discard(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if paths.is_empty() || !self.trusted_or_ask(cx) {
            return;
        }
        self.show_panel(Panel::Changes, cx);
        self.set_uncommitted_open(true, cx);
        let next = self.shown_after(&paths, cx);
        let worktree = self.worktree.clone();
        let discard = self
            .projects
            .update(cx, |projects, cx| projects.discard(&worktree, &paths, cx));
        cx.spawn(async move |this, cx| {
            if discard.await.is_ok() {
                this.update(cx, |this, cx| this.show_after_discard(next, cx))
                    .ok();
            }
        })
        .detach();
    }

    /// [`Self::discard`] for every uncommitted file.
    pub(crate) fn discard_all(&mut self, cx: &mut Context<Self>) {
        let changes = self.changes(cx);
        let paths = changes.uncommitted.iter().map(|file| file.path.clone());
        self.discard(paths.collect(), cx);
    }

    /// The file to show once those at `paths` are discarded, if the selected file is one of
    /// them: the next one down the list that stays, or else the last one above. The outer none
    /// is for a selection the discard leaves alone.
    fn shown_after(&self, paths: &[PathBuf], cx: &App) -> Option<Option<FileKey>> {
        let selected = self.selected_uncommitted()?;
        let changes = self.changes(cx);
        let files = &changes.uncommitted;
        let at = files.iter().position(|file| file.path == selected)?;
        if !paths.contains(&files[at].path) {
            return None;
        }
        let stays = |file: &&FileChange| !paths.contains(&file.path);
        let (above, below) = files.split_at(at);
        let next = below.iter().find(stays).or(above.iter().rfind(stays));
        Some(next.map(|file| uncommitted(&file.path)))
    }

    fn show_after_discard(&mut self, next: Option<Option<FileKey>>, cx: &mut Context<Self>) {
        let Some(next) = next else {
            return;
        };
        self.selected = None;
        match next.filter(|key| self.changes(cx).find(key).is_some()) {
            Some(key) => self.select(key, None, cx),
            None => {
                self.select_first(cx);
                self.show_selected(cx);
                cx.notify();
            }
        }
    }

    /// Brings back the discard whose stash is at `sha`, and shows its first file again.
    fn undo_discard(&mut self, sha: SharedString, cx: &mut Context<Self>) {
        let worktree = self.worktree.clone();
        let first = {
            let mut discarded = self.projects.read(cx).discarded(&worktree);
            let discarded = discarded.find(|discarded| discarded.sha == sha);
            discarded.and_then(|discarded| discarded.paths.first().cloned())
        };
        let undo = self.projects.update(cx, |projects, cx| {
            projects.undo_discard(&worktree, &sha, cx)
        });
        cx.spawn(async move |this, cx| {
            if undo.await.is_err() {
                return;
            }
            this.update(cx, |this, cx| {
                let key = first.map(|path| uncommitted(&path));
                if let Some(key) = key.filter(|key| this.changes(cx).find(key).is_some()) {
                    this.select(key, None, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// The line a discard leaves where its files were: what was discarded, and Undo. The discard
    /// doesn't end while the pointer is on it.
    pub(super) fn discarded_line(&self, sha: &SharedString, cx: &mut Context<Self>) -> AnyElement {
        let projects = self.projects.read(cx);
        let mut discarded = projects.discarded(&self.worktree);
        let Some(discarded) = discarded.find(|discarded| discarded.sha == *sha) else {
            return div().into_any_element();
        };
        let verb = DiscardVerb::deleting(discarded.deleted);
        let what = files_named(discarded);
        let colors = &cx.theme().colors;
        let density = cx.density();
        let held = sha.clone();
        let undone = sha.clone();
        div()
            .id(ElementId::Name(format!("discarded-{sha}").into()))
            .flex()
            .flex_none()
            .items_center()
            .h(density.row_height)
            .px_2()
            .typeset(density.body)
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                let worktree = this.worktree.clone();
                this.projects.update(cx, |projects, cx| {
                    projects.hold_discarded(&worktree, &held, *hovered, cx)
                });
            }))
            .child(
                // As wide as a row's status ring, so the name lines up with the files'.
                div().flex().flex_none().w(ListRow::step(density)).child(
                    div()
                        .flex()
                        .justify_center()
                        .w(density.row_height / 2.)
                        .child(
                            Icon::new(verb.icon())
                                .size(IconSize::Small)
                                .color(colors.text_faint),
                        ),
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(
                        div()
                            .flex_none()
                            .text_color(colors.text_faint)
                            .child(verb.done()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(colors.text_muted)
                            .child(FadeText::new(what)),
                    ),
            )
            .child(
                div().debug_selector(|| "undo-discard".into()).child(
                    Button::new(ElementId::Name(format!("undo-{sha}").into()), "Undo")
                        .style(ButtonStyle::Outline)
                        .small()
                        .on_click(view_callback(cx, move |this: &mut Self, _, cx| {
                            this.undo_discard(undone.clone(), cx)
                        })),
                ),
            )
            .into_any_element()
    }
}

fn uncommitted(path: &Path) -> FileKey {
    FileKey {
        source: Source::Uncommitted,
        path: path.to_path_buf(),
    }
}

/// The one file's name, or how many files there were.
fn files_named(discarded: &Discarded) -> SharedString {
    match &discarded.paths[..] {
        [path] => {
            let name = path.file_name().unwrap_or(path.as_os_str());
            name.to_string_lossy().into_owned().into()
        }
        paths => format!("{} files", paths.len()).into(),
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Entity, TestAppContext, VisualTestContext};
    use model::fixtures;

    use super::*;
    use crate::test_support::{click, project_window};

    const PALETTE: &str = "crates/components/src/palette.rs";
    const ROW: &str = "crates/components/src/palette/row.rs";

    fn selected(view: &Entity<ProjectView>, cx: &mut VisualTestContext) -> Option<PathBuf> {
        view.read_with(cx, |view, _| {
            view.selected_uncommitted().map(Path::to_path_buf)
        })
    }

    fn is_uncommitted(path: &str, view: &Entity<ProjectView>, cx: &mut VisualTestContext) -> bool {
        view.read_with(cx, |view, cx| {
            view.changes(cx).file(Path::new(path)).is_some()
        })
    }

    #[gpui::test]
    async fn undo_brings_a_discarded_file_back_and_shows_it(cx: &mut TestAppContext) {
        let (view, projects, cx) = project_window(fixtures::TARKKA_ROOT.into(), cx).await;
        view.update(cx, |view, cx| view.discard(vec![PALETTE.into()], cx));
        cx.run_until_parked();
        assert!(!is_uncommitted(PALETTE, &view, cx));
        // The file under it takes its place in the editor.
        assert_eq!(selected(&view, cx).as_deref(), Some(Path::new(ROW)));
        let discarded = projects.read_with(cx, |projects, _| {
            let discarded = projects.discarded(Path::new(fixtures::TARKKA_ROOT));
            discarded.map(|it| it.paths.clone()).collect::<Vec<_>>()
        });
        assert_eq!(discarded, [[PathBuf::from(PALETTE)]]);

        let undo = cx.debug_bounds("undo-discard").expect("Undo isn't drawn");
        click(cx, undo.center());
        cx.run_until_parked();
        assert!(is_uncommitted(PALETTE, &view, cx));
        assert_eq!(selected(&view, cx).as_deref(), Some(Path::new(PALETTE)));
        assert!(cx.debug_bounds("undo-discard").is_none());
    }

    #[gpui::test]
    async fn the_file_under_a_discarded_one_is_shown_or_else_the_one_above(
        cx: &mut TestAppContext,
    ) {
        let (view, _, cx) = project_window(fixtures::TARKKA_ROOT.into(), cx).await;
        let files: Vec<_> = view.read_with(cx, |view, cx| {
            let files = view.changes(cx).uncommitted.clone();
            files.into_iter().map(|file| file.path).collect()
        });
        let [.., above, last] = &files[..] else {
            panic!("the sample has too few files");
        };
        view.update(cx, |view, cx| {
            view.select(uncommitted(&files[1]), None, cx);
            view.discard(vec![files[1].clone()], cx)
        });
        cx.run_until_parked();
        assert_eq!(selected(&view, cx).as_ref(), Some(&files[2]));

        view.update(cx, |view, cx| {
            view.select(uncommitted(last), None, cx);
            view.discard(vec![last.clone()], cx)
        });
        cx.run_until_parked();
        assert_eq!(selected(&view, cx).as_ref(), Some(above));
    }

    #[gpui::test]
    async fn discarding_a_file_that_isnt_shown_leaves_the_selection(cx: &mut TestAppContext) {
        let (view, _, cx) = project_window(fixtures::TARKKA_ROOT.into(), cx).await;
        view.update(cx, |view, cx| view.discard(vec![ROW.into()], cx));
        cx.run_until_parked();
        assert!(!is_uncommitted(ROW, &view, cx));
        assert_eq!(selected(&view, cx).as_deref(), Some(Path::new(PALETTE)));
    }

    #[gpui::test]
    async fn discarding_everything_leaves_one_line_and_nothing_selected(cx: &mut TestAppContext) {
        let (view, projects, cx) = project_window(fixtures::TARKKA_ROOT.into(), cx).await;
        view.update(cx, |view, cx| view.discard_all(cx));
        cx.run_until_parked();
        view.read_with(cx, |view, cx| {
            assert!(view.changes(cx).uncommitted.is_empty())
        });
        assert_eq!(selected(&view, cx), None);
        let discards = projects.read_with(cx, |projects, _| {
            projects.discarded(Path::new(fixtures::TARKKA_ROOT)).count()
        });
        assert_eq!(discards, 1);
        assert!(cx.debug_bounds("undo-discard").is_some());
    }
}

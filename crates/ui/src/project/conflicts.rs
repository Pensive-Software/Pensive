//! Settling a merge's conflicts from the main view's header: how many the selected file has
//! left, the steps between them and on to the next conflicted file, and marking a file resolved.

use std::path::{Path, PathBuf};

use components::{Button, ButtonStyle, IconButton, IconName};
use gpui::{Action, AnyElement, App, Context, div, prelude::*};
use model::{DocumentEvent, FileChange, FileKey, Source};
use theme::{ActiveTheme, dp};

use super::ProjectView;
use crate::{
    editor::{ConflictStep, NextConflict, PreviousConflict},
    shortcut::shortcut,
    view_callback,
};

impl ProjectView {
    /// What the header says about conflicts beside the selected file's path. A conflicted file
    /// counts the ones it has left, between arrows that step through them, and once it has none
    /// offers to mark it resolved. Any other uncommitted file leads to the next conflicted one.
    pub(super) fn render_conflict_controls(
        &self,
        key: &FileKey,
        file: &FileChange,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let colors = &cx.theme().colors;
        if !file.is_conflicted() {
            let next = self.conflicted_file(&key.path, ConflictStep::Next, cx)?;
            let name = next.file_name()?.to_string_lossy().into_owned();
            let button = Button::new("next-conflicted", format!("Next: {name}"))
                .icon(IconName::ArrowDown)
                .small()
                .on_click(view_callback(cx, move |this: &mut Self, _, cx| {
                    this.select_uncommitted_path(&next, cx)
                }));
            return (key.source == Source::Uncommitted).then(|| button.into_any_element());
        }
        let editor = self.editor.read(cx);
        let document = editor.document()?.read(cx);
        if document.key() != key {
            return None;
        }
        let controls = div().flex().flex_none().items_center().gap_2();
        let controls = match editor.conflict_count() {
            0 => controls.child("No conflicts left").child(
                Button::new("mark-resolved", "Mark resolved")
                    .icon(IconName::Check)
                    .style(ButtonStyle::Outline)
                    .small()
                    .on_click(view_callback(cx, |this: &mut Self, _, cx| {
                        this.mark_resolved(cx)
                    })),
            ),
            left => {
                let step = |id, icon, name: &str, action: &dyn Action, step| {
                    let tooltip = match shortcut(action, cx) {
                        Some(keys) => format!("{name} ({keys})"),
                        None => name.to_owned(),
                    };
                    IconButton::new(id, icon)
                        .tooltip(tooltip)
                        .on_click(view_callback(cx, move |this: &mut Self, _, cx| {
                            this.editor
                                .update(cx, |editor, cx| editor.step_conflict(step, cx))
                        }))
                };
                let (previous, next) = (ConflictStep::Previous, ConflictStep::Next);
                controls
                    .child(div().text_color(colors.diff_modified).child(match left {
                        1 => "1 conflict".to_owned(),
                        left => format!("{left} conflicts"),
                    }))
                    .child(
                        div()
                            .flex()
                            .child(step(
                                "previous-conflict",
                                IconName::ArrowUp,
                                "Previous conflict",
                                &PreviousConflict,
                                previous,
                            ))
                            // The arrows are one control, so they sit closer than two buttons.
                            .child(div().ml(-dp(6.)).child(step(
                                "next-conflict",
                                IconName::ArrowDown,
                                "Next conflict",
                                &NextConflict,
                                next,
                            ))),
                    )
            }
        };
        Some(controls.into_any_element())
    }

    /// The conflicted file a step from the one at `path` gets to, going round the uncommitted
    /// files. None when no other file is conflicted.
    fn conflicted_file(&self, path: &Path, step: ConflictStep, cx: &App) -> Option<PathBuf> {
        let changes = self.changes(cx);
        let files = &changes.uncommitted;
        let count = files.len();
        let from = files.iter().position(|file| file.path == path);
        (0..count)
            .map(|nth| match step {
                ConflictStep::Next => (from.map_or(0, |from| from + 1) + nth) % count,
                ConflictStep::Previous => (from.unwrap_or(0) + count - 1 - nth) % count,
            })
            .filter(|&index| Some(index) != from)
            .find(|&index| files[index].is_conflicted())
            .map(|index| files[index].path.clone())
    }

    /// Goes on from the selected file's last conflict in the way of `step`: into the next
    /// conflicted file, or round to this file's other end when it's the only one.
    pub(super) fn leave_conflicts(&mut self, step: ConflictStep, cx: &mut Context<Self>) {
        let Some(selected) = self.selected.clone() else {
            return;
        };
        match self.conflicted_file(&selected.path, step, cx) {
            Some(path) => {
                let key = FileKey {
                    source: Source::Uncommitted,
                    path,
                };
                self.entering_conflicts = Some((key.clone(), step));
                self.select(key, None, cx);
            }
            None => self
                .editor
                .update(cx, |editor, cx| editor.enter_conflicts(step, cx)),
        }
    }

    fn select_uncommitted_path(&mut self, path: &Path, cx: &mut Context<Self>) {
        let key = FileKey {
            source: Source::Uncommitted,
            path: path.to_path_buf(),
        };
        self.select(key, None, cx);
    }

    /// Settles the selected file's conflicts once it's open, as clicking through them does, and
    /// then marks it resolved if `mark` is set.
    #[cfg(feature = "mocks")]
    pub fn settle_when_open(&mut self, mark: bool, cx: &mut Context<Self>) {
        let mut settled = false;
        cx.observe(&self.editor, move |this, editor, cx| {
            if !settled && editor.read(cx).conflict_count() > 0 {
                settled = true;
                editor.update(cx, |editor, cx| editor.settle_conflicts(cx));
                if mark {
                    this.mark_resolved(cx);
                }
            }
        })
        .detach();
    }

    /// Saves the selected file and stages it, which is how Git records its conflicts as settled.
    fn mark_resolved(&mut self, cx: &mut Context<Self>) {
        let (Some(key), Some(document)) = (
            self.selected.clone(),
            self.editor.read(cx).document().cloned(),
        ) else {
            return;
        };
        if !self.trusted_or_ask(cx) {
            return;
        }
        if !document.read(cx).is_dirty() {
            return self.stage(&key.path, cx);
        }
        // Git stages the file as it is on disk, so the edits go there first.
        self.resolving = Some(cx.subscribe(&document, move |this, _, event, cx| {
            if matches!(event, DocumentEvent::Saved) {
                this.resolving = None;
                this.stage(&key.path, cx);
            }
        }));
        document.update(cx, |document, cx| document.save(cx));
    }

    fn stage(&mut self, path: &Path, cx: &mut Context<Self>) {
        let worktree = self.worktree.clone();
        self.projects.update(cx, |projects, cx| {
            projects.set_staged(&worktree, path, true, cx)
        });
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui::{Entity, TestAppContext, VisualTestContext};
    use model::{
        GitBackend, Projects, Staging, Version,
        fixtures::{self, CONFLICTED_SAMPLE, FakeGit, HARBOR_ROOT},
    };

    use super::*;
    use crate::text_editing::TextEditing as _;

    /// The other file the sample merge left a conflict in, which sorts first.
    const OTHER: &str = "src/gui/layout.rs";

    /// A window on harbor's view, partway through a merge with two conflicted files.
    async fn merging_window(
        cx: &mut TestAppContext,
    ) -> (
        Entity<ProjectView>,
        Entity<Projects>,
        Arc<FakeGit>,
        &mut VisualTestContext,
    ) {
        crate::test_support::init(cx);
        let git = Arc::new(FakeGit::default());
        let projects = cx.new(|_| fixtures::trusting(git.clone()));
        let open = projects.update(cx, |projects, cx| projects.open(HARBOR_ROOT.into(), cx));
        let project = open.await.unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| {
            ProjectView::new(projects.clone(), project, HARBOR_ROOT.into(), window, cx)
        });
        cx.run_until_parked();
        (view, projects, git, cx)
    }

    /// The selected file's path, how many conflicts it has left, and the line the cursor is on.
    fn place(view: &Entity<ProjectView>, cx: &mut VisualTestContext) -> (String, usize, usize) {
        view.read_with(cx, |view, cx| {
            let editor = view.editor.read(cx);
            let text = editor.document().unwrap().read(cx).text();
            let path = view.selected.as_ref().unwrap().path.display().to_string();
            let line = text.byte_to_line(editor.selection().cursor());
            (path, editor.conflict_count(), line)
        })
    }

    fn step(view: &Entity<ProjectView>, step: ConflictStep, cx: &mut VisualTestContext) {
        view.update(cx, |view, cx| {
            view.editor
                .update(cx, |editor, cx| editor.step_conflict(step, cx))
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    async fn steps_go_through_a_files_conflicts_and_on_to_the_next_conflicted_file(
        cx: &mut TestAppContext,
    ) {
        let (view, _, _, cx) = merging_window(cx).await;
        // The cursor starts in the file's only conflict, under its first marker line.
        assert_eq!(place(&view, cx), (OTHER.to_owned(), 1, 2));
        step(&view, ConflictStep::Next, cx);
        assert_eq!(place(&view, cx), (CONFLICTED_SAMPLE.to_owned(), 2, 2));
        step(&view, ConflictStep::Next, cx);
        assert_eq!(place(&view, cx), (CONFLICTED_SAMPLE.to_owned(), 2, 13));
        // Past the last conflicted file is the first again.
        step(&view, ConflictStep::Next, cx);
        assert_eq!(place(&view, cx), (OTHER.to_owned(), 1, 2));
        // Stepping back lands on the last conflict of the file before.
        step(&view, ConflictStep::Previous, cx);
        assert_eq!(place(&view, cx), (CONFLICTED_SAMPLE.to_owned(), 2, 13));
        step(&view, ConflictStep::Previous, cx);
        assert_eq!(place(&view, cx), (CONFLICTED_SAMPLE.to_owned(), 2, 2));
    }

    #[gpui::test]
    async fn picking_another_file_before_a_step_arrives_drops_the_step(cx: &mut TestAppContext) {
        let (view, _, _, cx) = merging_window(cx).await;
        view.update(cx, |view, cx| {
            view.editor.update(cx, |editor, cx| {
                editor.step_conflict(ConflictStep::Previous, cx);
            });
        });
        view.update(cx, |view, cx| {
            view.select_uncommitted_path(Path::new(OTHER), cx)
        });
        cx.run_until_parked();
        // Coming back to the file by hand lands on its first change, not the step's last conflict.
        view.update(cx, |view, cx| {
            view.select_uncommitted_path(Path::new(CONFLICTED_SAMPLE), cx);
        });
        cx.run_until_parked();
        assert_eq!(place(&view, cx), (CONFLICTED_SAMPLE.to_owned(), 2, 2));
    }

    #[gpui::test]
    async fn marking_a_file_resolved_saves_its_edits_and_stages_it(cx: &mut TestAppContext) {
        let (view, projects, git, cx) = merging_window(cx).await;
        let root = Path::new(HARBOR_ROOT);
        let document = view.read_with(cx, |view, cx| {
            view.editor.read(cx).document().unwrap().clone()
        });
        let settled = "pub fn row_height(metrics: &Metrics) -> f32 {\n    metrics.row_height\n}\n";
        document.update(cx, |document, cx| {
            let all = 0..document.text().len_bytes();
            document.edit(all, settled, cx);
        });
        cx.run_until_parked();
        assert_eq!(place(&view, cx).1, 0);

        view.update(cx, |view, cx| view.mark_resolved(cx));
        cx.run_until_parked();
        let on_disk = git.read_file(root, Path::new(OTHER)).unwrap();
        assert_eq!(on_disk, Version::Text(settled.to_owned()));
        let changes = projects.read_with(cx, |projects, _| projects.changes(root).unwrap().clone());
        let file = changes.file(Path::new(OTHER)).unwrap();
        assert!(!file.is_conflicted());
        assert_eq!(file.staging(), Staging::Staged);
        assert_eq!(changes.conflicted_count(), 1);
    }
}

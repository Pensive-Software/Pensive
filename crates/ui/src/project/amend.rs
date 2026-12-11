//! Amending the branch's newest commit from the commit box and taking it back off the branch,
//! with a warning before either changes a commit that's already pushed.

use components::{IconButton, IconName, MENU_CONTEXT, WarningDialog};
use gpui::{
    AnyElement, App, Context, Focusable as _, MouseButton, SharedString, Window, anchored,
    deferred, div, prelude::*,
};
use model::{Commit, Source, short_sha};
use theme::{ActiveTheme, Typeset};

use super::{Control, Panel, ProjectView, undo_line::UndoLine};
use crate::{
    palette::scrim,
    popover::{self, ClosePopover, Popover, PopoverHost},
    shortcut::shortcut,
    view_callback,
};

/// A change to the newest commit, which waits for an answer when that commit is pushed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Rewrite {
    Amend,
    Undo,
}

impl Rewrite {
    fn title(self) -> &'static str {
        match self {
            Rewrite::Amend => "Amend a pushed commit?",
            Rewrite::Undo => "Undo a pushed commit?",
        }
    }

    /// What it does to a pushed commit, and what that means for the next push.
    fn warning(self) -> String {
        let does = match self {
            Rewrite::Amend => {
                "Amending replaces it with a new commit, so the remote and this branch will \
                 disagree."
            }
            Rewrite::Undo => "Undoing takes it off this branch while the remote keeps it.",
        };
        format!(
            "{does} The next push has to be a force push, which Tarkka can't do yet, so it \
             happens in a terminal."
        )
    }

    fn confirm(self) -> &'static str {
        match self {
            Rewrite::Amend => "Amend anyway",
            Rewrite::Undo => "Undo anyway",
        }
    }
}

impl PopoverHost<Rewrite> for ProjectView {
    fn popover(&mut self) -> &mut Popover<Rewrite> {
        &mut self.changes_panel.warning
    }
}

impl ProjectView {
    /// The branch's newest commit, while Git can amend it or take it off.
    pub(super) fn rewritable(&self, cx: &App) -> Option<Commit> {
        let changes = self.changes(cx);
        let newest = changes.commits.first().filter(|_| changes.can_rewrite());
        newest.cloned()
    }

    /// The commit the commit box is amending, which is only ever the newest.
    pub(super) fn amending(&self, cx: &App) -> Option<Commit> {
        let amending = self.changes_panel.amending.as_ref()?;
        self.rewritable(cx).filter(|commit| commit.sha == *amending)
    }

    /// Starts amending the newest commit: its title goes in the commit box, which the Changes
    /// panel shows with the focus in it. The box holds one line, so the description stays with
    /// the commit.
    pub(crate) fn start_amend(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(commit) = self.rewritable(cx) else {
            return;
        };
        self.changes_panel.amending = Some(commit.sha.clone());
        self.message
            .update(cx, |input, cx| input.set_text(commit.title.clone(), cx));
        self.focus_commit_message(window, cx);
        cx.notify();
    }

    /// Leaves the commit as it was, and the commit box empty.
    pub(super) fn cancel_amend(&mut self, cx: &mut Context<Self>) {
        self.changes_panel.amending = None;
        self.message.update(cx, |input, cx| input.set_text("", cx));
        cx.notify();
    }

    /// Amends `commit` with what's staged and the message typed, after a warning when it's
    /// pushed. Without a message, the button says so instead.
    pub(super) fn amend_typed(
        &mut self,
        commit: &Commit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.message.read(cx).text().trim().is_empty() {
            window.focus(&self.message.focus_handle(cx), cx);
            let notice = model::Notice::hint("Write a commit message first");
            return self.show_notice(Control::Commit, notice, cx);
        }
        if commit.pushed {
            self.open_popover(Rewrite::Amend, window, cx);
        } else {
            self.amend_now(commit, cx);
        }
    }

    /// Amends `commit` under the title typed, with the description it has.
    fn amend_now(&mut self, commit: &Commit, cx: &mut Context<Self>) {
        let message = described(self.message.read(cx).text(), commit);
        self.run_git(
            Control::Commit,
            |projects, worktree, cx| projects.amend(worktree, message, cx),
            |this, (), cx| {
                this.changes_panel.amending = None;
                this.committed(cx)
            },
            cx,
        );
    }

    /// Puts back the commit the last amend replaced.
    fn undo_amend(&mut self, cx: &mut Context<Self>) {
        let worktree = self.worktree.clone();
        self.projects
            .update(cx, |projects, cx| projects.undo_amend(&worktree, cx))
            .detach();
    }

    /// Takes the newest commit off the branch, after a warning when it's pushed. Its changes
    /// stay staged. A merge stays, since committing its changes again wouldn't make a merge.
    pub(crate) fn undo_last_commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let undoable = self.changes(cx).can_undo_commit();
        match self.rewritable(cx).filter(|_| undoable) {
            Some(commit) if commit.pushed => self.open_popover(Rewrite::Undo, window, cx),
            Some(commit) => self.undo_commit_now(commit, cx),
            None => {}
        }
    }

    /// Undoes `commit`, and puts its title in the commit box unless something is typed there,
    /// so committing again makes it as it was. The Changes panel shows its files uncommitted.
    fn undo_commit_now(&mut self, commit: Commit, cx: &mut Context<Self>) {
        if !self.trusted_or_ask(cx) {
            return;
        }
        self.show_panel(Panel::Changes, cx);
        let worktree = self.worktree.clone();
        let undo = self
            .projects
            .update(cx, |projects, cx| projects.undo_commit(&worktree, cx));
        cx.spawn(async move |this, cx| {
            if undo.await.is_err() {
                return;
            }
            this.update(cx, |this, cx| {
                this.changes_panel.amending = None;
                this.set_uncommitted_open(true, cx);
                this.message.update(cx, |input, cx| {
                    if input.text().is_empty() {
                        input.set_text(commit.title.clone(), cx);
                    }
                });
                this.changes_panel.undone = Some(commit.clone());
                let shown = Source::Commit(commit.sha.clone());
                if this
                    .selected
                    .as_ref()
                    .is_some_and(|key| key.source == shown)
                {
                    this.changes_panel.close_commit();
                    this.selected = None;
                    this.select_first(cx);
                    this.show_selected(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The message to commit with when `typed` is in the commit box: with the description of the
    /// commit last undone, while the box still holds that commit's title, since it can't show a
    /// description to keep.
    pub(super) fn message_typed(&mut self, typed: String) -> String {
        match self.changes_panel.undone.take() {
            Some(undone) if typed.trim() == undone.title.as_ref() => {
                described(typed.trim(), &undone)
            }
            _ => typed,
        }
    }

    /// Goes ahead with what the warning asked about.
    fn confirm_rewrite(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(rewrite) = self.changes_panel.warning.key().copied() else {
            return;
        };
        PopoverHost::<Rewrite>::close_popover(self, window, cx);
        match (rewrite, self.rewritable(cx)) {
            (Rewrite::Amend, Some(commit)) => self.amend_now(&commit, cx),
            (Rewrite::Undo, Some(commit)) => self.undo_commit_now(commit, cx),
            (_, None) => {}
        }
    }

    /// The warning over the whole window while it waits for an answer. A click beside it, or
    /// Escape, cancels.
    pub(super) fn rewrite_warning(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (rewrite, opened) = self.changes_panel.warning.shown()?;
        let commit = self.rewritable(cx)?;
        let upstream = self.changes(cx).upstream.as_ref()?.remote.clone();
        let subject = format!("{} is on {upstream}", short_sha(&commit.sha));
        let dialog = WarningDialog::new(
            "rewrite-warning",
            rewrite.title(),
            subject,
            rewrite.warning(),
            rewrite.confirm(),
        )
        .cancel_keys(shortcut(&ClosePopover, cx))
        .on_cancel(popover::dismiss::<Rewrite, _>(cx))
        .on_confirm(view_callback(cx, Self::confirm_rewrite));
        let dismiss = popover::dismiss::<Rewrite, _>(cx);
        let viewport = window.viewport_size();
        let layer = div()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .w(viewport.width)
            .h(viewport.height)
            .bg(scrim(self.scope(), cx))
            .key_context(MENU_CONTEXT)
            .when_some(opened.focus, |layer, focus| layer.track_focus(&focus))
            .on_action(popover::close_on_escape::<Rewrite, _>(cx))
            .on_mouse_down(MouseButton::Left, move |_, window, cx| dismiss(window, cx))
            .child(dialog);
        Some(
            deferred(anchored().position(gpui::Point::default()).child(layer))
                .priority(3)
                .into_any_element(),
        )
    }

    /// The line over the commit box's message while it amends `commit`: which commit, and the
    /// button that stops.
    pub(super) fn amending_line(&self, commit: &Commit, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let colors = &theme.colors;
        let density = cx.density();
        div()
            .flex()
            .items_center()
            .gap_1p5()
            .pl_0p5()
            .typeset(density.small)
            .text_color(colors.text_faint)
            .child("Amending")
            .child(
                div()
                    .flex_1()
                    .font_family(theme.fonts.code.clone())
                    .text_color(colors.text_muted)
                    .child(short_sha(&commit.sha).to_owned()),
            )
            .child(
                IconButton::new("stop-amending", IconName::X)
                    .tooltip("Stop amending")
                    .on_click(view_callback(cx, |this: &mut Self, _, cx| {
                        this.cancel_amend(cx)
                    })),
            )
            .into_any_element()
    }

    /// The line an amend leaves under the commit it made: which commit it replaced, and Undo.
    pub(super) fn amended_line(
        &self,
        replaced: &SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let line = UndoLine {
            kind: "amend",
            id: replaced.clone(),
            icon: IconName::RotateCcw,
            done: "Amended",
            what: short_sha(replaced).to_owned().into(),
            hold: |this: &mut Self, hovered, cx: &mut Context<Self>| {
                let worktree = this.worktree.clone();
                this.projects.update(cx, |projects, cx| {
                    projects.hold_amended(&worktree, hovered, cx)
                });
            },
            undo: Self::undo_amend,
        };
        self.undo_line(line, cx)
    }

    /// Opens the warning about `rewrite`, as picking it on a pushed commit does.
    #[cfg(feature = "mocks")]
    pub fn show_rewrite_warning(
        &mut self,
        rewrite: Rewrite,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_popover(rewrite, window, cx);
    }
}

/// A message with `title` and the description `commit` has, under a blank line.
fn described(title: &str, commit: &Commit) -> String {
    match &commit.description {
        Some(description) => format!("{title}\n\n{description}"),
        None => title.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Entity, TestAppContext, VisualTestContext};
    use model::fixtures;

    use super::{super::CommitStaged, *};
    use crate::test_support::{click, project_window};

    fn newest(view: &Entity<ProjectView>, cx: &mut VisualTestContext) -> Commit {
        view.read_with(cx, |view, cx| view.changes(cx).commits[0].clone())
    }

    fn typed(view: &Entity<ProjectView>, cx: &mut VisualTestContext) -> String {
        view.read_with(cx, |view, cx| view.message.read(cx).text().to_string())
    }

    fn type_title(view: &Entity<ProjectView>, title: &str, cx: &mut VisualTestContext) {
        view.update(cx, |view, cx| {
            view.message
                .update(cx, |input, cx| input.set_text(title.to_owned(), cx))
        });
    }

    fn press_commit(view: &Entity<ProjectView>, cx: &mut VisualTestContext) {
        view.update_in(cx, |view, window, cx| {
            view.commit_staged(&CommitStaged, window, cx)
        });
        cx.run_until_parked();
    }

    fn is_amending(view: &Entity<ProjectView>, cx: &mut VisualTestContext) -> bool {
        view.read_with(cx, |view, cx| view.amending(cx).is_some())
    }

    fn warning(view: &Entity<ProjectView>, cx: &mut VisualTestContext) -> Option<Rewrite> {
        view.read_with(cx, |view, _| view.changes_panel.warning.key().copied())
    }

    #[gpui::test]
    async fn amending_retitles_the_newest_commit_and_undo_puts_it_back(cx: &mut TestAppContext) {
        let (view, _, cx) = project_window(fixtures::TARKKA_ROOT.into(), cx).await;
        let old = newest(&view, cx);
        assert!(old.description.is_some(), "the sample has no description");
        view.update_in(cx, |view, window, cx| view.start_amend(window, cx));
        assert_eq!(typed(&view, cx), old.title.as_ref());
        assert!(is_amending(&view, cx));

        type_title(&view, "A better title", cx);
        press_commit(&view, cx);
        let amended = newest(&view, cx);
        assert_ne!(amended.sha, old.sha);
        assert_eq!(amended.title, "A better title");
        assert_eq!(amended.description, old.description);
        assert_eq!(typed(&view, cx), "");
        assert!(!is_amending(&view, cx));

        let undo = cx.debug_bounds("undo-amend").expect("Undo isn't drawn");
        click(cx, undo.center());
        cx.run_until_parked();
        assert_eq!(newest(&view, cx).sha, old.sha);
        assert!(cx.debug_bounds("undo-amend").is_none());
    }

    #[gpui::test]
    async fn stopping_an_amend_leaves_the_commit_and_empties_the_box(cx: &mut TestAppContext) {
        let (view, _, cx) = project_window(fixtures::TARKKA_ROOT.into(), cx).await;
        let old = newest(&view, cx);
        view.update_in(cx, |view, window, cx| view.start_amend(window, cx));
        view.update(cx, |view, cx| view.cancel_amend(cx));
        assert!(!is_amending(&view, cx));
        assert_eq!(typed(&view, cx), "");
        press_commit(&view, cx);
        assert_eq!(newest(&view, cx).sha, old.sha, "it amended after all");
    }

    #[gpui::test]
    async fn an_undone_commit_is_made_again_as_it_was_by_committing(cx: &mut TestAppContext) {
        let (view, _, cx) = project_window(fixtures::TARKKA_ROOT.into(), cx).await;
        let old = newest(&view, cx);
        view.update_in(cx, |view, window, cx| view.undo_last_commit(window, cx));
        cx.run_until_parked();
        assert_ne!(newest(&view, cx).sha, old.sha);
        assert_eq!(typed(&view, cx), old.title.as_ref());

        press_commit(&view, cx);
        let again = newest(&view, cx);
        assert_eq!(again.title, old.title);
        assert_eq!(again.description, old.description);
        let paths = |commit: &Commit| -> Vec<_> {
            commit.files.iter().map(|file| file.path.clone()).collect()
        };
        for path in paths(&old) {
            assert!(paths(&again).contains(&path), "{}", path.display());
        }
    }

    #[gpui::test]
    async fn a_pushed_commit_is_only_changed_after_the_warning(cx: &mut TestAppContext) {
        let (view, _, cx) = project_window(fixtures::TARKKA_ROOT.into(), cx).await;
        cx.update(|window, _| window.activate_window());
        view.update(cx, |view, cx| view.sync(Control::Push, cx));
        cx.run_until_parked();
        let pushed = newest(&view, cx);
        assert!(pushed.pushed);

        view.update_in(cx, |view, window, cx| view.start_amend(window, cx));
        type_title(&view, "Amended after the push", cx);
        press_commit(&view, cx);
        assert_eq!(warning(&view, cx), Some(Rewrite::Amend));
        assert_eq!(newest(&view, cx).sha, pushed.sha);

        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert_eq!(warning(&view, cx), None);
        assert_eq!(newest(&view, cx).sha, pushed.sha);
        assert!(is_amending(&view, cx), "cancelling stopped the amend");

        press_commit(&view, cx);
        let confirm = cx.debug_bounds("confirm-warning").expect("no warning");
        click(cx, confirm.center());
        cx.run_until_parked();
        assert_eq!(newest(&view, cx).title, "Amended after the push");
        assert_eq!(warning(&view, cx), None);
    }

    #[gpui::test]
    async fn undoing_a_pushed_commit_warns_first(cx: &mut TestAppContext) {
        let (view, _, cx) = project_window(fixtures::TARKKA_ROOT.into(), cx).await;
        view.update(cx, |view, cx| view.sync(Control::Push, cx));
        cx.run_until_parked();
        let pushed = newest(&view, cx);
        view.update_in(cx, |view, window, cx| view.undo_last_commit(window, cx));
        cx.run_until_parked();
        assert_eq!(warning(&view, cx), Some(Rewrite::Undo));
        assert_eq!(newest(&view, cx).sha, pushed.sha);

        let confirm = cx.debug_bounds("confirm-warning").expect("no warning");
        click(cx, confirm.center());
        cx.run_until_parked();
        assert_ne!(newest(&view, cx).sha, pushed.sha);
    }

    /// Harbor's sample is partway through a merge, where Git refuses both.
    #[gpui::test]
    async fn a_merge_left_to_finish_keeps_the_newest_commit_as_it_is(cx: &mut TestAppContext) {
        let (view, _, cx) = project_window("~/code/harbor".into(), cx).await;
        let commits = view.read_with(cx, |view, cx| view.changes(cx).commits.len());
        assert!(commits > 0, "the sample has no commit to refuse");
        view.update_in(cx, |view, window, cx| {
            view.start_amend(window, cx);
            view.undo_last_commit(window, cx);
        });
        cx.run_until_parked();
        assert!(!is_amending(&view, cx));
        let left = view.read_with(cx, |view, cx| view.changes(cx).commits.len());
        assert_eq!(left, commits);
    }
}

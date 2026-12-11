//! The ways out of a branch that has diverged from its upstream, or that stopped partway through
//! bringing it in: the Pull button's menu, Continue and Abort.

use components::{ActionMenu, ButtonStyle, IconName, MenuAction, Opened, Tone};
use gpui::{AnyElement, Context, div, prelude::*};
use model::{Changes, InProgress, Merged, Reconcile};

use super::{Control, ProjectView};
use crate::{view_callback, view_callback_with};

/// The ways the Pull menu offers, in the order it lists them.
const WAYS: [Reconcile; 2] = [Reconcile::Merge, Reconcile::Rebase];

impl ProjectView {
    /// The header's Pull button, with how far behind the upstream the branch is. A click moves
    /// the branch up to it. When the branch has commits of its own too, a click opens a menu of
    /// the ways to bring the upstream in.
    pub(super) fn render_pull(
        &self,
        changes: &Changes,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let upstream = changes.upstream.as_ref();
        let behind = upstream.map_or(0, |upstream| upstream.behind);
        let ahead = changes.ahead_of_upstream();
        // It stays while its outcome shows, though its count is gone by then.
        let offered = behind > 0 && changes.can_merge();
        if !offered && self.notice.on(Control::Pull).is_none() {
            return None;
        }
        let diverged = offered && ahead > 0;
        let button = self
            .result_button("pull", Control::Pull, behind.to_string())
            .icon(IconName::ArrowDownToLine)
            .small()
            .busy(self.is_running(Control::Pull, cx))
            .on_click(view_callback(cx, move |this: &mut Self, _, cx| {
                if diverged {
                    this.pull_menu = !this.pull_menu;
                    cx.notify();
                } else {
                    this.sync(Control::Pull, cx);
                }
            }));
        let menu = (diverged && self.pull_menu).then(|| {
            let remote = upstream.map_or("the upstream".into(), |it| it.remote.clone());
            let commits = |count: usize| match count {
                1 => "1 commit".to_owned(),
                count => format!("{count} commits"),
            };
            let merge = format!("Merge {} from {remote} in", commits(behind));
            let rebase = format!("Rebase {} onto {remote}", commits(ahead));
            // Git won't start a rebase over uncommitted work.
            let dirty = (!changes.can_rebase()).then_some("Commit or stash your changes first");
            let actions = [
                MenuAction::new(IconName::GitMerge, merge),
                MenuAction::new(IconName::GitCommitHorizontal, rebase).unavailable(dirty),
            ];
            ActionMenu::new("pull-menu", actions)
                .opened(Opened::highlighting(self.pull_menu_highlighted))
                .on_pick(view_callback_with(
                    cx,
                    |this: &mut Self, index: usize, _, cx| this.pull_with(WAYS[index], cx),
                ))
                .on_close(view_callback(cx, |this: &mut Self, _, cx| {
                    this.pull_menu = false;
                    cx.notify();
                }))
        });
        let pull = div()
            .relative()
            .child(self.with_notice(Control::Pull, button, cx))
            .children(menu);
        Some(pull.into_any_element())
    }

    /// The header's Abort button, which stands where Pull does while a merge or a rebase is left
    /// to finish. The first click asks, by name. The second aborts, and a click anywhere else
    /// takes the question back.
    pub(super) fn render_abort(
        &self,
        changes: &Changes,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let what = match &changes.in_progress {
            Some(InProgress::Merge(_)) => Some("merge"),
            Some(InProgress::Rebase(_)) => Some("rebase"),
            None => None,
        };
        let aborting = self.is_running(Control::Abort, cx);
        // It stays while its outcome shows, though nothing is left to abort by then.
        if what.is_none() && !aborting && self.notice.on(Control::Abort).is_none() {
            return None;
        }
        let armed = self.abort_armed && what.is_some() && !aborting;
        let label = match what {
            _ if aborting => "Aborting…".to_owned(),
            Some(what) if armed => format!("Abort {what}?"),
            _ => String::new(),
        };
        let button = self
            .result_button("abort", Control::Abort, label)
            .icon(IconName::X)
            .icon_color(|colors| colors.diff_removed)
            .style(ButtonStyle::Secondary)
            .small()
            .busy(aborting);
        let button = if armed {
            button.outcome(Tone::Error)
        } else {
            button
        };
        let button = button.on_click(view_callback(cx, |this: &mut Self, _, cx| {
            if this.abort_armed {
                this.abort(cx);
            } else {
                this.abort_armed = true;
            }
            cx.notify();
        }));
        let abort = div()
            .id("abort")
            .child(self.with_notice(Control::Abort, button, cx))
            .when(armed, |abort| {
                abort.on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.abort_armed = false;
                    cx.notify();
                }))
            });
        Some(abort.into_any_element())
    }

    /// Opens the Pull menu with the action at `highlighted` filled, as the pointer on it does.
    #[cfg(feature = "mocks")]
    pub fn show_pull_menu(&mut self, highlighted: Option<usize>, cx: &mut Context<Self>) {
        self.pull_menu = true;
        self.pull_menu_highlighted = highlighted;
        cx.notify();
    }

    /// Presses Abort once, which asks before it aborts.
    #[cfg(any(test, feature = "mocks"))]
    pub fn arm_abort(&mut self, cx: &mut Context<Self>) {
        self.abort_armed = true;
        cx.notify();
    }

    /// Brings the upstream in by `how`. A merge that stops on conflicts offers Git's message to
    /// commit it with.
    fn pull_with(&mut self, how: Reconcile, cx: &mut Context<Self>) {
        self.pull_menu = false;
        self.run_git(
            Control::Pull,
            move |projects, worktree, cx| projects.pull_with(worktree, how, cx),
            |this, merged, cx| {
                if merged == Merged::Conflicted {
                    this.offer_merge_message(cx);
                }
            },
            cx,
        );
    }

    /// Goes on with the rebase left to finish, as the commit box's button does once its
    /// conflicts are settled.
    pub(super) fn continue_rebase(&mut self, cx: &mut Context<Self>) {
        self.run_git(
            Control::Commit,
            |projects, worktree, cx| projects.continue_rebase(worktree, cx),
            |this, _, cx| this.reselect_if_gone(cx),
            cx,
        );
    }

    /// Aborts the merge or the rebase left to finish.
    pub(crate) fn abort(&mut self, cx: &mut Context<Self>) {
        self.abort_armed = false;
        match self.changes(cx).in_progress {
            Some(InProgress::Merge(_)) => self.abort_merge(cx),
            Some(InProgress::Rebase(_)) => self.run_git(
                Control::Abort,
                |projects, worktree, cx| projects.abort_rebase(worktree, cx),
                |this, (), cx| this.reselect_if_gone(cx),
                cx,
            ),
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{path::Path, sync::Arc};

    use gpui::{Entity, TestAppContext, VisualTestContext};
    use model::{
        Changes, Projects, Severity,
        fixtures::{self, FakeGit, HARBOR_ROOT, TARKKA_ROOT},
    };

    use super::*;

    /// A window on the sample repository at `root`, reading `git`.
    async fn window_on<'a>(
        git: FakeGit,
        root: &'static str,
        cx: &'a mut TestAppContext,
    ) -> (
        Entity<ProjectView>,
        Entity<Projects>,
        &'a mut VisualTestContext,
    ) {
        crate::test_support::init(cx);
        let projects = cx.new(|_| fixtures::trusting(Arc::new(git)));
        let open = projects.update(cx, |projects, cx| projects.open(root.into(), cx));
        let project = open.await.unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| {
            ProjectView::new(projects.clone(), project, root.into(), window, cx)
        });
        cx.run_until_parked();
        (view, projects, cx)
    }

    fn changes(
        projects: &Entity<Projects>,
        root: &str,
        cx: &mut VisualTestContext,
    ) -> Arc<Changes> {
        projects.read_with(cx, |projects, _| {
            projects.changes(Path::new(root)).unwrap().clone()
        })
    }

    /// The severity and title of what shows on `control`.
    fn shown(
        view: &Entity<ProjectView>,
        control: Control,
        cx: &mut VisualTestContext,
    ) -> Option<(Severity, String)> {
        view.read_with(cx, |view, _| {
            let notice = view.notice.on(control)?;
            Some((notice.severity, notice.title.to_string()))
        })
    }

    #[gpui::test]
    async fn a_diverged_branch_pulls_by_the_way_picked_from_the_menu(cx: &mut TestAppContext) {
        let (view, projects, cx) = window_on(FakeGit::default(), TARKKA_ROOT, cx).await;
        let before = changes(&projects, TARKKA_ROOT, cx);
        // Behind and ahead of its upstream, with uncommitted files a rebase won't start over.
        assert!(before.upstream.as_ref().unwrap().behind > 0 && before.ahead_of_upstream() > 0);
        assert!(before.can_merge() && !before.can_rebase());

        view.update(cx, |view, cx| view.pull_with(Reconcile::Rebase, cx));
        cx.run_until_parked();
        let refused = shown(&view, Control::Pull, cx).unwrap();
        assert_eq!(refused.0, Severity::Error);
        assert!(
            changes(&projects, TARKKA_ROOT, cx)
                .upstream
                .as_ref()
                .unwrap()
                .behind
                > 0
        );

        view.update(cx, |view, cx| view.pull_with(Reconcile::Merge, cx));
        cx.run_until_parked();
        let pulled = shown(&view, Control::Pull, cx).unwrap();
        assert_eq!(pulled, (Severity::Success, "Pulled".to_owned()));
        assert_eq!(
            changes(&projects, TARKKA_ROOT, cx)
                .upstream
                .as_ref()
                .unwrap()
                .behind,
            0
        );
    }

    #[gpui::test]
    async fn abort_asks_once_then_ends_the_merge_and_says_so(cx: &mut TestAppContext) {
        let (view, projects, cx) = window_on(FakeGit::default(), HARBOR_ROOT, cx).await;
        assert!(changes(&projects, HARBOR_ROOT, cx).merging().is_some());
        let armed = |cx: &mut VisualTestContext| view.read_with(cx, |view, _| view.abort_armed);
        assert!(!armed(cx));

        view.update(cx, |view, cx| view.arm_abort(cx));
        assert!(armed(cx));
        view.update(cx, |view, cx| view.abort(cx));
        cx.run_until_parked();
        assert!(!armed(cx));
        let after = changes(&projects, HARBOR_ROOT, cx);
        assert!(after.in_progress.is_none());
        assert_eq!(after.conflicted_count(), 0);
        let aborted = shown(&view, Control::Abort, cx).unwrap();
        assert_eq!(aborted, (Severity::Success, "Aborted".to_owned()));
    }

    #[gpui::test]
    async fn the_commit_button_continues_a_rebase_once_its_conflicts_are_settled(
        cx: &mut TestAppContext,
    ) {
        let git = FakeGit::default();
        git.start_rebase(Path::new(HARBOR_ROOT), fixtures::rebasing());
        let (view, projects, cx) = window_on(git, HARBOR_ROOT, cx).await;
        let stopped = changes(&projects, HARBOR_ROOT, cx);
        assert!(stopped.rebasing().is_some() && !stopped.can_continue_rebase());
        let commit = |cx: &mut VisualTestContext| {
            view.update_in(cx, |view, window, cx| {
                view.commit_staged(&super::super::CommitStaged, window, cx)
            });
            cx.run_until_parked();
        };

        // With a conflict left, the button says why it can't go on.
        commit(cx);
        let hint = shown(&view, Control::Commit, cx).unwrap();
        assert_eq!(hint.1, "Resolve the conflicts first");
        assert!(changes(&projects, HARBOR_ROOT, cx).rebasing().is_some());

        // Staging each conflicted file marks it resolved, and then it continues.
        view.update(cx, |view, cx| view.set_all_staged(true, cx));
        cx.run_until_parked();
        assert!(changes(&projects, HARBOR_ROOT, cx).can_continue_rebase());
        commit(cx);
        assert!(changes(&projects, HARBOR_ROOT, cx).in_progress.is_none());
        let rebased = shown(&view, Control::Commit, cx).unwrap();
        assert_eq!(rebased, (Severity::Success, "Rebased".to_owned()));
    }

    #[gpui::test]
    async fn abort_ends_a_rebase_too(cx: &mut TestAppContext) {
        let git = FakeGit::default();
        git.start_rebase(Path::new(HARBOR_ROOT), fixtures::rebasing());
        let (view, projects, cx) = window_on(git, HARBOR_ROOT, cx).await;
        view.update(cx, |view, cx| view.abort(cx));
        cx.run_until_parked();
        let after = changes(&projects, HARBOR_ROOT, cx);
        assert!(after.in_progress.is_none());
        assert_eq!(after.conflicted_count(), 0);
        let aborted = shown(&view, Control::Abort, cx).unwrap();
        assert_eq!(aborted, (Severity::Success, "Aborted".to_owned()));
    }
}

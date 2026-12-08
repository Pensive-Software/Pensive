//! Stashing the uncommitted work and getting it back, and the Stashed row above Uncommitted that
//! pops the newest stash made on this branch.

use components::{ButtonStyle, Icon, IconName, TimelineNode, TimelineRow};
use gpui::{AnyElement, Context, SharedString, div, prelude::*};
use model::{Changes, Notice, Notices, Origin, Restore, Restored, Severity};
use theme::{ActiveTheme, IconSize, Typeset, dp};

use super::{Control, Panel, ProjectView};
use crate::{root::ShowStashes, view_callback};

/// What's done with a stash once it's made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StashVerb {
    /// Brings it back and drops it.
    Pop,
    /// Brings it back and keeps it.
    Apply,
    Drop,
}

impl StashVerb {
    pub(super) fn name(self) -> &'static str {
        match self {
            StashVerb::Pop => "Pop stash",
            StashVerb::Apply => "Apply stash",
            StashVerb::Drop => "Drop stash",
        }
    }
}

impl ProjectView {
    /// Stashes every uncommitted change, or says there's nothing to stash. The Changes panel
    /// shows, since its Stash button reports how it went.
    pub(crate) fn stash(&mut self, cx: &mut Context<Self>) {
        self.show_panel(Panel::Changes, cx);
        let read = self.projects.read(cx).changes(&self.worktree);
        if read.is_some_and(|changes| changes.uncommitted.is_empty()) {
            return self.show_notice(Control::Stash, Notice::hint("Nothing to stash"), cx);
        }
        self.run_git(
            Control::Stash,
            |projects, worktree, cx| projects.stash(worktree, cx),
            |this, (), cx| this.reselect_if_gone(cx),
            cx,
        );
    }

    /// Pops, applies or drops the stash with `sha`. A stash that comes back with conflicts says
    /// so on the Stashed row.
    pub(crate) fn use_stash(&mut self, verb: StashVerb, sha: SharedString, cx: &mut Context<Self>) {
        let control = Control::Stashed(verb);
        let restore = match verb {
            StashVerb::Pop => Restore::Pop,
            StashVerb::Apply => Restore::Apply,
            StashVerb::Drop => {
                return self.run_git(
                    control,
                    move |projects, worktree, cx| projects.drop_stash(worktree, sha, cx),
                    |_, (), _| {},
                    cx,
                );
            }
        };
        self.run_git(
            control,
            move |projects, worktree, cx| projects.restore_stash(worktree, sha, restore, cx),
            move |this, restored, cx| {
                if restored == Restored::Conflicted {
                    let notice = conflicted(verb);
                    Notices::post(notice.clone(), cx);
                    this.show_notice(control, notice, cx);
                }
                if this.selected.is_none() {
                    this.select_first(cx);
                    this.show_selected(cx);
                }
            },
            cx,
        );
    }

    /// The Stashed row, while this branch has stashes: how many, which opens them in the palette,
    /// and Pop for the newest. Any stash's notice shows on Pop.
    pub(super) fn stashed(&self, changes: &Changes, cx: &mut Context<Self>) -> AnyElement {
        let colors = &cx.theme().colors;
        let density = cx.density();
        let branch = self.branch(cx);
        let mut on_branch = changes.stashes_on(branch.as_deref().unwrap_or_default());
        let Some(newest) = on_branch.next() else {
            return div().into_any_element();
        };
        let count = 1 + on_branch.count();
        let sha = newest.sha.clone();
        let control = match self.notice.shown().map(|(control, _)| control) {
            Some(control @ Control::Stashed(_)) => control,
            _ => Control::Stashed(StashVerb::Pop),
        };
        let busy = [StashVerb::Pop, StashVerb::Apply, StashVerb::Drop]
            .into_iter()
            .any(|verb| self.is_running(Control::Stashed(verb)));
        TimelineRow::new()
            .items_center()
            .h(density.row_height + dp(4.))
            .node(TimelineNode::Mark(
                Icon::new(IconName::Archive)
                    .size(IconSize::Medium)
                    .color(colors.text_faint)
                    .into_any_element(),
            ))
            .child(
                div()
                    .id("stashed")
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap_1p5()
                    .h(density.row_height)
                    .ml_1()
                    .px_1()
                    .rounded(density.radius_md)
                    .hover(|label| label.bg(colors.surface_raised))
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(ShowStashes), cx))
                    .child(
                        div()
                            .typeset(density.body)
                            .text_color(colors.text_muted)
                            .child("Stashed"),
                    )
                    .child(
                        div()
                            .typeset(density.small)
                            .text_color(colors.text_faint)
                            .child(format!("{count} on this branch")),
                    ),
            )
            .when(
                changes.can_apply_stash() || self.notice.on(control).is_some(),
                |row| {
                    row.child(
                        self.with_notice(
                            control,
                            self.result_button("pop", control, "Pop")
                                .style(ButtonStyle::Outline)
                                .small()
                                .busy(busy)
                                .on_click(view_callback(cx, move |this: &mut Self, _, cx| {
                                    this.use_stash(StashVerb::Pop, sha.clone(), cx)
                                })),
                        ),
                    )
                },
            )
            .into_any_element()
    }

    /// The Stash button on the Uncommitted row while there's something to stash, which shows
    /// the palette's notices about stashing too.
    pub(super) fn stash_button(
        &self,
        offered: bool,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        // It stays while its outcome shows, though the files are gone by then.
        let shown = offered || self.notice.on(Control::Stash).is_some();
        shown.then(|| {
            let button = components::IconButton::new("stash", IconName::Archive)
                .tooltip("Stash changes")
                .busy(self.is_running(Control::Stash))
                .outcome(self.notice.tone(Control::Stash))
                .on_click(view_callback(cx, |this: &mut Self, _, cx| this.stash(cx)));
            self.with_notice(Control::Stash, button)
        })
    }
}

/// The warning that a stash came back with conflicts to resolve, and was kept.
pub(super) fn conflicted(verb: StashVerb) -> Notice {
    let title = match verb {
        StashVerb::Pop => "Popped with conflicts",
        _ => "Applied with conflicts",
    };
    Notice {
        severity: Severity::Warning,
        origin: Origin::Git,
        title: title.into(),
        detail: Some("Resolve them, then drop the stash. It was kept.".into()),
    }
}

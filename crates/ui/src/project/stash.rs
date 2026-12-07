//! Stashing the uncommitted work, and the Stash button on the Uncommitted row.

use components::IconName;
use gpui::{Context, div, prelude::*};
use model::Notice;

use super::{Control, Panel, ProjectView};
use crate::view_callback;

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
            Self::reselect_if_gone,
            cx,
        );
    }

    /// The Stash button on the Uncommitted row while there's something to stash, which shows
    /// the palette's notices about stashing too.
    pub(super) fn stash_button(&self, has_files: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let button = has_files.then(|| {
            components::IconButton::new("stash", IconName::Archive)
                .tooltip("Stash changes")
                .busy(self.is_running(Control::Stash))
                .on_click(view_callback(cx, |this: &mut Self, _, cx| this.stash(cx)))
        });
        self.with_notice(Control::Stash, div().children(button))
    }
}

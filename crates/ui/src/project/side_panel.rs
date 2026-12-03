//! The frame around the panel beside the rail, at the width its edge was dragged to.

use components::ResizeHandle;
use gpui::{Context, Window, div, prelude::*};
use theme::{Dp, dp};

use super::ProjectView;
use crate::{PANEL, view_callback, view_callback_with};

/// The narrowest the panel drags to. It's never wider than half the window.
const NARROWEST: Dp = dp(200.);

impl ProjectView {
    /// `panel` at the width the user dragged it to.
    pub(super) fn side_panel(
        &self,
        panel: impl IntoElement,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        // The handle measures from where the edge was drawn, which is this width, however many
        // moves arrive before the next frame.
        let shown = self.shown_panel_width(window);
        div()
            .relative()
            .flex()
            .flex_none()
            .w(shown)
            .child(panel)
            .child(
                ResizeHandle::new("panel-edge")
                    .on_resize(view_callback_with(cx, move |this, by, window, cx| {
                        this.panel_width = shown + Dp::from_pixels(by, window.rem_size());
                        cx.notify();
                    }))
                    .on_reset(view_callback(cx, |this, _, cx| {
                        this.panel_width = PANEL;
                        cx.notify();
                    })),
            )
    }

    /// The width it was dragged to, kept within what fits the window now.
    fn shown_panel_width(&self, window: &Window) -> Dp {
        let window_width = Dp::from_pixels(window.viewport_size().width, window.rem_size());
        self.panel_width.min(window_width / 2.).max(NARROWEST)
    }

    /// The width dragged to in the view this one replaces, so a worktree opens at it too.
    pub(crate) fn panel_width(&self) -> Dp {
        self.panel_width
    }

    pub(crate) fn set_panel_width(&mut self, width: Dp) {
        self.panel_width = width;
    }
}

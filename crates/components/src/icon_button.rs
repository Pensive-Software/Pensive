//! A square button that shows only an icon, or a spinner while its work runs.

use gpui::{App, ElementId, SharedString, Window, div, prelude::*};
use theme::{ActiveTheme, ColorRole, Dp, IconSize, dp};

use crate::{
    Callback, Icon, IconName, OnClick as _, Spinner, Tone, callback, outcome, tooltip::text_tooltip,
};

#[derive(IntoElement)]
pub struct IconButton {
    id: ElementId,
    icon: IconName,
    size: Dp,
    color: ColorRole,
    hover_fill: ColorRole,
    tooltip: Option<SharedString>,
    busy: bool,
    outcome: Tone,
    on_click: Option<Callback<()>>,
}

impl IconButton {
    /// A 24 px button with a 14 px icon in `text_muted`.
    pub fn new(id: impl Into<ElementId>, icon: IconName) -> Self {
        Self {
            id: id.into(),
            icon,
            size: dp(24.),
            color: |colors| colors.text_muted,
            hover_fill: |colors| colors.surface_raised,
            tooltip: None,
            busy: false,
            outcome: Tone::Neutral,
            on_click: None,
        }
    }

    /// The button's side. The icon stays 14 px.
    pub fn size(mut self, size: Dp) -> Self {
        self.size = size;
        self
    }

    /// Picks the icon's color role.
    pub fn color(mut self, color: ColorRole) -> Self {
        self.color = color;
        self
    }

    /// The fill under the pointer, `surface_raised` by default. A button on a raised surface
    /// needs a step above it.
    pub fn hover_fill(mut self, fill: ColorRole) -> Self {
        self.hover_fill = fill;
        self
    }

    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    /// Running what it started: a spinner in place of its icon, and clicks ignored.
    pub fn busy(mut self, busy: bool) -> Self {
        self.busy = busy;
        self
    }

    /// How its last use went, shown on it for a moment: an outline in the tone's hue, and a
    /// success or failure's mark in place of its icon.
    pub fn outcome(mut self, outcome: Tone) -> Self {
        self.outcome = outcome;
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(callback(handler));
        self
    }
}

impl RenderOnce for IconButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let mark = outcome::mark(self.outcome, IconSize::Medium, cx);
        let hover = (self.hover_fill)(&cx.theme().colors);
        let color = (self.color)(&cx.theme().colors);
        let radius = cx.density().radius_md;
        let ring = outcome::ring(&self.id, radius, self.outcome, window, cx);
        div()
            .id(self.id)
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(self.size)
            .rounded(radius)
            .hover(move |button| button.bg(hover))
            .map(|button| {
                if self.busy {
                    button.child(Spinner::new("busy").size(IconSize::Medium).color(color))
                } else if let Some(mark) = mark {
                    button.child(mark)
                } else {
                    button.child(Icon::new(self.icon).size(IconSize::Medium).color(color))
                }
            })
            .when_some(self.tooltip, |button, text| {
                button.tooltip(text_tooltip(text))
            })
            .child(ring)
            .when(!self.busy, |button| button.on_click_callback(self.on_click))
    }
}

#[cfg(feature = "mocks")]
pub(crate) fn mocks() -> Vec<mock::Mock> {
    vec![
        mock::Mock::component("icon_button", "gallery", || {
            crate::Gallery::new("IconButton")
                .section(
                    "Icons",
                    [
                        ("Fetch", IconName::RefreshCw),
                        ("Settings", IconName::Settings),
                        ("Minimize", IconName::WindowMinimize),
                        ("Maximize", IconName::WindowMaximize),
                        ("Close", IconName::WindowClose),
                    ]
                    .map(|(label, icon)| (label, IconButton::new(label, icon).into_any_element())),
                )
                .section(
                    "Busy",
                    [(
                        "Fetching",
                        IconButton::new("fetching", IconName::RefreshCw)
                            .busy(true)
                            .into_any_element(),
                    )],
                )
                .section(
                    "Outcomes",
                    [
                        ("Fetched", Tone::Success),
                        ("Couldn't fetch", Tone::Error),
                        ("A hint", Tone::Warning),
                    ]
                    .map(|(label, tone)| {
                        let button = IconButton::new(label, IconName::RefreshCw).outcome(tone);
                        (label, button.into_any_element())
                    }),
                )
                .into_any_element()
        })
        .size(640., 360.),
    ]
}

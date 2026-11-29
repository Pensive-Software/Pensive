//! A labeled button in one of four emphases, with an optional icon and shortcut, that can show
//! its work running.

use gpui::{App, ElementId, FontWeight, Hsla, SharedString, Window, div, prelude::*};
use strum::{IntoStaticStr, VariantArray};
use theme::{ActiveTheme, HAIRLINE, IconSize, ThemeColors, Typeset, dp};

use crate::{Callback, Icon, IconName, OnClick as _, Spinner, callback};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, VariantArray, IntoStaticStr)]
pub enum ButtonStyle {
    /// The brightest fill, for the one action a screen is for.
    Primary,
    /// Everyday actions.
    #[default]
    Secondary,
    /// Emphasis without a bright fill, so the button doesn't outshine content.
    Outline,
    /// The accent blue.
    Accent,
    /// A faint accent fill and edge, for actions on an accent-tinted surface such as a fold.
    Tinted,
}

struct Tone {
    fill: Hsla,
    hover: Hsla,
    border: Hsla,
    label: Hsla,
    divider: Hsla,
    hint: Hsla,
}

impl ButtonStyle {
    fn tone(self, colors: &ThemeColors) -> Tone {
        match self {
            ButtonStyle::Primary => Tone {
                fill: colors.button_primary,
                hover: colors.text,
                border: colors.button_primary,
                label: colors.surface_app,
                divider: colors.text_muted,
                hint: colors.text_disabled,
            },
            ButtonStyle::Secondary => Tone {
                fill: colors.button_secondary,
                hover: colors.surface_selected,
                border: colors.border_subtle,
                label: colors.text,
                divider: colors.border,
                hint: colors.text_faint,
            },
            ButtonStyle::Outline => Tone {
                fill: colors.button_secondary,
                hover: colors.surface_selected,
                border: colors.text_muted,
                label: colors.text_strong,
                divider: colors.border,
                hint: colors.text_faint,
            },
            ButtonStyle::Accent => Tone {
                fill: colors.accent_solid,
                hover: colors.accent_solid_hover,
                border: colors.accent_solid,
                label: colors.accent_label,
                divider: colors.accent_border,
                hint: colors.accent_label.opacity(0.8),
            },
            ButtonStyle::Tinted => Tone {
                fill: colors.accent_solid.opacity(0.1),
                hover: colors.accent_solid.opacity(0.2),
                border: colors.accent_border,
                label: colors.accent_fg,
                divider: colors.accent_border,
                hint: colors.accent_fg,
            },
        }
    }
}

/// Where a button sits in a [`ButtonGroup`](crate::ButtonGroup): only the group's outer ends
/// are rounded, and neighbors share the edge between them.
#[derive(Clone, Copy)]
pub(crate) struct Joined {
    pub(crate) first: bool,
    pub(crate) last: bool,
}

#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    label: SharedString,
    style: ButtonStyle,
    icon: Option<IconName>,
    shortcut: Option<SharedString>,
    small: bool,
    disabled: bool,
    busy: bool,
    hovered: bool,
    pub(crate) joined: Option<Joined>,
    on_click: Option<Callback<()>>,
}

impl Button {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            style: ButtonStyle::default(),
            icon: None,
            shortcut: None,
            small: false,
            disabled: false,
            busy: false,
            hovered: false,
            joined: None,
            on_click: None,
        }
    }

    pub fn style(mut self, style: ButtonStyle) -> Self {
        self.style = style;
        self
    }

    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    /// The keys that press it, shown inside after a divider so they read as this button's.
    pub fn shortcut(mut self, keys: impl Into<SharedString>) -> Self {
        self.shortcut = Some(keys.into());
        self
    }

    /// 24 px tall instead of 28.
    pub fn small(mut self) -> Self {
        self.small = true;
        self
    }

    /// Grayed out, without its shortcut, and ignoring clicks.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Running what it started: a spinner in place of its icon, and clicks ignored, without
    /// graying out. The label should say what's running, such as "Committing…".
    pub fn busy(mut self, busy: bool) -> Self {
        self.busy = busy;
        self
    }

    /// Draws it as hovered, for a mock. The pointer does the same.
    pub fn hovered(mut self, hovered: bool) -> Self {
        self.hovered = hovered;
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(callback(handler));
        self
    }
}

impl RenderOnce for Button {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = &cx.theme().colors;
        let density = cx.density();
        let tone = self.style.tone(colors);
        let (fill, border, label) = if self.disabled {
            (
                colors.surface_raised,
                colors.border_subtle,
                colors.text_disabled,
            )
        } else if self.hovered {
            (tone.hover, tone.border, tone.label)
        } else {
            (tone.fill, tone.border, tone.label)
        };
        let radius = if self.small {
            density.radius_sm
        } else {
            density.radius_md
        };
        let Joined { first, last } = self.joined.unwrap_or(Joined {
            first: true,
            last: true,
        });
        // A joined button is one segment of a group, so its icon sits closer to a short label.
        let icon = |icon| match self.joined {
            Some(_) => Icon::new(icon).exact_size(density.icon_sm - dp(2.)),
            None => Icon::new(icon).size(IconSize::Small),
        };
        div()
            .id(self.id)
            .flex()
            .flex_none()
            .items_center()
            .when_else(
                self.joined.is_some(),
                |button| button.gap_1(),
                |button| button.gap_2(),
            )
            .h(if self.small { dp(24.) } else { dp(28.) })
            .when_else(self.small, |button| button.px_2(), |button| button.px_3())
            .when(first, |button| button.rounded_l(radius).border_l_1())
            .when(last, |button| button.rounded_r(radius))
            .border_y_1()
            .border_r_1()
            .border_color(border)
            .bg(fill)
            .text_color(label)
            .typeset(density.small)
            .font_weight(FontWeight::MEDIUM)
            .whitespace_nowrap()
            .map(|button| {
                if self.busy {
                    button.child(Spinner::new("busy").color(label))
                } else {
                    button.children(self.icon.map(|name| icon(name).color(label)))
                }
            })
            .child(self.label)
            .when(!self.disabled && !self.busy, |button| {
                button
                    .hover(move |button| button.bg(tone.hover))
                    .when_some(self.shortcut, |button, keys| {
                        button
                            .child(div().w(HAIRLINE).h(dp(12.)).bg(tone.divider))
                            .child(
                                div()
                                    .font_weight(FontWeight::NORMAL)
                                    .text_color(tone.hint)
                                    .child(keys),
                            )
                    })
                    .on_click_callback(self.on_click)
            })
    }
}

#[cfg(feature = "mocks")]
pub(crate) fn mocks() -> Vec<mock::Mock> {
    #[derive(Clone, Copy, VariantArray, IntoStaticStr)]
    enum Shape {
        Plain,
        Shortcut,
        Icon,
        Small,
        Disabled,
        Busy,
    }

    vec![
        mock::Mock::component("button", "gallery", || {
            crate::Gallery::new("Button")
                .matrix(
                    "Styles",
                    ButtonStyle::VARIANTS,
                    Shape::VARIANTS,
                    |style, shape| {
                        let button = Button::new("button", "Commit 3 files").style(style);
                        match shape {
                            Shape::Plain => button,
                            Shape::Shortcut => button.shortcut("Ctrl Enter"),
                            Shape::Icon => Button::new("button", "2")
                                .style(style)
                                .icon(IconName::ArrowUpFromLine),
                            Shape::Small => Button::new("button", "2")
                                .style(style)
                                .icon(IconName::ArrowUpFromLine)
                                .small(),
                            Shape::Disabled => Button::new("button", "Nothing staged")
                                .style(style)
                                .disabled(true),
                            Shape::Busy => {
                                Button::new("button", "Committing…").style(style).busy(true)
                            }
                        }
                        .into_any_element()
                    },
                )
                .into_any_element()
        })
        .size(1440., 384.),
    ]
}

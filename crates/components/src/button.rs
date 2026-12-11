//! A labeled button in one of four emphases or as a warning that it discards work, with an
//! optional icon and shortcut, that can show its work running.

use gpui::{App, ElementId, FontWeight, Hsla, SharedString, Window, div, prelude::*};
use strum::{IntoStaticStr, VariantArray};
use theme::{ActiveTheme, ColorRole, HAIRLINE, IconSize, ThemeColors, Typeset, dp};

use crate::{Callback, Icon, IconName, OnClick as _, Spinner, callback, outcome};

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
    /// The removed red on its edge and label, for an action that discards work.
    Danger,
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
                hint: colors.accent_hint,
            },
            ButtonStyle::Tinted => Tone {
                fill: colors.accent_tint,
                hover: colors.accent_tint_hover,
                border: colors.accent_border,
                label: colors.accent_fg,
                divider: colors.accent_border,
                hint: colors.accent_fg,
            },
            ButtonStyle::Danger => Tone {
                fill: colors.button_secondary,
                hover: colors.surface_selected,
                border: colors.error_outline,
                label: colors.diff_removed,
                divider: colors.border,
                hint: colors.text_faint,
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
    icon_color: Option<ColorRole>,
    shortcut: Option<SharedString>,
    small: bool,
    disabled: bool,
    busy: bool,
    outcome: crate::Tone,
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
            icon_color: None,
            shortcut: None,
            small: false,
            disabled: false,
            busy: false,
            outcome: crate::Tone::Neutral,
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

    /// Picks the icon's color role, where the label's own wouldn't say what the icon means, such
    /// as the red of an X that undoes something.
    pub fn icon_color(mut self, color: ColorRole) -> Self {
        self.icon_color = Some(color);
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

    /// How its last use went, shown on it for a moment: its outline takes the tone's hue, and a
    /// success or failure shows the tone's mark in place of its icon. The label should say what
    /// happened, such as "Pushed".
    pub fn outcome(mut self, outcome: crate::Tone) -> Self {
        self.outcome = outcome;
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
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let bare = self.label.is_empty();
        let size = cx.density().small;
        let label = outcome::label(
            &self.id,
            self.label,
            self.outcome,
            size,
            FontWeight::MEDIUM,
            window,
            cx,
        );
        let mark = outcome::mark(self.outcome, IconSize::Small, cx);
        let colors = &cx.theme().colors;
        let density = cx.density();
        let tone = self.style.tone(colors);
        let (fill, border, text) = if self.disabled {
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
        let id = self.id.clone();
        let button = div()
            .id(self.id)
            .flex()
            .flex_none()
            .items_center()
            // A button with no label is its icon alone, with nothing to keep it apart from.
            .when(!bare, |button| {
                button.when_else(
                    self.joined.is_some(),
                    |button| button.gap_1(),
                    |button| button.gap_2(),
                )
            })
            .h(if self.small { dp(24.) } else { dp(28.) })
            .when_else(self.small, |button| button.px_2(), |button| button.px_3())
            .when(first, |button| button.rounded_l(radius).border_l_1())
            .when(last, |button| button.rounded_r(radius))
            .border_y_1()
            .border_r_1()
            .bg(fill)
            .text_color(text)
            .typeset(density.small)
            .font_weight(FontWeight::MEDIUM)
            .whitespace_nowrap()
            .map(|button| {
                if self.busy {
                    button.child(Spinner::new("busy").color(text))
                } else if let Some(mark) = mark {
                    button.child(mark)
                } else {
                    let color = match self.icon_color {
                        Some(color) if !self.disabled => color(colors),
                        _ => text,
                    };
                    button.children(self.icon.map(|name| icon(name).color(color)))
                }
            })
            .child(label)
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
            });
        outcome::outline(button, &id, Some(border), self.outcome, window, cx)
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
        Succeeded,
        Failed,
        Hinted,
    }

    vec![
        mock::Mock::component("button", "gallery", || {
            crate::Gallery::new("Button")
                .matrix(
                    "Styles",
                    ButtonStyle::VARIANTS,
                    Shape::VARIANTS,
                    |style, shape| {
                        // Each its own, so no two share an animation's state.
                        let id = format!("{}-{}", <&str>::from(style), <&str>::from(shape));
                        let new = |label: &'static str| Button::new(id.clone(), label);
                        let button = new("Commit 3 files").style(style);
                        match shape {
                            Shape::Plain => button,
                            Shape::Shortcut => button.shortcut("Ctrl Enter"),
                            Shape::Icon => new("2").style(style).icon(IconName::ArrowUpFromLine),
                            Shape::Small => new("2")
                                .style(style)
                                .icon(IconName::ArrowUpFromLine)
                                .small(),
                            Shape::Disabled => new("Nothing staged").style(style).disabled(true),
                            Shape::Busy => new("Committing…").style(style).busy(true),
                            Shape::Succeeded => new("Pushed")
                                .style(style)
                                .icon(IconName::ArrowUpFromLine)
                                .outcome(crate::Tone::Success),
                            Shape::Failed => new("Couldn't push")
                                .style(style)
                                .icon(IconName::ArrowUpFromLine)
                                .outcome(crate::Tone::Error),
                            Shape::Hinted => new("Nothing staged")
                                .style(style)
                                .outcome(crate::Tone::Warning),
                        }
                        .into_any_element()
                    },
                )
                .into_any_element()
        })
        .size(2048., 384.),
    ]
}

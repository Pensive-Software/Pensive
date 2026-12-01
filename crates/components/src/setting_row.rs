//! One setting in a card: its name and description, its control, and once it's changed, a button
//! before the control that goes back to the default.

use std::ops::Range;

use gpui::{
    AnyElement, App, ElementId, HighlightStyle, SharedString, StyledText, Window, div, prelude::*,
};
use theme::{ActiveTheme, IconSize, Typeset, dp};

use crate::{Callback, Icon, IconButton, IconName, Tag, callback, tooltip::text_tooltip};

/// A link at the end of a row's note.
struct Link {
    text: SharedString,
    tooltip: SharedString,
    on_click: Callback<()>,
}

#[derive(IntoElement)]
pub struct SettingRow {
    id: ElementId,
    name: SharedString,
    tag: Option<SharedString>,
    description: SharedString,
    matches: Vec<Range<usize>>,
    control: AnyElement,
    note: Option<SharedString>,
    link: Option<Link>,
    warning: Option<SharedString>,
    default: Option<SharedString>,
    on_reset: Option<Callback<()>>,
}

impl SettingRow {
    pub fn new(
        id: impl Into<ElementId>,
        name: impl Into<SharedString>,
        description: impl Into<SharedString>,
        control: impl IntoElement,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            tag: None,
            description: description.into(),
            matches: Vec::new(),
            control: control.into_any_element(),
            note: None,
            link: None,
            warning: None,
            default: None,
            on_reset: None,
        }
    }

    /// Tags the name with `tag`, such as the project whose settings change the value.
    pub fn tag(mut self, tag: Option<SharedString>) -> Self {
        self.tag = tag;
        self
    }

    /// Byte ranges of the name that matched a search.
    pub fn matches(mut self, matches: Vec<Range<usize>>) -> Self {
        self.matches = matches;
        self
    }

    /// Shows `note` under the description, for something worth knowing about the value.
    pub fn note(mut self, note: Option<SharedString>) -> Self {
        self.note = note;
        self
    }

    /// Adds `text` after the note as a link, which shows `tooltip` and runs `on_click`.
    pub fn link(
        mut self,
        text: impl Into<SharedString>,
        tooltip: impl Into<SharedString>,
        on_click: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.link = Some(Link {
            text: text.into(),
            tooltip: tooltip.into(),
            on_click: callback(on_click),
        });
        self
    }

    /// Shows `warning` under the description, for a value that costs something.
    pub fn warning(mut self, warning: Option<SharedString>) -> Self {
        self.warning = warning;
        self
    }

    /// Marks the setting as changed. The reset button's tooltip names `default`.
    pub fn changed_from(mut self, default: Option<SharedString>) -> Self {
        self.default = default;
        self
    }

    pub fn on_reset(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_reset = Some(callback(handler));
        self
    }
}

impl RenderOnce for SettingRow {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = &cx.theme().colors;
        let density = cx.density();
        let reset = self.default.zip(self.on_reset).map(|(default, handler)| {
            IconButton::new("reset", IconName::RotateCcw)
                .size(dp(20.))
                .hover_fill(|colors| colors.surface_selected)
                .tooltip(format!("Reset to {default}"))
                .on_click(move |window, cx| handler((), window, cx))
        });
        let name =
            StyledText::new(self.name).with_highlights(self.matches.into_iter().map(|range| {
                (
                    range,
                    HighlightStyle {
                        color: Some(colors.accent_fg),
                        ..Default::default()
                    },
                )
            }));
        div()
            .id(self.id)
            .flex()
            .items_center()
            .gap_4()
            .px(density.row_padding)
            .py((density.row_height - dp(8.)) / 2.)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .typeset(density.body)
                            .text_color(colors.text)
                            .child(name)
                            .children(self.tag.map(Tag::new)),
                    )
                    .child(
                        div()
                            .typeset(density.small)
                            .text_color(colors.text_faint)
                            .child(self.description),
                    )
                    .when(self.note.is_some() || self.link.is_some(), |text| {
                        text.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_x_1()
                                .mt_0p5()
                                .typeset(density.small)
                                .text_color(colors.text_muted)
                                .children(self.note)
                                .children(self.link.map(|link| {
                                    let on_click = link.on_click;
                                    div()
                                        .id("link")
                                        .min_w_0()
                                        .underline()
                                        .text_decoration_color(colors.text_faint)
                                        .cursor_pointer()
                                        .hover(|link| {
                                            link.text_color(colors.text)
                                                .text_decoration_color(colors.text_muted)
                                        })
                                        .tooltip(text_tooltip(link.tooltip))
                                        .on_click(move |_, window, cx| on_click((), window, cx))
                                        .child(link.text)
                                })),
                        )
                    })
                    .children(self.warning.map(|warning| {
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .mt_0p5()
                            .typeset(density.small)
                            .text_color(colors.diff_modified)
                            .child(
                                Icon::new(IconName::TriangleAlert)
                                    .size(IconSize::Small)
                                    .color(colors.diff_modified),
                            )
                            .child(warning)
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .children(reset)
                    .child(self.control),
            )
    }
}

#[cfg(feature = "mocks")]
pub(crate) fn mocks() -> Vec<mock::Mock> {
    use crate::{Card, SegmentedControl, Select, Toggle};

    vec![
        mock::Mock::component("setting_row", "gallery", || {
            div()
                .p_6()
                .w(dp(640.))
                .child(
                    Card::new("rows").rows([
                        SettingRow::new(
                            "theme",
                            "Theme",
                            "The colors, and the fonts unless they're set below",
                            Select::new("theme-select", "nord"),
                        )
                        .note(Some("Saved in".into()))
                        .link(
                            "~/.config/pensive/themes/nord.toml",
                            "Click to open in Files",
                            |_, _| {},
                        )
                        .into_any_element(),
                        SettingRow::new(
                            "density",
                            "Density",
                            "Calm has larger text and 30 px rows",
                            SegmentedControl::new("density-control", ["Calm", "Dense"], Some(1)),
                        )
                        .tag(Some("pensive".into()))
                        .changed_from(Some("Calm".into()))
                        .on_reset(|_, _| {})
                        .into_any_element(),
                        SettingRow::new(
                            "tabs",
                            "Show tabs",
                            "All, Active and Commands in the search field",
                            Toggle::new("tabs-toggle", true),
                        )
                        .matches(std::iter::once(0..4).collect())
                        .into_any_element(),
                        SettingRow::new(
                            "code-colors",
                            "Code colors",
                            "Syntax colors from another theme. Follows Theme until it's set",
                            Select::new("code-colors-select", "Pensive Light"),
                        )
                        .warning(Some(
                            "Made for light themes, so contrast might be harmed".into(),
                        ))
                        .changed_from(Some("From the theme".into()))
                        .on_reset(|_, _| {})
                        .into_any_element(),
                    ]),
                )
                .into_any_element()
        })
        .size(640., 350.),
    ]
}

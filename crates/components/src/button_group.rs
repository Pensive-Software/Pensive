//! Buttons joined into one control, for a few related actions that sit side by side.

use gpui::{App, Window, div, prelude::*};

use crate::{Button, button::Joined};

#[derive(IntoElement)]
pub struct ButtonGroup {
    buttons: Vec<Button>,
}

impl ButtonGroup {
    pub fn new(buttons: impl IntoIterator<Item = Button>) -> Self {
        Self {
            buttons: buttons.into_iter().collect(),
        }
    }
}

impl RenderOnce for ButtonGroup {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let last = self.buttons.len().saturating_sub(1);
        div()
            .flex()
            .flex_none()
            .children(
                self.buttons
                    .into_iter()
                    .enumerate()
                    .map(|(index, mut button)| {
                        button.joined = Some(Joined {
                            first: index == 0,
                            last: index == last,
                        });
                        button
                    }),
            )
    }
}

#[cfg(feature = "mocks")]
pub(crate) fn mocks() -> Vec<mock::Mock> {
    use crate::{ButtonStyle, IconName};

    /// The fold's buttons in the editor, which reveal folded lines.
    fn fold(style: ButtonStyle, hovered: Option<usize>) -> gpui::AnyElement {
        let buttons = [
            (IconName::ArrowDown, "20"),
            (IconName::ArrowUp, "20"),
            (IconName::ChevronsUpDown, "All"),
        ];
        ButtonGroup::new(
            buttons
                .into_iter()
                .enumerate()
                .map(|(index, (icon, label))| {
                    Button::new(index, label)
                        .style(style)
                        .icon(icon)
                        .small()
                        .hovered(hovered == Some(index))
                }),
        )
        .into_any_element()
    }

    vec![
        mock::Mock::component("button_group", "gallery", || {
            crate::Gallery::new("ButtonGroup")
                .section(
                    "Styles",
                    [ButtonStyle::Secondary, ButtonStyle::Tinted]
                        .map(|style| (<&str>::from(style), fold(style, None))),
                )
                .section(
                    "Hovered",
                    [("First", 0), ("Middle", 1), ("Last", 2)]
                        .map(|(label, index)| (label, fold(ButtonStyle::Tinted, Some(index)))),
                )
                .section(
                    "One button",
                    [(
                        "Rounded on both ends",
                        ButtonGroup::new([Button::new("all", "All")
                            .style(ButtonStyle::Tinted)
                            .icon(IconName::ChevronsUpDown)
                            .small()])
                        .into_any_element(),
                    )],
                )
                .into_any_element()
        })
        .size(640., 420.),
    ]
}

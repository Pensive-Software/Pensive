//! A conflict side's two answers, an arrow that takes it and an X that leaves it out, or the one
//! it got.

use gpui::{AnyElement, App, ElementId, Hsla, Window, div, prelude::*};
use strum::{IntoStaticStr, VariantArray};
use theme::{ActiveTheme, IconSize, Typeset, dp};

use crate::{Callback, Icon, IconName, child_id, tooltip::text_tooltip};

/// What a side of a conflict was answered with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, VariantArray, IntoStaticStr)]
pub enum Answer {
    /// It goes into the result.
    Accepted,
    /// It's left out.
    Dismissed,
}

impl Answer {
    fn tooltip(self) -> &'static str {
        match self {
            Answer::Accepted => "Accept this side",
            Answer::Dismissed => "Dismiss this side",
        }
    }
}

#[derive(IntoElement)]
pub struct AnswerButtons {
    id: ElementId,
    arrow: IconName,
    answer: Option<Answer>,
    compact: bool,
    mirrored: bool,
    on_answer: Option<Callback<Answer>>,
}

impl AnswerButtons {
    /// Both buttons. `arrow` points from the side to where its lines go.
    pub fn new(id: impl Into<ElementId>, arrow: IconName) -> Self {
        Self {
            id: id.into(),
            arrow,
            answer: None,
            compact: false,
            mirrored: false,
            on_answer: None,
        }
    }

    /// Smaller buttons closer together, and an answer as its mark alone, for the slot beside a
    /// line in a pane.
    pub fn compact(mut self, compact: bool) -> Self {
        self.compact = compact;
        self
    }

    /// The X first, so the arrow sits next to where it points, for a side on the left.
    pub fn mirrored(mut self, mirrored: bool) -> Self {
        self.mirrored = mirrored;
        self
    }

    /// The answer the side got, which shows in place of the buttons.
    pub fn answer(mut self, answer: Option<Answer>) -> Self {
        self.answer = answer;
        self
    }

    pub fn on_answer(mut self, handler: impl Fn(Answer, &mut Window, &mut App) + 'static) -> Self {
        self.on_answer = Some(std::rc::Rc::new(handler));
        self
    }

    fn button(
        &self,
        answer: Answer,
        icon: IconName,
        edge: Hsla,
        mark: Hsla,
        cx: &App,
    ) -> AnyElement {
        let colors = &cx.theme().colors;
        let density = cx.density();
        let line = density.code.line_height;
        let (width, height) = if self.compact {
            (line, line - dp(2.))
        } else {
            (line + dp(6.), line)
        };
        let hover = colors.surface_selected;
        let on_answer = self.on_answer.clone();
        div()
            .id(child_id(&self.id, <&str>::from(answer)))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(width)
            .h(height)
            .border_1()
            .border_color(edge)
            .rounded(density.radius_sm)
            .bg(colors.button_secondary)
            .hover(move |button| button.bg(hover))
            .child(Icon::new(icon).size(IconSize::Medium).color(mark))
            .tooltip(text_tooltip(answer.tooltip().into()))
            .when_some(on_answer, |button, on_answer| {
                button.on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    on_answer(answer, window, cx);
                })
            })
            .into_any_element()
    }
}

impl RenderOnce for AnswerButtons {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = &cx.theme().colors;
        let row = div().flex().flex_none().items_center();
        match self.answer {
            None => {
                let accept = self.button(
                    Answer::Accepted,
                    self.arrow,
                    colors.text_muted,
                    colors.text_strong,
                    cx,
                );
                let dismiss = self.button(
                    Answer::Dismissed,
                    IconName::X,
                    colors.control_outline,
                    colors.text_muted,
                    cx,
                );
                let buttons = if self.mirrored {
                    [dismiss, accept]
                } else {
                    [accept, dismiss]
                };
                row.when_else(self.compact, |row| row.gap(dp(2.)), |row| row.gap_2())
                    .children(buttons)
            }
            Some(answer) => {
                let (icon, hue) = match answer {
                    Answer::Accepted => (IconName::Check, colors.diff_added),
                    Answer::Dismissed => (IconName::X, colors.text_faint),
                };
                row.gap(dp(6.))
                    .typeset(cx.density().small)
                    .text_color(colors.text_faint)
                    .child(Icon::new(icon).size(IconSize::Medium).color(hue))
                    .when(!self.compact, |row| row.child(<&str>::from(answer)))
            }
        }
    }
}

#[cfg(feature = "mocks")]
pub(crate) fn mocks() -> Vec<mock::Mock> {
    vec![
        mock::Mock::component("answer_buttons", "gallery", || {
            crate::Gallery::new("AnswerButtons")
                .section(
                    "Waiting for an answer",
                    [
                        ("Ours", IconName::ChevronsRight),
                        ("Theirs", IconName::ChevronsLeft),
                    ]
                    .map(|(label, arrow)| {
                        (label, AnswerButtons::new(label, arrow).into_any_element())
                    }),
                )
                .section(
                    "Compact, for a pane",
                    [
                        ("Ours, mirrored", IconName::ChevronsRight, None, true),
                        ("Theirs", IconName::ChevronsLeft, None, false),
                        (
                            "Accepted",
                            IconName::ChevronsLeft,
                            Some(Answer::Accepted),
                            false,
                        ),
                        (
                            "Dismissed",
                            IconName::ChevronsLeft,
                            Some(Answer::Dismissed),
                            false,
                        ),
                    ]
                    .map(|(label, arrow, answer, mirrored)| {
                        let buttons = AnswerButtons::new(label, arrow)
                            .answer(answer)
                            .compact(true)
                            .mirrored(mirrored);
                        (label, buttons.into_any_element())
                    }),
                )
                .section(
                    "Answered",
                    Answer::VARIANTS.iter().map(|&answer| {
                        let label = <&str>::from(answer);
                        let buttons = AnswerButtons::new(label, IconName::ChevronsRight);
                        (label, buttons.answer(Some(answer)).into_any_element())
                    }),
                )
                .into_any_element()
        })
        .size(560., 420.),
    ]
}

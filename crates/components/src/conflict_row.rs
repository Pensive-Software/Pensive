//! The rows that frame a conflict among a diff's lines: a label over each side, and the edge
//! under the last.

use gpui::{AnyElement, App, FontWeight, SharedString, Window, div, prelude::*};
use theme::{ActiveTheme, HAIRLINE, Typeset, dp};

use crate::diff::{edge_bar, number_column};

/// The label over one side of a conflict, which stands where Git's marker line for it is: whose
/// side it is, what Git calls it, then whatever answers for it.
#[derive(IntoElement)]
pub struct SideLabel {
    side: SharedString,
    name: SharedString,
    muted: bool,
    trailing: Option<AnyElement>,
}

impl SideLabel {
    pub fn new(side: impl Into<SharedString>, name: impl Into<SharedString>) -> Self {
        Self {
            side: side.into(),
            name: name.into(),
            muted: false,
            trailing: None,
        }
    }

    /// Draws the side's name without the conflict's hue, for a side that's only there to read.
    pub fn muted(mut self, muted: bool) -> Self {
        self.muted = muted;
        self
    }

    /// Follows the names, such as the side's answer buttons.
    pub fn trailing(mut self, trailing: impl IntoElement) -> Self {
        self.trailing = Some(trailing.into_any_element());
        self
    }
}

impl RenderOnce for SideLabel {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let colors = &theme.colors;
        let density = cx.density();
        div()
            .flex()
            .w_full()
            .h(density.row_height)
            .child(number_column())
            .child(edge_bar(Some(colors.diff_modified)))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap_2()
                    .pl_3()
                    .overflow_hidden()
                    .border_t_1()
                    .border_color(colors.warning_outline)
                    .bg(colors.conflict_fill)
                    .font_family(theme.fonts.ui.clone())
                    .typeset(density.small)
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if self.muted {
                                colors.text_muted
                            } else {
                                colors.diff_modified
                            })
                            .child(self.side),
                    )
                    .child(
                        div()
                            .mr(dp(6.))
                            .font_family(theme.fonts.code.clone())
                            .text_color(colors.text_muted)
                            .child(self.name),
                    )
                    .children(self.trailing),
            )
    }
}

/// The line under a conflict's last side, where Git's closing marker is.
#[derive(IntoElement)]
pub struct ConflictEdge;

impl RenderOnce for ConflictEdge {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        div().flex().w_full().child(number_column()).child(
            div()
                .flex_1()
                .h(HAIRLINE)
                .bg(cx.theme().colors.warning_outline),
        )
    }
}

#[cfg(feature = "mocks")]
pub(crate) fn mocks() -> Vec<mock::Mock> {
    use crate::{Answer, AnswerButtons, IconName, LineKind, diff::Sample};

    fn conflict(ours: Option<Answer>) -> AnyElement {
        div()
            .w(dp(640.))
            .py_1()
            .whitespace_nowrap()
            .child(Sample(
                LineKind::Context,
                Some(12),
                "    let size = base * scale;",
                None,
            ))
            .child(
                SideLabel::new("Ours", "HEAD")
                    .trailing(AnswerButtons::new("ours", IconName::ChevronsRight).answer(ours)),
            )
            .child(Sample(
                LineKind::Conflict,
                Some(14),
                "    size.round()",
                None,
            ))
            .child(SideLabel::new("Base", "1d0c7be").muted(true))
            .child(Sample(LineKind::Conflict, Some(16), "    size", None))
            .child(
                SideLabel::new("Theirs", "master")
                    .trailing(AnswerButtons::new("theirs", IconName::ChevronsLeft)),
            )
            .child(Sample(
                LineKind::Conflict,
                Some(18),
                "    let size = size.max(MIN_FONT);",
                None,
            ))
            .child(Sample(
                LineKind::Conflict,
                Some(19),
                "    size.round()",
                None,
            ))
            .child(ConflictEdge)
            .child(Sample(LineKind::Context, Some(21), "}", None))
            .into_any_element()
    }

    vec![
        mock::Mock::component("conflict_row", "gallery", || {
            crate::Gallery::new("Conflict rows")
                .section(
                    "A conflict among a diff's lines",
                    [(
                        "Each side waiting, with the diff3 style's base",
                        conflict(None),
                    )],
                )
                .section(
                    "Once a side has its answer",
                    [("Ours accepted", conflict(Some(Answer::Accepted)))],
                )
                .into_any_element()
        })
        .size(800., 780.),
    ]
}

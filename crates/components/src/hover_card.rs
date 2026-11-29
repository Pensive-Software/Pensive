//! A raised box under the pointer that says what's under it: the problems there, then what a
//! language server says about the symbol, in blocks of code and text.

use gpui::{App, ElementId, SharedString, Window, div, prelude::*};
use theme::{ActiveTheme, Dp, HAIRLINE, IconSize, Shadow, Typeset, dp};

use crate::Tone;

/// Wide enough for most signatures on one line.
const MAX_WIDTH: Dp = dp(560.);
/// Longer documentation scrolls.
const MAX_HEIGHT: Dp = dp(360.);

/// One block of what's said about a symbol.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HoverBlock {
    /// Code, in the code font, one line per line.
    Code(SharedString),
    /// A paragraph, which wraps. A line break starts a new line, as in a list.
    Text(SharedString),
    /// A line between sections.
    Rule,
}

#[derive(IntoElement)]
pub struct HoverCard {
    id: ElementId,
    problems: Vec<(Tone, SharedString, Option<SharedString>)>,
    blocks: Vec<HoverBlock>,
}

impl HoverCard {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            problems: Vec::new(),
            blocks: Vec::new(),
        }
    }

    /// A problem at the pointer, with what reported it, such as `rustc`.
    pub fn problem(
        mut self,
        tone: Tone,
        message: impl Into<SharedString>,
        source: Option<SharedString>,
    ) -> Self {
        self.problems.push((tone, message.into(), source));
        self
    }

    pub fn blocks(mut self, blocks: impl IntoIterator<Item = HoverBlock>) -> Self {
        self.blocks.extend(blocks);
        self
    }

    /// Whether it has anything to show.
    pub fn is_empty(&self) -> bool {
        self.problems.is_empty() && self.blocks.is_empty()
    }
}

impl RenderOnce for HoverCard {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let colors = &theme.colors;
        let density = cx.density();
        let divider = !self.problems.is_empty() && !self.blocks.is_empty();
        let lines = |text: &SharedString| {
            text.split('\n')
                .map(|line| div().child(SharedString::from(line.to_owned())))
                .collect::<Vec<_>>()
        };
        let problems = self.problems.into_iter().map(|(tone, message, source)| {
            div()
                .flex()
                .items_start()
                .gap_1p5()
                .children(tone.icon(IconSize::Small, colors).map(|icon| {
                    // Centered on the first line of the message.
                    div()
                        .flex()
                        .items_center()
                        .h(density.small.line_height)
                        .child(icon)
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(colors.text_strong)
                        .children(lines(&message)),
                )
                .children(source.map(|source| div().text_color(colors.text_faint).child(source)))
        });
        let blocks = self.blocks.into_iter().map(|block| match block {
            HoverBlock::Code(code) => div()
                .font_family(theme.fonts.code.clone())
                .typeset(density.code)
                .text_color(colors.text_strong)
                .children(lines(&code))
                .into_any_element(),
            HoverBlock::Text(text) => div()
                .text_color(colors.text)
                .children(lines(&text))
                .into_any_element(),
            HoverBlock::Rule => div()
                .h(HAIRLINE)
                .bg(colors.border_subtle)
                .into_any_element(),
        });
        div()
            .id(self.id)
            .flex()
            .flex_col()
            .gap_2()
            .max_w(MAX_WIDTH)
            .max_h(MAX_HEIGHT)
            .overflow_y_scroll()
            .px_2p5()
            .py_2()
            .rounded(density.radius_md)
            .border_1()
            .border_color(colors.border)
            .bg(colors.surface_raised)
            .shadow(Shadow::Small.layers(cx))
            .font_family(theme.fonts.ui.clone())
            .typeset(density.small)
            .whitespace_normal()
            // The editor under it doesn't take the pointer's clicks or scrolling.
            .occlude()
            .children(problems)
            .children(divider.then(|| div().h(HAIRLINE).bg(colors.border_subtle)))
            .children(blocks)
    }
}

#[cfg(feature = "mocks")]
pub(crate) fn mocks() -> Vec<mock::Mock> {
    vec![
        mock::Mock::component("hover_card", "gallery", || {
            let signature = HoverBlock::Code("pub fn greet(name: &str) -> String".into());
            let docs = HoverBlock::Text("Greets `name`, shortened to fit the limit.".into());
            let card = |id: &'static str| HoverCard::new(id);
            crate::Gallery::new("Hover card")
                .section(
                    "Problems",
                    [
                        (
                            "Error",
                            card("error")
                                .problem(
                                    Tone::Error,
                                    "cannot find value `nme` in this scope",
                                    Some("rustc".into()),
                                )
                                .into_any_element(),
                        ),
                        (
                            "Warning and a note",
                            card("warning")
                                .problem(
                                    Tone::Warning,
                                    "not yet implemented",
                                    Some("clippy".into()),
                                )
                                .problem(Tone::Neutral, "expected due to this", None)
                                .into_any_element(),
                        ),
                    ],
                )
                .section(
                    "Symbols",
                    [
                        (
                            "Signature and docs",
                            card("docs")
                                .blocks([signature.clone(), docs.clone()])
                                .into_any_element(),
                        ),
                        (
                            "Sections",
                            card("sections")
                                .blocks([
                                    HoverBlock::Code("smoke".into()),
                                    HoverBlock::Rule,
                                    HoverBlock::Code(
                                        "pub struct Limits {
    pub chars: usize,
}"
                                        .into(),
                                    ),
                                    HoverBlock::Text(
                                        "How long things may be.
- chars: characters, not bytes"
                                            .into(),
                                    ),
                                ])
                                .into_any_element(),
                        ),
                    ],
                )
                .section(
                    "Both",
                    [(
                        "A problem on a symbol",
                        card("both")
                            .problem(
                                Tone::Error,
                                "mismatched types
expected `u8`, found `&str`",
                                Some("rustc".into()),
                            )
                            .blocks([signature, docs])
                            .into_any_element(),
                    )],
                )
                .into_any_element()
        })
        .size(820., 720.),
    ]
}

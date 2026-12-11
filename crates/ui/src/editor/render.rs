//! Draws the editor: its rows, the folds between them, each conflict's labels, and the text it
//! scrolls.

use std::ops::Range;

use components::{
    Answer, AnswerButtons, Button, ButtonGroup, ButtonStyle, ConflictEdge, DiffRow, IconName,
    LineKind, SideLabel,
};
use gpui::{
    AnchoredPositionMode, AnyElement, App, Context, CursorStyle, ElementId, ElementInputHandler,
    Hsla, MouseButton, TextRun, UnderlineStyle, WeakEntity, Window, anchored, canvas, deferred,
    div, list, point, prelude::*,
};
use model::{
    ConflictSide, Diagnostic, DiagnosticSeverity, Document, DocumentSide, SyntaxViewport,
    changed_words,
};
use theme::{ActiveTheme, ThemeColors, Typeset, dp};

use super::{
    Editor,
    display_line::{DisplayLine, InlineText, Underlines, local_range, runs},
    keys::CONTEXT,
    line::{LineElement, LineInteraction},
    rows::{Mode, Row, STEP},
    syntax::foregrounds,
};
use crate::text_editing::{self, movement};

impl Editor {
    fn render_row(
        &self,
        index: usize,
        this: &WeakEntity<Self>,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let (Some(row), Some(document)) = (self.rows.get(index), &self.document) else {
            return div().into_any_element();
        };
        let document = document.read(cx);
        let colors = &cx.theme().colors;
        let panes = self.shows_panes();
        // The three panes mark the result whatever the mode, since the sides say what changed.
        let marks = panes || self.mode != Mode::Plain;
        let word = |kind: LineKind| kind.word_fill(colors);
        let display_line =
            |side, start, text: String, highlights: &[_], marked: Option<&Range<usize>>, dimmed| {
                let mut base = window.text_style().to_run(text.len());
                let foregrounds = if dimmed {
                    base.color = colors.text_disabled;
                    Vec::new()
                } else {
                    foregrounds(
                        document.syntax_spans(&self.syntax_viewport, side),
                        start,
                        &text,
                        &colors.syntax,
                    )
                };
                // Only the file in the worktree is analyzed.
                let (problems, hints, link) = match side {
                    DocumentSide::New => (
                        problems(document.diagnostics(), start, &text, colors, window),
                        hints(document, &self.syntax_viewport, start, &text, &base, colors),
                        self.link
                            .as_ref()
                            .and_then(|link| local_range(&text, start, link)),
                    ),
                    DocumentSide::Base => (Vec::new(), Vec::new(), None),
                };
                let underlines = Underlines {
                    problems: &problems,
                    marked,
                    link: link.as_ref(),
                };
                let styles = runs(&text, base, &foregrounds, highlights, underlines);
                DisplayLine::compose(start, text, styles, &hints).into()
            };
        // A line of the text, which the cursor can sit on. `replaced` is the committed line it
        // took the place of and the fill for the words that differ from it.
        let text_line = |line: usize, kind, dimmed, replaced: Option<(usize, Hsla)>| {
            let (start, text) = movement::line(document.text(), line);
            let end = start + text.len();
            let highlights: Vec<_> = replaced
                .map(|(pair, color)| {
                    changed_words(document.base_line(pair), &text)
                        .1
                        .into_iter()
                        .map(|range| (range, color))
                        .collect()
                })
                .unwrap_or_default();
            let selected = &self.selection.range;
            let selection = (selected.start <= end
                && selected.end >= start
                && !selected.is_empty())
            .then(|| {
                let from = selected.start.max(start);
                let to = selected.end.min(end);
                (from..to, selected.end > end)
            });
            let cursor = self.selection.cursor();
            let focused = self.focus_handle.is_focused(window);
            let marked = self
                .selection
                .marked
                .as_ref()
                .and_then(|range| local_range(&text, start, range));
            let element = LineElement {
                display: display_line(
                    DocumentSide::New,
                    start,
                    text,
                    &highlights,
                    marked.as_ref(),
                    dimmed,
                ),
                interaction: Some(LineInteraction {
                    line,
                    selection,
                    cursor: (focused && (start..=end).contains(&cursor)).then_some(cursor),
                    autoscroll: self.autoscroll.then(|| this.clone()),
                    layouts: self.layouts.clone(),
                }),
                scroll_x: self.scroll_x,
            };
            let row = DiffRow::new(kind, Some(line + 1), element).narrow(panes);
            let Some((x, card)) = self.hover_card(line, cx) else {
                return row.into_any_element();
            };
            // The card hangs from this row, which in the three panes starts a pane in.
            let x = if panes {
                x - self.list.viewport_bounds().size.width / 3.
            } else {
                x
            };
            let margin = dp(8.).to_pixels(window.rem_size());
            let hovered = this.clone();
            // Right below the row, so the pointer reaches it without crossing other text,
            // from where it rests, and inside the window.
            let card =
                anchored()
                    .position_mode(AnchoredPositionMode::Local)
                    .position(point(x, window.line_height()))
                    .snap_to_window_with_margin(margin)
                    .child(div().id("hover-card").child(card).on_hover(
                        move |hovered_now, _, cx| {
                            hovered
                                .update(cx, |this, cx| this.hover_card_hovered(*hovered_now, cx))
                                .ok();
                        },
                    ));
            div()
                .relative()
                .child(row)
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .child(deferred(card).with_priority(1)),
                )
                .into_any_element()
        };
        let center = match row.clone() {
            Row::Line { line, added, pair } => {
                let kind = if added && marks {
                    LineKind::Added
                } else {
                    LineKind::Context
                };
                text_line(line, kind, false, pair.zip(word(kind)).filter(|_| marks))
            }
            Row::Sided {
                line,
                conflict,
                side,
            } => {
                // What won't go into the result reads as set aside.
                let dimmed = side == ConflictSide::Base
                    || self.conflicts.answer(conflict, side) == Some(Answer::Dismissed);
                text_line(line, LineKind::Conflict, dimmed, None)
            }
            Row::SideLabel { conflict, side } => self.render_side_label(conflict, side, this),
            Row::ConflictEnd => ConflictEdge.into_any_element(),
            Row::Gap => self.render_gap(cx),
            Row::Band { conflict, nth } => self.render_band(conflict, nth, window, cx),
            Row::Removed { line, pair } => {
                let text = document.base_line(line);
                let highlights: Vec<_> = pair
                    .zip(word(LineKind::Removed))
                    .filter(|(pair, _)| marks && *pair < document.text().len_lines())
                    .map(|(pair, color)| {
                        changed_words(text, &movement::line(document.text(), pair).1)
                            .0
                            .into_iter()
                            .map(|range| (range, color))
                            .collect()
                    })
                    .unwrap_or_default();
                let element = LineElement {
                    display: display_line(
                        DocumentSide::Base,
                        document
                            .base_line_range(line)
                            .map_or(0, |range| range.start),
                        text.to_owned(),
                        &highlights,
                        None,
                        false,
                    ),
                    scroll_x: self.scroll_x,
                    interaction: None,
                };
                div()
                    .cursor(CursorStyle::Arrow)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(DiffRow::new(LineKind::Removed, None, element))
                    .into_any_element()
            }
            Row::Fold { lines, down, up } => self.render_fold(lines, down, up, this, cx),
        };
        self.beside_sides(index, center, this, window, cx)
    }

    /// Whose side of a conflict the lines under it are and what Git calls it, then the buttons
    /// that answer for it, or the answer it has. The base both sides started from has neither.
    fn render_side_label(
        &self,
        index: usize,
        side: ConflictSide,
        this: &WeakEntity<Self>,
    ) -> AnyElement {
        let Some(conflict) = self.conflicts.all().get(index) else {
            return div().into_any_element();
        };
        let (name, arrow) = match side {
            ConflictSide::Ours => ("Ours", Some(IconName::ChevronsRight)),
            ConflictSide::Base => ("Base", None),
            ConflictSide::Theirs => ("Theirs", Some(IconName::ChevronsLeft)),
        };
        let label = SideLabel::new(name, conflict.label(side).to_owned()).muted(arrow.is_none());
        let label = match arrow {
            Some(arrow) => {
                let this = this.clone();
                let id = ElementId::Name(format!("answer-{index}-{name}").into());
                label.trailing(
                    AnswerButtons::new(id, arrow)
                        .answer(self.conflicts.answer(index, side))
                        .on_answer(move |answer, _, cx| {
                            this.update(cx, |this, cx| this.answer(index, side, answer, cx))
                                .ok();
                        }),
                )
            }
            None => label,
        };
        div()
            .cursor(CursorStyle::Arrow)
            // A click on a label is for its buttons, not for placing the cursor.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(label)
            .into_any_element()
    }

    /// Buttons that show hidden lines from the top, from the bottom, or all of them, then how
    /// many are hidden.
    fn render_fold(
        &self,
        lines: Range<usize>,
        down: bool,
        up: bool,
        this: &WeakEntity<Self>,
        cx: &App,
    ) -> AnyElement {
        let theme = cx.theme();
        let density = cx.density();
        let reveal = |range: Range<usize>| {
            let this = this.clone();
            move |_: &mut Window, cx: &mut App| {
                this.update(cx, |this, cx| this.reveal(range.clone(), cx))
                    .ok();
            }
        };
        let step = STEP.min(lines.len());
        let id = |name: &str| ElementId::Name(format!("fold-{name}-{}", lines.start).into());
        div()
            // A click on a fold is for its buttons, not for placing the cursor.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .flex()
            .w_full()
            .items_center()
            .gap_1()
            .h(density.row_height + dp(4.))
            .my_0p5()
            .px_2()
            .border_y_1()
            .border_color(theme.colors.accent_border)
            .bg(theme.colors.fold_fill)
            .font_family(theme.fonts.ui.clone())
            .typeset(density.small)
            .text_color(theme.colors.accent_fg)
            .child(ButtonGroup::new(
                [
                    down.then(|| {
                        Button::new(id("down"), step.to_string())
                            .icon(IconName::ArrowDown)
                            .on_click(reveal(lines.start..lines.start + step))
                    }),
                    up.then(|| {
                        Button::new(id("up"), step.to_string())
                            .icon(IconName::ArrowUp)
                            .on_click(reveal(lines.end - step..lines.end))
                    }),
                    Some(
                        Button::new(id("all"), "All")
                            .icon(IconName::ChevronsUpDown)
                            .on_click(reveal(lines.clone())),
                    ),
                ]
                .into_iter()
                .flatten()
                .map(|button| button.style(ButtonStyle::Tinted).small()),
            ))
            .child(div().pl_2().child(match lines.len() {
                1 => "1 unchanged line".to_string(),
                count => format!("{count} unchanged lines"),
            }))
            .into_any_element()
    }
}

/// Wavy underlines under the problems on a line, as disjoint ranges of its text. Where problems
/// overlap, the most severe shows. A hint's isn't drawn: it's in the hover card.
fn problems(
    diagnostics: &[Diagnostic],
    start: usize,
    text: &str,
    colors: &ThemeColors,
    window: &Window,
) -> Vec<(Range<usize>, UnderlineStyle)> {
    let end = start + text.len();
    let spans: Vec<(Range<usize>, DiagnosticSeverity)> = diagnostics
        .iter()
        .take_while(|diagnostic| diagnostic.range.start <= end)
        .filter(|diagnostic| diagnostic.severity != DiagnosticSeverity::Hint)
        .filter_map(|diagnostic| {
            let range = &diagnostic.range;
            let local = if range.is_empty() {
                // One with no width marks the character after it, or before it at a line's end.
                let at = range
                    .start
                    .checked_sub(start)
                    .filter(|&at| at <= text.len())?;
                match text[at..].chars().next() {
                    Some(c) => at..at + c.len_utf8(),
                    None => {
                        let c = text.chars().next_back()?;
                        at - c.len_utf8()..at
                    }
                }
            } else {
                local_range(text, start, range)?
            };
            Some((local, diagnostic.severity))
        })
        .collect();
    let mut edges: Vec<usize> = spans
        .iter()
        .flat_map(|(range, _)| [range.start, range.end])
        .collect();
    edges.sort_unstable();
    edges.dedup();
    let thickness = dp(1.5).to_pixels(window.rem_size());
    let mut merged: Vec<(Range<usize>, DiagnosticSeverity)> = Vec::new();
    for pair in edges.windows(2) {
        let piece = pair[0]..pair[1];
        let Some(severity) = spans
            .iter()
            .filter(|(range, _)| range.start <= piece.start && piece.end <= range.end)
            .map(|(_, severity)| *severity)
            .min()
        else {
            continue;
        };
        match merged.last_mut() {
            Some((last, previous)) if last.end == piece.start && *previous == severity => {
                last.end = piece.end
            }
            _ => merged.push((piece, severity)),
        }
    }
    merged
        .into_iter()
        .map(|(range, severity)| {
            let color = match severity {
                DiagnosticSeverity::Error => colors.diff_removed,
                DiagnosticSeverity::Warning => colors.diff_modified,
                DiagnosticSeverity::Information | DiagnosticSeverity::Hint => colors.accent_fg,
            };
            let underline = UnderlineStyle {
                color: Some(color),
                thickness,
                wavy: true,
            };
            (range, underline)
        })
        .collect()
}

/// The viewport's inlay hints on a line, as text anchored where each goes.
fn hints(
    document: &Document,
    viewport: &SyntaxViewport,
    start: usize,
    text: &str,
    base: &TextRun,
    colors: &ThemeColors,
) -> Vec<InlineText> {
    let hints = document.inlay_hints(viewport);
    let first = hints.partition_point(|hint| hint.offset < start);
    hints[first..]
        .iter()
        .take_while(|hint| hint.offset <= start + text.len())
        .filter(|hint| text.is_char_boundary(hint.offset - start))
        .map(|hint| {
            let label = hint.label.replace(['\n', '\r'], " ");
            InlineText {
                anchor: hint.offset,
                style: TextRun {
                    len: label.len(),
                    color: colors.text_faint,
                    background_color: Some(colors.surface_panel),
                    underline: None,
                    strikethrough: None,
                    ..base.clone()
                },
                text: label.into(),
            }
        })
        .collect()
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow_width(window, cx);
        let heads = self.render_pane_heads(cx);
        // Lines record where they're painted this frame.
        self.layouts.borrow_mut().clear();
        let theme = cx.theme();
        let code = cx.density().code;
        let rows = cx.entity().downgrade();
        let syntax = rows.clone();
        let entity = cx.entity();
        let focus_handle = self.focus_handle.clone();
        let editor = div().id("editor").track_focus(&self.focus_handle);
        let editor = text_editing::attach(editor, CONTEXT, cx)
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::top))
            .on_action(cx.listener(Self::bottom))
            .on_action(cx.listener(Self::page_up))
            .on_action(cx.listener(Self::page_down))
            .on_action(cx.listener(Self::newline))
            .on_action(cx.listener(Self::indent))
            .on_action(cx.listener(Self::outdent))
            .on_action(cx.listener(Self::toggle_comment))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::save))
            .on_action(cx.listener(Self::next_conflict))
            .on_action(cx.listener(Self::previous_conflict))
            .on_action(cx.listener(Self::open_find))
            .on_action(cx.listener(Self::close_find))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_modifiers_changed(cx.listener(Self::on_modifiers_changed))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !hovered {
                    this.link = None;
                    this.leave_text(cx);
                }
            }))
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .pb_1()
            // The panes' names sit right under the header.
            .when(heads.is_none(), |editor| editor.pt_1())
            .cursor(if self.link.is_some() {
                CursorStyle::PointingHand
            } else {
                CursorStyle::IBeam
            })
            .font_family(theme.fonts.code.clone())
            .typeset(code)
            .text_color(theme.colors.text)
            .whitespace_nowrap()
            .children(heads)
            .child(
                div().flex_1().min_h_0().child(
                    list(self.list.clone(), move |index, window, cx| {
                        let Some(editor) = rows.upgrade() else {
                            return div().into_any_element();
                        };
                        editor.read(cx).render_row(index, &rows, window, cx)
                    })
                    .size_full(),
                ),
            )
            .child(
                self.scroll
                    .wheel_layer_then(cx, cx.listener(Self::on_scroll)),
            )
            .child(
                canvas(
                    move |_, _, cx| {
                        Self::schedule_syntax(&syntax, cx);
                        Self::schedule_sides_syntax(&syntax, cx);
                    },
                    move |bounds, _, window, cx| {
                        window.handle_input(
                            &focus_handle,
                            ElementInputHandler::new(bounds, entity.clone()),
                            cx,
                        );
                    },
                )
                .absolute()
                .inset_0(),
            );
        // The find field sits beside the editor, so the editor's keys don't reach what's typed
        // in it.
        div()
            .relative()
            .size_full()
            .child(editor)
            .children(self.find_field(cx))
    }
}

//! Schedules syntax, and the language server's hints and colors, from the laid-out list and maps
//! model spans to rendered lines.

use std::ops::Range;

use gpui::{App, Hsla, WeakEntity};
use model::{Document, DocumentSide, TokenRole, TokenSpan};
use theme::SyntaxColors;

use super::{Editor, Row, display_line::local_range};

// Keep nearby rows colored while scrolling a few lines at a time.
pub(super) const PREFETCH_ROWS: usize = 8;

impl Editor {
    /// Called in prepaint, after the list has resolved its actual scroll anchor
    /// and measured the viewport. Submit from a deferred app update.
    pub(super) fn schedule_syntax(editor: &WeakEntity<Self>, cx: &mut App) {
        let Some(view) = editor.upgrade() else { return };
        let view = view.read(cx);
        if view.syntax_requests(cx).next().is_none() && view.language_server_request(cx).is_none() {
            return;
        }
        let editor = editor.clone();
        cx.defer(move |cx| {
            let Some(view) = editor.upgrade() else { return };
            let view = view.read(cx);
            let Some(document) = view.document.clone() else {
                return;
            };
            // Read the latest rows and source again in case a document update
            // was queued during the frame.
            let requests: Vec<_> = view.syntax_requests(cx).collect();
            let analysis = view.language_server_request(cx);
            if !requests.is_empty() || analysis.is_some() {
                let viewport = view.syntax_viewport.clone();
                document.update(cx, |document, cx| {
                    for (side, ranges) in requests {
                        document
                            .request_viewport_syntax(&viewport, side, ranges, cx)
                            .expect("viewport ranges come from the current document");
                    }
                    if let Some(range) = analysis {
                        document.request_viewport_analysis(&viewport, range, cx);
                    }
                });
            }
        });
    }

    /// The rows in the viewport.
    pub(super) fn visible_rows(&self) -> Range<usize> {
        let start = self.list.logical_scroll_top().item_ix.min(self.rows.len());
        let bottom = self.list.viewport_bounds().bottom();
        let end = (start..self.rows.len())
            .take_while(|&index| {
                self.list
                    .bounds_for_item(index)
                    .is_some_and(|bounds| bounds.top() < bottom)
            })
            .last()
            .map_or(start, |index| index + 1);
        start..end
    }

    /// The bytes to ask the language server's hints and colors for, when the visible text's are
    /// missing or out of date: from the first visible line to the last, with a few more each side.
    fn language_server_request(&self, cx: &App) -> Option<Range<usize>> {
        let document = self.document.as_ref()?.read(cx);
        let Range { start, end } = self.visible_rows();
        let covering = |rows: &[Row]| {
            let ranges = source_ranges(document, DocumentSide::New, rows, &[]);
            Some(ranges.first()?.start..ranges.last()?.end)
        };
        let visible = covering(&self.rows[start..end])?;
        if !document.language_server_needed(&self.syntax_viewport, &visible) {
            return None;
        }
        let before = start.saturating_sub(PREFETCH_ROWS);
        let after = (end + PREFETCH_ROWS).min(self.rows.len());
        covering(&self.rows[before..after])
    }

    fn syntax_requests(&self, cx: &App) -> impl Iterator<Item = (DocumentSide, Vec<Range<usize>>)> {
        let Range { start, end } = self.visible_rows();

        self.document.iter().flat_map(move |document| {
            let document = document.read(cx);
            [DocumentSide::Base, DocumentSide::New]
                .into_iter()
                .filter_map(move |side| {
                    if start == end {
                        return None;
                    }
                    let beside = |rows: Range<usize>| match side {
                        DocumentSide::New => self.merged_lines_beside(rows),
                        DocumentSide::Base => Vec::new(),
                    };
                    let visible =
                        source_ranges(document, side, &self.rows[start..end], &beside(start..end));
                    if !document.syntax_viewport_needs(&self.syntax_viewport, side, &visible) {
                        return None;
                    }
                    if visible.is_empty() {
                        return Some((side, Vec::new()));
                    }
                    let before = start.saturating_sub(PREFETCH_ROWS);
                    let after = (end + PREFETCH_ROWS).min(self.rows.len());
                    let rows = &self.rows[before..after];
                    Some((
                        side,
                        source_ranges(document, side, rows, &beside(before..after)),
                    ))
                })
        })
    }
}

/// The bytes of `side` that `rows` show, in order, and for the new side those of the `beside`
/// lines too, which the three panes' sides show.
fn source_ranges(
    document: &Document,
    side: DocumentSide,
    rows: &[Row],
    beside: &[usize],
) -> Vec<Range<usize>> {
    let mut ranges: Vec<Range<usize>> = Vec::new();
    let mut previous = None;
    for row in rows {
        let (line, bytes) = match (side, row) {
            (DocumentSide::Base, Row::Removed { line, .. }) => {
                let Some(bytes) = document.base_line_range(*line) else {
                    continue;
                };
                (*line, bytes)
            }
            (DocumentSide::New, Row::Line { line, .. } | Row::Sided { line, .. }) => {
                let text = document.text();
                if *line >= text.len_lines() {
                    continue;
                }
                (
                    *line,
                    text.line_to_byte(*line)..text.line_to_byte(*line + 1),
                )
            }
            _ => continue,
        };
        if previous.is_some_and(|last| line == last + 1)
            && let Some(last) = ranges.last_mut()
        {
            last.end = bytes.end;
        } else {
            ranges.push(bytes);
        }
        previous = Some(line);
    }
    let text = document.text();
    let beside = beside.iter().filter(|line| **line < text.len_lines());
    ranges.extend(beside.map(|&line| text.line_to_byte(line)..text.line_to_byte(line + 1)));
    ranges.retain(|range| !range.is_empty());
    ranges.sort_by_key(|range| range.start);
    ranges.dedup_by(|next, last| {
        let joins = next.start <= last.end;
        if joins {
            last.end = last.end.max(next.end);
        }
        joins
    });
    ranges
}

pub(super) fn foregrounds(
    spans: &[TokenSpan],
    start: usize,
    text: &str,
    syntax: &SyntaxColors,
) -> Vec<(Range<usize>, Hsla)> {
    let first = spans.partition_point(|span| span.bytes().end <= start);
    spans[first..]
        .iter()
        .take_while(|span| span.bytes().start < start + text.len())
        .filter_map(|span| {
            Some((
                local_range(text, start, &span.bytes())?,
                match span.role() {
                    TokenRole::Keyword => syntax.keyword,
                    TokenRole::String => syntax.string,
                    TokenRole::Number => syntax.number,
                    TokenRole::Comment => syntax.comment,
                    TokenRole::Type => syntax.r#type,
                    TokenRole::AbstractClass => syntax.abstract_class,
                    TokenRole::Interface => syntax.interface,
                    TokenRole::Enum => syntax.r#enum,
                    TokenRole::TypeParameter => syntax.type_parameter,
                    TokenRole::Function => syntax.function,
                    TokenRole::Method => syntax.method,
                    TokenRole::StaticMethod => syntax.static_method,
                    TokenRole::AbstractMethod => syntax.abstract_method,
                    TokenRole::FunctionCall => syntax.call,
                    TokenRole::MethodCall => syntax.method_call,
                    TokenRole::Variable => syntax.variable,
                    TokenRole::Parameter => syntax.parameter,
                    TokenRole::CapturedVariable => syntax.captured_variable,
                    TokenRole::Property => syntax.property,
                    TokenRole::Constant => syntax.constant,
                    TokenRole::Annotation => syntax.annotation,
                    TokenRole::Operator => syntax.operator,
                    TokenRole::Tag => syntax.tag,
                    TokenRole::TagAttribute => syntax.tag_attribute,
                    TokenRole::TagValue => syntax.tag_value,
                    TokenRole::Plain => return None,
                },
            ))
        })
        .collect()
}

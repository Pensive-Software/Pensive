//! Edits to the whole lines a selection touches: indenting them and taking indentation off.

use std::ops::{Range, RangeInclusive};

use gpui::{Context, Window};
use model::Rope;

use super::{
    Editor,
    keys::{Indent, Outdent},
    saving::AUTO_SAVE_DELAY,
};
use crate::text_editing::{Selection, movement};

/// What Tab inserts, unless the line is indented with tabs.
const INDENT: &str = "    ";

/// The bytes to replace, in the text before any edit, and what replaces them.
type Edit = (Range<usize>, &'static str);

/// The lines `selection` touches. One that ends at a line's start leaves that line out.
fn touched(text: &Rope, selection: &Range<usize>) -> RangeInclusive<usize> {
    let first = text.byte_to_line(selection.start);
    let last = text.byte_to_line(selection.end);
    let ends_at_start = last > first && selection.end == text.line_to_byte(last);
    first..=last - usize::from(ends_at_start)
}

/// One level of indentation for `lines`: a tab when any of them starts with one.
fn indentation(text: &Rope, mut lines: RangeInclusive<usize>) -> &'static str {
    if lines.any(|line| movement::line(text, line).1.starts_with('\t')) {
        "\t"
    } else {
        INDENT
    }
}

/// The edits that indent each of `lines` that has text by one level.
fn indents(text: &Rope, lines: RangeInclusive<usize>) -> Vec<Edit> {
    let indent = indentation(text, lines.clone());
    lines
        .filter_map(|line| {
            let (start, line) = movement::line(text, line);
            (!line.is_empty()).then_some((start..start, indent))
        })
        .collect()
}

/// The edits that take one level of indentation off each of `lines`: a tab, or as many spaces as
/// one level has.
fn outdents(text: &Rope, lines: RangeInclusive<usize>) -> Vec<Edit> {
    lines
        .filter_map(|line| {
            let (start, line) = movement::line(text, line);
            let width = if line.starts_with('\t') {
                1
            } else {
                let spaces = line.bytes().take(INDENT.len());
                spaces.take_while(|byte| *byte == b' ').count()
            };
            (width > 0).then_some((start..start + width, ""))
        })
        .collect()
}

/// Where `offset` is once `edits` apply. Text put in right at `offset` lands before it when
/// `pushed`, and after it otherwise.
fn follow(offset: usize, edits: &[Edit], pushed: bool) -> usize {
    let mut moved = offset;
    for (range, text) in edits {
        if range.end < offset || (range.end == offset && (pushed || !range.is_empty())) {
            moved = moved + text.len() - range.len();
        } else if range.start < offset {
            // Inside replaced text, it goes to the replacement's end.
            return moved - (offset - range.start) + text.len();
        } else {
            break;
        }
    }
    moved
}

impl Editor {
    /// Indents the selected lines when the selection spans more than one, and types one level of
    /// indentation otherwise.
    pub(super) fn indent(&mut self, _: &Indent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.text(cx) else {
            return;
        };
        let lines = touched(text, &self.selection.range);
        if lines.start() == lines.end() {
            self.insert(None, indentation(text, lines), cx);
        } else {
            self.edit_lines(indents(text, lines), cx);
        }
    }

    pub(super) fn outdent(&mut self, _: &Outdent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.text(cx) else {
            return;
        };
        let edits = outdents(text, touched(text, &self.selection.range));
        self.edit_lines(edits, cx);
    }

    /// Applies `edits` as one undo step, and keeps the selection on the text it was on. Does
    /// nothing in a read-only document.
    fn edit_lines(&mut self, edits: Vec<Edit>, cx: &mut Context<Self>) {
        let Some(document) = self.document.clone() else {
            return;
        };
        if edits.is_empty() || !self.editable(cx) {
            return;
        }
        self.clear_hover(cx);
        let auto_saves = self.auto_saves(cx);
        document.update(cx, |document, cx| {
            document.edit_all(&edits, cx);
            if auto_saves {
                document.save_after(AUTO_SAVE_DELAY, cx);
            }
        });
        let range = &self.selection.range;
        // A selection grows over text put in at its start. A cursor moves past it.
        let start = follow(range.start, &edits, range.is_empty());
        self.selection = Selection {
            range: start..follow(range.end, &edits, true),
            reversed: self.selection.reversed,
            marked: None,
        };
        self.goal_column = None;
        self.reveal_cursor(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `text` after `edits`.
    fn edited(text: &str, edits: &[Edit]) -> String {
        let mut text = text.to_owned();
        for (range, replacement) in edits.iter().rev() {
            text.replace_range(range.clone(), replacement);
        }
        text
    }

    #[test]
    fn a_selection_that_ends_at_a_lines_start_leaves_that_line_out() {
        let text = Rope::from_str("one\ntwo\nthree");
        assert_eq!(touched(&text, &(1..5)), 0..=1);
        assert_eq!(touched(&text, &(1..4)), 0..=0);
        // The cursor's own line counts, even with the cursor at its start.
        assert_eq!(touched(&text, &(4..4)), 1..=1);
    }

    #[test]
    fn outdenting_takes_one_level_off_each_line() {
        let source = "        deep\n  short\n\t\ttabs\nnone\n     five";
        let text = Rope::from_str(source);
        let edits = outdents(&text, 0..=4);
        assert_eq!(
            edited(source, &edits),
            "    deep\nshort\n\ttabs\nnone\n five"
        );
    }

    #[test]
    fn indenting_skips_blank_lines_and_follows_the_lines_tabs() {
        let source = "one\n\n    two";
        let edits = indents(&Rope::from_str(source), 0..=2);
        assert_eq!(edited(source, &edits), "    one\n\n        two");

        let source = "one\n\ttwo";
        let edits = indents(&Rope::from_str(source), 0..=1);
        assert_eq!(edited(source, &edits), "\tone\n\t\ttwo");
    }

    #[test]
    fn offsets_stay_on_the_text_they_were_on() {
        // Two lines of "    ab", each losing its indentation.
        let edits = [(0..4, ""), (7..11, "")];
        assert_eq!(follow(5, &edits, true), 1);
        assert_eq!(follow(12, &edits, true), 4);
        // Inside removed text, an offset goes to where that text was.
        assert_eq!(follow(2, &edits, true), 0);
        assert_eq!(follow(9, &edits, true), 3);

        let edits = [(3..3, "    ")];
        assert_eq!(follow(3, &edits, true), 7);
        assert_eq!(follow(3, &edits, false), 3);
        assert_eq!(follow(2, &edits, true), 2);
    }
}

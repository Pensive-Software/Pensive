//! Lines up each side of a conflicted file with the merged text, row by row, for showing the
//! three side by side: ours, the result, theirs.

use std::ops::Range;

use model::{Conflict, ConflictSide, LineDiff, Rope, taking};

use super::rows::Row;

/// What one side's pane shows on a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SideCell {
    /// Nothing, where the side has no line for what the others show.
    Gap,
    /// A line of the side's own file.
    Line(usize),
    /// A line of a conflict's side in the merged text, which is what accepting the side takes.
    /// Numbered as the side's file has it, when that's known.
    Conflict { line: usize, number: Option<usize> },
}

/// The rows of the three panes: the result's in `rows`, and beside each one what ours and theirs
/// show on it.
#[derive(Default)]
pub(crate) struct Panes {
    pub(crate) rows: Vec<Row>,
    pub(crate) sides: Vec<[SideCell; 2]>,
}

impl Panes {
    /// Lines up `ours` and `theirs`, each side's whole file, with the `merged` text and the
    /// `conflicts` in it. A conflict is a band as tall as its longer side, with each side's lines
    /// from its top. `added` says which of the merged lines to mark as added.
    pub(crate) fn new(
        merged: &Rope,
        conflicts: &[Conflict],
        [ours, theirs]: [&str; 2],
        added: impl Fn(usize) -> bool,
    ) -> Self {
        let sides = [
            SideLines::new(ours, merged, ConflictSide::Ours),
            SideLines::new(theirs, merged, ConflictSide::Theirs),
        ];
        // A text that ends in a line break has an empty last line, which the cursor can sit on
        // and no side has.
        let count = merged.len_lines();
        let ends_empty = merged.line(count - 1).len_bytes() == 0;
        let lines = if ends_empty { count - 1 } else { count };

        let mut panes = Self::default();
        // Where each side is in the merged text as taking that side leaves it.
        let mut at = [0; 2];
        let mut conflicts = conflicts.iter().enumerate().peekable();
        let mut line = 0;
        while line < lines {
            panes.push_alone(&sides, at);
            let cell = |side: usize, nth: usize| sides[side].paired(at[side] + nth);
            match conflicts.next_if(|(_, conflict)| conflict.lines().start == line) {
                Some((index, conflict)) => {
                    let parts =
                        [ConflictSide::Ours, ConflictSide::Theirs].map(|it| conflict.side(it));
                    for nth in 0..parts[0].len().max(parts[1].len()).max(1) {
                        let side = |side: usize| match parts[side].clone().nth(nth) {
                            Some(line) => SideCell::Conflict {
                                line,
                                number: cell(side, nth),
                            },
                            None => SideCell::Gap,
                        };
                        let band = Row::Band {
                            conflict: index,
                            nth,
                        };
                        panes.push(band, [side(0), side(1)]);
                    }
                    at = [at[0] + parts[0].len(), at[1] + parts[1].len()];
                    line = conflict.lines().end;
                }
                None => {
                    let side = |side| cell(side, 0).map_or(SideCell::Gap, SideCell::Line);
                    let row = Row::Line {
                        line,
                        added: added(line),
                        pair: None,
                    };
                    panes.push(row, [side(0), side(1)]);
                    at = [at[0] + 1, at[1] + 1];
                    line += 1;
                }
            }
        }
        panes.push_alone(&sides, at);
        if ends_empty {
            let last = Row::Line {
                line: lines,
                added: false,
                pair: None,
            };
            panes.push(last, [SideCell::Gap; 2]);
        }
        panes
    }

    fn push(&mut self, row: Row, sides: [SideCell; 2]) {
        self.rows.push(row);
        self.sides.push(sides);
    }

    /// Pushes a row for each line the sides have alone before where each is `at`, from the top
    /// on both.
    fn push_alone(&mut self, sides: &[SideLines; 2], at: [usize; 2]) {
        let alone = [sides[0].alone_before(at[0]), sides[1].alone_before(at[1])];
        for nth in 0..alone[0].len().max(alone[1].len()) {
            let side = |side: usize| {
                let line = alone[side].clone().nth(nth);
                line.map_or(SideCell::Gap, SideCell::Line)
            };
            self.push(Row::Gap, [side(0), side(1)]);
        }
    }
}

/// How one side's file differs from the merged text as taking that side everywhere leaves it,
/// which is the side's file plus what merged in cleanly from the other.
struct SideLines(LineDiff);

impl SideLines {
    fn new(side: &str, merged: &Rope, which: ConflictSide) -> Self {
        Self(LineDiff::new(side, &taking(merged, which)))
    }

    /// The side's line beside line `at` of the merged text taking this side, if it has one.
    fn paired(&self, at: usize) -> Option<usize> {
        let changes = &self.0.changes;
        let after = changes.partition_point(|change| change.new.start <= at);
        let Some(change) = after.checked_sub(1).map(|last| &changes[last]) else {
            return Some(at);
        };
        if at < change.new.end {
            let side = change.old.start + (at - change.new.start);
            (side < change.old.end).then_some(side)
        } else {
            Some(at - change.new.end + change.old.end)
        }
    }

    /// The side's lines that nothing in the merged text is beside, which come before line `at`
    /// of it.
    fn alone_before(&self, at: usize) -> Range<usize> {
        let changes = &self.0.changes;
        let ends_here = changes.partition_point(|change| change.new.end < at);
        match changes.get(ends_here) {
            Some(change) if change.new.end == at => {
                change.old.start + change.new.len().min(change.old.len())..change.old.end
            }
            _ => 0..0,
        }
    }
}

#[cfg(test)]
mod tests {
    use SideCell::{Conflict as InConflict, Gap, Line};

    use super::*;

    /// The rows for `merged`, as what each pane shows: ours, the result, theirs. A line is its
    /// number there, a gap `-`, and a conflict's rows are bracketed.
    fn aligned(ours: &str, merged: &str, theirs: &str) -> Vec<String> {
        let merged = Rope::from_str(merged);
        let conflicts = model::conflicts(&merged);
        let panes = Panes::new(&merged, &conflicts, [ours, theirs], |_| false);
        let side = |cell: &SideCell| match cell {
            Gap => "-".to_owned(),
            Line(line) => (line + 1).to_string(),
            InConflict { line, number } => {
                let number = number.map_or("?".to_owned(), |number| (number + 1).to_string());
                format!("[{number}={}]", line + 1)
            }
        };
        let rows = panes.rows.iter().zip(&panes.sides);
        rows.map(|(row, [ours, theirs])| {
            let result = match row {
                Row::Line { line, .. } => (line + 1).to_string(),
                Row::Band { .. } => "[]".to_owned(),
                _ => "-".to_owned(),
            };
            format!("{} {result} {}", side(ours), side(theirs))
        })
        .collect()
    }

    #[test]
    fn unchanged_lines_sit_beside_each_other() {
        assert_eq!(
            aligned("a\nb\n", "a\nb\n", "a\nb\n"),
            ["1 1 1", "2 2 2", "- 3 -"]
        );
    }

    #[test]
    fn what_merged_in_cleanly_from_one_side_leaves_a_gap_on_the_other() {
        // Theirs added a line at the top and dropped the last, which ours still has.
        let rows = aligned("a\nb\nc", "new\na\nb", "new\na\nb");
        assert_eq!(rows, ["- 1 1", "1 2 2", "2 3 3", "3 - -"]);
    }

    #[test]
    fn a_conflict_is_a_band_with_each_side_from_its_top() {
        let merged = "a\n<<<<<<< HEAD\nours\n=======\ntheirs\nmore\n>>>>>>> side\nb";
        let rows = aligned("a\nours\nb", merged, "a\ntheirs\nmore\nb");
        assert_eq!(rows, ["1 1 1", "[2=3] [] [2=5]", "- [] [3=6]", "3 8 4"]);
    }

    #[test]
    fn a_conflict_with_an_empty_side_still_has_a_row() {
        let merged = "<<<<<<< HEAD\n=======\ntheirs\n>>>>>>> side\nb";
        assert_eq!(aligned("b", merged, "theirs\nb"), ["- [] [1=3]", "1 5 2"]);
        let neither = "<<<<<<< HEAD\n=======\n>>>>>>> side\nb";
        assert_eq!(aligned("b", neither, "b"), ["- [] -", "1 4 1"]);
    }

    #[test]
    fn a_settled_conflict_lines_up_by_what_was_kept() {
        // Theirs first, then ours, as accepting both in that order leaves it.
        let rows = aligned("a\nours\nb", "a\ntheirs\nours\nb", "a\ntheirs\nb");
        assert_eq!(rows, ["1 1 1", "- 2 2", "2 3 -", "3 4 3"]);
    }
}

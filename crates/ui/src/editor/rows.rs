//! The rows the editor shows in each mode: the text's lines, the removed lines between them,
//! folds over unchanged lines, and each conflict as its sides.

use std::ops::Range;

use components::IconName;
use model::{Conflict, ConflictSide, LineDiff};
use strum::VariantArray;

/// Unchanged lines kept around each change in Changes mode.
const CONTEXT: usize = 3;
/// Lines a fold's up or down button shows.
pub(crate) const STEP: usize = 20;

/// How much of a file the editor shows, and whether it marks the diff.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, VariantArray)]
pub enum Mode {
    /// The changes with a few lines around each, and the rest folded.
    #[default]
    Changes,
    /// The whole file with the diff marked.
    File,
    /// The whole file with no marks.
    Plain,
}

impl Mode {
    pub(crate) fn icon(self) -> IconName {
        match self {
            Mode::Changes => IconName::FoldVertical,
            Mode::File => IconName::FileDiff,
            Mode::Plain => IconName::FileText,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Mode::Changes => "Changes",
            Mode::File => "File",
            Mode::Plain => "Plain",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Row {
    /// A line of the text, by index. An added line can pair with the removed line it replaced,
    /// for marking the words that changed.
    Line {
        line: usize,
        added: bool,
        pair: Option<usize>,
    },
    /// A line of the committed text that's gone, by its index there.
    Removed { line: usize, pair: Option<usize> },
    /// Unchanged lines that are hidden. `down` shows them from the top, growing what's above, and
    /// `up` from the bottom, growing what's below.
    Fold {
        lines: Range<usize>,
        down: bool,
        up: bool,
    },
    /// A line of the text on one side of a conflict, the `conflict`th in the text.
    Sided {
        line: usize,
        conflict: usize,
        side: ConflictSide,
    },
    /// The label over a side of a conflict, where the marker line that starts the side is.
    SideLabel { conflict: usize, side: ConflictSide },
    /// The edge under a conflict, where its closing marker line is.
    ConflictEnd,
    /// In the three panes, a row the result has no line on, beside one a side has alone.
    Gap,
    /// In the three panes, the `nth` row of an unsettled conflict, which the result shows as a
    /// band in place of its lines.
    Band { conflict: usize, nth: usize },
}

impl Row {
    /// The text line a cursor can sit on, if the row is one.
    pub(crate) fn text_line(&self) -> Option<usize> {
        match self {
            Row::Line { line, .. } | Row::Sided { line, .. } => Some(*line),
            _ => None,
        }
    }

    /// Whether `other` is as tall, so the list needn't measure again when it takes this one's
    /// place.
    pub(crate) fn as_tall_as(&self, other: &Row) -> bool {
        let line = |row: &Row| {
            matches!(
                row,
                Row::Line { .. }
                    | Row::Removed { .. }
                    | Row::Sided { .. }
                    | Row::Gap
                    | Row::Band { .. }
            )
        };
        (line(self) && line(other)) || std::mem::discriminant(self) == std::mem::discriminant(other)
    }
}

/// The rows for a text of `line_count` lines whose changes are `diff`. In Changes mode, lines in
/// `revealed` and the cursor's line stay unfolded too. The diff may lag the text, so its ranges
/// are clamped to it. Outside Plain mode, each of the text's `conflicts` shows as its sides, which
/// never fold.
pub(crate) fn rows(
    diff: &LineDiff,
    line_count: usize,
    mode: Mode,
    revealed: &[Range<usize>],
    cursor: Option<usize>,
    conflicts: &[Conflict],
) -> Vec<Row> {
    let unchanged = |line| Row::Line {
        line,
        added: false,
        pair: None,
    };
    if mode == Mode::Plain {
        return (0..line_count).map(unchanged).collect();
    }
    let unfolded: Vec<_> = revealed
        .iter()
        .cloned()
        .chain(conflicts.iter().map(Conflict::lines))
        .collect();
    let revealed = unfolded.as_slice();
    let mut rows = Vec::new();
    let mut next = 0;
    let changes: Vec<_> = diff
        .changes
        .iter()
        .filter(|change| change.new.start <= line_count)
        .collect();
    for (index, change) in changes.iter().enumerate() {
        let new = change.new.start..change.new.end.min(line_count);
        let gap = next..new.start;
        let shown = Shown {
            first: index == 0,
            last: false,
            mode,
            revealed,
            cursor,
        };
        unchanged_run(&mut rows, gap, &shown);
        for (offset, line) in change.old.clone().enumerate() {
            rows.push(Row::Removed {
                line,
                pair: (offset < new.len()).then(|| new.start + offset),
            });
        }
        for (offset, line) in new.clone().enumerate() {
            rows.push(Row::Line {
                line,
                added: true,
                pair: (offset < change.old.len()).then(|| change.old.start + offset),
            });
        }
        next = new.end;
    }
    let shown = Shown {
        first: changes.is_empty(),
        last: true,
        mode,
        revealed,
        cursor,
    };
    unchanged_run(&mut rows, next..line_count, &shown);
    frame_conflicts(rows, conflicts)
}

/// Turns the lines of each conflict into its sides: a label where each marker line is, the
/// sides' lines between them, and an edge where the closing marker is. What the diff removed
/// inside a conflict doesn't show, since the sides are what there is to read.
fn frame_conflicts(rows: Vec<Row>, conflicts: &[Conflict]) -> Vec<Row> {
    if conflicts.is_empty() {
        return rows;
    }
    let mut framed = Vec::with_capacity(rows.len());
    let mut index = 0;
    let mut inside = false;
    for row in rows {
        let line = match row {
            Row::Line { line, .. } => line,
            Row::Removed { .. } if inside => continue,
            row => {
                framed.push(row);
                continue;
            }
        };
        while conflicts
            .get(index)
            .is_some_and(|conflict| conflict.lines().end <= line)
        {
            index += 1;
        }
        let Some(conflict) = conflicts
            .get(index)
            .filter(|conflict| conflict.lines().contains(&line))
        else {
            framed.push(row);
            continue;
        };
        inside = line != conflict.end();
        framed.push(match (conflict.side_of(line), conflict.marker_of(line)) {
            (Some(side), _) => Row::Sided {
                line,
                conflict: index,
                side,
            },
            (None, Some(side)) => Row::SideLabel {
                conflict: index,
                side,
            },
            (None, None) => Row::ConflictEnd,
        });
    }
    framed
}

/// Which unchanged lines in a run show.
struct Shown<'a> {
    /// The run starts the file, where there's no change above to keep context for.
    first: bool,
    /// The run ends the file.
    last: bool,
    mode: Mode,
    revealed: &'a [Range<usize>],
    cursor: Option<usize>,
}

/// Pushes the unchanged lines in `run`. In Changes mode, only the context next to a change,
/// revealed lines and the cursor's line show, and the rest fold.
fn unchanged_run(rows: &mut Vec<Row>, run: Range<usize>, shown: &Shown) {
    let Shown { first, last, .. } = *shown;
    let shown = |line: usize| {
        shown.mode == Mode::File
            || (!first && line < run.start + CONTEXT)
            || (!last && line + CONTEXT >= run.end)
            || shown.revealed.iter().any(|range| range.contains(&line))
            || shown.cursor == Some(line)
    };
    let mut line = run.start;
    while line < run.end {
        if shown(line) {
            rows.push(Row::Line {
                line,
                added: false,
                pair: None,
            });
            line += 1;
            continue;
        }
        let start = line;
        while line < run.end && !shown(line) {
            line += 1;
        }
        let long = line - start > STEP;
        rows.push(Row::Fold {
            lines: start..line,
            down: long && !(first && start == run.start),
            up: long && !(last && line == run.end),
        });
    }
}

#[cfg(test)]
mod tests {
    use model::ChangedLines;

    use super::*;

    /// Line 10 of 100 replaced by one line.
    fn one_change() -> LineDiff {
        LineDiff {
            changes: vec![ChangedLines {
                old: 9..10,
                new: 9..10,
            }],
        }
    }

    fn folds(rows: &[Row]) -> Vec<(Range<usize>, bool, bool)> {
        rows.iter()
            .filter_map(|row| match row {
                Row::Fold { lines, down, up } => Some((lines.clone(), *down, *up)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn plain_shows_every_line_without_marks() {
        let rows = rows(&one_change(), 100, Mode::Plain, &[], None, &[]);
        assert_eq!(rows.len(), 100);
        assert!(
            rows.iter()
                .all(|row| matches!(row, Row::Line { added: false, .. }))
        );
    }

    #[test]
    fn file_shows_every_line_and_the_removed_one() {
        let rows = rows(&one_change(), 100, Mode::File, &[], None, &[]);
        assert_eq!(rows.len(), 101);
        assert_eq!(
            rows[9],
            Row::Removed {
                line: 9,
                pair: Some(9)
            }
        );
        assert_eq!(
            rows[10],
            Row::Line {
                line: 9,
                added: true,
                pair: Some(9)
            }
        );
    }

    #[test]
    fn changes_folds_all_but_three_lines_around_each_change() {
        let rows = rows(&one_change(), 100, Mode::Changes, &[], None, &[]);
        // Above the first change nothing grows downward into the fold, and below the last
        // nothing grows up. The first fold is short anyway.
        assert_eq!(folds(&rows), [(0..6, false, false), (13..100, true, false)]);
    }

    #[test]
    fn revealed_lines_split_a_fold() {
        let revealed = std::slice::from_ref(&(13..33));
        let rows = rows(&one_change(), 100, Mode::Changes, revealed, None, &[]);
        assert_eq!(folds(&rows), [(0..6, false, false), (33..100, true, false)]);
    }

    #[test]
    fn the_cursors_line_never_folds() {
        let rows = rows(&LineDiff::default(), 100, Mode::Changes, &[], Some(50), &[]);
        assert_eq!(folds(&rows), [(0..50, false, true), (51..100, true, false)]);
    }

    #[test]
    fn a_fold_between_changes_grows_both_ways() {
        let diff = LineDiff {
            changes: vec![
                ChangedLines {
                    old: 0..1,
                    new: 0..1,
                },
                ChangedLines {
                    old: 60..61,
                    new: 60..61,
                },
            ],
        };
        let rows = rows(&diff, 100, Mode::Changes, &[], None, &[]);
        assert_eq!(folds(&rows)[0], (4..57, true, true));
    }

    #[test]
    fn a_short_fold_only_shows_all() {
        let diff = LineDiff {
            changes: vec![
                ChangedLines {
                    old: 0..1,
                    new: 0..1,
                },
                ChangedLines {
                    old: 20..21,
                    new: 20..21,
                },
            ],
        };
        let rows = rows(&diff, 30, Mode::Changes, &[], None, &[]);
        assert_eq!(folds(&rows)[0], (4..17, false, false));
    }

    #[test]
    fn a_diff_longer_than_the_text_is_clamped() {
        let diff = LineDiff {
            changes: vec![ChangedLines {
                old: 0..0,
                new: 0..50,
            }],
        };
        assert_eq!(rows(&diff, 10, Mode::File, &[], None, &[]).len(), 10);
    }

    /// Line 2 of 60 changed, then a conflict on lines 40 to 45 that the diff sees as two added
    /// markers, a replaced line and an added marker.
    fn conflicted() -> (LineDiff, Vec<Conflict>) {
        let mut lines = vec!["line"; 60];
        lines[40] = "<<<<<<< HEAD";
        lines[42] = "=======";
        lines[45] = ">>>>>>> side";
        let conflicts = model::conflicts(&model::Rope::from_str(&lines.join("\n")));
        let changed = |old: Range<usize>, new: Range<usize>| ChangedLines { old, new };
        let changes = vec![
            changed(2..3, 2..3),
            changed(40..40, 40..41),
            changed(41..42, 42..44),
            changed(43..43, 45..46),
        ];
        (LineDiff { changes }, conflicts)
    }

    #[test]
    fn a_conflict_shows_as_its_sides_between_labels() {
        let (diff, conflicts) = conflicted();
        let rows = rows(&diff, 60, Mode::File, &[], None, &conflicts);
        let sided = |line, side| Row::Sided {
            line,
            conflict: 0,
            side,
        };
        let label = |side| Row::SideLabel { conflict: 0, side };
        // The removed line above line 2 shifts every row after it down one, and the one the diff
        // removed inside the conflict is left out.
        assert_eq!(
            rows[41..48],
            [
                label(ConflictSide::Ours),
                sided(41, ConflictSide::Ours),
                label(ConflictSide::Theirs),
                sided(43, ConflictSide::Theirs),
                sided(44, ConflictSide::Theirs),
                Row::ConflictEnd,
                Row::Line {
                    line: 46,
                    added: false,
                    pair: None
                },
            ]
        );
        assert_eq!(rows.len(), 61);
    }

    #[test]
    fn a_conflict_never_folds_and_plain_shows_its_markers() {
        let (_, conflicts) = conflicted();
        let unchanged = LineDiff::default();
        let rows_in = |mode| rows(&unchanged, 60, mode, &[], None, &conflicts);
        assert_eq!(
            folds(&rows_in(Mode::Changes)),
            [(0..40, false, true), (46..60, false, false)]
        );
        assert!(
            rows_in(Mode::Plain)
                .iter()
                .all(|row| matches!(row, Row::Line { .. }))
        );
    }
}

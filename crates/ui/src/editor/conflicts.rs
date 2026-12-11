//! The conflicts in the editor's text: the side of each that has its answer while the other
//! waits for one, settling a conflict once both do, stepping from one to the next, and keeping
//! the cursor and edits off the marker lines.

use std::ops::Range;

use components::Answer;
use gpui::{App, Context, EventEmitter, Window, actions};
use model::{Conflict, ConflictSide, Rope, conflicts};

use super::{Editor, Mode, pane_view::Landing, rows::Row};
use crate::text_editing::movement;

actions!(editor, [NextConflict, PreviousConflict]);

/// Which conflict to go to from the cursor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictStep {
    Next,
    Previous,
}

/// A step ran out of conflicts in the file, so whoever shows the files can go on to another
/// conflicted one.
pub struct ConflictsPassed(pub ConflictStep);

impl EventEmitter<ConflictsPassed> for Editor {}

/// The first answer a conflict got.
struct Waiting {
    /// The bytes the conflict covers, which say which conflict it is.
    conflict: Range<usize>,
    side: ConflictSide,
    answer: Answer,
}

#[derive(Default)]
pub(crate) struct Conflicts {
    found: Vec<Conflict>,
    /// The bytes each of `found` covers.
    bytes: Vec<Range<usize>>,
    /// At most one for a conflict, since its second answer settles it.
    waiting: Vec<Waiting>,
}

impl Conflicts {
    /// Finds the conflicts in `text` again, or forgets them without one.
    pub(crate) fn find(&mut self, text: Option<&Rope>) {
        self.found = text.map(conflicts).unwrap_or_default();
        let bytes = |conflict: &Conflict| bytes(text.expect("found in a text"), conflict.lines());
        self.bytes = self.found.iter().map(bytes).collect();
    }

    /// Follows an edit that put `new` where `old` was, so each waiting answer stays with its
    /// conflict. An edit inside a conflict changes what was answered for, so that answer goes.
    pub(crate) fn follow(&mut self, old: &Range<usize>, new: &Range<usize>) {
        self.waiting.retain_mut(|waiting| {
            let conflict = &mut waiting.conflict;
            if old.end <= conflict.start {
                let moved = |offset: usize| offset - old.end + new.end;
                *conflict = moved(conflict.start)..moved(conflict.end);
                true
            } else {
                conflict.end <= old.start
            }
        });
    }

    pub(crate) fn all(&self) -> &[Conflict] {
        &self.found
    }

    /// The answer `side` of the `conflict`th has, if it's the one answered so far.
    pub(crate) fn answer(&self, conflict: usize, side: ConflictSide) -> Option<Answer> {
        let waiting = self.waiting(conflict)?;
        (waiting.side == side).then_some(waiting.answer)
    }

    fn waiting(&self, conflict: usize) -> Option<&Waiting> {
        let bytes = self.bytes.get(conflict)?;
        self.waiting.iter().find(|it| it.conflict == *bytes)
    }

    /// The conflict `line` is in, a marker line or a side's.
    fn at(&self, line: usize) -> Option<&Conflict> {
        let after = self
            .found
            .partition_point(|conflict| conflict.lines().end <= line);
        let conflict = self.found.get(after)?;
        conflict.lines().contains(&line).then_some(conflict)
    }

    /// Whether `line` is in a conflict.
    pub(crate) fn holds(&self, line: usize) -> bool {
        self.at(line).is_some()
    }

    /// Whether `line` is one of a conflict's marker lines, which a label stands in for.
    pub(crate) fn is_marker(&self, line: usize) -> bool {
        self.at(line)
            .is_some_and(|conflict| conflict.side_of(line).is_none())
    }

    /// Gives `side` of the `conflict`th its answer. The first one waits. The second settles the
    /// conflict, and returns the edit that does it: the conflict's bytes, and the accepted sides
    /// to put there, in the order they were answered.
    pub(crate) fn give(
        &mut self,
        conflict: usize,
        side: ConflictSide,
        answer: Answer,
        text: &Rope,
    ) -> Option<(Range<usize>, String)> {
        let bytes_of = self.bytes.get(conflict)?.clone();
        let Some(first) = self.waiting(conflict) else {
            self.waiting.push(Waiting {
                conflict: bytes_of,
                side,
                answer,
            });
            return None;
        };
        if first.side == side {
            return None;
        }
        let conflict = &self.found[conflict];
        let accepted = [(first.side, first.answer), (side, answer)]
            .into_iter()
            .filter(|(_, answer)| *answer == Answer::Accepted)
            .map(|(side, _)| {
                text.byte_slice(bytes(text, conflict.side(side)))
                    .to_string()
            })
            .collect();
        self.waiting.retain(|it| it.conflict != bytes_of);
        Some((bytes_of, accepted))
    }
}

impl Editor {
    /// Says whether Git has the document's file as conflicted, which shows the conflicts in its
    /// text as their sides.
    pub fn set_conflicted(&mut self, conflicted: bool, cx: &mut Context<Self>) {
        if self.conflicted != conflicted {
            self.conflicted = conflicted;
            self.update_rows(cx);
        }
    }

    /// Finds the conflicts that show as their sides in the text as it is now: a conflicted
    /// file's, outside Plain mode.
    pub(super) fn find_conflicts(&mut self, cx: &App) {
        let shown = self.conflicted && self.mode != Mode::Plain && self.editable(cx);
        self.conflicts.find(self.text(cx).filter(|_| shown));
    }

    /// How many conflicts the conflicted file has left to settle.
    pub fn conflict_count(&self) -> usize {
        self.conflicts.all().len()
    }

    /// Settles every conflict by accepting ours and dismissing theirs, as clicking through them
    /// does.
    #[cfg(feature = "mocks")]
    pub fn settle_conflicts(&mut self, cx: &mut Context<Self>) {
        while self.conflict_count() > 0 {
            self.answer(0, ConflictSide::Ours, Answer::Accepted, cx);
            self.answer(0, ConflictSide::Theirs, Answer::Dismissed, cx);
        }
    }

    /// Moves the cursor into the conflict after it, or the one before it. With none that way in
    /// the file, says so with [`ConflictsPassed`].
    pub fn step_conflict(&mut self, step: ConflictStep, cx: &mut Context<Self>) {
        let Some(text) = self.text(cx) else {
            return;
        };
        let line = text.byte_to_line(self.selection.cursor());
        let found = self.conflicts.all();
        let to = match (self.at_conflict.filter(|at| *at < found.len()), step) {
            // The cursor is still where the last step left it, which in the three panes is past
            // the conflict and not in it.
            (Some(at), ConflictStep::Next) => (at + 1 < found.len()).then_some(at + 1),
            (Some(at), ConflictStep::Previous) => at.checked_sub(1),
            (None, ConflictStep::Next) => found.iter().position(|it| it.lines().start > line),
            (None, ConflictStep::Previous) => found.iter().rposition(|it| it.lines().end <= line),
        };
        match to {
            Some(conflict) => self.enter_conflict(conflict, cx),
            None => cx.emit(ConflictsPassed(step)),
        }
    }

    /// Moves the cursor into the file's first conflict, or its last when stepping back, as
    /// arriving from another file does.
    pub fn enter_conflicts(&mut self, step: ConflictStep, cx: &mut Context<Self>) {
        let conflict = match step {
            ConflictStep::Next => 0,
            ConflictStep::Previous => self.conflict_count().saturating_sub(1),
        };
        self.enter_conflict(conflict, cx);
    }

    /// Puts the cursor on the first line that shows from the start of the `conflict`th conflict,
    /// with the conflict's top in view.
    fn enter_conflict(&mut self, conflict: usize, cx: &mut Context<Self>) {
        let (Some(text), Some(found)) = (self.text(cx), self.conflicts.all().get(conflict)) else {
            return;
        };
        let start = text.line_to_byte(found.lines().start);
        self.selection.move_cursor(start, false);
        self.goal_column = None;
        self.cursor_moved(cx);
        self.at_conflict = Some(conflict);
        let top = |row: &Row| match row {
            Row::SideLabel { conflict: of, side } => *of == conflict && *side == ConflictSide::Ours,
            Row::Band { conflict: of, nth } => *of == conflict && *nth == 0,
            _ => false,
        };
        if let Some(row) = self.rows.iter().position(top) {
            self.list.scroll_to_reveal_item(row);
        }
    }

    pub(super) fn next_conflict(
        &mut self,
        _: &NextConflict,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step_conflict(ConflictStep::Next, cx);
    }

    pub(super) fn previous_conflict(
        &mut self,
        _: &PreviousConflict,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step_conflict(ConflictStep::Previous, cx);
    }

    /// Whether `line` of the text doesn't show as a line the cursor can sit on: every line of a
    /// conflict in the three panes, where the sides show them, and outside Plain mode a marker
    /// line, which a label stands in for.
    fn hides(&self, line: usize, cx: &App) -> bool {
        if self.wants_panes(cx) {
            self.conflicts.holds(line)
        } else {
            self.mode != Mode::Plain && self.conflicts.is_marker(line)
        }
    }

    /// Moves the cursor off a line of a conflict that doesn't show as text. From the line's
    /// start, where stepping right gets to, it goes on to the next line that shows, and from
    /// anywhere else back to the end of the one before.
    pub(super) fn leave_markers(&mut self, cx: &App) {
        let Some(text) = self.text(cx) else {
            return;
        };
        let cursor = self.selection.cursor();
        let line = text.byte_to_line(cursor);
        if !self.hides(line, cx) {
            return;
        }
        let shows = |line: &usize| !self.hides(*line, cx);
        let after = (line + 1..text.len_lines())
            .find(shows)
            .map(|line| text.line_to_byte(line));
        let before = (0..line)
            .rev()
            .find(shows)
            .map(|line| movement::end(text, text.line_to_byte(line)));
        let to = if cursor == text.line_to_byte(line) {
            after.or(before)
        } else {
            before.or(after)
        };
        if let Some(to) = to {
            let selecting = !self.selection.range.is_empty();
            self.selection.move_cursor(to, selecting);
        }
    }

    /// Whether an edit of `range` would start or end on a line of a conflict that doesn't show as
    /// text, so nothing typed or deleted reaches into one.
    pub(super) fn reaches_marker(&self, range: &Range<usize>, cx: &App) -> bool {
        self.text(cx).is_some_and(|text| {
            [range.start, range.end]
                .into_iter()
                .any(|offset| self.hides(text.byte_to_line(offset), cx))
        })
    }

    /// Gives a side of the `conflict`th conflict its answer. The second answer settles the
    /// conflict into the sides that were accepted, in the order they were answered, as one undo
    /// step.
    pub(super) fn answer(
        &mut self,
        conflict: usize,
        side: ConflictSide,
        answer: Answer,
        cx: &mut Context<Self>,
    ) {
        let Some(document) = self.document.clone() else {
            return;
        };
        let text = document.read(cx).text();
        // Where this side's lines land if this answer settles the conflict: after the other
        // side's, when those were accepted first.
        let landing = self.conflicts.all().get(conflict).map(|found| {
            let other = match side {
                ConflictSide::Ours => ConflictSide::Theirs,
                _ => ConflictSide::Ours,
            };
            let before = match self.conflicts.answer(conflict, other) {
                Some(Answer::Accepted) => found.side(other).len(),
                _ => 0,
            };
            let start = found.lines().start + before;
            start..start + found.side(side).len()
        });
        let accepts = answer == Answer::Accepted;
        let Some((range, accepted)) = self.conflicts.give(conflict, side, answer, text) else {
            if accepts {
                self.slide(side, Landing::Band(conflict), cx);
            }
            cx.notify();
            return;
        };
        document.update(cx, |document, _| document.break_undo_group());
        self.edit(range, &accepted, cx);
        document.update(cx, |document, _| document.break_undo_group());
        if let Some(lines) = landing.filter(|_| accepts) {
            self.slide(side, Landing::Lines(lines), cx);
        }
    }
}

/// The bytes of whole `lines`, line endings included.
fn bytes(text: &Rope, lines: Range<usize>) -> Range<usize> {
    text.line_to_byte(lines.start)..text.line_to_byte(lines.end)
}

#[cfg(test)]
mod tests {
    use Answer::{Accepted, Dismissed};
    use ConflictSide::{Ours, Theirs};

    use super::*;

    const ONE: &str = "<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> side\n";

    fn found(text: &str) -> (Conflicts, Rope) {
        let text = Rope::from_str(text);
        let mut conflicts = Conflicts::default();
        conflicts.find(Some(&text));
        (conflicts, text)
    }

    /// Replaces `old` with `with`, as the document does, and tells `conflicts`.
    fn edit(conflicts: &mut Conflicts, text: &mut Rope, old: Range<usize>, with: &str) {
        text.remove(text.byte_to_char(old.start)..text.byte_to_char(old.end));
        text.insert(text.byte_to_char(old.start), with);
        conflicts.follow(&old, &(old.start..old.start + with.len()));
        conflicts.find(Some(text));
    }

    /// Gives the `conflict`th's sides `answers` in that order, and settles it.
    fn settle(
        conflicts: &mut Conflicts,
        text: &mut Rope,
        conflict: usize,
        answers: [(ConflictSide, Answer); 2],
    ) {
        let [(first, first_answer), (second, second_answer)] = answers;
        assert_eq!(conflicts.give(conflict, first, first_answer, text), None);
        assert_eq!(conflicts.answer(conflict, first), Some(first_answer));
        let settled = conflicts.give(conflict, second, second_answer, text);
        let (old, with) = settled.expect("the second answer settles it");
        edit(conflicts, text, old, &with);
    }

    /// The text once the only conflict's sides get `answers` in that order.
    fn settled(answers: [(ConflictSide, Answer); 2]) -> String {
        let (mut conflicts, mut text) = found(&format!("a\n{ONE}b\n"));
        settle(&mut conflicts, &mut text, 0, answers);
        text.to_string()
    }

    #[test]
    fn the_accepted_sides_land_in_the_order_they_were_answered() {
        let both = [(Theirs, Accepted), (Ours, Accepted)];
        assert_eq!(settled(both), "a\ntheirs\nours\nb\n");
        let both = [(Ours, Accepted), (Theirs, Accepted)];
        assert_eq!(settled(both), "a\nours\ntheirs\nb\n");
        let ours = [(Theirs, Dismissed), (Ours, Accepted)];
        assert_eq!(settled(ours), "a\nours\nb\n");
        let neither = [(Ours, Dismissed), (Theirs, Dismissed)];
        assert_eq!(settled(neither), "a\nb\n");
    }

    #[test]
    fn an_answer_stays_with_its_conflict_while_the_text_around_it_changes() {
        // Three that read the same, so only where each one is tells them apart.
        let (mut conflicts, mut text) = found(&format!("{ONE}{ONE}{ONE}"));
        conflicts.give(1, Theirs, Dismissed, &text);
        assert_eq!(conflicts.answer(0, Theirs), None);
        assert_eq!(conflicts.answer(2, Theirs), None);

        let answers = [(Ours, Accepted), (Theirs, Dismissed)];
        settle(&mut conflicts, &mut text, 0, answers);
        assert_eq!(conflicts.answer(0, Theirs), Some(Dismissed));
        assert_eq!(conflicts.answer(0, Ours), None);
        assert_eq!(conflicts.answer(1, Theirs), None);

        edit(&mut conflicts, &mut text, 0..0, "above\n");
        let end = text.len_bytes();
        edit(&mut conflicts, &mut text, end..end, "below\n");
        assert_eq!(conflicts.answer(0, Theirs), Some(Dismissed));
    }

    #[test]
    fn an_edit_inside_a_conflict_asks_for_its_answer_again() {
        let (mut conflicts, mut text) = found(&format!("a\n{ONE}"));
        conflicts.give(0, Ours, Accepted, &text);
        let ours = text.to_string().find("ours").unwrap();
        edit(&mut conflicts, &mut text, ours..ours, "all of ");
        assert_eq!(conflicts.all().len(), 1);
        assert_eq!(conflicts.answer(0, Ours), None);
    }

    #[test]
    fn marker_lines_are_told_from_a_sides_lines() {
        let (conflicts, _) = found(&format!("a\n{ONE}b\n"));
        let markers: Vec<_> = (0..7).filter(|line| conflicts.is_marker(*line)).collect();
        assert_eq!(markers, [1, 3, 5]);
    }
}

//! The conflicts in the editor's text: the side of each that has its answer while the other
//! waits for one, settling a conflict once both do, and keeping the cursor and edits off the
//! marker lines.

use std::ops::Range;

use components::Answer;
use gpui::{App, Context};
use model::{Conflict, ConflictSide, Rope, conflicts};

use super::{Editor, Mode};
use crate::text_editing::movement;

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

    /// Whether `line` is one of a conflict's marker lines, which a label stands in for.
    pub(crate) fn is_marker(&self, line: usize) -> bool {
        let after = self
            .found
            .partition_point(|conflict| conflict.lines().end <= line);
        self.found.get(after).is_some_and(|conflict| {
            conflict.lines().contains(&line) && conflict.side_of(line).is_none()
        })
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

    /// Moves the cursor off a conflict's marker line, which only its label shows. From the
    /// line's start, where stepping right gets to, it goes on to the next line that shows, and
    /// from anywhere else back to the end of the one before.
    pub(super) fn leave_markers(&mut self, cx: &App) {
        let Some(text) = self.text(cx) else {
            return;
        };
        let cursor = self.selection.cursor();
        let line = text.byte_to_line(cursor);
        if !self.conflicts.is_marker(line) {
            return;
        }
        let shows = |line: &usize| !self.conflicts.is_marker(*line);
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

    /// Whether an edit of `range` would start or end on a conflict's marker line. Those don't
    /// show, so nothing typed or deleted reaches into one.
    pub(super) fn reaches_marker(&self, range: &Range<usize>, cx: &App) -> bool {
        self.text(cx).is_some_and(|text| {
            [range.start, range.end]
                .into_iter()
                .any(|offset| self.conflicts.is_marker(text.byte_to_line(offset)))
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
        let Some((range, accepted)) = self.conflicts.give(conflict, side, answer, text) else {
            cx.notify();
            return;
        };
        document.update(cx, |document, _| document.break_undo_group());
        self.edit(range, &accepted, cx);
        document.update(cx, |document, _| document.break_undo_group());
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

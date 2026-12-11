//! The edits a document records, and how they group into undo and redo steps.

use std::ops::Range;

use text::{Rope, TextEdit};

/// One replacement, as applied: `old` at `start` became `new`.
#[derive(Clone, Debug)]
pub(super) struct Edit {
    pub(super) start: usize,
    pub(super) old: String,
    pub(super) new: String,
}

impl Edit {
    /// Replaces the bytes in `range` of `text` with `replacement`. Returns the edit to record
    /// and the change to publish.
    pub(super) fn apply(
        text: &mut Rope,
        range: Range<usize>,
        replacement: &str,
    ) -> (Self, TextEdit) {
        let change = TextEdit::replacement(text, range.clone(), replacement)
            .expect("edits use valid UTF-8 byte ranges");
        let start = text.byte_to_char(range.start);
        let end = text.byte_to_char(range.end);
        let old = text.slice(start..end).to_string();
        text.remove(start..end);
        text.insert(start, replacement);
        (
            Self {
                start: range.start,
                old,
                new: replacement.to_owned(),
            },
            change,
        )
    }

    /// Whether `self` continues typing or deleting where `last` left off.
    fn joins(&self, last: &Edit) -> bool {
        let typing = last.old.is_empty()
            && self.old.is_empty()
            && self.start == last.start + last.new.len()
            && !self.new.contains('\n');
        let deleting = last.new.is_empty()
            && self.new.is_empty()
            && (self.start + self.old.len() == last.start || self.start == last.start);
        typing || deleting
    }
}

#[derive(Default)]
pub(super) struct History {
    undo: Vec<Vec<Edit>>,
    redo: Vec<Vec<Edit>>,
    /// Whether the next edit may join the last undo step.
    grouping: bool,
}

impl History {
    /// Records a new edit, which joins the last undo step if it continues it.
    pub(super) fn record(&mut self, edit: Edit) {
        self.redo.clear();
        match self.undo.last_mut() {
            Some(step) if self.grouping && edit.joins(step.last().expect("steps aren't empty")) => {
                step.push(edit)
            }
            _ => self.undo.push(vec![edit]),
        }
        self.grouping = true;
    }

    /// Records `step`'s edits as one undo step, which no later edit joins.
    pub(super) fn record_step(&mut self, step: Vec<Edit>) {
        self.redo.clear();
        self.undo.push(step);
        self.grouping = false;
    }

    /// Starts a new undo step with the next edit.
    pub(super) fn break_group(&mut self) {
        self.grouping = false;
    }

    /// Moves the last undo step to the redo stack, and returns it for the text to revert.
    pub(super) fn undo(&mut self) -> Option<&[Edit]> {
        let step = self.undo.pop()?;
        self.redo.push(step);
        self.grouping = false;
        self.redo.last().map(Vec::as_slice)
    }

    /// Moves the last redo step back to the undo stack, and returns it for the text to apply.
    pub(super) fn redo(&mut self) -> Option<&[Edit]> {
        let step = self.redo.pop()?;
        self.undo.push(step);
        self.grouping = false;
        self.undo.last().map(Vec::as_slice)
    }
}

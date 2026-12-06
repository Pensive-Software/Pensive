//! A document's line diff against its committed text, recomputed off the UI thread after each
//! change.

use gpui::{Context, Task};
use text::SourceStamp;

use super::Document;
use crate::{
    LineDiff,
    generation::{Generation, Ticket},
};

/// One computation of a document's diff. Only the latest run's result is shown.
enum DiffRun {}

pub(super) struct DocumentDiff {
    shown: LineDiff,
    /// The run that computed `shown`.
    revision: Ticket<DiffRun>,
    /// Replacing it cancels it; stamps also guard publication.
    running: Option<Task<()>>,
    runs: Generation<DiffRun>,
}

impl DocumentDiff {
    pub(super) fn new(shown: LineDiff) -> Self {
        let runs = Generation::default();
        Self {
            shown,
            revision: runs.current(),
            running: None,
            runs,
        }
    }
}

/// What a view of the document's lines was built from. Equal stamps mean the same lines with the
/// same changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinesStamp {
    diff: Ticket<DiffRun>,
    text: usize,
    lines: usize,
}

/// Both inputs and the particular request must still match before a diff can land.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DiffStamp {
    pub(super) base: SourceStamp,
    pub(super) text: SourceStamp,
    run: Ticket<DiffRun>,
}

impl Document {
    /// Which lines differ from the committed text. Recomputed off the UI thread after each edit,
    /// so it can lag the text by an edit or two.
    pub fn diff(&self) -> &LineDiff {
        &self.diff.shown
    }

    /// Changes with each edit, and again when the diff for it is published.
    pub fn lines_stamp(&self) -> LinesStamp {
        LinesStamp {
            diff: self.diff.revision,
            text: self.revision,
            lines: self.line_count(),
        }
    }

    pub(super) fn diff_stamp(&self) -> DiffStamp {
        DiffStamp {
            base: self.base.snapshot.stamp().clone(),
            text: self.text_stamp(),
            run: self.diff.runs.current(),
        }
    }

    pub(super) fn accept_diff(&mut self, stamp: &DiffStamp, diff: LineDiff) -> bool {
        if *stamp != self.diff_stamp() {
            return false;
        }
        self.diff.shown = diff;
        self.diff.revision = stamp.run;
        true
    }

    /// Diffs the text off the UI thread. A newer diff drops the one still running.
    pub(super) fn rediff(&mut self, cx: &mut Context<Self>) {
        self.diff.runs.advance();
        let stamp = self.diff_stamp();
        let (base, text) = (self.base.text.clone(), self.text.clone());
        self.diff.running = Some(cx.spawn(async move |this, cx| {
            let diff = cx
                .background_executor()
                .spawn(async move { LineDiff::new(&base, &text.to_string()) })
                .await;
            this.update(cx, |this, cx| {
                if this.accept_diff(&stamp, diff) {
                    cx.notify();
                }
            })
            .ok();
        }));
        cx.notify();
    }
}

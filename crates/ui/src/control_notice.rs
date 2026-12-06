//! Notices that show on the control they're about rather than as a toast.

use std::time::Duration;

use gpui::{Context, Task};
use model::Notice;

use crate::clear_after;

/// How long a notice stays on the control it's about.
const NOTICE_FOR: Duration = Duration::from_secs(3);

/// A notice shown on the control `C` it's about, until its timer clears it.
pub(crate) struct ControlNotice<C> {
    pub(crate) control: C,
    pub(crate) notice: Notice,
    _clear: Task<()>,
}

impl<C: PartialEq> ControlNotice<C> {
    /// Shows `notice` on `control` until `clear` takes it off the view.
    pub(crate) fn new<V: 'static>(
        control: C,
        notice: Notice,
        clear: fn(&mut V),
        cx: &mut Context<V>,
    ) -> Self {
        Self {
            control,
            notice,
            _clear: clear_after(NOTICE_FOR, clear, cx),
        }
    }

    /// Shows `notice` on `control` until something replaces it, for a mock to hold still.
    #[cfg(feature = "mocks")]
    pub(crate) fn lasting(control: C, notice: Notice) -> Self {
        Self {
            control,
            notice,
            _clear: Task::ready(()),
        }
    }

    /// The notice, if it's on `control`.
    pub(crate) fn on(&self, control: C) -> Option<&Notice> {
        (self.control == control).then_some(&self.notice)
    }
}

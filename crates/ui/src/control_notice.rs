//! Notices that show on the control they're about rather than as a toast.

use std::time::Duration;

use components::{Tone, Tooltip};
use gpui::{Context, Task};
use model::{Notice, Severity};

use crate::{clear_after, notices};

/// How long a notice stays on the control it's about.
pub(crate) const NOTICE_FOR: Duration = Duration::from_secs(3);

/// The notice shown on one of a view's controls `C`, if any, until its timer clears it.
pub(crate) struct ControlNotice<C> {
    shown: Option<Shown<C>>,
}

struct Shown<C> {
    control: C,
    notice: Notice,
    _clear: Task<()>,
}

impl<C> Default for ControlNotice<C> {
    fn default() -> Self {
        Self { shown: None }
    }
}

impl<C: Copy + PartialEq> ControlNotice<C> {
    /// Shows `notice` on `control` until `clear` takes it off the view.
    pub(crate) fn show<V: 'static>(
        &mut self,
        control: C,
        notice: Notice,
        clear: fn(&mut V),
        cx: &mut Context<V>,
    ) {
        self.shown = Some(Shown {
            control,
            notice,
            _clear: clear_after(NOTICE_FOR, clear, cx),
        });
    }

    /// Shows `notice` on `control` until something replaces it, for a mock to hold still.
    #[cfg(feature = "mocks")]
    pub(crate) fn lasting(control: C, notice: Notice) -> Self {
        Self {
            shown: Some(Shown {
                control,
                notice,
                _clear: Task::ready(()),
            }),
        }
    }

    pub(crate) fn clear(&mut self) {
        self.shown = None;
    }

    /// The notice, if it's on `control`.
    pub(crate) fn on(&self, control: C) -> Option<&Notice> {
        self.shown
            .as_ref()
            .filter(|shown| shown.control == control)
            .map(|shown| &shown.notice)
    }

    /// The control a notice is on, and the notice.
    pub(crate) fn shown(&self) -> Option<(C, &Notice)> {
        self.shown
            .as_ref()
            .map(|shown| (shown.control, &shown.notice))
    }

    /// The tone `control` shows: its notice's, or neutral with none on it.
    pub(crate) fn tone(&self, control: C) -> Tone {
        self.on(control)
            .map_or(Tone::Neutral, |notice| notices::tone(notice.severity))
    }

    /// What a failure or a hint on `control` says, beside it. A success shows on the control
    /// alone.
    pub(crate) fn tooltip(&self, control: C) -> Option<Tooltip> {
        self.on(control)
            .filter(|notice| notice.severity != Severity::Success)
            .map(notices::tooltip)
    }
}

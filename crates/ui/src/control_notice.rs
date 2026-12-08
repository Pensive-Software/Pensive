//! Notices that show on the control they're about rather than as a toast.

use std::time::Duration;

use components::{Tone, Tooltip};
use gpui::{Context, Task};
use model::{Notice, Severity};

use crate::notices;

/// How long a notice stays on the control it's about.
pub(crate) const NOTICE_FOR: Duration = Duration::from_secs(3);

/// The notices on a view's controls `C`, each until its own timer clears it. Any number of
/// controls can show one, and one tooltip at a time says what a failure or a hint was.
pub(crate) struct ControlNotice<C> {
    /// Oldest first.
    shown: Vec<Shown<C>>,
    /// The control under the pointer, whose tooltip shows in place of the newest one's.
    hovered: Option<C>,
}

struct Shown<C> {
    control: C,
    notice: Notice,
    _clear: Task<()>,
}

impl<C> Default for ControlNotice<C> {
    fn default() -> Self {
        Self {
            shown: Vec::new(),
            hovered: None,
        }
    }
}

impl<C: Copy + PartialEq + 'static> ControlNotice<C> {
    /// Shows `notice` on `control` for [`NOTICE_FOR`], in place of any it showed. `slots` finds
    /// these notices on the view once the time is up.
    pub(crate) fn show<V: 'static>(
        &mut self,
        control: C,
        notice: Notice,
        slots: fn(&mut V) -> &mut Self,
        cx: &mut Context<V>,
    ) {
        let clear = cx.spawn(async move |view, cx| {
            cx.background_executor().timer(NOTICE_FOR).await;
            view.update(cx, |view, cx| {
                slots(view).clear(control);
                cx.notify();
            })
            .ok();
        });
        self.hold(control, notice, clear);
    }

    /// Shows `notice` on `control` until something replaces it, for a mock to hold still.
    #[cfg(feature = "mocks")]
    pub(crate) fn show_lasting(&mut self, control: C, notice: Notice) {
        self.hold(control, notice, Task::ready(()));
    }

    fn hold(&mut self, control: C, notice: Notice, clear: Task<()>) {
        self.clear(control);
        self.shown.push(Shown {
            control,
            notice,
            _clear: clear,
        });
    }

    /// Takes the notice off `control`, if it shows one.
    pub(crate) fn clear(&mut self, control: C) {
        self.shown.retain(|shown| shown.control != control);
    }

    /// Notes whether the pointer is on `control`.
    pub(crate) fn hover(&mut self, control: C, hovered: bool) {
        if hovered {
            self.hovered = Some(control);
        } else if self.hovered == Some(control) {
            self.hovered = None;
        }
    }

    /// The notice on `control`, if it shows one.
    pub(crate) fn on(&self, control: C) -> Option<&Notice> {
        self.newest(|shown| shown == control)
            .map(|(_, notice)| notice)
    }

    /// The newest notice on a control `matching` takes, and the control.
    pub(crate) fn newest(&self, matching: impl Fn(C) -> bool) -> Option<(C, &Notice)> {
        self.shown
            .iter()
            .rev()
            .find(|shown| matching(shown.control))
            .map(|shown| (shown.control, &shown.notice))
    }

    /// The newest notice on any control, and the control.
    pub(crate) fn shown(&self) -> Option<(C, &Notice)> {
        self.newest(|_| true)
    }

    /// The tone `control` shows: its notice's, or neutral with none on it.
    pub(crate) fn tone(&self, control: C) -> Tone {
        self.on(control)
            .map_or(Tone::Neutral, |notice| notices::tone(notice.severity))
    }

    /// Whether `control`'s tooltip is the one showing: the hovered control's, if it has a failure
    /// or a hint, or else the newest one's. Its control alone gets the label that says so.
    pub(crate) fn says_why(&self, control: C) -> bool {
        let says_why = |control| self.on(control).is_some_and(has_reason);
        let newest = || {
            let shown = self.shown.iter().rev();
            shown
                .map(|shown| shown.control)
                .find(|&shown| says_why(shown))
        };
        let showing = self
            .hovered
            .filter(|&hovered| says_why(hovered))
            .or_else(newest);
        showing == Some(control)
    }

    /// What a failure or a hint on `control` says, if its tooltip is the one showing. A success
    /// shows on the control alone.
    pub(crate) fn tooltip(&self, control: C) -> Option<Tooltip> {
        self.says_why(control)
            .then(|| self.on(control).map(notices::tooltip))
            .flatten()
    }
}

/// Whether `notice` has a tooltip that says why, as a failure or a hint does.
fn has_reason(notice: &Notice) -> bool {
    notice.severity != Severity::Success
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext as _, TestAppContext};
    use model::Origin;

    use super::*;

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Control {
        Fetch,
        Pull,
        Push,
    }

    #[derive(Default)]
    struct View {
        notices: ControlNotice<Control>,
    }

    fn slots(view: &mut View) -> &mut ControlNotice<Control> {
        &mut view.notices
    }

    fn failed(title: &str) -> Notice {
        Notice::failed(title.to_owned(), Origin::Git, &anyhow::anyhow!("refused"))
    }

    fn tooltip_on(notices: &ControlNotice<Control>) -> Vec<Control> {
        [Control::Fetch, Control::Pull, Control::Push]
            .into_iter()
            .filter(|&control| notices.tooltip(control).is_some())
            .collect()
    }

    #[gpui::test]
    fn each_control_keeps_its_own_notice_and_one_tooltip_shows(cx: &mut TestAppContext) {
        let view = cx.new(|_| View::default());
        view.update(cx, |view, cx| {
            view.notices
                .show(Control::Pull, failed("Couldn't pull"), slots, cx)
        });
        cx.executor().advance_clock(Duration::from_secs(1));
        view.update(cx, |view, cx| {
            view.notices
                .show(Control::Push, failed("Couldn't push"), slots, cx);
            let fetched = Notice::done("Fetched", Origin::Git);
            view.notices.show(Control::Fetch, fetched, slots, cx);
        });
        view.read_with(cx, |view, _| {
            assert_eq!(
                view.notices.on(Control::Pull).unwrap().title,
                "Couldn't pull"
            );
            assert_eq!(view.notices.on(Control::Fetch).unwrap().title, "Fetched");
            assert_eq!(tooltip_on(&view.notices), [Control::Push]);
        });

        view.update(cx, |view, _| view.notices.hover(Control::Pull, true));
        view.read_with(cx, |view, _| {
            assert_eq!(tooltip_on(&view.notices), [Control::Pull])
        });
        view.update(cx, |view, _| view.notices.hover(Control::Pull, false));

        // Pull's time runs out first, and Push's tooltip stays.
        cx.executor().advance_clock(Duration::from_millis(2500));
        view.read_with(cx, |view, _| {
            assert!(view.notices.on(Control::Pull).is_none());
            assert_eq!(tooltip_on(&view.notices), [Control::Push]);
        });
    }

    #[gpui::test]
    fn the_older_failure_says_why_once_the_newer_one_is_cleared(cx: &mut TestAppContext) {
        let view = cx.new(|_| View::default());
        view.update(cx, |view, cx| {
            view.notices
                .show(Control::Pull, failed("Couldn't pull"), slots, cx)
        });
        cx.executor().advance_clock(Duration::from_secs(1));
        view.update(cx, |view, cx| {
            view.notices
                .show(Control::Push, failed("Couldn't push"), slots, cx);
            view.notices.clear(Control::Push);
        });
        view.read_with(cx, |view, _| {
            assert_eq!(tooltip_on(&view.notices), [Control::Pull])
        });
    }
}

//! A popover a view shows, such as a menu: focused while it's open, closed by Escape, a click
//! outside it, losing the focus or a scroll under it, and handing the focus back when it closes.

use components::{MENU_CONTEXT, Opened};
use gpui::{
    App, Context, FocusHandle, Focusable, ScrollEvent, Subscription, WeakFocusHandle, Window,
    actions,
};

use crate::{key_binding, view_callback};

actions!(popover, [ClosePopover]);

pub(crate) fn bind_keys(cx: &mut App) {
    cx.bind_keys([key_binding("escape", ClosePopover, Some(MENU_CONTEXT), cx)]);
}

/// The one popover a view has open, if any, and what it's open on.
pub(crate) struct Popover<K> {
    open: Option<Open<K>>,
}

struct Open<K> {
    key: K,
    focus: FocusHandle,
    /// What had the focus before it opened, which gets it back.
    previous: Option<WeakFocusHandle>,
    highlighted: Option<usize>,
    /// Closes it when something else takes the focus, or when it's no longer drawn.
    _blurred: Subscription,
}

impl<K> Default for Popover<K> {
    fn default() -> Self {
        Self { open: None }
    }
}

impl<K> Popover<K> {
    /// What it's open on, and how it shows.
    pub fn shown(&self) -> Option<(&K, Opened)> {
        let open = self.open.as_ref()?;
        let opened = Opened {
            focus: Some(open.focus.clone()),
            highlighted: open.highlighted,
        };
        Some((&open.key, opened))
    }

    /// What it's open on.
    pub fn key(&self) -> Option<&K> {
        self.open.as_ref().map(|open| &open.key)
    }

    /// How it shows, while it's open on `key`.
    pub fn opened(&self, key: &K) -> Option<Opened>
    where
        K: PartialEq,
    {
        let (open_on, opened) = self.shown()?;
        (open_on == key).then_some(opened)
    }

    /// Fills the row at `highlighted` as if the pointer were on it, for a mock.
    #[cfg(feature = "mocks")]
    pub fn highlight(&mut self, highlighted: Option<usize>) {
        if let Some(open) = &mut self.open {
            open.highlighted = highlighted;
        }
    }
}

/// A view that shows a popover open on a `K`, and implements this once for each kind it shows.
/// Its own focus is where the focus goes when the popover closes and whatever had it before is
/// gone.
pub(crate) trait PopoverHost<K: 'static>: Focusable + Sized + 'static {
    fn popover(&mut self) -> &mut Popover<K>;

    /// Opens the popover on `key` and focuses it, in place of any already open.
    fn open_popover(&mut self, key: K, window: &mut Window, cx: &mut Context<Self>) {
        let previous = match self.popover().open.take() {
            Some(open) => open.previous,
            None => window.focused(cx).map(|focus| focus.downgrade()),
        };
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let blurred = cx.on_blur(&focus, window, <Self as PopoverHost<K>>::close_popover);
        self.popover().open = Some(Open {
            key,
            focus,
            previous,
            highlighted: None,
            _blurred: blurred,
        });
        cx.notify();
    }

    /// Closes the popover. While it has the focus, the focus goes back to what had it before, or
    /// to this view when that's gone.
    fn close_popover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = self.popover().open.take() else {
            return;
        };
        if open.focus.is_focused(window) {
            let back = open.previous.and_then(|previous| previous.upgrade());
            window.focus(&back.unwrap_or_else(|| self.focus_handle(cx)), cx);
        }
        cx.notify();
    }
}

/// Closes the popover on Escape, for any element the popover is drawn inside.
pub(crate) fn close_on_escape<K: 'static, V: PopoverHost<K>>(
    cx: &Context<V>,
) -> impl Fn(&ClosePopover, &mut Window, &mut App) + 'static {
    cx.listener(|view: &mut V, _: &ClosePopover, window, cx| view.close_popover(window, cx))
}

/// Closes the popover, for a click outside it or a row picked.
pub(crate) fn dismiss<K: 'static, V: PopoverHost<K>>(
    cx: &Context<V>,
) -> impl Fn(&mut Window, &mut App) + 'static {
    view_callback(cx, <V as PopoverHost<K>>::close_popover)
}

/// Closes the popover when what it's anchored to scrolls, for the scroll container's wheel.
pub(crate) fn close_on_scroll<K: 'static, V: PopoverHost<K>>(
    cx: &Context<V>,
) -> impl Fn(&ScrollEvent, &mut Window, &mut App) + 'static {
    let close = dismiss::<K, V>(cx);
    move |_, window, cx| close(window, cx)
}

#[cfg(test)]
mod tests {
    use components::{ContextMenu, IconName};
    use gpui::{
        Entity, KeyBinding, Modifiers, MouseButton, ScrollDelta, TestAppContext, VisualTestContext,
        div, point, prelude::*,
    };
    use theme::dp;

    use super::*;

    actions!(popover_test, [CancelField]);

    /// A field in a scrolling area, and a popover the test opens over them. A click anywhere
    /// else lands on nothing that takes the focus.
    struct Host {
        /// The view's own focus, on a small spot under the scrolling area.
        focus: FocusHandle,
        /// Like a naming row, it has its own Escape, and it can go away while the popover is open.
        field: Option<FocusHandle>,
        field_cancelled: bool,
        /// Whether the popover is drawn, as a menu is while its panel shows.
        drawn: bool,
        popover: Popover<()>,
    }

    impl Focusable for Host {
        fn focus_handle(&self, _: &App) -> FocusHandle {
            self.focus.clone()
        }
    }

    impl PopoverHost<()> for Host {
        fn popover(&mut self) -> &mut Popover<()> {
            &mut self.popover
        }
    }

    impl Render for Host {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let rem = window.rem_size();
            let menu = self
                .popover
                .shown()
                .filter(|_| self.drawn)
                .map(|(_, opened)| {
                    ContextMenu::new([(IconName::File, "New file")])
                        .position(point(dp(300.).to_pixels(rem), dp(20.).to_pixels(rem)))
                        .opened(opened)
                        .on_close(dismiss(cx))
                });
            div()
                .size_full()
                .on_action(close_on_escape(cx))
                .child(
                    div()
                        .id("scroller")
                        .size(dp(200.))
                        .on_scroll(close_on_scroll(cx))
                        .children(self.field.as_ref().map(|field| {
                            div()
                                .key_context("Field")
                                .track_focus(field)
                                .on_action(cx.listener(|host, _: &CancelField, _, _| {
                                    host.field_cancelled = true
                                }))
                                .size(dp(100.))
                        })),
                )
                .child(div().track_focus(&self.focus).size(dp(20.)))
                .children(menu)
        }
    }

    /// A host with its field focused and the popover open over it, in a window that reports
    /// focus changes.
    fn opened_over_the_field(cx: &mut TestAppContext) -> (Entity<Host>, &mut VisualTestContext) {
        crate::test_support::init(cx);
        cx.update(|cx| cx.bind_keys([KeyBinding::new("escape", CancelField, Some("Field"))]));
        let (host, cx) = cx.add_window_view(|_, cx| Host {
            focus: cx.focus_handle(),
            field: Some(cx.focus_handle()),
            field_cancelled: false,
            drawn: true,
            popover: Popover::default(),
        });
        // An inactive window reports no change of focus.
        cx.update(|window, _| window.activate_window());
        host.update_in(cx, |host, window, cx| {
            window.focus(host.field.as_ref().unwrap(), cx);
            host.open_popover((), window, cx);
        });
        cx.run_until_parked();
        (host, cx)
    }

    fn is_open(host: &Entity<Host>, cx: &mut VisualTestContext) -> bool {
        host.read_with(cx, |host, _| host.popover.key().is_some())
    }

    fn field_is_focused(host: &Entity<Host>, cx: &mut VisualTestContext) -> bool {
        host.update_in(cx, |host, window, _| {
            host.field.as_ref().unwrap().is_focused(window)
        })
    }

    #[gpui::test]
    fn escape_closes_it_before_what_it_opened_over(cx: &mut TestAppContext) {
        let (host, cx) = opened_over_the_field(cx);
        cx.simulate_keystrokes("escape");
        let cancelled = host.read_with(cx, |host, _| host.field_cancelled);
        assert!(!cancelled, "Escape reached the field under it");
        assert!(!is_open(&host, cx), "Escape left it open");
        assert!(
            field_is_focused(&host, cx),
            "the field didn't get the focus back"
        );
    }

    #[gpui::test]
    fn a_click_outside_closes_it(cx: &mut TestAppContext) {
        let (host, cx) = opened_over_the_field(cx);
        let position = cx.update(|window, _| {
            point(dp(500.), dp(500.)).map(|it| it.to_pixels(window.rem_size()))
        });
        cx.simulate_mouse_down(position, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        assert!(!is_open(&host, cx));
        assert!(field_is_focused(&host, cx));
    }

    #[gpui::test]
    fn losing_the_focus_closes_it_and_leaves_the_focus_where_it_went(cx: &mut TestAppContext) {
        let (host, cx) = opened_over_the_field(cx);
        let elsewhere = host.update_in(cx, |host, window, cx| {
            window.focus(&host.focus, cx);
            host.focus.clone()
        });
        cx.run_until_parked();
        assert!(!is_open(&host, cx));
        cx.update(|window, _| assert!(elsewhere.is_focused(window)));
    }

    #[gpui::test]
    fn it_closes_once_it_isnt_drawn(cx: &mut TestAppContext) {
        let (host, cx) = opened_over_the_field(cx);
        host.update(cx, |host, cx| {
            host.drawn = false;
            cx.notify();
        });
        cx.run_until_parked();
        assert!(!is_open(&host, cx), "it stayed open unseen");
        assert!(field_is_focused(&host, cx));
    }

    #[gpui::test]
    fn scrolling_what_its_anchored_to_closes_it(cx: &mut TestAppContext) {
        let (host, cx) = opened_over_the_field(cx);
        let position = cx
            .update(|window, _| point(dp(50.), dp(50.)).map(|it| it.to_pixels(window.rem_size())));
        cx.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Lines(point(0., 1.)),
            ..ScrollEvent::default()
        });
        cx.run_until_parked();
        assert!(!is_open(&host, cx));
        assert!(field_is_focused(&host, cx));
    }

    #[gpui::test]
    fn the_focus_goes_to_the_view_when_what_had_it_is_gone(cx: &mut TestAppContext) {
        let (host, cx) = opened_over_the_field(cx);
        host.update(cx, |host, cx| {
            host.field = None;
            cx.notify();
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("escape");
        assert!(!is_open(&host, cx));
        host.update_in(cx, |host, window, _| assert!(host.focus.is_focused(window)));
    }
}

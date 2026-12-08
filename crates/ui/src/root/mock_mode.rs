//! The root view's mock mode: the mock browser over the window, and the mocks it opens there.
//! Without the `mocks` feature the window never enters it.

use gpui::{AnyElement, App, Context, Div, Stateful, Window};
#[cfg(feature = "mocks")]
use gpui::{Entity, Focusable, prelude::*};

use super::Pensive;
#[cfg(feature = "mocks")]
use crate::{
    mock_browser::{MockBrowser, MockBrowserEvent, MockMode, ViewMocks},
    notices::NoticeOverlay,
};

#[cfg(feature = "mocks")]
impl Pensive {
    /// Ctrl Shift M: the browser from anywhere, closing the palette, back to it from a mock, or
    /// out of it.
    pub(crate) fn view_mocks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &mut self.mocks {
            None => {
                let browser = cx.new(MockBrowser::new);
                let subscription = cx.subscribe_in(&browser, window, Self::on_mock_browser_event);
                self.mocks = Some(MockMode::new(browser, subscription, window, cx));
                self.screen.close_palette();
            }
            Some(mode) if mode.shown.is_some() => mode.restore(cx),
            Some(_) => return self.back_from_mocks(window, cx),
        }
        if let Some(mode) = &self.mocks {
            window.focus(&mode.browser.focus_handle(cx), cx);
        }
        cx.notify();
    }

    fn on_mock_browser_event(
        &mut self,
        _: &Entity<MockBrowser>,
        event: &MockBrowserEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            MockBrowserEvent::Open { mock, component } => {
                self.open_mock(mock.clone(), *component, window, cx)
            }
            MockBrowserEvent::Back => self.back_from_mocks(window, cx),
        }
    }

    pub(crate) fn open_mock(
        &mut self,
        mock: mock::Mock,
        component: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(mode) = &mut self.mocks {
            window.focus(&self.focus_handle, cx);
            mode.show(mock, component, window, cx);
            cx.notify();
        }
    }

    pub(crate) fn notices(&self) -> Entity<NoticeOverlay> {
        self.notices.clone()
    }

    pub(crate) fn mock_browser(&self) -> Option<Entity<MockBrowser>> {
        Some(self.mocks.as_ref()?.browser.clone())
    }

    /// Out of the mocks, to the project or landing screen as it was.
    fn back_from_mocks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_mocks(cx);
        self.focus_content(window, cx);
    }

    pub(super) fn leave_mocks(&mut self, cx: &mut Context<Self>) {
        if let Some(mut mode) = self.mocks.take() {
            mode.restore(cx);
            cx.notify();
        }
    }

    /// Whether the window shows the mock browser or a mock opened from it.
    pub(super) fn in_mocks(&self) -> bool {
        self.mocks.is_some()
    }

    /// What mock mode shows in place of the window's own screen.
    pub(super) fn mock_screen(&self, window: &Window, cx: &App) -> Option<AnyElement> {
        self.mocks.as_ref().map(|mode| mode.render(window, cx))
    }

    /// `root` answering Ctrl Shift M, which a window shown inside a mock leaves to the real one.
    pub(super) fn on_view_mocks(root: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
        root.on_action(cx.listener(|pensive, _: &ViewMocks, window, cx| {
            if pensive.is_window_root(window, cx) {
                pensive.view_mocks(window, cx)
            } else {
                cx.propagate()
            }
        }))
    }
}

#[cfg(not(feature = "mocks"))]
impl Pensive {
    pub(super) fn leave_mocks(&mut self, _: &mut Context<Self>) {}

    pub(super) fn in_mocks(&self) -> bool {
        false
    }

    pub(super) fn mock_screen(&self, _: &Window, _: &App) -> Option<AnyElement> {
        None
    }

    pub(super) fn on_view_mocks(root: Stateful<Div>, _: &mut Context<Self>) -> Stateful<Div> {
        root
    }
}

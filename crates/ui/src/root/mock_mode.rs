//! The root view's mock mode: the mock browser over the window, and the mocks it opens there.

use gpui::{Context, Entity, Focusable, Window, prelude::*};

use super::Pensive;
use crate::{
    mock_browser::{MockBrowser, MockBrowserEvent, MockMode},
    notices::NoticeOverlay,
};

impl Pensive {
    /// Ctrl Shift M: the browser from anywhere, closing the palette, back to it from a mock, or
    /// out of it.
    pub(crate) fn view_mocks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &mut self.mocks {
            None => {
                let browser = cx.new(MockBrowser::new);
                let subscription = cx.subscribe_in(&browser, window, Self::on_mock_browser_event);
                self.mocks = Some(MockMode::new(browser, subscription, cx));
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
}

//! The set-up, windows and input that ui's tests share.

use std::{path::PathBuf, sync::Arc, time::Duration};

use gpui::{AppContext, Entity, Modifiers, Pixels, Point, TestAppContext, VisualTestContext};
use model::{
    Projects,
    fixtures::{self, FakeGit},
};

use crate::{project::ProjectView, root::Tarkka};

/// The theme, keys and settings, set up as the app sets them up.
pub(crate) fn init(cx: &mut TestAppContext) {
    cx.update(|cx| {
        theme::init(cx);
        crate::init(cx);
    });
}

/// A window on the sample tarkka project, laid out and idle.
pub(crate) fn tarkka_window(cx: &mut TestAppContext) -> (Entity<Tarkka>, &mut VisualTestContext) {
    init(cx);
    let projects = cx.new(|_| fixtures::projects());
    let (view, cx) =
        cx.add_window_view(|window, cx| Tarkka::new(projects, Some(fixtures::TARKKA), window, cx));
    cx.run_until_parked();
    (view, cx)
}

/// Lets `duration` pass a frame at a time, as a 120 Hz display would draw it. Tests have no
/// display, so nothing waiting for the next frame runs without this.
pub(crate) fn run_frames(cx: &mut VisualTestContext, duration: Duration) {
    const FRAME: Duration = Duration::from_micros(8_333);
    let mut passed = Duration::ZERO;
    while passed < duration {
        let frame = FRAME.min(duration - passed);
        cx.executor().advance_clock(frame);
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
        });
        cx.run_until_parked();
        passed += frame;
    }
}

/// Moves the pointer to `position` and clicks there.
pub(crate) fn click(cx: &mut VisualTestContext, position: Point<Pixels>) {
    cx.simulate_mouse_move(position, None, Modifiers::none());
    cx.simulate_click(position, Modifiers::none());
}

/// `key` with the platform's main modifier, Cmd on macOS and Ctrl elsewhere, as the app's
/// `secondary-` bindings read it.
pub(crate) fn secondary(key: &str) -> String {
    let modifier = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    format!("{modifier}-{key}")
}

/// `key` with the platform's word modifier, Alt on macOS and Ctrl elsewhere, as the text-editing
/// word keys read it.
pub(crate) fn word(key: &str) -> String {
    let modifier = if cfg!(target_os = "macos") {
        "alt"
    } else {
        "ctrl"
    };
    format!("{modifier}-{key}")
}

/// A window on the view of the sample worktree at `root`, in a repository that's trusted, so
/// the view can change it.
pub(crate) async fn project_window(
    root: PathBuf,
    cx: &mut TestAppContext,
) -> (
    Entity<ProjectView>,
    Entity<Projects>,
    &mut VisualTestContext,
) {
    init(cx);
    let projects = cx.new(|_| fixtures::trusting(Arc::new(FakeGit::default())));
    let open = projects.update(cx, |projects, cx| projects.open(root.clone(), cx));
    let project = open.await.unwrap();
    let (view, cx) = cx.add_window_view(|window, cx| {
        ProjectView::new(projects.clone(), project, root, window, cx)
    });
    cx.run_until_parked();
    (view, projects, cx)
}

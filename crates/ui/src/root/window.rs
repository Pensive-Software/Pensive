//! Where Pensive's windows open, and the sizes they open and shrink to.

use std::path::PathBuf;

use components::TitleBar;
use gpui::{
    App, Bounds, DisplayId, Entity, Pixels, Size, Task, TitlebarOptions, Window, WindowBounds,
    WindowDecorations, WindowOptions, prelude::*, px, size,
};
use model::{ProjectId, Projects};

use super::Pensive;

/// The share of a display's usable area that a windowed window takes.
const WINDOWED_SHARE: f32 = 0.75;
/// The windowed size when GPUI reports no display.
#[expect(
    clippy::disallowed_methods,
    reason = "window sizes are in window pixels"
)]
const FALLBACK_SIZE: Size<Pixels> = size(px(1280.), px(800.));
/// The smallest a window can be resized to.
#[expect(
    clippy::disallowed_methods,
    reason = "window sizes are in window pixels"
)]
const MIN_SIZE: Size<Pixels> = size(px(720.), px(480.));

/// Opens the app's first window, on what `opening` resolves to, as [`Pensive::launching`] does.
pub fn open_window(
    projects: Entity<Projects>,
    opening: Task<Option<(ProjectId, PathBuf)>>,
    cx: &mut App,
) {
    cx.open_window(window_options(first_window_bounds(cx)), |window, cx| {
        cx.new(|cx| Pensive::launching(projects, opening, window, cx))
    })
    .expect("failed to open a window");
}

/// Opens a window on `project`, with Settings open in it if `settings`. It opens windowed on
/// `window`'s display, so it doesn't hide the window it was opened from.
pub(super) fn open_beside(
    window: &Window,
    projects: Entity<Projects>,
    project: Option<ProjectId>,
    worktree: Option<PathBuf>,
    settings: bool,
    cx: &mut App,
) {
    let bounds = WindowBounds::Windowed(windowed_bounds(window.display(cx).map(|d| d.id()), cx));
    open_with(projects, project, worktree, settings, bounds, cx);
}

/// The first window fills the screen, and un-maximizing it gives the windowed size.
pub(crate) fn first_window_bounds(cx: &App) -> WindowBounds {
    WindowBounds::Maximized(windowed_bounds(None, cx))
}

/// A window centered on `display`, sized as a share of it. With no display given it uses the
/// primary one, or the first GPUI knows, since Wayland reports no primary display.
fn windowed_bounds(display: Option<DisplayId>, cx: &App) -> Bounds<Pixels> {
    let display = display
        .and_then(|id| cx.find_display(id))
        .or_else(|| cx.primary_display())
        .or_else(|| cx.displays().into_iter().next());
    let size = display
        .as_ref()
        .map_or(FALLBACK_SIZE, |display| {
            display
                .visible_bounds()
                .size
                .map(|side| side * WINDOWED_SHARE)
        })
        .max(&MIN_SIZE);
    Bounds::centered(display.map(|display| display.id()), size, cx)
}

/// A Pensive window that opens at `bounds`.
pub(crate) fn window_options(bounds: WindowBounds) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(bounds),
        window_min_size: Some(MIN_SIZE),
        titlebar: Some(TitlebarOptions {
            title: Some("Pensive".into()),
            appears_transparent: true,
            traffic_light_position: Some(TitleBar::TRAFFIC_LIGHTS),
        }),
        window_decorations: Some(WindowDecorations::Client),
        app_id: Some("pensive".into()),
        icon: Some(assets::app_icon()),
        ..Default::default()
    }
}

/// Opens a window at `bounds` on `project` or the landing screen, with Settings open in it if
/// `settings`.
fn open_with(
    projects: Entity<Projects>,
    project: Option<ProjectId>,
    worktree: Option<PathBuf>,
    settings: bool,
    bounds: WindowBounds,
    cx: &mut App,
) {
    cx.open_window(window_options(bounds), |window, cx| {
        cx.new(|cx| {
            let mut pensive = Pensive::new(projects, project, window, cx);
            if let (Some(project), Some(worktree)) = (project, worktree) {
                pensive.show_worktree(project, worktree, window, cx);
            }
            if settings {
                pensive.open_settings(window, cx);
            }
            pensive
        })
    })
    .expect("failed to open a window");
}

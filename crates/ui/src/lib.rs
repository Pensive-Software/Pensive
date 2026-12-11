//! Views: the screens and panels that read models and own their view state.

mod age;
mod control_notice;
#[cfg(feature = "mocks")]
mod demo_window;
mod editor;
mod fuzzy;
mod languages;
mod list_splice;
#[cfg(feature = "mocks")]
mod mock_browser;
#[cfg(feature = "mocks")]
mod mock_window;
mod notices;
mod palette;
mod popover;
mod project;
mod projects_folder;
mod rail_gear;
mod root;
mod setting_control;
mod settings;
mod shortcut;
mod smooth_scroll;
#[cfg(test)]
mod test_support;
mod text_editing;
mod text_input;
mod window_frame;

use std::{rc::Rc, time::Duration};

use ::settings::Category;
use gpui::{Action, App, Context, KeyBinding, KeyBindingContextPredicate, Task, Window};
use theme::{Dp, dp};

#[cfg(feature = "mocks")]
pub use demo_window::open_demo_window;
pub use languages::{
    apply as apply_language_settings, declare_settings as declare_language_settings,
    follow_language_servers,
};
#[cfg(feature = "mocks")]
pub use mock_browser::MockThumbnails;
pub use palette::{Keyword, NewRepository, PaletteEvent, PaletteView, Tab};
pub use project::base_branch::follow_base_branches;
pub use root::{Tarkka, open_window};

/// A view's panel beside the rail, such as the project's changes or Settings' pages. Every view
/// uses one width, so switching between them reads as a change of view rather than a new place.
const PANEL: Dp = dp(280.);

/// Where Git's settings are listed: a project's base branch and worktrees, and where new
/// repositories go.
pub(crate) static GIT: Category = Category::new("Git", "Branches, worktrees and repositories");

/// Binds every view's keys and declares the views' settings.
pub fn init(cx: &mut App) {
    declare_settings(cx);
    bind_keys(cx);
}

/// Binds every view's keys, which the shortcut labels are read from.
fn bind_keys(cx: &mut App) {
    text_editing::bind_keys(cx);
    editor::bind_keys(cx);
    palette::bind_keys(cx);
    popover::bind_keys(cx);
    project::bind_keys(cx);
    root::bind_keys(cx);
    settings::bind_keys(cx);
    #[cfg(feature = "mocks")]
    mock_browser::bind_keys(cx);
}

/// Declares every view's settings, so the palette and the settings view list them. Declaring them
/// again lists each once.
fn declare_settings(cx: &mut App) {
    palette::declare_settings(cx);
    notices::declare_settings(cx);
    editor::declare_settings(cx);
    project::files_options::declare_settings(cx);
    project::base_branch::declare_settings(cx);
    project::worktree_folder::declare_settings(cx);
    projects_folder::declare_settings(cx);
    project::background_fetch::declare_settings(cx);
    smooth_scroll::declare_settings(cx);
}

/// Binds `keys` to `action` in `context`. Unlike `KeyBinding::new`, it reads `secondary-` as Cmd
/// on macOS and Ctrl elsewhere.
fn key_binding(keys: &str, action: impl Action, context: Option<&str>, cx: &App) -> KeyBinding {
    let context = context.map(|context| {
        Rc::new(KeyBindingContextPredicate::parse(context).expect("the key context is valid"))
    });
    KeyBinding::load(keys, Box::new(action), context, false, None, cx)
        .expect("the keystrokes are valid")
}

/// Calls `handler` on the view behind `cx` when a component reports an event that carries no
/// value, such as a click.
fn view_callback<V: 'static>(
    cx: &Context<V>,
    handler: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> impl Fn(&mut Window, &mut App) + 'static {
    let view = cx.entity().downgrade();
    move |window, cx| {
        view.update(cx, |view, cx| handler(view, window, cx)).ok();
    }
}

/// [`view_callback`] for events that carry a value, such as a selected index.
fn view_callback_with<V: 'static, T: 'static>(
    cx: &Context<V>,
    handler: impl Fn(&mut V, T, &mut Window, &mut Context<V>) + 'static,
) -> impl Fn(T, &mut Window, &mut App) + 'static {
    let view = cx.entity().downgrade();
    move |value, window, cx| {
        view.update(cx, |view, cx| handler(view, value, window, cx))
            .ok();
    }
}

/// Runs `clear` on the view once `duration` has passed, unless the task is dropped first.
fn clear_after<V: 'static>(duration: Duration, clear: fn(&mut V), cx: &mut Context<V>) -> Task<()> {
    cx.spawn(async move |this, cx| {
        cx.background_executor().timer(duration).await;
        this.update(cx, |this, cx| {
            clear(this);
            cx.notify();
        })
        .ok();
    })
}

/// Every view's mocks.
#[cfg(feature = "mocks")]
pub fn mocks() -> Vec<mock::Mock> {
    [
        root::mocks(),
        project::mocks(),
        editor::mocks::mocks(),
        settings::mocks(),
        notices::mocks(),
        mock_browser::mocks(),
    ]
    .into_iter()
    .flatten()
    // A headless render starts without the app's keys, and labels name only bound keys.
    .map(|mock| mock.with_setup(bind_keys))
    .collect()
}

/// Every component's mocks, then every view's.
#[cfg(feature = "mocks")]
pub fn every_mock() -> Vec<mock::Mock> {
    components::mocks().into_iter().chain(mocks()).collect()
}

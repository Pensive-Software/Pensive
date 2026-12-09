//! The setting that lets a project fetch without being asked, on opening and on coming back to its
//! window.

use std::path::Path;

use gpui::{App, Entity};
use model::Projects;
use settings::{AnySetting, Control, Page, Scope, Setting, Settings};

static FETCH_IN_BACKGROUND: Setting<bool> = Setting {
    key: "fetch_in_background",
    name: "Fetch in the background",
    description: "When a project opens and when you come back to its window, at most every five \
                  minutes. Never in a repository you haven't trusted",
    default: true,
    control: Control::Toggle,
};

pub(crate) fn declare_settings(cx: &mut App) {
    let page = Page::new(&crate::GIT, "Repositories");
    Settings::declare(page, [&FETCH_IN_BACKGROUND as &dyn AnySetting], cx);
}

/// Fetches the repository with a worktree at `worktree` in the background, when the setting
/// allows.
pub(super) fn fetch(projects: &Entity<Projects>, worktree: &Path, cx: &mut App) {
    if FETCH_IN_BACKGROUND.get_in(Scope::Everywhere, cx) {
        projects.update(cx, |projects, cx| {
            projects.fetch_in_background(worktree, cx)
        });
    }
}

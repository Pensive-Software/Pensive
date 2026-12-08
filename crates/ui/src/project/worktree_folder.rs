//! Where New worktree puts each project's worktrees, picked for the project in Settings.

use std::path::PathBuf;

use gpui::{App, SharedString};
use model::ProjectId;
use settings::{AnySetting, Control, Folder, Page, Scope, Setting, Settings};

use super::base_branch::{CATEGORY, project_of};

/// Unset, it's a folder beside the project, as [`model::Repository::worktree_folder`] names it.
static WORKTREE_FOLDER: Setting<Option<Folder>> = Setting {
    key: "worktree_folder",
    name: "Worktree folder",
    description: "Where New worktree puts this project's worktrees",
    default: None,
    control: Control::Folder {
        pick: Folder::picked,
        unset: beside_the_project,
    },
};

pub(crate) fn declare_settings(cx: &mut App) {
    let page = Page::new(&CATEGORY, "Worktrees");
    Settings::declare_per_project(page, [&WORKTREE_FOLDER as &dyn AnySetting], cx);
}

/// The folder `project`'s new worktrees go in, when one is picked.
pub(crate) fn worktree_parent(project: ProjectId, cx: &App) -> Option<PathBuf> {
    let parent = WORKTREE_FOLDER.get_in(Scope::Project(project.0), cx);
    parent.map(|parent| parent.path().to_path_buf())
}

fn beside_the_project(scope: Scope, cx: &App) -> SharedString {
    match project_of(scope, cx).1 {
        Some(project) => format!("{}-worktrees beside the project", project.name).into(),
        None => "A folder beside the project".into(),
    }
}

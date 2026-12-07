//! The folder Clone and New repository put a repository in: the one the setting names, or
//! Projects in the home folder.

use std::path::PathBuf;

use gpui::{App, SharedString};
use model::Desktop;
use settings::{AnySetting, Control, Page, Scope, Setting, Settings};

/// Unset, it's [`default`].
static FOLDER: Setting<Option<PathBuf>> = Setting {
    key: "projects_folder",
    name: "Projects folder",
    description: "Where Clone and New repository put a repository",
    default: None,
    control: Control::Folder {
        pick: Some,
        unset: |cx| {
            default(cx).map_or("Not set".into(), |folder| {
                Desktop::global(cx).shown(&folder)
            })
        },
    },
};

pub(crate) fn declare_settings(cx: &mut App) {
    let page = Page::new(&crate::GIT, "Repositories");
    Settings::declare(page, [&FOLDER as &dyn AnySetting], cx);
}

/// Projects in the home folder, when the home folder is known.
fn default(cx: &App) -> Option<PathBuf> {
    Desktop::global(cx).home.map(|home| home.join("Projects"))
}

/// The folder a new repository goes in, and how to show it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ProjectsFolder {
    pub path: PathBuf,
    pub shown: SharedString,
}

impl ProjectsFolder {
    /// The setting's folder, or Projects in the home folder. `None` when the setting is unset and
    /// there's no home folder to default to.
    pub(crate) fn get(cx: &App) -> Option<Self> {
        let path = FOLDER
            .get_in(Scope::Everywhere, cx)
            .or_else(|| default(cx))?;
        let shown = Desktop::global(cx).shown(&path);
        Some(Self { path, shown })
    }
}

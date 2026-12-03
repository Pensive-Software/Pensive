//! The folder Pensive keeps what it downloads or builds in, so it can be rebuilt when lost. Each
//! cache gets a folder in it, and the backends that fill them follow the setting as it changes.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{App, Global, SharedString};
use serde::{Deserialize, Deserializer, Serialize, de::Error as _};
use settings::{AnySetting, Category, Control, Page, Scope, Setting, Settings};

static CATEGORY: Category = Category::new("Storage", "Cache");

/// Unset, it's [`default`].
static FOLDER: Setting<Option<Folder>> = Setting {
    key: "cache.folder",
    name: "Cache folder",
    description: "Where Pensive keeps what it can download again, such as language servers",
    default: None,
    control: Control::Folder {
        pick: |folder| Some(Folder(folder)),
        unset: |cx| {
            cx.try_global::<DefaultFolder>()
                .and_then(|folder| folder.0.clone())
                .unwrap_or_else(|| "Not set".into())
        },
    },
};

/// An absolute path. A relative one would depend on where Pensive was started.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(transparent)]
struct Folder(PathBuf);

impl<'de> Deserialize<'de> for Folder {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let path = PathBuf::deserialize(deserializer)?;
        if !path.is_absolute() {
            return Err(D::Error::custom("it must be an absolute path"));
        }
        Ok(Self(path))
    }
}

/// The folder used when the setting is unset, shown as its choice.
struct DefaultFolder(Option<SharedString>);

impl Global for DefaultFolder {}

/// `Pensive` in the user's cache folder, as the environment names it.
pub fn default() -> Option<PathBuf> {
    let var = std::env::var_os;
    #[cfg(windows)]
    let cache = var("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let cache = var("HOME").map(|home| PathBuf::from(home).join("Library/Caches"));
    #[cfg(not(any(windows, target_os = "macos")))]
    let cache = var("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| var("HOME").map(|home| PathBuf::from(home).join(".cache")));
    cache.map(|cache| cache.join("Pensive"))
}

/// Declares the setting, and points each cache at its folder in the one it names, from now on.
pub fn init(servers: Arc<lsp::LanguageServers>, cx: &mut App) {
    let default = default();
    cx.set_global(DefaultFolder(
        default
            .as_ref()
            .map(|folder| folder.display().to_string().into()),
    ));
    let settings: [&'static dyn AnySetting; 1] = [&FOLDER];
    Settings::declare(Page::new(&CATEGORY, "Cache"), settings, cx);
    let apply = move |cx: &mut App| {
        let folder = FOLDER
            .get_in(Scope::Everywhere, cx)
            .map(|folder| folder.0)
            .or(default.clone());
        let servers_folder = folder.as_deref().map(language_servers);
        if servers.folder() != servers_folder {
            servers.set_folder(servers_folder);
        }
    };
    apply(cx);
    cx.observe_global::<Settings>(apply).detach();
}

/// Where language servers are installed.
fn language_servers(cache: &Path) -> PathBuf {
    cache.join("language-servers")
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use settings::bad_value;

    use super::*;

    #[gpui::test]
    fn servers_install_in_the_cache_folder_and_a_relative_one_is_ignored(cx: &mut TestAppContext) {
        let servers = Arc::new(lsp::LanguageServers::default());
        let by_default = default().as_deref().map(language_servers);
        cx.update(|cx| init(servers.clone(), cx));
        assert_eq!(servers.folder(), by_default);

        let chosen = std::env::temp_dir().join("pensive-cache");
        let source = format!("[cache]\nfolder = '{}'\n", chosen.display());
        let problems = cx.update(|cx| Settings::load(&source, cx));
        assert_eq!(problems, Vec::<String>::new());
        assert_eq!(servers.folder(), Some(chosen.join("language-servers")));

        let problems = cx.update(|cx| Settings::load("cache.folder = 'pensive-cache'\n", cx));
        assert_eq!(
            problems,
            [bad_value("cache.folder", "it must be an absolute path")]
        );
        assert_eq!(servers.folder(), by_default);
    }
}

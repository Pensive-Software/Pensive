//! What Pensive knows about the computer it runs on, which the app reads once at startup.

use std::path::{Path, PathBuf};

use gpui::{App, Global, SharedString};

#[derive(Clone, Debug)]
pub struct Desktop {
    pub home: Option<PathBuf>,
    /// The name the system shows for the app that opens folders, such as Finder.
    pub file_manager: SharedString,
}

impl Default for Desktop {
    fn default() -> Self {
        Self {
            home: None,
            file_manager: "your file manager".into(),
        }
    }
}

impl Global for Desktop {}

impl Desktop {
    /// What the app set at startup, or the defaults where it hasn't.
    pub fn global(cx: &App) -> Self {
        cx.try_global::<Self>().cloned().unwrap_or_default()
    }

    /// `path` with the home folder written as `~`.
    pub fn shown(&self, path: &Path) -> SharedString {
        match self
            .home
            .as_deref()
            .and_then(|home| path.strip_prefix(home).ok())
        {
            Some(inside) => format!("~/{}", inside.display()).into(),
            None => path.display().to_string().into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_in_the_home_folder_starts_with_a_tilde() {
        let desktop = Desktop {
            home: Some("/home/you".into()),
            ..Desktop::default()
        };
        assert_eq!(
            desktop.shown(Path::new("/home/you/.config/pensive/themes/nord.toml")),
            "~/.config/pensive/themes/nord.toml"
        );
        assert_eq!(desktop.shown(Path::new("/etc/nord.toml")), "/etc/nord.toml");
    }
}

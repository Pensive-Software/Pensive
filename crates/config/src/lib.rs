//! The backends for Pensive's folders on disk: the config folder, and the list of projects
//! opened in the state folder.

mod recent;

use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use anyhow::Result;
use disk::{link_target, replace_file, toml_files};
use etcetera::BaseStrategy;
use model::{ConfigBackend, TomlFile};
use notify::{RecursiveMode, Watcher};
pub use recent::RecentFile;

/// Pensive's folder in each of the user's folders, such as `~/.config/pensive`.
const FOLDER: &str = if cfg!(windows) { "Pensive" } else { "pensive" };

#[derive(Debug)]
pub struct ConfigFolder {
    dir: PathBuf,
}

impl ConfigFolder {
    /// `~/.config/pensive` on Linux and macOS, `%APPDATA%\Pensive` on Windows. `None` when
    /// there's no home folder.
    pub fn find() -> Option<Self> {
        let base = etcetera::choose_base_strategy().ok()?;
        Some(Self::new(base.config_dir().join(FOLDER)))
    }

    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    fn settings_path(&self) -> PathBuf {
        self.dir.join("settings.toml")
    }

    fn trusted_path(&self) -> PathBuf {
        self.dir.join("trusted.toml")
    }

    fn themes_dir(&self) -> PathBuf {
        self.dir.join("themes")
    }

    fn projects_dir(&self) -> PathBuf {
        self.dir.join("projects")
    }
}

/// The text of the file at `path`, empty when there's no file.
fn read_or_empty(path: &Path) -> Result<String> {
    match fs::read_to_string(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        result => Ok(result?),
    }
}

impl ConfigBackend for ConfigFolder {
    fn read_settings(&self) -> Result<String> {
        read_or_empty(&self.settings_path())
    }

    fn write_settings(&self, text: &str) -> Result<()> {
        replace_file(&self.settings_path(), text)
    }

    /// A symlinked `settings.toml` stays the path opened, and a dangling one gets its target.
    fn settings_file(&self) -> Result<Option<PathBuf>> {
        let file = self.settings_path();
        let target = link_target(&file);
        if let Some(folder) = target.parent() {
            fs::create_dir_all(folder)?;
        }
        let created = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target);
        match created {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            created => drop(created?),
        }
        Ok(Some(file))
    }

    fn read_trusted(&self) -> Result<String> {
        read_or_empty(&self.trusted_path())
    }

    fn write_trusted(&self, text: &str) -> Result<()> {
        replace_file(&self.trusted_path(), text)
    }

    fn read_themes(&self) -> Result<Vec<TomlFile>> {
        toml_files(&self.themes_dir())
    }

    fn read_projects(&self) -> Result<Vec<TomlFile>> {
        toml_files(&self.projects_dir())
    }

    fn write_project(&self, name: &str, text: &str) -> Result<()> {
        replace_file(&self.projects_dir().join(format!("{name}.toml")), text)
    }

    fn themes_folder(&self) -> Option<PathBuf> {
        Some(self.themes_dir())
    }

    /// Creates the file only if it doesn't exist, so nothing is ever replaced.
    fn write_theme(&self, name: &str, text: &str) -> Result<()> {
        let folder = self.themes_dir();
        fs::create_dir_all(&folder)?;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(folder.join(format!("{name}.toml")))?;
        file.write_all(text.as_bytes())?;
        Ok(())
    }

    /// Watches the folder, the themes in it, and the real folder of a symlinked `settings.toml`.
    /// Editors often save by replacing the file, so this watches folders rather than files. A
    /// folder that doesn't exist yet isn't watched until the next launch.
    fn watch(&self, changed: Box<dyn Fn() + Send + Sync>) -> Result<Box<dyn Send>> {
        let mut watcher =
            notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                if event.is_ok_and(|event| !event.kind.is_access()) {
                    changed();
                }
            })?;
        let linked = link_target(&self.settings_path())
            .parent()
            .map(Path::to_path_buf)
            .filter(|linked| *linked != self.dir);
        let folders = [self.dir.clone(), self.themes_dir(), self.projects_dir()];
        for folder in folders
            .into_iter()
            .chain(linked)
            .filter(|folder| folder.is_dir())
        {
            watcher.watch(&folder, RecursiveMode::NonRecursive)?;
        }
        Ok(Box::new(watcher))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_config_contract() {
        let dir = tempfile::tempdir().unwrap();
        let not_created_yet = dir.path().join("pensive");
        model::fixtures::contract::config(&ConfigFolder::new(not_created_yet));
    }

    #[test]
    fn opening_settings_creates_the_file_and_its_folder() {
        let dir = tempfile::tempdir().unwrap();
        let folder = ConfigFolder::new(dir.path().join("pensive"));

        let file = folder.settings_file().unwrap();

        let file = file.unwrap();
        assert_eq!(file, dir.path().join("pensive").join("settings.toml"));
        assert_eq!(fs::read_to_string(&file).unwrap(), "");
    }

    #[cfg(unix)]
    #[test]
    fn opening_settings_through_a_dangling_symlink_creates_its_target() {
        let dir = tempfile::tempdir().unwrap();
        let dotfiles = dir.path().join("dotfiles").join("pensive.toml");
        let link = dir.path().join("settings.toml");
        std::os::unix::fs::symlink(&dotfiles, &link).unwrap();

        let file = ConfigFolder::new(dir.path().into())
            .settings_file()
            .unwrap();

        assert_eq!(file, Some(link.clone()));
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(fs::read_to_string(&dotfiles).unwrap(), "");
    }
}

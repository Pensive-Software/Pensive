//! The backends for Pensive's folders on disk: the config folder, and the list of projects
//! opened in the state folder.

mod recent;

use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use anyhow::Result;
use etcetera::BaseStrategy;
use model::ConfigBackend;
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

/// Each `.toml` file in `folder`, as its name without `.toml` and its text, sorted by name.
/// Unreadable files are left out, and a folder that doesn't exist has none.
fn toml_files(folder: &Path) -> Result<Vec<(String, String)>> {
    let entries = match fs::read_dir(folder) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    let mut files: Vec<_> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "toml")
        })
        .filter_map(|path| {
            let name = path.file_stem()?.to_string_lossy().into_owned();
            Some((name, fs::read_to_string(&path).ok()?))
        })
        .collect();
    files.sort();
    Ok(files)
}

/// Replaces the file at `path` in one step, so a crash never leaves half a file. When it's a
/// symlink, even one whose target doesn't exist yet, this replaces the target, so the link
/// survives.
fn replace_file(path: &Path, text: &str) -> Result<()> {
    let target = link_target(path);
    if let Some(folder) = target.parent() {
        fs::create_dir_all(folder)?;
    }
    let temporary = target.with_extension("toml.saving");
    fs::write(&temporary, text)?;
    fs::rename(&temporary, &target)?;
    Ok(())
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

    fn read_themes(&self) -> Result<Vec<(String, String)>> {
        toml_files(&self.themes_dir())
    }

    fn read_projects(&self) -> Result<Vec<(String, String)>> {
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

/// Where `path` ends up after following its symlinks. Unlike `fs::canonicalize`, the end doesn't
/// have to exist.
fn link_target(path: &Path) -> PathBuf {
    let mut path = path.to_path_buf();
    // A loop of links stops here and fails when it's written.
    for _ in 0..32 {
        let Ok(target) = fs::read_link(&path) else {
            break;
        };
        path = match path.parent() {
            Some(folder) => folder.join(target),
            None => target,
        };
    }
    path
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

    #[cfg(unix)]
    #[test]
    fn saving_through_a_symlink_keeps_the_link() {
        let dir = tempfile::tempdir().unwrap();
        let dotfiles = dir.path().join("dotfiles.toml");
        let link = dir.path().join("settings.toml");
        fs::write(&dotfiles, "density = \"calm\"\n").unwrap();
        std::os::unix::fs::symlink(&dotfiles, &link).unwrap();

        ConfigFolder::new(dir.path().into())
            .write_settings("density = \"dense\"\n")
            .unwrap();

        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(
            fs::read_to_string(&dotfiles).unwrap(),
            "density = \"dense\"\n"
        );
    }

    #[cfg(unix)]
    #[test]
    fn saving_through_a_dangling_symlink_creates_its_target() {
        let dir = tempfile::tempdir().unwrap();
        let dotfiles = dir.path().join("dotfiles").join("pensive.toml");
        let link = dir.path().join("settings.toml");
        std::os::unix::fs::symlink(&dotfiles, &link).unwrap();

        ConfigFolder::new(dir.path().into())
            .write_settings("density = \"dense\"\n")
            .unwrap();

        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(
            fs::read_to_string(&dotfiles).unwrap(),
            "density = \"dense\"\n"
        );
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

    #[test]
    fn themes_are_the_toml_files_by_name() {
        let dir = tempfile::tempdir().unwrap();
        let themes = dir.path().join("themes");
        fs::create_dir(&themes).unwrap();
        fs::write(themes.join("nord.toml"), "[colors]").unwrap();
        fs::write(themes.join("notes.md"), "").unwrap();

        assert_eq!(
            ConfigFolder::new(dir.path().into()).read_themes().unwrap(),
            [("nord".to_string(), "[colors]".to_string())]
        );
    }
}

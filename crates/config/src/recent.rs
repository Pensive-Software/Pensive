//! A `RecentBackend` for `recent.toml`, which lists the projects opened, in the state folder.

use std::{
    fs, io,
    path::PathBuf,
    time::{Duration, SystemTime},
};

use anyhow::Result;
use disk::replace_file;
use etcetera::BaseStrategy;
use model::{RecentBackend, RecentProject};
use serde::{Deserialize, Serialize};

use crate::FOLDER;

#[derive(Debug)]
pub struct RecentFile {
    path: PathBuf,
}

impl RecentFile {
    /// In `~/.local/state/pensive` on Linux and macOS, and `%APPDATA%\Pensive` on Windows, which
    /// has no state folder. `None` when there's no home folder.
    pub fn find() -> Option<Self> {
        let base = etcetera::choose_base_strategy().ok()?;
        let folder = base.state_dir().unwrap_or_else(|| base.data_dir());
        Some(Self::new(folder.join(FOLDER).join("recent.toml")))
    }

    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }
}

#[derive(Default, Serialize, Deserialize)]
struct File {
    #[serde(default, rename = "project")]
    projects: Vec<Entry>,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    root: PathBuf,
    worktree: PathBuf,
    /// Seconds since 1970.
    opened: u64,
}

impl RecentBackend for RecentFile {
    fn read(&self) -> Result<Vec<RecentProject>> {
        let text = match fs::read_to_string(&self.path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            text => text?,
        };
        let file: File = toml::from_str(&text)?;
        let mut projects: Vec<_> = file
            .projects
            .into_iter()
            .filter(|entry| entry.root.is_dir())
            .map(|entry| RecentProject {
                root: entry.root,
                worktree: entry.worktree,
                opened: SystemTime::UNIX_EPOCH + Duration::from_secs(entry.opened),
            })
            .collect();
        projects.sort_by_key(|project| std::cmp::Reverse(project.opened));
        Ok(projects)
    }

    fn write(&self, projects: &[RecentProject]) -> Result<()> {
        let projects = projects
            .iter()
            .map(|project| Entry {
                root: project.root.clone(),
                worktree: project.worktree.clone(),
                opened: project
                    .opened
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs(),
            })
            .collect();
        replace_file(&self.path, &toml::to_string(&File { projects })?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_recent_contract() {
        let dir = tempfile::tempdir().unwrap();
        let roots = [dir.path().join("harbor"), dir.path().join("lantern")];
        for root in &roots {
            fs::create_dir(root).unwrap();
        }
        let not_created_yet = dir.path().join("state/pensive/recent.toml");
        model::fixtures::contract::recent(
            &RecentFile::new(not_created_yet),
            [&roots[0], &roots[1]],
        );
    }

    #[test]
    fn a_project_whose_root_is_gone_is_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let file = RecentFile::new(dir.path().join("recent.toml"));
        let gone = RecentProject {
            root: dir.path().join("gone"),
            worktree: dir.path().join("gone"),
            opened: SystemTime::UNIX_EPOCH,
        };
        file.write(&[gone]).unwrap();
        assert_eq!(file.read().unwrap(), []);
    }
}

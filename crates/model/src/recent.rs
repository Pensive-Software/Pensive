//! The projects Pensive remembers between launches, and the backend that keeps them.

use std::{fmt::Debug, path::PathBuf, time::SystemTime};

use anyhow::Result;

/// A project as remembered: its repository, the worktree last shown, and when.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecentProject {
    /// The repository's main worktree.
    pub root: PathBuf,
    pub worktree: PathBuf,
    pub opened: SystemTime,
}

pub trait RecentBackend: Send + Sync + Debug {
    /// The projects last written, most recent first. Leaves out each one whose root is gone, and
    /// reads as empty before anything is written.
    fn read(&self) -> Result<Vec<RecentProject>>;
    /// Replaces the projects remembered with `projects`, each one's time kept to the second.
    fn write(&self, projects: &[RecentProject]) -> Result<()>;
}

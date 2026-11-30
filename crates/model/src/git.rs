//! The trait that Git backends implement, and the repository it reads.

use std::{
    fmt::Debug,
    path::{Path, PathBuf},
};

use anyhow::Result;
use gpui::SharedString;

use crate::{Branch, Changes, FileKey, FileVersions, Version, Worktree, WorktreeFiles};

/// Calls block, so models run them off the UI thread.
pub trait GitBackend: Send + Sync + Debug {
    /// Reads the repository that contains `path`.
    fn repository(&self, path: &Path) -> Result<Repository>;

    /// Reads the uncommitted changes and the branch's commits in the worktree at `worktree`, with
    /// each file's line counts but not its lines, then up to `earlier` of the base's commits from
    /// where the branch started.
    fn changes(&self, worktree: &Path, earlier: usize) -> Result<Changes>;

    /// Reads both versions of the file `key` names. The old version is read at `renamed_from`
    /// when that's given, and at `key.path` otherwise, where a renamed file has none.
    /// Retains each original path and resolves committed origins once, before reading
    /// their bytes, so moving HEAD cannot relabel a snapshot from another revision.
    fn versions(
        &self,
        worktree: &Path,
        key: &FileKey,
        renamed_from: Option<&Path>,
    ) -> Result<FileVersions>;

    /// Lists every file in the worktree at `worktree`, and what `.gitignore` leaves out.
    fn files(&self, worktree: &Path) -> Result<WorktreeFiles>;

    /// Reads the file at `path` in the worktree as it is on disk.
    fn read_file(&self, worktree: &Path, path: &Path) -> Result<Version>;

    /// Replaces the file at `path` in the worktree with `text`.
    fn write_file(&self, worktree: &Path, path: &Path, text: &str) -> Result<()>;

    /// Stages all of each file at `paths`, relative to the worktree's root, or unstages it back
    /// to its committed state. A path can be a deleted file. Unstaging a rename takes the path it
    /// came from too, but staging one doesn't: the index no longer has that path, so Git refuses
    /// it.
    fn set_staged(&self, worktree: &Path, paths: &[PathBuf], staged: bool) -> Result<()>;

    /// Commits what's staged in the worktree, with `message`'s first line as the title and the
    /// rest as the description. Fails with nothing staged, an empty message, or a conflict left
    /// to resolve.
    fn commit(&self, worktree: &Path, message: &str) -> Result<()>;

    /// Downloads what the remotes have, so the changes can say how far behind the upstream is.
    fn fetch(&self, worktree: &Path) -> Result<()>;

    /// Moves the branch up to its upstream. Fails rather than merge or rebase when both have
    /// commits the other doesn't, and while a merge is left to finish.
    fn pull(&self, worktree: &Path) -> Result<()>;

    /// Sends the branch's commits to its upstream, setting one up on the repository's remote when
    /// the branch has none.
    fn push(&self, worktree: &Path) -> Result<()>;

    /// Checks out a branch in the worktree. Uncommitted changes come along, and Git refuses when
    /// they'd be overwritten, when the branch is checked out in another worktree, or while a merge
    /// is left to finish. A new branch fails when its name is taken or isn't one Git allows.
    fn check_out(&self, worktree: &Path, checkout: &Checkout) -> Result<()>;
}

/// The branch to check out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Checkout {
    Existing(SharedString),
    /// Starts where the worktree is.
    New(SharedString),
}

/// A repository as Git reports it.
#[derive(Clone, Debug)]
pub struct Repository {
    /// The first folder `git worktree list` gives: the main worktree, or the repository itself
    /// when it's bare.
    pub root: PathBuf,
    /// The worktrees that are checked out, the main one first.
    pub worktrees: Vec<Worktree>,
    pub branches: Vec<Branch>,
}

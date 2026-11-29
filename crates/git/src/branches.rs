//! Checks out a branch, or starts a new one.

use std::path::Path;

use anyhow::Result;

use crate::GitCli;

/// Checks out `branch` in `worktree`. Git refuses rather than overwrite uncommitted changes.
pub(crate) fn switch_branch(cli: &GitCli, worktree: &Path, branch: &str) -> Result<()> {
    cli.git(worktree, &["switch", "--quiet", "--no-guess", branch, "--"])
        .map(drop)
}

/// Starts `name` at the worktree's commit and checks it out. Git checks the name.
pub(crate) fn create_branch(cli: &GitCli, worktree: &Path, name: &str) -> Result<()> {
    cli.git(worktree, &["switch", "--quiet", "--create", name, "--"])
        .map(drop)
}

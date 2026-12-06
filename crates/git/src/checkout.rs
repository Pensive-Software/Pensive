//! Checks out a branch, or starts a new one.

use std::path::Path;

use anyhow::Result;
use model::Checkout;

use crate::command::Runner;

/// Switches `worktree` to the branch. Git checks a new branch's name, and refuses rather than
/// overwrite uncommitted changes.
pub(crate) fn check_out(cli: Runner<'_>, worktree: &Path, checkout: &Checkout) -> Result<()> {
    let (flag, branch) = match checkout {
        Checkout::Existing(branch) => ("--no-guess", branch),
        Checkout::New(branch) => ("--create", branch),
    };
    cli.git(worktree, &["switch", "--quiet", flag, branch, "--"])
        .map(drop)
}

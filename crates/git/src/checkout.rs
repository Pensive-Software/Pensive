//! Checks out a branch, or starts a new one.

use anyhow::Result;
use model::Checkout;

use crate::command::Runner;

/// Switches the worktree to the branch. Git checks a new branch's name, and refuses rather than
/// overwrite uncommitted changes.
pub(crate) fn check_out(cli: &Runner<'_>, checkout: &Checkout) -> Result<()> {
    let (flag, branch) = match checkout {
        Checkout::Existing(branch) => ("--no-guess", branch),
        Checkout::New(branch) => ("--create", branch),
    };
    cli.git(&["switch", "--quiet", flag, branch, "--"])
        .map(drop)
}

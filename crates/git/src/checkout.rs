//! Checks out a branch, or starts a new one, in a worktree or in a new worktree.

use std::{ffi::OsStr, path::Path};

use anyhow::Result;
use model::Checkout;

use crate::command::Runner;

/// Switches the worktree to the branch. Git checks a new branch's name, and refuses rather than
/// overwrite uncommitted changes.
pub(crate) fn check_out(cli: &Runner<'_>, checkout: &Checkout) -> Result<()> {
    let args: &[&str] = match checkout {
        Checkout::Existing(branch) => &["--no-guess", branch],
        Checkout::New(branch) => &["--create", branch],
        Checkout::NewFrom { branch, start } => &["--no-track", "--create", branch, start],
    };
    cli.git(&[&["switch", "--quiet"], args, &["--"]].concat())
        .map(drop)
}

/// Adds a worktree at `folder` with the branch checked out. A new branch starts where the
/// worktree `cli` runs in is.
pub(crate) fn add_worktree(cli: &Runner<'_>, folder: &Path, checkout: &Checkout) -> Result<()> {
    let (flags, start): (&[&str], &str) = match checkout {
        Checkout::Existing(branch) => (&["--no-guess-remote"], branch),
        Checkout::New(branch) => (&["-b", branch], "HEAD"),
        Checkout::NewFrom { branch, start } => (&["--no-track", "-b", branch], start),
    };
    let mut args: Vec<&OsStr> = ["worktree", "add", "--quiet"].map(OsStr::new).into();
    args.extend(flags.iter().map(OsStr::new));
    args.extend([folder.as_os_str(), OsStr::new(start)]);
    cli.git(&args).map(drop)
}

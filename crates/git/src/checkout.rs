//! Checks out a branch, or starts a new one, in a worktree or in a new worktree.

use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context as _, Result, bail};
use model::Checkout;

use crate::{command::Runner, parse};

/// Switches the worktree to the branch. Git checks a new branch's name, and refuses rather than
/// overwrite uncommitted changes.
pub(crate) fn check_out(cli: &Runner<'_>, checkout: &Checkout) -> Result<()> {
    let args: &[&str] = match checkout {
        Checkout::Existing(branch) => &["--no-guess", branch],
        Checkout::New(branch) => &["--create", branch],
        Checkout::NewFrom { branch, start } => &["--no-track", "--create", branch, start],
        Checkout::Track { branch, upstream } => &["--track", "--create", branch, upstream],
    };
    cli.git(&[&["switch", "--quiet"], args, &["--"]].concat())
        .map(drop)
}

/// Adds a worktree at `folder` with the branch checked out, and returns its path as Git lists it.
/// A new branch starts where the worktree `cli` runs in is. Git creates a new branch before it
/// finds `folder` taken, so a folder with files in it is refused first.
pub(crate) fn add_worktree(
    cli: &Runner<'_>,
    folder: &Path,
    checkout: &Checkout,
) -> Result<PathBuf> {
    if fs::read_dir(folder).is_ok_and(|mut entries| entries.next().is_some()) {
        bail!("{} already exists and has files in it", folder.display());
    }
    let (flags, start): (&[&str], &str) = match checkout {
        Checkout::Existing(branch) => (&["--no-guess-remote"], branch),
        Checkout::New(branch) => (&["-b", branch], "HEAD"),
        Checkout::NewFrom { branch, start } => (&["--no-track", "-b", branch], start),
        Checkout::Track { branch, upstream } => (&["--track", "-b", branch], upstream),
    };
    let mut args: Vec<&OsStr> = ["worktree", "add", "--quiet"].map(OsStr::new).into();
    args.extend(flags.iter().map(OsStr::new));
    args.extend([folder.as_os_str(), OsStr::new(start)]);
    cli.git(&args)?;
    let branch = checkout.branch().as_ref();
    let listed = parse::worktrees(&cli.git(parse::WORKTREES)?);
    let mut listed = listed.into_iter();
    let added = listed.find(|worktree| worktree.branch.as_deref() == Some(branch));
    added
        .map(|worktree| worktree.path)
        .with_context(|| format!("Git doesn't list a worktree on {branch}"))
}

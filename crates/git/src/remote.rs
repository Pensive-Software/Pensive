//! Brings in the upstream's new commits and sends it the branch's own.

use std::path::Path;

use anyhow::{Result, bail};

use crate::command::Runner;

/// Downloads what the remotes have that this repository doesn't, without changing any branch.
pub(crate) fn fetch(cli: Runner<'_>, worktree: &Path) -> Result<()> {
    cli.git(worktree, &["fetch", "--quiet"]).map(drop)
}

/// Moves the branch up to its upstream. A branch that has diverged is refused rather than merged
/// or rebased, whatever `pull.rebase` says, so nothing changes that the user didn't ask for.
pub(crate) fn pull(cli: Runner<'_>, worktree: &Path) -> Result<()> {
    cli.git(worktree, &["pull", "--quiet", "--ff-only", "--no-rebase"])
        .map(drop)
}

/// Sends the branch's commits to its upstream. A branch with none yet gets one of the same name
/// on `origin`, or on the only remote when there's no `origin`.
pub(crate) fn push(cli: Runner<'_>, worktree: &Path) -> Result<()> {
    let upstream = [
        "rev-parse",
        "--abbrev-ref",
        "--symbolic-full-name",
        "@{upstream}",
    ];
    if cli.git(worktree, &upstream).is_ok() {
        return cli.git(worktree, &["push", "--quiet"]).map(drop);
    }
    let listed = cli.git(worktree, &["remote"])?;
    let listed = String::from_utf8_lossy(&listed);
    let remotes: Vec<&str> = listed.lines().collect();
    let remote = match remotes.as_slice() {
        [] => bail!("the repository has no remote to push to"),
        [only] => *only,
        _ if remotes.contains(&"origin") => "origin",
        _ => bail!(
            "the branch has no upstream, and there's no `origin` among {}",
            remotes.join(", ")
        ),
    };
    cli.git(
        worktree,
        &["push", "--quiet", "--set-upstream", remote, "HEAD"],
    )
    .map(drop)
}

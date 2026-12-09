//! Brings in the upstream's new commits and sends it the branch's own.

use anyhow::{Result, bail};

use crate::command::Runner;

/// Downloads what the remotes have that this repository doesn't, without changing any branch,
/// and returns whether a remote branch moved.
pub(crate) fn fetch(cli: &Runner<'_>) -> Result<bool> {
    let remote_branches = || {
        let format = "--format=%(objectname) %(refname)";
        cli.git(&["for-each-ref", format, "refs/remotes"])
    };
    let before = remote_branches()?;
    cli.git(&["fetch", "--quiet"])?;
    Ok(remote_branches()? != before)
}

/// Moves the branch up to its upstream. A branch that has diverged is refused rather than merged
/// or rebased, whatever `pull.rebase` says, so nothing changes that the user didn't ask for.
pub(crate) fn pull(cli: &Runner<'_>) -> Result<()> {
    cli.git(&["pull", "--quiet", "--ff-only", "--no-rebase"])
        .map(drop)
}

/// Sends the branch's commits to its upstream. A branch with none yet gets one of the same name
/// on `origin`, or on the only remote when there's no `origin`.
pub(crate) fn push(cli: &Runner<'_>) -> Result<()> {
    let upstream = [
        "rev-parse",
        "--abbrev-ref",
        "--symbolic-full-name",
        "@{upstream}",
    ];
    if cli.git(&upstream).is_ok() {
        return cli.git(&["push", "--quiet"]).map(drop);
    }
    let listed = cli.git(&["remote"])?;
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
    cli.git(&["push", "--quiet", "--set-upstream", remote, "HEAD"])
        .map(drop)
}

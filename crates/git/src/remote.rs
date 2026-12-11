//! Brings in the upstream's new commits and sends it the branch's own.

use anyhow::{Result, bail};
use model::{Merged, Reconcile};

use crate::{command::Runner, conflicts, merge};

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

/// Brings in an upstream the branch has diverged from, as `how` says and whatever `pull.rebase`
/// says. Stopping on conflicts leaves the merge or the rebase to finish. Any other failure is
/// Git's error.
pub(crate) fn pull_with(cli: &Runner<'_>, how: Reconcile) -> Result<Merged> {
    let how = match how {
        Reconcile::Merge => &["--no-rebase", "--no-edit"][..],
        Reconcile::Rebase => &["--rebase"],
    };
    let conflicted = conflicts::any(cli)?;
    // The apply backend keeps a stopped rebase where `rebase::rebasing` doesn't look.
    let pull = ["-c", "rebase.backend=merge", "pull", "--quiet"];
    match cli.git(&[&pull[..], how].concat()) {
        Ok(_) => Ok(Merged::Done),
        Err(_) if merge::in_progress(cli).is_some() && conflicts::stopped_on(cli, conflicted)? => {
            Ok(Merged::Conflicted)
        }
        Err(error) => Err(error),
    }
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

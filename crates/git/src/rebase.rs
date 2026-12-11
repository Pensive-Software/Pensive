//! Goes on with or aborts a rebase left to finish, and reads how far one got.

use std::fs;

use anyhow::Result;
use model::{Merged, Rebasing, short_sha};

use crate::{command::Runner, conflicts, merge::message};

/// Commits the commit that stopped as it's now resolved, with its own message, and goes on.
/// Stopping again, on the next commit that conflicts, isn't a failure. Git refuses while the
/// commit that stopped still has a conflict.
pub(crate) fn go_on(cli: &Runner<'_>) -> Result<Merged> {
    let conflicted = conflicts::any(cli)?;
    // Git would open an editor on the message, which stays as the commit had it.
    match cli.git(&["-c", "core.editor=true", "rebase", "--continue"]) {
        Ok(_) => Ok(Merged::Done),
        Err(_) if rebasing(cli).is_some() && conflicts::stopped_on(cli, conflicted)? => {
            Ok(Merged::Conflicted)
        }
        Err(error) => Err(error),
    }
}

pub(crate) fn abort(cli: &Runner<'_>) -> Result<()> {
    cli.git(&["rebase", "--abort"]).map(drop)
}

/// The rebase left to finish in the worktree, if any, from the folder Git keeps its state in.
pub(crate) fn rebasing(cli: &Runner<'_>) -> Option<Rebasing> {
    let folder = text(&cli.git(&["rev-parse", "--git-path", "rebase-merge"]).ok()?);
    let folder = cli.dir().join(folder);
    let read = |name: &str| {
        Some(
            fs::read_to_string(folder.join(name))
                .ok()?
                .trim()
                .to_owned(),
        )
    };
    let step = read("msgnum")?.parse().ok()?;
    let total = read("end")?.parse().ok()?;
    let onto = read("onto")?;
    Some(Rebasing {
        onto: named(cli, &onto).into(),
        step,
        total,
        message: message(&read("message").unwrap_or_default()).into(),
    })
}

/// What the commit `sha` goes by: a remote branch there, or else a local one, or else its short
/// SHA.
fn named(cli: &Runner<'_>, sha: &str) -> String {
    let at = |refs: &str| {
        // A remote's HEAD points at one of its branches, which is the name to show.
        let format = "--format=%(symref)\t%(refname:short)";
        let listed = cli.git(&["for-each-ref", "--points-at", sha, format, refs]);
        let listed = text(&listed.ok()?);
        let mut branches = listed.lines().filter_map(|line| line.strip_prefix('\t'));
        branches.next().map(str::to_owned)
    };
    at("refs/remotes")
        .or_else(|| at("refs/heads"))
        .unwrap_or_else(|| short_sha(sha).to_owned())
}

fn text(output: &[u8]) -> String {
    String::from_utf8_lossy(output).trim().to_owned()
}

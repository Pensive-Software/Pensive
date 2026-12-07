//! Sets uncommitted work aside with `git stash`, lists what's set aside, and brings it back.

use std::time::{Duration, SystemTime};

use anyhow::{Result, bail};
use model::{Restore, Restored, Stash};

use crate::command::Runner;

/// Every stash in the repository, newest first.
pub(crate) fn list(cli: &Runner<'_>) -> Result<Vec<Stash>> {
    let listed = cli.git(&["stash", "list", "--format=%H%x09%ct%x09%gs"])?;
    Ok(String::from_utf8_lossy(&listed)
        .lines()
        .filter_map(parse)
        .collect())
}

/// A line of [`list`]: the stash's commit, when it was made, and the subject Git gave it, which
/// is `On <branch>: <message>`, or `WIP on <branch>: <sha> <title>` without a message.
fn parse(line: &str) -> Option<Stash> {
    let mut fields = line.splitn(3, '\t');
    let (sha, made, subject) = (fields.next()?, fields.next()?, fields.next()?);
    let subject = subject
        .strip_prefix("WIP on ")
        .or_else(|| subject.strip_prefix("On "))?;
    // Git allows no `:` in a branch name.
    let (branch, message) = subject.split_once(": ")?;
    Some(Stash {
        sha: sha.to_string().into(),
        branch: (branch != "(no branch)").then(|| branch.to_string().into()),
        message: message.to_string().into(),
        made: SystemTime::UNIX_EPOCH + Duration::from_secs(made.parse().ok()?),
    })
}

/// Stashes every uncommitted change, untracked files too. Git says nothing and stashes nothing
/// when there's nothing to stash, so this checks that a stash was made.
pub(crate) fn stash(cli: &Runner<'_>, message: &str) -> Result<()> {
    let newest = || cli.git(&["rev-parse", "-q", "--verify", "refs/stash"]).ok();
    let before = newest();
    cli.git(&[
        "stash",
        "push",
        "--quiet",
        "--include-untracked",
        "--message",
        message,
    ])?;
    if newest() == before {
        bail!("there are no changes to stash");
    }
    Ok(())
}

/// Applies the stash at `sha`, with what was staged staged again when Git can do that. Popping
/// drops it after, unless it conflicts, when Git leaves the conflicted files to resolve and the
/// stash is kept.
pub(crate) fn restore(cli: &Runner<'_>, sha: &str, restore: Restore) -> Result<Restored> {
    let unmerged = || {
        cli.git(&["ls-files", "--unmerged"])
            .map(|out| !out.is_empty())
    };
    let already_unmerged = unmerged()?;
    let mut applied = cli.git(&["stash", "apply", "--quiet", "--index", sha]);
    // Git refuses `--index` when the staged changes don't apply, without touching anything.
    if applied.is_err() && !unmerged()? {
        applied = cli.git(&["stash", "apply", "--quiet", sha]);
    }
    match applied {
        Ok(_) => {
            if restore == Restore::Pop {
                drop_stash(cli, sha)?;
            }
            Ok(Restored::Clean)
        }
        Err(_) if !already_unmerged && unmerged()? => Ok(Restored::Conflicted),
        Err(error) => Err(error),
    }
}

/// Drops the stash at `sha`. Git drops by position, which another stash made since moves, so the
/// position is found first.
pub(crate) fn drop_stash(cli: &Runner<'_>, sha: &str) -> Result<()> {
    let listed = cli.git(&["stash", "list", "--format=%H %gd"])?;
    let listed = String::from_utf8_lossy(&listed);
    let Some(position) = listed
        .lines()
        .find_map(|line| line.strip_prefix(sha)?.strip_prefix(' '))
    else {
        bail!("there's no stash {}", model::short_sha(sha));
    };
    cli.git(&["stash", "drop", "--quiet", position]).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_subject_gives_the_branch_and_message() {
        let stash = |subject: &str| parse(&format!("5e35ea9\t1800000000\t{subject}")).unwrap();
        let on = stash("On feat/palette: palette.rs: a: b");
        assert_eq!(on.branch.as_deref(), Some("feat/palette"));
        assert_eq!(on.message, "palette.rs: a: b");
        let wip = stash("WIP on main: 7d57b11 init");
        assert_eq!(wip.branch.as_deref(), Some("main"));
        assert_eq!(wip.message, "7d57b11 init");
        assert_eq!(stash("On (no branch): detached").branch, None);
    }
}

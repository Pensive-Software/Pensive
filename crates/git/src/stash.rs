//! Sets uncommitted work aside with `git stash`, lists what's set aside, and brings it back.

use std::{
    path::PathBuf,
    time::{Duration, SystemTime},
};

use anyhow::{Result, bail};
use model::{Restore, Restored, Stash};

use crate::{
    command::Runner,
    conflicts,
    staging::{PATHS_FROM_STDIN, nul_separated},
};

/// Every stash in the repository, newest first.
pub(crate) fn list(cli: &Runner<'_>) -> Result<Vec<Stash>> {
    let listed = cli.git(&["stash", "list", "--format=%H%x09%ct%x09%gs"])?;
    Ok(String::from_utf8_lossy(&listed)
        .lines()
        .filter_map(parse)
        .collect())
}

/// A line of [`list`]: the stash's commit, when it was made, and the subject Git gave it, which
/// is `On <branch>: <message>`, or `WIP on <branch>: <sha> <title>` without a message. Any other
/// subject, such as an autostash's, is the whole message.
fn parse(line: &str) -> Option<Stash> {
    let mut fields = line.splitn(3, '\t');
    let (sha, made, subject) = (fields.next()?, fields.next()?, fields.next()?);
    let (branch, message) = subject
        .strip_prefix("WIP on ")
        .or_else(|| subject.strip_prefix("On "))
        // Git allows no `:` in a branch name.
        .and_then(|on| on.split_once(": "))
        .map_or((None, subject), |(branch, message)| {
            ((branch != "(no branch)").then_some(branch), message)
        });
    Some(Stash {
        sha: sha.to_string().into(),
        branch: branch.map(|branch| branch.to_string().into()),
        message: message.to_string().into(),
        made: SystemTime::UNIX_EPOCH + Duration::from_secs(made.parse().ok()?),
    })
}

/// Stashes every uncommitted change, untracked files too.
pub(crate) fn stash(cli: &Runner<'_>, message: &str) -> Result<()> {
    push(cli, &[], message).map(drop)
}

/// Stashes the changes to the files at `paths` and no others, untracked ones too, and returns
/// the stash's sha. The paths are taken literally, as staging takes them.
pub(crate) fn stash_paths(cli: &Runner<'_>, paths: &[PathBuf], message: &str) -> Result<String> {
    if paths.is_empty() {
        bail!("there are no changes to stash");
    }
    push(cli, paths, message)
}

/// Stashes the changes at `paths`, or every change when there are none. Git says nothing and
/// stashes nothing when there's nothing to stash, so this checks that a stash was made. Git
/// makes the stash before it leaves the files as committed, and fails there on a path whose
/// deletion is staged, so a stash made by a push that failed is dropped again.
fn push(cli: &Runner<'_>, paths: &[PathBuf], message: &str) -> Result<String> {
    let newest = || cli.git(&["rev-parse", "-q", "--verify", "refs/stash"]).ok();
    let before = newest();
    let push: &[&str] = &[
        "stash",
        "push",
        "--quiet",
        "--include-untracked",
        "--message",
        message,
    ];
    let pushed = if paths.is_empty() {
        cli.git(push)
    } else {
        // Without pathspecs, the flag makes Git leave the untracked files behind.
        let args = [&["--literal-pathspecs"], push, PATHS_FROM_STDIN].concat();
        cli.git_with_input(&args, Some(&nul_separated(paths)))
    };
    let made = newest().filter(|made| Some(made) != before.as_ref());
    match (pushed, made) {
        (Ok(_), Some(made)) => Ok(String::from_utf8_lossy(&made).trim().to_owned()),
        (Ok(_), None) => bail!("there are no changes to stash"),
        (Err(error), made) => {
            if made.is_some() {
                cli.git(&["stash", "drop", "--quiet"])?;
            }
            Err(error)
        }
    }
}

/// Applies the stash at `sha`, with what was staged staged again when nothing is staged now
/// and Git can do that. Popping drops it after, unless it conflicts, when Git leaves the
/// conflicted files to resolve and the stash is kept.
pub(crate) fn restore(cli: &Runner<'_>, sha: &str, restore: Restore) -> Result<Restored> {
    // Git applies a stash that was dropped, as long as its commit is still around.
    position(cli, sha)?;
    let conflicted = conflicts::any(cli)?;
    let status = || cli.git(&["status", "--porcelain=v2", "-z"]);
    let before = status()?;
    // `--index` unstages what's staged on its way to refusing.
    let staged = !cli
        .git(&["diff", "--cached", "--name-only", "-z"])?
        .is_empty();
    let mut applied = if staged {
        cli.git(&["stash", "apply", "--quiet", sha])
    } else {
        cli.git(&["stash", "apply", "--quiet", "--index", sha])
    };
    // `--index` fails when the staged changes don't apply, and then Git may have changed nothing.
    if applied.is_err() && !staged && status()? == before {
        applied = cli.git(&["stash", "apply", "--quiet", sha]);
    }
    match applied {
        Ok(_) => {
            if restore == Restore::Pop {
                drop_stash(cli, sha)?;
            }
            Ok(Restored::Clean)
        }
        Err(_) if conflicts::stopped_on(cli, conflicted)? => Ok(Restored::Conflicted),
        Err(error) => Err(error),
    }
}

/// Drops the stash at `sha`.
pub(crate) fn drop_stash(cli: &Runner<'_>, sha: &str) -> Result<()> {
    let position = position(cli, sha)?;
    cli.git(&["stash", "drop", "--quiet", &position]).map(drop)
}

/// Where the stash at `sha` is in the list, as `stash@{n}`, which Git drops by. Another stash
/// made since moves it. One made between this and the drop would move it too, but Git can't drop
/// by sha.
fn position(cli: &Runner<'_>, sha: &str) -> Result<String> {
    let listed = cli.git(&["stash", "list", "--format=%H %gd"])?;
    let listed = String::from_utf8_lossy(&listed);
    let position = listed
        .lines()
        .find_map(|line| line.strip_prefix(sha)?.strip_prefix(' '));
    match position {
        Some(position) => Ok(position.to_owned()),
        None => bail!("there's no stash {}", model::short_sha(sha)),
    }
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
        let autostash = stash("autostash");
        assert_eq!(autostash.branch, None);
        assert_eq!(autostash.message, "autostash");
    }
}

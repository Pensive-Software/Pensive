//! Records what's staged as a new commit or in the newest one, and takes the newest one back off.

use anyhow::{Result, bail};

use crate::command::Runner;

/// Commits what's staged. The message goes to Git on its standard input, so no
/// editor opens and no character in it needs quoting. Git refuses an empty message itself.
pub(crate) fn commit(cli: &Runner<'_>, message: &str) -> Result<()> {
    cli.git_with_input(&["commit", "-q", "--file=-"], Some(message.as_bytes()))
        .map(drop)
}

/// Replaces the newest commit with one that also takes what's staged, under `message`, and
/// returns the sha of the one it replaced.
pub(crate) fn amend(cli: &Runner<'_>, message: &str) -> Result<String> {
    let replaced = cli.git(&["rev-parse", "--verify", "HEAD"])?;
    let amend = ["commit", "--amend", "-q", "--file=-"];
    cli.git_with_input(&amend, Some(message.as_bytes()))?;
    Ok(String::from_utf8_lossy(&replaced).trim().to_owned())
}

/// Moves the branch back to the commit at `sha`, which an amend replaced. The index stays, so
/// what the amend took is staged again.
pub(crate) fn undo_amend(cli: &Runner<'_>, sha: &str) -> Result<()> {
    cli.git(&["reset", "--soft", "-q", sha]).map(drop)
}

/// Takes the newest commit off the branch and leaves its changes staged. A merge is refused,
/// since Git would go back to its first parent and leave what it merged staged, which commits
/// again as an ordinary commit that no longer joins the two branches.
pub(crate) fn undo(cli: &Runner<'_>) -> Result<()> {
    if cli.git(&["rev-parse", "-q", "--verify", "HEAD^2"]).is_ok() {
        bail!("the newest commit is a merge, which committing again wouldn't make");
    }
    match cli.git(&["rev-parse", "-q", "--verify", "HEAD^"]) {
        Ok(_) => cli.git(&["reset", "--soft", "-q", "HEAD^"]).map(drop),
        // A repository's first commit has none before it, so the branch goes back to having none.
        Err(_) => cli.git(&["update-ref", "-d", "HEAD"]).map(drop),
    }
}

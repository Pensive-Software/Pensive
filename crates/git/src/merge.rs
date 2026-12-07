//! Merges a branch in, and reads or aborts a merge left to finish.

use std::fs;

use anyhow::Result;
use model::{Merged, Merging, short_sha};

use crate::command::Runner;

/// Merges `branch` into the worktree's branch with Git's message. Stopping on conflicts leaves
/// the merge to finish, and any other failure is Git refusing to start it.
pub(crate) fn merge(cli: &Runner<'_>, branch: &str) -> Result<Merged> {
    match cli.git(&["merge", "--no-edit", "--quiet", branch]) {
        Ok(_) => Ok(Merged::Done),
        Err(_) if merging(cli).is_some() => Ok(Merged::Conflicted),
        Err(error) => Err(error),
    }
}

pub(crate) fn abort(cli: &Runner<'_>) -> Result<()> {
    cli.git(&["merge", "--abort"]).map(drop)
}

/// The merge left to finish in the worktree, if any, named as Git's message for it names it.
pub(crate) fn merging(cli: &Runner<'_>) -> Option<Merging> {
    let head = text(
        &cli.git(&["rev-parse", "-q", "--verify", "MERGE_HEAD"])
            .ok()?,
    );
    let path = text(&cli.git(&["rev-parse", "--git-path", "MERGE_MSG"]).ok()?);
    let written = fs::read_to_string(cli.dir().join(path)).unwrap_or_default();
    let message: Vec<&str> = written
        .lines()
        .filter(|line| !line.starts_with('#'))
        .collect();
    let message = message.join("\n").trim().to_owned();
    // Such as "Merge remote-tracking branch 'origin/main'".
    let quoted = message
        .lines()
        .next()
        .and_then(|title| title.split('\'').nth(1));
    let from = quoted.map_or_else(|| short_sha(&head).to_owned(), str::to_owned);
    Some(Merging {
        from: from.into(),
        message: message.into(),
    })
}

fn text(output: &[u8]) -> String {
    String::from_utf8_lossy(output).trim().to_owned()
}

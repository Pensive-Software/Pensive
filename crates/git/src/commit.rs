//! Records what's staged as a new commit.

use std::path::Path;

use anyhow::Result;

use crate::command::Runner;

/// Commits what's staged in `worktree`. The message goes to Git on its standard input, so no
/// editor opens and no character in it needs quoting. Git refuses an empty message itself.
pub(crate) fn commit(cli: Runner<'_>, worktree: &Path, message: &str) -> Result<()> {
    cli.git_with_input(
        worktree,
        &["commit", "-q", "--file=-"],
        Some(message.as_bytes()),
    )
    .map(drop)
}

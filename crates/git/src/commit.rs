//! Records what's staged as a new commit.

use anyhow::Result;

use crate::command::Runner;

/// Commits what's staged. The message goes to Git on its standard input, so no
/// editor opens and no character in it needs quoting. Git refuses an empty message itself.
pub(crate) fn commit(cli: &Runner<'_>, message: &str) -> Result<()> {
    cli.git_with_input(&["commit", "-q", "--file=-"], Some(message.as_bytes()))
        .map(drop)
}

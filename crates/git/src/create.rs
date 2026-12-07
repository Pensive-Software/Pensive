//! Makes repositories: a clone of one elsewhere, or an empty one.

use std::{fs, path::Path};

use anyhow::{Context as _, Result, bail};
use model::Trust;

use crate::GitCli;

/// Clones `url` into `path`, from the folder above it. There's no repository to restrict yet, and
/// a clone runs nothing from the one it copies.
pub(crate) fn clone(cli: &GitCli, url: &str, path: &Path) -> Result<()> {
    let parent = path
        .parent()
        .with_context(|| format!("{} has no folder to clone into", path.display()))?;
    fs::create_dir_all(parent).with_context(|| format!("couldn't make {}", parent.display()))?;
    let git = cli.at(parent, Trust::Trusted)?;
    git.git(&[
        "clone".as_ref(),
        "--quiet".as_ref(),
        "--".as_ref(),
        url.as_ref(),
        path.as_os_str(),
    ])
    .map(drop)
}

/// Makes an empty repository at `path`, unless something's there already.
pub(crate) fn init(cli: &GitCli, path: &Path) -> Result<()> {
    let taken = fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_some());
    if taken {
        bail!("{} already has files in it", path.display());
    }
    fs::create_dir_all(path).with_context(|| format!("couldn't make {}", path.display()))?;
    cli.at(path, Trust::Trusted)?
        .git(&["init", "--quiet"])
        .map(drop)
}

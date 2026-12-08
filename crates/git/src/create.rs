//! Makes repositories: a clone of one elsewhere, or an empty one.

use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context as _, Result, bail};
use model::Trust;

use crate::GitCli;

/// Clones `url` into `path`, from the folder above it. There's no repository to restrict yet, and
/// a clone runs nothing from the one it copies. Git removes `path` when the clone fails, and this
/// removes the folders it made above it.
pub(crate) fn clone(cli: &GitCli, url: &str, path: &Path) -> Result<()> {
    let parent = path
        .parent()
        .with_context(|| format!("{} has no folder to clone into", path.display()))?;
    let made = make_folders(parent)?;
    let cloned = cli.at(parent, Trust::Trusted).and_then(|git| {
        git.git(&[
            "clone".as_ref(),
            "--quiet".as_ref(),
            "--".as_ref(),
            url.as_ref(),
            path.as_os_str(),
        ])
    });
    if cloned.is_err() {
        remove_made(&made);
    }
    cloned.map(drop)
}

/// Makes an empty repository at `path`, unless something's there already. When Git fails, the
/// folders it made go.
pub(crate) fn init(cli: &GitCli, path: &Path) -> Result<()> {
    let taken = fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_some());
    if taken {
        bail!("{} already has files in it", path.display());
    }
    let made = make_folders(path)?;
    let initialized = cli
        .at(path, Trust::Trusted)
        .and_then(|git| git.git(&["init", "--quiet"]));
    if initialized.is_err() {
        // What Git left in a folder made for it goes too, though not in one that was there.
        if made.last().is_some_and(|last| last == path) {
            fs::remove_dir_all(path).ok();
        }
        remove_made(&made);
    }
    initialized.map(drop)
}

/// Makes `folder` and the missing ones above it, and returns those it made, outermost first.
fn make_folders(folder: &Path) -> Result<Vec<PathBuf>> {
    let mut missing: Vec<PathBuf> = folder
        .ancestors()
        .take_while(|ancestor| !ancestor.as_os_str().is_empty() && !ancestor.exists())
        .map(Path::to_path_buf)
        .collect();
    missing.reverse();
    fs::create_dir_all(folder).with_context(|| format!("couldn't make {}", folder.display()))?;
    Ok(missing)
}

/// Removes the folders `made` made, innermost first, leaving any that aren't empty.
fn remove_made(made: &[PathBuf]) {
    for folder in made.iter().rev() {
        fs::remove_dir(folder).ok();
    }
}

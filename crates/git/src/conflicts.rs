//! Whether Git stopped a command on conflicts, as a merge or a stash restore does when the
//! changes it brings in clash, and the two sides of a file it stopped on.

use std::{ffi::OsString, path::Path};

use anyhow::{Result, bail};
use model::{ConflictSides, Version};

use crate::{changes::object, command::Runner};

/// The index stage Git keeps our version of a conflicted file at, and the one for theirs.
const OURS: &str = "2";
const THEIRS: &str = "3";

/// Whether the index has a conflict left to resolve.
pub(crate) fn any(cli: &Runner<'_>) -> Result<bool> {
    Ok(!cli.git(&["ls-files", "--unmerged"])?.is_empty())
}

/// Whether a command that failed stopped on conflicts: it left some where `before` says there
/// were none. Git refuses outright when conflicts are left already.
pub(crate) fn stopped_on(cli: &Runner<'_>, before: bool) -> Result<bool> {
    Ok(!before && any(cli)?)
}

/// The conflicted file at `path` as each branch has it, from the index, where a side that
/// deleted the file has no entry.
pub(crate) fn sides(cli: &Runner<'_>, path: &Path) -> Result<ConflictSides> {
    // `--format` would be simpler, but it needs Git 2.38.
    let listing = cli.git(&[
        OsString::from("ls-files"),
        "-z".into(),
        "--unmerged".into(),
        "--".into(),
        path.into(),
    ])?;
    let entries = stages(&listing);
    if entries.is_empty() {
        bail!("{} has no conflict in the index", path.display());
    }
    let side = |stage: &str| match entries.iter().find(|(at, _)| *at == stage) {
        Some((_, id)) => object(cli, id, path),
        None => Ok(Version::Missing),
    };
    Ok(ConflictSides {
        ours: side(OURS)?,
        theirs: side(THEIRS)?,
    })
}

/// The stage and object of each entry `ls-files -z --unmerged` lists, which it prints as
/// `<mode> <object> <stage>\t<path>`.
fn stages(listing: &[u8]) -> Vec<(&str, &str)> {
    listing
        .split(|&byte| byte == 0)
        .filter_map(|entry| {
            let (fields, _path) = std::str::from_utf8(entry).ok()?.split_once('\t')?;
            let mut fields = fields.split(' ');
            let (_mode, object, stage) = (fields.next()?, fields.next()?, fields.next()?);
            Some((stage, object))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stages_come_from_each_entry_ls_files_lists() {
        let listing = b"100644 1a2b 1\tsrc/a b.rs\x00100644 3c4d 3\tsrc/a b.rs\0";
        assert_eq!(stages(listing), [("1", "1a2b"), ("3", "3c4d")]);
        assert!(stages(b"").is_empty());
    }
}

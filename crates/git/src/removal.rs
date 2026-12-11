//! Removes a linked worktree, deletes a branch, and counts the commits the base branch lacks of
//! each branch.

use std::{collections::HashSet, ffi::OsStr, path::Path};

use anyhow::{Result, bail};
use model::{Loss, Unmerged};

use crate::{
    changes::{lines, repository_base},
    command::Runner,
};

const LOCAL_BRANCHES: &[&str] = &["for-each-ref", "--format=%(refname:strip=2)"];

/// Git deletes the folder too, and refuses the main worktree whatever `loss` says.
pub(crate) fn remove_worktree(cli: &Runner<'_>, folder: &Path, loss: Loss) -> Result<()> {
    let mut args: Vec<&OsStr> = ["worktree", "remove"].map(OsStr::new).into();
    if loss == Loss::Accept {
        args.push(OsStr::new("--force"));
    }
    args.extend([OsStr::new("--"), folder.as_os_str()]);
    cli.git(&args).map(drop)
}

/// `git branch -d` compares with the branch's upstream or with HEAD, neither of which is the
/// base, so the commits are counted here and Git is told to delete whatever it finds.
pub(crate) fn delete_branch(
    cli: &Runner<'_>,
    branch: &str,
    base: Option<&str>,
    loss: Loss,
) -> Result<()> {
    if loss == Loss::Refuse {
        let Some((base, references)) = repository_base(cli, base) else {
            bail!("there's no base branch to compare {branch} with");
        };
        match commits_lacked(cli, branch, &references)? {
            0 => {}
            1 => bail!("{branch} has a commit that isn't in {base}"),
            count => bail!("{branch} has {count} commits that aren't in {base}"),
        }
    }
    cli.git(&["branch", "--quiet", "-D", "--", branch])
        .map(drop)
}

/// A branch one of the base's refs has merged is skipped without counting, since most branches
/// left behind are merged.
pub(crate) fn unmerged(cli: &Runner<'_>, base: Option<&str>) -> Result<Unmerged> {
    let Some((base, references)) = repository_base(cli, base) else {
        return Ok(Unmerged::default());
    };
    let mut merged = HashSet::new();
    for reference in &references {
        let merged_into = format!("--merged={reference}");
        let listed = cli.git(&[LOCAL_BRANCHES, &[&merged_into, "refs/heads"]].concat())?;
        merged.extend(lines(&listed));
    }
    let branches = cli.git(&[LOCAL_BRANCHES, &["refs/heads"]].concat())?;
    let mut commits = Vec::new();
    for branch in lines(&branches).filter(|branch| !merged.contains(branch)) {
        let lacked = commits_lacked(cli, &branch, &references)?;
        if lacked > 0 {
            commits.push((branch.into(), lacked));
        }
    }
    Ok(Unmerged {
        base: Some(base.into()),
        commits: commits.into_iter().collect(),
    })
}

/// How many commits `branch` has that none of `references` has.
fn commits_lacked(cli: &Runner<'_>, branch: &str, references: &[String]) -> Result<usize> {
    let branch = format!("refs/heads/{branch}");
    let excluded = references.iter().map(|reference| format!("^{reference}"));
    let args: Vec<String> = ["rev-list".into(), "--count".into(), branch]
        .into_iter()
        .chain(excluded)
        .chain(["--".into()])
        .collect();
    let count = cli.git(&args)?;
    Ok(String::from_utf8_lossy(&count).trim().parse()?)
}

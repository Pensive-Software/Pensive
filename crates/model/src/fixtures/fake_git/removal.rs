//! Removing a sample worktree, deleting a sample branch, and the commits each sample branch has
//! that its base lacks.

use std::{collections::HashMap, path::Path, path::PathBuf};

use anyhow::{Result, bail};
use gpui::SharedString;

use super::{FakeGit, sample_mut};
use crate::{Branch, Checkout, Loss, Repository, Unmerged};

/// The commits a branch has that its base lacks, apart from its worktree's own, by its
/// repository's root and its name.
pub(super) type Lacked = HashMap<(PathBuf, SharedString), usize>;

/// The sample branches no worktree has checked out that aren't merged.
pub(super) fn sample_lacked() -> Lacked {
    let harbor = [
        ("morgan/gui-tooltips", 2),
        ("morgan/fix-locale-fallback", 1),
        ("hotfix/1.8.2", 3),
    ];
    harbor
        .into_iter()
        .map(|(branch, lacked)| (("~/code/harbor".into(), branch.into()), lacked))
        .collect()
}

impl FakeGit {
    pub(super) fn remove_sample_worktree(
        &self,
        worktree: &Path,
        folder: &Path,
        loss: Loss,
    ) -> Result<()> {
        let mut repositories = self.repositories.lock().expect("not poisoned");
        let repository = sample_mut(&mut repositories, worktree)?;
        if folder == repository.root {
            bail!("'{}' is a main working tree", folder.display());
        }
        let mut listed = repository.worktrees.iter();
        let Some(index) = listed.position(|it| it.path == folder) else {
            bail!("'{}' is not a working tree", folder.display());
        };
        let mut states = self.worktrees.lock().expect("not poisoned");
        let state = states.get(folder);
        let changed = state.is_some_and(|state| !state.changes(0).uncommitted.is_empty());
        if changed && loss == Loss::Refuse {
            bail!(
                "'{}' contains modified or untracked files, use --force to delete it",
                folder.display()
            );
        }
        let commits = state.map_or(0, |state| state.commits.len());
        if repository.worktrees[index].branch.is_none() && commits > 0 && loss == Loss::Refuse {
            bail!(
                "'{}' has {commits} commits on a detached head that no branch has",
                folder.display()
            );
        }
        let removed = repository.worktrees.remove(index);
        states.remove(folder);
        let Some(branch) = removed.branch else {
            return Ok(());
        };
        // The samples list a linked worktree's branch only as its worktree.
        if repository.branches.iter().all(|it| it.name != branch) {
            repository.branches.push(Branch {
                name: branch.clone(),
                last_commit: removed.last_change,
                upstream: None,
            });
        }
        if commits > 0 {
            let mut lacked = self.lacked.lock().expect("not poisoned");
            *lacked.entry((repository.root.clone(), branch)).or_default() += commits;
        }
        Ok(())
    }

    pub(super) fn delete_sample_branch(
        &self,
        worktree: &Path,
        branch: &str,
        base: Option<&str>,
        loss: Loss,
    ) -> Result<()> {
        let mut repositories = self.repositories.lock().expect("not poisoned");
        let repository = sample_mut(&mut repositories, worktree)?;
        if let Some(at) = repository.checked_out(branch) {
            bail!(
                "cannot delete branch '{branch}' used by worktree at '{}'",
                at.display()
            );
        }
        let mut listed = repository.branches.iter();
        let Some(index) = listed.position(|it| it.name == branch) else {
            bail!("branch '{branch}' not found");
        };
        if loss == Loss::Refuse {
            let unmerged = self.unmerged_in(repository, base);
            let Some(base) = &unmerged.base else {
                bail!("there's no base branch to compare {branch} with");
            };
            if let Some(count) = unmerged.commits.get(branch) {
                bail!("{branch} has {count} commits that aren't in {base}");
            }
        }
        let deleted = repository.branches.remove(index);
        let mut lacked = self.lacked.lock().expect("not poisoned");
        lacked.remove(&(repository.root.clone(), deleted.name));
        Ok(())
    }

    /// A worktree added on a new branch has no commits of its own, so its branch keeps what the
    /// branch at `here` lacks, where it started.
    pub(super) fn note_started(&self, repository: &Repository, checkout: &Checkout, here: &Path) {
        let Checkout::New(branch) = checkout else {
            return;
        };
        let mut worktrees = repository.worktrees.iter();
        let from = worktrees.find(|it| it.path == here);
        let Some(from) = from.and_then(|it| it.branch.as_ref()) else {
            return;
        };
        let started_with = self
            .unmerged_in(repository, None)
            .commits
            .get(from)
            .copied();
        if let Some(commits) = started_with {
            let mut lacked = self.lacked.lock().expect("not poisoned");
            lacked.insert((repository.root.clone(), branch.clone()), commits);
        }
    }

    /// The base is the branch named `named` when `repository` has it, or else the one a sample
    /// worktree's changes name, or else `main` or `master`. A branch lacks what the sample says
    /// it does and its worktree's commits.
    pub(super) fn unmerged_in(&self, repository: &Repository, named: Option<&str>) -> Unmerged {
        let states = self.worktrees.lock().expect("not poisoned");
        let checked_out = repository.worktrees.iter();
        let checked_out = checked_out.filter_map(|it| it.branch.as_ref());
        let mut names: Vec<_> = repository.branches.iter().map(|it| &it.name).collect();
        for name in checked_out {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        let known = |name: &str| names.iter().find(|it| it.as_ref() == name).copied();
        let sampled = || {
            let mut states = repository.worktrees.iter().map(|it| states.get(&it.path));
            states.find_map(|state| Some(state?.base.as_ref()?.branch.clone()))
        };
        let base = named
            .and_then(known)
            .cloned()
            .or_else(sampled)
            .or_else(|| ["main", "master"].into_iter().find_map(known).cloned());
        let Some(base) = base else {
            return Unmerged::default();
        };
        let lacked = self.lacked.lock().expect("not poisoned");
        let commits = names.into_iter().filter(|name| **name != base);
        let commits = commits.filter_map(|name| {
            let kept = lacked.get(&(repository.root.clone(), name.clone()));
            let worktree = repository.checked_out(name);
            let own = worktree.and_then(|worktree| states.get(worktree));
            let count = kept.copied().unwrap_or(0) + own.map_or(0, |state| state.commits.len());
            (count > 0).then(|| (name.clone(), count))
        });
        Unmerged {
            commits: commits.collect(),
            base: Some(base),
        }
    }
}

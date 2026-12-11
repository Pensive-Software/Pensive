//! A worktree's uncommitted files and its branch's commits, with how far it is from its upstream
//! and the work its repository has stashed.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

use gpui::SharedString;

/// How a file changed, as Git's status letters say it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileStatus {
    Added,
    Modified,
    Deleted,
    /// Moved from the path in [`FileChange::renamed_from`], perhaps with edits.
    Renamed,
    /// New and not yet added. Only the worktree side can be untracked.
    Untracked,
    /// Left mid-merge with conflicts to resolve.
    Conflicted,
}

/// How much of a file's change the next commit takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Staging {
    Unstaged,
    /// Some hunks are staged and some aren't, as when Git reports a file as `MM`.
    Partly,
    Staged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SymbolKind {
    Function,
    /// A struct, enum, trait or class.
    Type,
    /// A Markdown heading.
    Heading,
}

/// A function, type or heading that a file's hunks touch.
#[derive(Clone, Debug)]
pub struct Symbol {
    pub kind: SymbolKind,
    pub name: SharedString,
    pub added: usize,
    pub removed: usize,
}

#[derive(Clone, Debug)]
pub struct FileChange {
    /// Relative to the worktree's root.
    pub path: PathBuf,
    /// Where a renamed file came from.
    pub renamed_from: Option<PathBuf>,
    /// The staged part: what the index changes against HEAD, if anything.
    pub index: Option<FileStatus>,
    /// The unstaged part: what the worktree changes against the index, if anything.
    pub worktree: Option<FileStatus>,
    pub added: usize,
    pub removed: usize,
    pub symbols: Vec<Symbol>,
}

impl FileChange {
    pub fn name(&self) -> SharedString {
        self.path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned().into())
            .unwrap_or_default()
    }

    /// The folder it's in, relative to the root, or an empty string at the root.
    pub fn folder(&self) -> SharedString {
        self.path
            .parent()
            .map(|folder| folder.to_string_lossy().into_owned().into())
            .unwrap_or_default()
    }

    /// The status to show: a conflict first, then the staged side, then the unstaged one.
    pub fn status(&self) -> FileStatus {
        if self.worktree == Some(FileStatus::Conflicted) {
            return FileStatus::Conflicted;
        }
        self.index.or(self.worktree).unwrap_or(FileStatus::Modified)
    }

    /// Whether it has a conflict left to resolve.
    pub fn is_conflicted(&self) -> bool {
        self.status() == FileStatus::Conflicted
    }

    pub fn staging(&self) -> Staging {
        match (self.index, self.worktree) {
            (Some(_), None) => Staging::Staged,
            (Some(_), Some(_)) => Staging::Partly,
            (None, _) => Staging::Unstaged,
        }
    }

    /// Moves the whole change into the index, or all of it back out. Either resolves a conflict,
    /// as Git's add and reset do.
    fn set_staged(&mut self, staged: bool) {
        let status = match self.status() {
            FileStatus::Conflicted => FileStatus::Modified,
            status => status,
        };
        if staged {
            self.index = Some(match status {
                FileStatus::Untracked => FileStatus::Added,
                status => status,
            });
            self.worktree = None;
        } else {
            self.worktree = Some(match status {
                FileStatus::Added => FileStatus::Untracked,
                status => status,
            });
            self.index = None;
        }
    }
}

/// Which list a file is in.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    Uncommitted,
    Commit(SharedString),
}

/// A file in one of a worktree's lists, by its path.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FileKey {
    pub source: Source,
    pub path: PathBuf,
}

#[derive(Clone, Debug)]
pub struct Commit {
    /// In full, since a short one can become ambiguous.
    pub sha: SharedString,
    pub title: SharedString,
    pub description: Option<SharedString>,
    /// Whether the upstream has it.
    pub pushed: bool,
    /// Each file's change sits on its `index` side, so it shows as staged: all of it is in. A
    /// commit never changes, so its files are shared: copying the changes to stage a file
    /// doesn't copy every commit's files too.
    pub files: Arc<[FileChange]>,
}

/// How a commit's `sha` shows.
pub fn short_sha(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

/// Uncommitted work set aside with `git stash`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stash {
    pub sha: SharedString,
    /// The branch it was made on, or none when no branch was checked out or Git didn't say, as
    /// for an autostash.
    pub branch: Option<SharedString>,
    /// The message it was made with, or else the commit it was made on, or for a stash Git made
    /// itself, such as an autostash, what Git called it.
    pub message: SharedString,
    pub made: SystemTime,
}

/// The branch this one started from.
#[derive(Clone, Debug)]
pub struct Base {
    pub branch: SharedString,
    /// Whether the project named it, rather than Tarkka guessing it.
    pub named: bool,
}

/// Something Git stopped partway through, which finishing it or an abort ends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InProgress {
    Merge(Merging),
    Rebase(Rebasing),
}

/// A merge Git stopped partway through, which a commit finishes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Merging {
    /// What's being merged in, as Git's message names it.
    pub from: SharedString,
    /// Git's message for the merge commit.
    pub message: SharedString,
}

/// A rebase Git stopped partway through, on a commit that conflicts with what it's rebased
/// onto. Continuing commits that one as resolved and goes on to the next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rebasing {
    /// What the branch's commits are being put on top of: a branch's name, or a short SHA when
    /// no branch is there.
    pub onto: SharedString,
    /// Which of the branch's commits stopped, counted from 1.
    pub step: usize,
    /// How many commits the rebase moves.
    pub total: usize,
    /// The message of the commit that stopped, which continuing keeps.
    pub message: SharedString,
}

/// The remote branch this one tracks.
#[derive(Clone, Debug)]
pub struct Upstream {
    pub remote: SharedString,
    /// Commits the upstream has that this branch doesn't.
    pub behind: usize,
}

/// One worktree's changes, cached so that reading them never runs Git.
#[derive(Clone, Debug, Default)]
pub struct Changes {
    pub base: Option<Base>,
    /// The base branch the project names, when the repository has no branch by that name, so
    /// `base` is a guess instead.
    pub unknown_base: Option<SharedString>,
    pub upstream: Option<Upstream>,
    pub uncommitted: Vec<FileChange>,
    /// The branch's own commits since its base, newest first.
    pub commits: Vec<Commit>,
    /// The base's commits from where the branch started, newest first, as many as were asked
    /// for.
    pub earlier: Vec<Commit>,
    /// What Git stopped partway through, if anything.
    pub in_progress: Option<InProgress>,
    /// Every stash in the repository, newest first, since its worktrees share them.
    pub stashes: Vec<Stash>,
}

impl Changes {
    /// How many commits the branch has over its base.
    pub fn ahead_of_base(&self) -> usize {
        self.commits.len()
    }

    /// How many commits the upstream doesn't have yet.
    pub fn ahead_of_upstream(&self) -> usize {
        self.commits.iter().filter(|commit| !commit.pushed).count()
    }

    /// Files with a conflict left to resolve.
    pub fn conflicted_count(&self) -> usize {
        let uncommitted = self.uncommitted.iter();
        uncommitted.filter(|file| file.is_conflicted()).count()
    }

    /// The merge left to finish, if that's what's in progress.
    pub fn merging(&self) -> Option<&Merging> {
        match &self.in_progress {
            Some(InProgress::Merge(merging)) => Some(merging),
            Some(InProgress::Rebase(_)) | None => None,
        }
    }

    /// The rebase left to finish, if that's what's in progress.
    pub fn rebasing(&self) -> Option<&Rebasing> {
        match &self.in_progress {
            Some(InProgress::Rebase(rebasing)) => Some(rebasing),
            Some(InProgress::Merge(_)) | None => None,
        }
    }

    /// Whether Git can commit: nothing is conflicted, and something is staged or a merge is left
    /// to finish, which Git commits even when its files all match the branch's.
    pub fn can_commit(&self) -> bool {
        self.conflicted_count() == 0 && (self.staged_count() > 0 || self.merging().is_some())
    }

    /// Whether Tarkka offers to commit: Git would, and no rebase is in progress, which Continue
    /// commits for.
    pub fn offers_commit(&self) -> bool {
        self.can_commit() && self.rebasing().is_none()
    }

    /// Whether Git stashes the uncommitted work: something is uncommitted and nothing is
    /// conflicted. A merge in progress is dropped, though its conflicts are all resolved, and a
    /// rebase stays.
    pub fn can_stash(&self) -> bool {
        self.conflicted_count() == 0 && !self.uncommitted.is_empty()
    }

    /// Whether Tarkka offers to stash: Git would, and nothing is in progress. Git's stash drops a
    /// merge, and takes the resolved files out from under a rebase.
    pub fn offers_stash(&self) -> bool {
        self.can_stash() && self.in_progress.is_none()
    }

    /// Whether Git can apply a stash: nothing is conflicted. A merge left to finish stays.
    pub fn can_apply_stash(&self) -> bool {
        self.conflicted_count() == 0
    }

    /// Whether there's a merge for Git to abort.
    pub fn can_abort_merge(&self) -> bool {
        self.merging().is_some()
    }

    /// Whether Git can check out a new branch at HEAD: nothing is in progress. Conflicts a stash
    /// left come along, since the index stays as it is.
    pub fn can_start_branch(&self) -> bool {
        self.in_progress.is_none()
    }

    /// Whether Git can check out another branch here: nothing is conflicted or in progress.
    pub fn can_switch(&self) -> bool {
        self.conflicted_count() == 0 && self.in_progress.is_none()
    }

    /// Whether Git can merge a branch in, or pull: nothing is conflicted or in progress.
    pub fn can_merge(&self) -> bool {
        self.can_switch()
    }

    /// Whether Git can rebase the branch onto its upstream: it could merge, and nothing is
    /// uncommitted, which a rebase refuses to start over.
    pub fn can_rebase(&self) -> bool {
        self.can_merge() && self.uncommitted.is_empty()
    }

    /// Whether Git can go on with the rebase left to finish: nothing is conflicted.
    pub fn can_continue_rebase(&self) -> bool {
        self.rebasing().is_some() && self.conflicted_count() == 0
    }

    /// Whether there's a rebase for Git to abort.
    pub fn can_abort_rebase(&self) -> bool {
        self.rebasing().is_some()
    }

    /// Files with at least part of their change staged.
    pub fn staged_count(&self) -> usize {
        self.uncommitted
            .iter()
            .filter(|file| file.staging() != Staging::Unstaged)
            .count()
    }

    /// How much of the uncommitted work the next commit takes, across every file.
    pub fn staging(&self) -> Staging {
        let staged = |file: &FileChange| file.staging() == Staging::Staged;
        if !self.uncommitted.is_empty() && self.uncommitted.iter().all(staged) {
            Staging::Staged
        } else if self.staged_count() > 0 {
            Staging::Partly
        } else {
            Staging::Unstaged
        }
    }

    pub fn file(&self, path: &Path) -> Option<&FileChange> {
        self.uncommitted.iter().find(|file| file.path == path)
    }

    /// Stages or unstages all of one uncommitted file.
    pub fn set_staged(&mut self, path: &Path, staged: bool) {
        if let Some(file) = self.uncommitted.iter_mut().find(|file| file.path == path) {
            file.set_staged(staged);
        }
    }

    /// Stages or unstages all of each uncommitted file at `paths`, in one pass over the files.
    pub fn set_staged_paths(&mut self, paths: &[PathBuf], staged: bool) {
        let paths: HashSet<&Path> = paths.iter().map(PathBuf::as_path).collect();
        for file in &mut self.uncommitted {
            if paths.contains(file.path.as_path()) {
                file.set_staged(staged);
            }
        }
    }

    /// The pathspecs that stage or unstage each uncommitted file at `paths` in Git's index. A
    /// rename unstages with the path it came from. Git refuses that path when staging, since the
    /// index no longer has it.
    pub fn staging_pathspecs(&self, paths: &[PathBuf], staged: bool) -> Vec<PathBuf> {
        let renamed: HashMap<&Path, &Path> = if staged {
            HashMap::new()
        } else {
            self.uncommitted
                .iter()
                .filter_map(|file| Some((file.path.as_path(), file.renamed_from.as_deref()?)))
                .collect()
        };
        let mut pathspecs = Vec::with_capacity(paths.len());
        for path in paths {
            if let Some(from) = renamed.get(path.as_path()) {
                pathspecs.push(from.to_path_buf());
            }
            pathspecs.push(path.clone());
        }
        pathspecs
    }

    pub fn set_all_staged(&mut self, staged: bool) {
        for file in &mut self.uncommitted {
            file.set_staged(staged);
        }
    }

    /// The stashes made on `branch`, newest first.
    pub fn stashes_on<'a>(&'a self, branch: &'a str) -> impl Iterator<Item = &'a Stash> {
        let on = move |stash: &&Stash| stash.branch.as_deref() == Some(branch);
        self.stashes.iter().filter(on)
    }

    pub fn commit(&self, sha: &str) -> Option<&Commit> {
        self.commits
            .iter()
            .chain(&self.earlier)
            .find(|commit| commit.sha == sha)
    }

    /// The file `key` names, in the uncommitted list or its commit.
    pub fn find(&self, key: &FileKey) -> Option<&FileChange> {
        let files: &[FileChange] = match &key.source {
            Source::Uncommitted => &self.uncommitted,
            Source::Commit(sha) => &self.commit(sha)?.files,
        };
        files.iter().find(|file| file.path == key.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures;

    #[test]
    fn staging_a_conflicted_file_resolves_it() {
        let mut file = fixtures::changes().uncommitted[3].clone();
        file.worktree = Some(FileStatus::Conflicted);
        file.set_staged(true);
        assert_eq!(file.index, Some(FileStatus::Modified));
        file.worktree = Some(FileStatus::Conflicted);
        file.set_staged(false);
        assert_eq!(file.worktree, Some(FileStatus::Modified));
    }

    #[test]
    fn staging_everything_then_one_file_less() {
        let mut changes = fixtures::changes();
        changes.set_all_staged(true);
        assert_eq!(changes.staging(), Staging::Staged);
        let first = changes.uncommitted[0].path.clone();
        changes.set_staged(&first, false);
        assert_eq!(changes.staging(), Staging::Partly);
        assert_eq!(changes.staged_count(), changes.uncommitted.len() - 1);
    }

    #[test]
    fn unstaging_a_new_file_makes_it_untracked_again() {
        let mut file = fixtures::changes().uncommitted[1].clone();
        assert_eq!(file.index, Some(FileStatus::Added));
        file.set_staged(false);
        assert_eq!(file.worktree, Some(FileStatus::Untracked));
        file.set_staged(true);
        assert_eq!(file.index, Some(FileStatus::Added));
    }

    #[test]
    fn unstaging_a_rename_also_unstages_the_path_it_came_from() {
        let mut changes = fixtures::changes();
        let renamed = &mut changes.uncommitted[0];
        renamed.renamed_from = Some("crates/old.rs".into());
        let paths = [renamed.path.clone()];
        assert_eq!(changes.staging_pathspecs(&paths, true), paths);
        let from = PathBuf::from("crates/old.rs");
        assert_eq!(
            changes.staging_pathspecs(&paths, false),
            [from, paths[0].clone()]
        );
    }

    #[test]
    fn ahead_counts_come_from_the_commits() {
        let changes = fixtures::changes();
        assert_eq!(changes.ahead_of_base(), 3);
        assert_eq!(changes.ahead_of_upstream(), 2);
    }

    #[test]
    fn a_file_splits_into_folder_and_name() {
        let changes = fixtures::changes();
        let file = &changes.uncommitted[1];
        assert_eq!(file.name(), "row.rs");
        assert_eq!(file.folder(), "crates/components/src/palette");
    }
}

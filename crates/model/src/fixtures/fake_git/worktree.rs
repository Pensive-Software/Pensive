//! One worktree as `FakeGit` keeps it: its files on disk, its index and HEAD, and the changes and
//! versions Git reads from them.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use anyhow::{Result, bail};
use gpui::SharedString;

use crate::{
    Base, Changes, Commit, FileChange, FileKey, FileOrigin, FileSource, FileStatus, FileVersions,
    InProgress, LineDiff, Source, Tracking, Upstream, Version,
};

/// Each file's contents, by its path.
pub(crate) type Tree = BTreeMap<PathBuf, Version>;

#[derive(Debug, Default)]
pub(crate) struct FakeWorktree {
    pub disk: Tree,
    /// What the next commit takes.
    pub index: Tree,
    /// The files as the newest commit has them.
    pub head: Tree,
    /// The branch's own commits since its base, newest first.
    pub commits: Vec<Recorded>,
    /// The base's commits from where the branch started, newest first.
    pub earlier: Vec<Commit>,
    pub base: Option<Base>,
    pub upstream: Option<Upstream>,
    pub in_progress: Option<InProgress>,
    /// Files with a conflict left to resolve, until they're staged or unstaged.
    pub conflicts: BTreeSet<PathBuf>,
    /// The commit the last amend replaced, and HEAD's files as they were with it.
    pub replaced: Option<(Recorded, Tree)>,
    /// Folders `.gitignore` leaves out whole.
    pub ignored_folders: Vec<PathBuf>,
    /// Line counts and symbols for files whose versions are the ones they describe.
    pub described: Vec<Described>,
}

/// A commit, with each of its files' old and new versions in the order it lists them.
#[derive(Debug)]
pub(crate) struct Recorded {
    pub commit: Commit,
    pub versions: Vec<(Version, Version)>,
}

/// A change's line counts and symbols, which a file shows while its versions are `old` and `new`.
#[derive(Debug)]
pub(crate) struct Described {
    pub change: FileChange,
    pub old: Version,
    pub new: Version,
}

/// A file a stash set aside: its path, and what the index and the disk had there.
pub(crate) type SetAside = (PathBuf, Option<Version>, Option<Version>);

impl FakeWorktree {
    /// The changes, with the commits and up to `earlier` of the base's.
    pub fn changes(&self, earlier: usize) -> Changes {
        Changes {
            base: self.base.clone(),
            unknown_base: None,
            upstream: self.upstream.clone(),
            uncommitted: self.uncommitted(),
            commits: self.commits.iter().map(|it| it.commit.clone()).collect(),
            earlier: self.earlier.iter().take(earlier).cloned().collect(),
            in_progress: self.in_progress.clone(),
            stashes: Vec::new(),
        }
    }

    /// How its branch compares with its upstream, agreeing with what its changes say.
    pub fn tracking(&self) -> Option<Tracking> {
        let upstream = self.upstream.as_ref()?;
        let unpushed = self.commits.iter().filter(|it| !it.commit.pushed);
        Some(Tracking::Counts {
            ahead: unpushed.count(),
            behind: upstream.behind,
        })
    }

    /// What the index changes against HEAD, and what the disk changes against the index, in the
    /// order Git lists them.
    fn uncommitted(&self) -> Vec<FileChange> {
        let mut files = BTreeMap::new();
        for (path, renamed_from, status) in tree_changes(&self.head, &self.index, true) {
            let file = files.entry(path.clone()).or_insert_with(|| unchanged(path));
            (file.renamed_from, file.index) = (renamed_from, Some(status));
        }
        for (path, _, status) in tree_changes(&self.index, &self.disk, false) {
            let file = files.entry(path.clone()).or_insert_with(|| unchanged(path));
            file.worktree = Some(match status {
                FileStatus::Added => FileStatus::Untracked,
                status => status,
            });
        }
        for path in &self.conflicts {
            let file = files
                .entry(path.clone())
                .or_insert_with(|| unchanged(path.clone()));
            match file.index {
                Some(_) => file.index = Some(FileStatus::Conflicted),
                None => file.worktree = Some(FileStatus::Conflicted),
            }
        }
        let mut files: Vec<_> = files
            .into_values()
            .map(|file| {
                let old = read(&self.head, old_path(&file));
                let new = read(&self.disk, &file.path);
                self.counted(file, &old, &new)
            })
            .collect();
        files.sort_by(|a, b| git_order(&a.path).cmp(git_order(&b.path)));
        files
    }

    /// `file` with the line counts and symbols a sample gives its versions, or else its lines
    /// counted.
    fn counted(&self, file: FileChange, old: &Version, new: &Version) -> FileChange {
        let described = self.described.iter().find(|described| {
            let change = &described.change;
            (&change.path, &change.renamed_from) == (&file.path, &file.renamed_from)
                && (&described.old, &described.new) == (old, new)
        });
        if let Some(Described { change, .. }) = described {
            return FileChange {
                added: change.added,
                removed: change.removed,
                symbols: change.symbols.clone(),
                ..file
            };
        }
        let (added, removed) = line_counts(old, new);
        FileChange {
            added,
            removed,
            ..file
        }
    }

    /// Both versions of the file `key` names, with its old version read at `from`, unless it's
    /// in a commit that doesn't have it.
    pub fn versions(&self, key: &FileKey, from: &Path) -> Option<FileVersions> {
        let (old_origin, new_origin) = self.origins(&key.source)?;
        let (old, new) = match &key.source {
            Source::Uncommitted => (read(&self.head, from), read(&self.disk, &key.path)),
            Source::Commit(sha) => {
                let recorded = self.commits.iter().find(|it| it.commit.sha == *sha)?;
                let files = || recorded.commit.files.iter().zip(&recorded.versions);
                let (_, (_, new)) = files().find(|(file, _)| file.path == key.path)?;
                let old = files().find(|(file, _)| old_path(file) == from);
                let old = old.map_or(Version::Missing, |(_, (old, _))| old.clone());
                (old, new.clone())
            }
        };
        Some(FileVersions {
            old,
            new,
            old_source: FileSource {
                path: from.to_path_buf(),
                origin: old_origin,
            },
            new_source: FileSource {
                path: key.path.clone(),
                origin: new_origin,
            },
        })
    }

    /// Where `source`'s old and new versions are read from, if it's this worktree's.
    pub fn origins(&self, source: &Source) -> Option<(FileOrigin, FileOrigin)> {
        let sha = |recorded: &Recorded| recorded.commit.sha.to_string();
        match source {
            Source::Uncommitted => Some((
                FileOrigin::Commit(self.commits.first().map(sha)),
                FileOrigin::Worktree,
            )),
            Source::Commit(made) => {
                let at = self.commits.iter().position(|it| it.commit.sha == *made)?;
                Some((
                    FileOrigin::Commit(self.commits.get(at + 1).map(sha)),
                    FileOrigin::Commit(Some(made.to_string())),
                ))
            }
        }
    }

    /// Makes an empty file at `path`, unless a file or folder is there or a file is where a
    /// folder on the way would go.
    pub fn create(&mut self, path: &Path) -> Result<()> {
        let mut on_disk = self.disk.keys();
        if on_disk.any(|file| file.starts_with(path) || path.starts_with(file)) {
            bail!("{} already exists", path.display());
        }
        self.disk
            .insert(path.to_path_buf(), Version::Text(String::new()));
        Ok(())
    }

    /// Copies each file at `paths` into the index from the disk, or back from HEAD, which
    /// resolves its conflict either way.
    pub fn set_staged(&mut self, paths: &[PathBuf], staged: bool) -> Result<()> {
        let from = if staged { &self.disk } else { &self.head };
        let mut index = self.index.clone();
        for path in paths {
            if [&self.disk, &self.index, &self.head]
                .iter()
                .all(|tree| !tree.contains_key(path))
            {
                bail!("pathspec '{}' did not match any files", path.display());
            }
            set(&mut index, path, from.get(path).cloned());
        }
        self.index = index;
        for path in paths {
            self.conflicts.remove(path);
        }
        Ok(())
    }

    /// Commits what's staged as the commit `sha`, with `message`'s first line as its title.
    pub fn commit(&mut self, sha: SharedString, message: &str) -> Result<()> {
        let changes = self.changes(0);
        if !changes.can_commit() {
            match changes.conflicted_count() {
                0 => bail!("nothing is staged"),
                _ => bail!("a conflict is left to resolve"),
            }
        }
        let recorded = self.record(&self.head, sha, message)?;
        self.commits.insert(0, recorded);
        self.head = self.index.clone();
        self.in_progress = None;
        Ok(())
    }

    /// Replaces the newest commit with the commit `sha`, which also takes what's staged, and
    /// returns the sha of the one it replaced.
    pub fn amend(&mut self, sha: SharedString, message: &str) -> Result<SharedString> {
        let Some(parent) = self.parent_tree() else {
            bail!("a merge or a conflict is left to finish, or there's no commit to amend");
        };
        let mut amended = self.record(&parent, sha, message)?;
        amended.commit.merge = self.commits[0].commit.merge;
        let replaced = std::mem::replace(&mut self.commits[0], amended);
        let sha = replaced.commit.sha.clone();
        let head = std::mem::replace(&mut self.head, self.index.clone());
        self.replaced = Some((replaced, head));
        Ok(sha)
    }

    /// Puts back the commit at `sha` that the last amend replaced. The index stays as it is.
    pub fn undo_amend(&mut self, sha: &str) -> Result<()> {
        match self.replaced.take() {
            Some((replaced, head)) if replaced.commit.sha == sha && !self.commits.is_empty() => {
                self.commits[0] = replaced;
                self.head = head;
                Ok(())
            }
            other => {
                self.replaced = other;
                bail!("there's no commit {sha}")
            }
        }
    }

    /// Takes the newest commit off the branch. The index stays, so its changes are staged.
    pub fn undo_commit(&mut self) -> Result<()> {
        let Some(parent) = self.parent_tree() else {
            bail!("a merge or a conflict is left to finish, or there's no commit to undo");
        };
        if self.commits[0].commit.merge {
            bail!("the newest commit is a merge, which committing again wouldn't make");
        }
        self.commits.remove(0);
        self.head = parent;
        self.replaced = None;
        Ok(())
    }

    /// The files as the commit before the newest has them, when the changes say the newest can
    /// be rewritten: HEAD's, with each file the newest commit changed as it was before.
    fn parent_tree(&self) -> Option<Tree> {
        let newest = self
            .commits
            .first()
            .filter(|_| self.changes(0).can_rewrite())?;
        let mut tree = self.head.clone();
        for (file, (old, _)) in newest.commit.files.iter().zip(&newest.versions) {
            tree.remove(&file.path);
            let old = (*old != Version::Missing).then(|| old.clone());
            set(&mut tree, old_path(file), old);
        }
        Some(tree)
    }

    /// The commit `sha` that takes the index over the files in `from`, with `message`'s first
    /// line as its title.
    fn record(&self, from: &Tree, sha: SharedString, message: &str) -> Result<Recorded> {
        let message = message.trim();
        let (title, description) = message.split_once('\n').unwrap_or((message, ""));
        if title.trim().is_empty() {
            bail!("the commit message is empty");
        }
        let staged = tree_changes(from, &self.index, true);
        let (files, versions) = staged
            .into_iter()
            .map(|(path, renamed_from, status)| {
                let file = FileChange {
                    renamed_from,
                    index: Some(status),
                    ..unchanged(path)
                };
                let old = read(from, old_path(&file));
                let new = read(&self.index, &file.path);
                (self.counted(file, &old, &new), (old, new))
            })
            .unzip::<_, _, Vec<_>, _>();
        let description = description.trim();
        let commit = Commit {
            sha,
            title: title.trim().to_owned().into(),
            description: (!description.is_empty())
                .then(|| SharedString::from(description.to_owned())),
            pushed: false,
            merge: self.in_progress.is_some(),
            files: files.into(),
        };
        Ok(Recorded { commit, versions })
    }

    /// Puts each conflicted file back as HEAD has it, and ends the merge.
    pub fn abort_merge(&mut self) {
        for path in std::mem::take(&mut self.conflicts) {
            let committed = self.head.get(&path).cloned();
            set(&mut self.index, &path, committed.clone());
            set(&mut self.disk, &path, committed);
        }
        self.in_progress = None;
    }

    /// Every changed file, untracked ones too, with what the index and the disk had, leaving each
    /// as HEAD has it, and no merge in progress, as Git's stash leaves it.
    pub fn set_aside(&mut self) -> Vec<SetAside> {
        self.in_progress = None;
        let changed = self.changed_paths();
        self.leave_as_committed(changed)
    }

    /// [`Self::set_aside`] for the changed files among `paths` alone, which leaves a merge in
    /// progress as it is.
    pub fn set_aside_at(&mut self, paths: &[PathBuf]) -> Vec<SetAside> {
        let mut changed = self.changed_paths();
        changed.retain(|path| paths.contains(path));
        self.leave_as_committed(changed)
    }

    /// Whether one of `paths` is a committed file the index no longer has.
    pub fn deletion_is_staged(&self, paths: &[PathBuf]) -> bool {
        let staged =
            |path: &&PathBuf| self.head.contains_key(*path) && !self.index.contains_key(*path);
        paths.iter().any(|path| staged(&path))
    }

    /// Leaves each file at `paths` as HEAD has it, and returns what the index and the disk had.
    fn leave_as_committed(&mut self, paths: BTreeSet<PathBuf>) -> Vec<SetAside> {
        let mut set_aside = Vec::with_capacity(paths.len());
        for path in paths {
            let committed = self.head.get(&path).cloned();
            let index = set(&mut self.index, &path, committed.clone());
            let disk = set(&mut self.disk, &path, committed);
            set_aside.push((path, index, disk));
        }
        set_aside
    }

    /// Puts back `files` a stash set aside, refusing when one of them has changed.
    pub fn bring_back(&mut self, files: &[SetAside]) -> Result<()> {
        let changed = self.changed_paths();
        if let Some((path, ..)) = files.iter().find(|(path, ..)| changed.contains(path)) {
            bail!("{} would be overwritten", path.display());
        }
        for (path, index, disk) in files {
            set(&mut self.index, path, index.clone());
            set(&mut self.disk, path, disk.clone());
        }
        Ok(())
    }

    /// Paths whose index or disk differs from HEAD's.
    fn changed_paths(&self) -> BTreeSet<PathBuf> {
        let trees = [&self.disk, &self.index, &self.head];
        let paths = trees.into_iter().flat_map(BTreeMap::keys);
        paths
            .filter(|path| {
                let committed = self.head.get(*path);
                self.index.get(*path) != committed || self.disk.get(*path) != committed
            })
            .cloned()
            .collect()
    }
}

/// What `to` changes against `from`, as each path, the path a rename came from, and its status.
/// With `renames`, a deleted file pairs with an added one when at least half their lines match,
/// as Git pairs them.
fn tree_changes(
    from: &Tree,
    to: &Tree,
    renames: bool,
) -> Vec<(PathBuf, Option<PathBuf>, FileStatus)> {
    let mut deleted: Vec<&PathBuf> = from.keys().filter(|it| !to.contains_key(*it)).collect();
    let mut changes = Vec::new();
    for (path, new) in to {
        let (renamed_from, status) = match from.get(path) {
            Some(old) if old == new => continue,
            Some(_) => (None, FileStatus::Modified),
            None => match deleted
                .iter()
                .position(|old| renames && similar(&from[*old], new))
            {
                Some(at) => (Some(deleted.remove(at).clone()), FileStatus::Renamed),
                None => (None, FileStatus::Added),
            },
        };
        changes.push((path.clone(), renamed_from, status));
    }
    let deleted = deleted.into_iter().cloned();
    changes.extend(deleted.map(|path| (path, None, FileStatus::Deleted)));
    changes
}

/// Whether at least half of the lines of `old` and `new` together are ones they share.
fn similar(old: &Version, new: &Version) -> bool {
    let (Version::Text(old), Version::Text(new)) = (old, new) else {
        return false;
    };
    let lines = old.lines().count() + new.lines().count();
    let changed: usize = LineDiff::new(old, new)
        .changes
        .iter()
        .map(|change| change.old.len() + change.new.len())
        .sum();
    lines > changed && 2 * (lines - changed) >= lines
}

/// The lines `new` adds and removes from `old`. A binary file has none.
fn line_counts(old: &Version, new: &Version) -> (usize, usize) {
    fn text(version: &Version) -> Option<&str> {
        match version {
            Version::Text(text) => Some(text),
            Version::Missing => Some(""),
            Version::Binary => None,
        }
    }
    let (Some(old), Some(new)) = (text(old), text(new)) else {
        return (0, 0);
    };
    let changes = LineDiff::new(old, new).changes;
    let counted = |side: fn(&crate::ChangedLines) -> usize| changes.iter().map(side).sum();
    (counted(|it| it.new.len()), counted(|it| it.old.len()))
}

/// A change at `path` with neither side changed yet.
fn unchanged(path: PathBuf) -> FileChange {
    FileChange {
        path,
        renamed_from: None,
        index: None,
        worktree: None,
        added: 0,
        removed: 0,
        symbols: Vec::new(),
    }
}

/// Where `file` was before its change.
pub(crate) fn old_path(file: &FileChange) -> &Path {
    file.renamed_from.as_deref().unwrap_or(&file.path)
}

/// The file at `path` in `tree`, or missing.
pub(crate) fn read(tree: &Tree, path: &Path) -> Version {
    tree.get(path).cloned().unwrap_or(Version::Missing)
}

/// Leaves `tree` with `version` at `path`, or nothing there, and returns what was.
pub(crate) fn set(tree: &mut Tree, path: &Path, version: Option<Version>) -> Option<Version> {
    match version {
        Some(version) => tree.insert(path.to_path_buf(), version),
        None => tree.remove(path),
    }
}

/// Git sorts paths by their bytes, so `a.rs` comes before `a/b.rs`.
pub(crate) fn git_order(path: &Path) -> &[u8] {
    path.as_os_str().as_encoded_bytes()
}

//! A `GitBackend` that answers from the sample repositories instead of running Git, and keeps
//! saved files, staging, commits, branches, stashes and what's been pushed and pulled in memory.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::SystemTime,
};

use anyhow::{Result, bail};
use gpui::SharedString;

use super::changes;
use crate::{
    Base, Branch, Changes, Checkout, Commit, FileChange, FileKey, FileOrigin, FileSource,
    FileStatus, FileVersions, FixtureGap, GitBackend, Merged, PROJECT_FILE, PROJECT_THEMES,
    RemoteBranch, Repository, Restore, Restored, Source, Stash, TomlFile, Trust, Upstream, Version,
    Worktree, WorktreeFiles, clock,
};

/// A value for each file a sample worktree has one for, by worktree and path.
type PerFile<T> = Mutex<HashMap<(PathBuf, PathBuf), T>>;

/// The pensive sample's `.pensive/project.toml`. The other samples have none.
pub(crate) const SAMPLE_PROJECT_FILE: &str = r#"[[run]]
name = "pensive"
command = "cargo run"

[[run]]
name = "demo"
command = "cargo run -p pensive --features demo -- --size 1280x800"

[[run]]
name = "mocks"
command = "cargo mocks"
"#;

const SAMPLE_THEME_FILE: &str = ".pensive/themes/team-dusk.toml";

/// A theme the pensive sample shares, in `SAMPLE_THEME_FILE`.
pub const SAMPLE_PROJECT_THEME: &str = r##"# The team's theme, shared in the repository.
extends = "pensive-dark"

[palette]
gray_1 = "#11131a"
gray_2 = "#161925"
gray_3 = "#1d2130"
blue = "#7aa2f7"
purple = "#bb9af7"
"##;

#[derive(Debug)]
pub struct FakeGit {
    /// The samples, with the branches created and checked out since.
    repositories: Mutex<Vec<Repository>>,
    /// Whether the main worktrees have the sample changes. Without them nothing has changed.
    sample_changes: bool,
    /// Files written in the main worktrees, over the samples.
    saved: PerFile<Version>,
    /// Files created in the main worktrees, which Git lists as untracked until a commit takes
    /// them, and only while they're on disk.
    created: Mutex<BTreeSet<(PathBuf, PathBuf)>>,
    /// Files staged or unstaged in the main worktrees, over the samples.
    staged: PerFile<bool>,
    /// Commits made in the main worktrees, newest first, over the samples'.
    commits: Mutex<HashMap<PathBuf, Vec<MadeCommit>>>,
    /// Each main worktree's uncommitted files since its last commit, in place of the samples'.
    uncommitted: Mutex<HashMap<PathBuf, Vec<FileChange>>>,
    /// Each repository's stashes by its root, newest first, with the files each set aside.
    stashes: Mutex<HashMap<PathBuf, Vec<MadeStash>>>,
    /// How many shas commits and stashes have been given, so no two share one.
    shas_made: AtomicUsize,
    /// The commits each main worktree has pushed, which its upstream then has.
    pushed: Mutex<HashMap<PathBuf, HashSet<SharedString>>>,
    /// Main worktrees pulled since their samples, which leaves them behind by nothing.
    pulled: Mutex<HashSet<PathBuf>>,
    /// Main worktrees whose sample merge was aborted or committed.
    merge_ended: Mutex<HashSet<PathBuf>>,
    /// Project ids kept in each repository's Git config, by its root.
    project_ids: Mutex<HashMap<PathBuf, String>>,
    /// Trust keys kept in each repository's Git config over the sample's, by its root. `None` is a
    /// config with none, as another repository put at the same path has.
    trust_keys: Mutex<HashMap<PathBuf, Option<String>>>,
    /// Roots whose Git config can't be written, as on a read-only mount.
    read_only: Mutex<HashSet<PathBuf>>,
    /// The read that fails, as Git does in a broken repository, if any.
    failing: Mutex<Option<FailingRead>>,
    /// The trust each worktree's changes, and each file's versions by its path, were last read
    /// with.
    read_with: Mutex<HashMap<(PathBuf, Option<PathBuf>), Trust>>,
}

/// A stash made in a main worktree, with the files it set aside and what each read as.
#[derive(Debug)]
struct MadeStash {
    stash: Stash,
    files: Vec<(FileChange, Version)>,
}

/// A read that [`FakeGit`] can fail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailingRead {
    /// Every worktree's changes.
    Changes,
    /// Both versions of every file.
    Versions,
}

/// A commit made in a main worktree, with each of its files' versions as committed.
#[derive(Debug)]
struct MadeCommit {
    commit: Commit,
    versions: Vec<FileVersions>,
}

impl Default for FakeGit {
    fn default() -> Self {
        Self {
            repositories: Mutex::new(
                super::repositories()
                    .into_iter()
                    .map(|(repository, _)| repository)
                    .collect(),
            ),
            sample_changes: true,
            saved: Mutex::default(),
            created: Mutex::default(),
            staged: Mutex::default(),
            commits: Mutex::default(),
            uncommitted: Mutex::default(),
            stashes: Mutex::default(),
            shas_made: AtomicUsize::default(),
            pushed: Mutex::default(),
            pulled: Mutex::default(),
            merge_ended: Mutex::default(),
            project_ids: Mutex::default(),
            trust_keys: Mutex::default(),
            read_only: Mutex::default(),
            failing: Mutex::default(),
            read_with: Mutex::default(),
        }
    }
}

impl FakeGit {
    /// The sample repositories with nothing changed in any of them.
    pub fn clean() -> Self {
        Self {
            sample_changes: false,
            ..Self::default()
        }
    }

    /// The sample repositories, where `read` fails until [`Self::fail`] says otherwise.
    pub fn failing(read: FailingRead) -> Self {
        Self {
            failing: Mutex::new(Some(read)),
            ..Self::default()
        }
    }

    /// Fails `read` from now on, or no read with `None`.
    pub fn fail(&self, read: Option<FailingRead>) {
        *self.failing.lock().expect("not poisoned") = read;
    }

    /// Puts another repository at `root`, as cloning into a folder the sample was deleted from
    /// does: same path and history, but a Git config without the sample's trust key.
    pub fn replace(&self, root: &Path) {
        self.trust_keys
            .lock()
            .expect("not poisoned")
            .insert(root.to_path_buf(), None);
    }

    /// Refuses to write the Git config of the repository at `root`, as a read-only mount does.
    pub fn make_read_only(&self, root: &Path) {
        self.read_only
            .lock()
            .expect("not poisoned")
            .insert(root.to_path_buf());
    }

    /// The trust the changes in `worktree` were last read with, or the versions of `file`.
    pub fn read_with(&self, worktree: &Path, file: Option<&Path>) -> Option<Trust> {
        let read = (worktree.to_path_buf(), file.map(Path::to_path_buf));
        self.read_with
            .lock()
            .expect("not poisoned")
            .get(&read)
            .copied()
    }

    fn note_read(&self, worktree: &Path, file: Option<&Path>, trust: Trust) {
        let read = (worktree.to_path_buf(), file.map(Path::to_path_buf));
        self.read_with
            .lock()
            .expect("not poisoned")
            .insert(read, trust);
    }

    /// Fails as Git does when `read` is the one failing.
    fn refuse(&self, read: FailingRead, worktree: &Path, command: &str) -> Result<()> {
        if *self.failing.lock().expect("not poisoned") == Some(read) {
            bail!(
                "`git {command}` failed in {}: fatal: unable to read tree \
                 4b825dc642cb6eb9a060e54bf8d69288fbee4904",
                worktree.display()
            );
        }
        Ok(())
    }

    fn sample_root(worktree: &Path, path: &Path) -> Result<()> {
        if changes::has_samples(worktree) {
            Ok(())
        } else {
            Err(FixtureGap(format!("{} has no sample versions", path.display())).into())
        }
    }

    /// The sample repository with a worktree at `path`, with the project id kept in its config.
    fn sample(&self, path: &Path) -> Result<Repository> {
        let mut repository = self
            .repositories
            .lock()
            .expect("not poisoned")
            .iter()
            .find(|repository| {
                repository
                    .worktrees
                    .iter()
                    .any(|worktree| worktree.path == path)
            })
            .cloned()
            .ok_or_else(|| {
                FixtureGap(format!("{} is not in a sample repository", path.display()))
            })?;
        repository.identity.id = self
            .project_ids
            .lock()
            .unwrap()
            .get(&repository.root)
            .cloned();
        if let Some(key) = self.trust_keys.lock().unwrap().get(&repository.root) {
            repository.trust_key = key.clone();
        }
        Ok(repository)
    }

    /// Adds a repository at `path` with nothing changed, its worktree on `branch` as of `when`,
    /// with `branches` and `remote_branches`, unless a sample is there already.
    fn make(
        &self,
        path: &Path,
        branch: SharedString,
        when: SystemTime,
        branches: Vec<Branch>,
        remote_branches: Vec<RemoteBranch>,
    ) -> Result<()> {
        let mut repositories = self.repositories.lock().expect("not poisoned");
        let taken = repositories.iter().any(|repository| {
            repository.root.starts_with(path)
                || repository
                    .worktrees
                    .iter()
                    .any(|it| it.path.starts_with(path))
        });
        if taken {
            bail!("{} already has files in it", path.display());
        }
        repositories.push(Repository {
            root: path.to_path_buf(),
            worktrees: vec![Worktree {
                path: path.to_path_buf(),
                branch: Some(branch),
                last_change: when,
            }],
            branches,
            remote_branches,
            identity: Default::default(),
            trust_key: None,
        });
        Ok(())
    }

    /// The files created in `worktree`, in order.
    fn created_in(&self, worktree: &Path) -> Vec<PathBuf> {
        let created: Vec<_> = (self.created.lock().expect("not poisoned"))
            .iter()
            .filter(|(created_in, _)| created_in == worktree)
            .map(|(_, path)| path.clone())
            .collect();
        // A stash sets a created file aside, and bringing it back puts it on disk again.
        let on_disk = |path: &PathBuf| {
            self.read_file(worktree, path)
                .is_ok_and(|version| version != Version::Missing)
        };
        created.into_iter().filter(on_disk).collect()
    }

    /// Lists the files created in `worktree` as untracked, unless a commit has taken them or
    /// they're listed already, as after a stash comes back.
    fn add_created(&self, worktree: &Path, changes: &mut Changes) {
        let untracked: Vec<_> = self
            .created_in(worktree)
            .into_iter()
            .filter(|path| self.last_commit_of(worktree, path).is_none())
            .filter(|path| changes.file(path).is_none())
            .collect();
        changes
            .uncommitted
            .extend(untracked.into_iter().map(|path| FileChange {
                path,
                renamed_from: None,
                index: None,
                worktree: Some(FileStatus::Untracked),
                added: 0,
                removed: 0,
                symbols: Vec::new(),
            }));
    }

    /// The newest commit made here that took the file at `path`, if any.
    fn last_commit_of(&self, worktree: &Path, path: &Path) -> Option<SharedString> {
        let commits = self.commits.lock().expect("not poisoned");
        let made = commits.get(worktree)?.iter();
        let mut made = made.map(|made| &made.commit);
        let commit = made.find(|commit| commit.files.iter().any(|file| file.path == path))?;
        Some(commit.sha.clone())
    }

    /// Leaves the file at `path` reading as `version`.
    fn saved_as(&self, worktree: &Path, path: &Path, version: Version) {
        let entry = (worktree.to_path_buf(), path.to_path_buf());
        self.saved
            .lock()
            .expect("not poisoned")
            .insert(entry, version);
    }

    /// A sha no commit or stash has had, starting with `prefix`.
    fn new_sha(&self, prefix: &str) -> SharedString {
        let made = self.shas_made.fetch_add(1, Ordering::Relaxed);
        format!("{prefix}{made:036x}").into()
    }

    /// Refuses, as Git does, to change branch, merge or stash while a merge or a conflict is left
    /// to finish.
    fn refuse_mid_merge(&self, worktree: &Path) -> Result<()> {
        let changes = self.changes(worktree, Trust::Trusted, 0, None)?;
        if changes.merging.is_some() || changes.conflicted_count() > 0 {
            bail!("a merge is left to finish");
        }
        Ok(())
    }

    fn end_merge(&self, worktree: &Path) {
        let ended = &mut self.merge_ended.lock().expect("not poisoned");
        ended.insert(worktree.to_path_buf());
    }

    /// Leaves `files` uncommitted in `worktree` in place of what was, staged as they say.
    fn leave_uncommitted(&self, worktree: &Path, files: Vec<FileChange>) {
        self.staged
            .lock()
            .expect("not poisoned")
            .retain(|(root, _), _| root != worktree);
        self.uncommitted
            .lock()
            .expect("not poisoned")
            .insert(worktree.to_path_buf(), files);
    }

    /// The versions of the file at `path` in the commit with `sha`, if it was made here, with
    /// its old version read at `old_path`.
    fn made_versions(
        &self,
        worktree: &Path,
        sha: &str,
        path: &Path,
        old_path: &Path,
    ) -> Option<FileVersions> {
        let commits = self.commits.lock().expect("not poisoned");
        let made = commits
            .get(worktree)?
            .iter()
            .find(|made| made.commit.sha == sha)?;
        let mut versions = made
            .versions
            .iter()
            .find(|versions| versions.new_source.path == path)?
            .clone();
        if versions.old_source.path != old_path {
            versions.old = Version::Missing;
            versions.old_source.path = old_path.to_path_buf();
        }
        Some(versions)
    }
}

impl GitBackend for FakeGit {
    fn repository(&self, path: &Path, _trust: Trust) -> Result<Repository> {
        self.sample(path)
    }

    fn set_project_id(&self, path: &Path, _trust: Trust, id: &str) -> Result<()> {
        let root = self.sample(path)?.root;
        self.project_ids.lock().unwrap().insert(root, id.into());
        Ok(())
    }

    fn make_trust_key(&self, path: &Path, _trust: Trust) -> Result<String> {
        let repository = self.sample(path)?;
        if let Some(key) = repository.trust_key {
            return Ok(key);
        }
        if self.read_only.lock().unwrap().contains(&repository.root) {
            bail!("could not lock config file: Read-only file system");
        }
        let key = format!("trust key made for {}", repository.root.display());
        self.trust_keys
            .lock()
            .unwrap()
            .insert(repository.root, Some(key.clone()));
        Ok(key)
    }

    /// The sample changes in a main worktree, as committed, staged, pushed and pulled since, and
    /// none in a linked worktree. A named base the repository has a branch for only changes the
    /// base's name, since each sample has one history.
    fn changes(
        &self,
        worktree: &Path,
        trust: Trust,
        earlier: usize,
        base: Option<&str>,
    ) -> Result<Changes> {
        let repository = self.sample(worktree)?;
        self.note_read(worktree, None, trust);
        self.refuse(FailingRead::Changes, worktree, "status --porcelain=v2 -z")?;
        let known = base.filter(|name| {
            let branches = repository.branches.iter();
            branches
                .map(|branch| &branch.name)
                .any(|branch| branch == name)
        });
        let unknown_base = base.filter(|_| known.is_none()).map(Into::into);
        let stashes = (self.stashes.lock().expect("not poisoned"))
            .get(&repository.root)
            .into_iter()
            .flatten()
            .map(|made| made.stash.clone())
            .collect();
        let samples = changes::changes_in(worktree).filter(|_| self.sample_changes);
        let uncommitted = self.uncommitted.lock().expect("not poisoned");
        let uncommitted = uncommitted.get(worktree).cloned();
        let Some(mut changes) = samples else {
            let mut changes = Changes {
                unknown_base,
                stashes,
                uncommitted: uncommitted.unwrap_or_default(),
                ..Changes::default()
            };
            self.add_created(worktree, &mut changes);
            return Ok(changes);
        };
        changes.unknown_base = unknown_base;
        changes.stashes = stashes;
        if let Some(name) = known {
            let checked_out = repository
                .worktrees
                .iter()
                .find(|checkout| checkout.path == worktree)
                .and_then(|checkout| checkout.branch.as_deref());
            changes.base = (checked_out != Some(name)).then(|| Base {
                branch: name.into(),
                named: true,
            });
        }
        changes.earlier.truncate(earlier);
        if let Some(made) = self.commits.lock().expect("not poisoned").get(worktree) {
            let made = made.iter().map(|made| made.commit.clone());
            changes.commits.splice(0..0, made);
        }
        if let Some(left) = uncommitted {
            changes.uncommitted = left;
        }
        self.add_created(worktree, &mut changes);
        if let Some(pushed) = self.pushed.lock().expect("not poisoned").get(worktree) {
            for commit in &mut changes.commits {
                commit.pushed |= pushed.contains(&commit.sha);
            }
            changes.upstream.get_or_insert(Upstream {
                remote: "origin".into(),
                behind: 0,
            });
        }
        if self.pulled.lock().expect("not poisoned").contains(worktree)
            && let Some(upstream) = &mut changes.upstream
        {
            upstream.behind = 0;
        }
        if self
            .merge_ended
            .lock()
            .expect("not poisoned")
            .contains(worktree)
        {
            changes.merging = None;
        }
        // Git lists an unstaged rename as its old path deleted and its new path untracked. This
        // keeps it one renamed file.
        for ((root, path), staged) in self.staged.lock().expect("not poisoned").iter() {
            if root == worktree {
                changes.set_staged(path, *staged);
            }
        }
        Ok(changes)
    }

    fn versions(
        &self,
        worktree: &Path,
        trust: Trust,
        key: &FileKey,
        renamed_from: Option<&Path>,
    ) -> Result<FileVersions> {
        Self::sample_root(worktree, &key.path)?;
        self.note_read(worktree, Some(&key.path), trust);
        let revision = match &key.source {
            Source::Commit(sha) => sha.as_ref(),
            Source::Uncommitted => "HEAD",
        };
        let show = format!("show {revision}:{}", key.path.display());
        self.refuse(FailingRead::Versions, worktree, &show)?;
        if key.source == Source::Uncommitted && self.created_in(worktree).contains(&key.path) {
            let (old, origin) = match self.last_commit_of(worktree, &key.path) {
                Some(sha) => {
                    let made = self.made_versions(worktree, &sha, &key.path, &key.path);
                    (
                        made.map_or(Version::Missing, |made| made.new),
                        Some(sha.to_string()),
                    )
                }
                None => {
                    let changes = self.changes(worktree, trust, 0, None)?;
                    let newest = changes.commits.first();
                    (
                        Version::Missing,
                        newest.map(|commit| commit.sha.to_string()),
                    )
                }
            };
            return Ok(FileVersions {
                old,
                new: self.read_file(worktree, &key.path)?,
                old_source: FileSource {
                    path: renamed_from.unwrap_or(&key.path).to_path_buf(),
                    origin: FileOrigin::Commit(origin),
                },
                new_source: FileSource {
                    path: key.path.clone(),
                    origin: FileOrigin::Worktree,
                },
            });
        }
        if let Source::Commit(sha) = &key.source {
            let old_path = renamed_from.unwrap_or(&key.path);
            if let Some(versions) = self.made_versions(worktree, sha, &key.path, old_path) {
                return Ok(versions);
            }
        }
        let mut versions = changes::versions(worktree, key, renamed_from)
            .ok_or_else(|| FixtureGap(format!("{} has no sample versions", key.path.display())))?;
        if key.source == Source::Uncommitted {
            versions.new = self.read_file(worktree, &key.path)?;
        }
        Ok(versions)
    }

    /// Pensive's sample tree, or else the files the worktree's samples leave on disk.
    fn files(&self, worktree: &Path, _trust: Trust) -> Result<WorktreeFiles> {
        self.sample(worktree)?;
        let mut files = if worktree == Path::new(super::PENSIVE_ROOT) {
            super::worktree_files()
        } else {
            WorktreeFiles {
                files: changes::on_disk(worktree),
                ..WorktreeFiles::default()
            }
        };
        files.files.extend(self.created_in(worktree));
        Ok(files)
    }

    /// A saved file, or what stashing left, or else the sample's new version, or else missing.
    fn read_file(&self, worktree: &Path, path: &Path) -> Result<Version> {
        let entry = (worktree.to_path_buf(), path.to_path_buf());
        let saved = self
            .saved
            .lock()
            .expect("not poisoned")
            .get(&entry)
            .cloned();
        if path == Path::new(PROJECT_FILE) {
            self.sample(worktree)?;
            return Ok(match saved {
                Some(version) => version,
                None if worktree == Path::new(super::PENSIVE_ROOT) => {
                    Version::Text(SAMPLE_PROJECT_FILE.into())
                }
                None => Version::Missing,
            });
        }
        Self::sample_root(worktree, path)?;
        if let Some(version) = saved {
            return Ok(version);
        }
        if worktree == Path::new(super::PENSIVE_ROOT) && path == Path::new(SAMPLE_THEME_FILE) {
            return Ok(Version::Text(SAMPLE_PROJECT_THEME.into()));
        }
        let key = FileKey {
            source: Source::Uncommitted,
            path: path.to_path_buf(),
        };
        Ok(changes::versions(worktree, &key, None)
            .map_or(Version::Missing, |versions| versions.new))
    }

    /// The files saved in `folder`, and the pensive sample's shared theme unless it was saved over.
    fn toml_files(&self, worktree: &Path, folder: &Path) -> Result<Vec<TomlFile>> {
        self.sample(worktree)?;
        let saved = self.saved.lock().expect("not poisoned");
        let mut files: BTreeMap<String, String> = saved
            .iter()
            .filter(|((saved_in, path), _)| saved_in == worktree && path.parent() == Some(folder))
            .filter_map(|((_, path), version)| {
                let Version::Text(text) = version else {
                    return None;
                };
                let name = path.file_name()?.to_str()?.strip_suffix(".toml")?;
                Some((name.to_owned(), text.clone()))
            })
            .collect();
        if worktree == Path::new(super::PENSIVE_ROOT) && folder == Path::new(PROJECT_THEMES) {
            files
                .entry("team-dusk".into())
                .or_insert_with(|| SAMPLE_PROJECT_THEME.into());
        }
        Ok(files
            .into_iter()
            .map(|(name, text)| TomlFile::new(name, text))
            .collect())
    }

    fn write_file(&self, worktree: &Path, path: &Path, text: &str) -> Result<()> {
        Self::sample_root(worktree, path)?;
        self.saved_as(worktree, path, Version::Text(text.to_owned()));
        Ok(())
    }

    fn create_file(&self, worktree: &Path, path: &Path) -> Result<()> {
        let listed = self.files(worktree, Trust::Trusted)?.files;
        // A file or folder at the path, or a file where a folder on the way would go.
        let taken = listed
            .iter()
            .any(|file| file.starts_with(path) || path.starts_with(file));
        if taken || self.read_file(worktree, path)? != Version::Missing {
            bail!("{} already exists", path.display());
        }
        self.write_file(worktree, path, "")?;
        self.created
            .lock()
            .expect("not poisoned")
            .insert((worktree.to_path_buf(), path.to_path_buf()));
        Ok(())
    }

    fn set_staged(
        &self,
        worktree: &Path,
        trust: Trust,
        paths: &[PathBuf],
        staged: bool,
    ) -> Result<()> {
        trust.allow_write()?;
        let mut staging = self.staged.lock().expect("not poisoned");
        for path in paths {
            Self::sample_root(worktree, path)?;
            staging.insert((worktree.to_path_buf(), path.clone()), staged);
        }
        Ok(())
    }

    /// Moves what's staged into a new commit, newest of the branch's. A partly staged file stays
    /// uncommitted with its unstaged part, though its old version is still the samples'.
    fn commit(&self, worktree: &Path, trust: Trust, message: &str) -> Result<()> {
        trust.allow_write()?;
        let changes = self.changes(worktree, trust, 0, None)?;
        if changes.uncommitted.iter().any(FileChange::is_conflicted) {
            bail!("a conflict is left to resolve");
        }
        let message = message.trim();
        let (title, description) = message.split_once('\n').unwrap_or((message, ""));
        if title.trim().is_empty() {
            bail!("the commit message is empty");
        }
        let staged: Vec<FileChange> = changes
            .uncommitted
            .iter()
            .filter(|file| file.index.is_some())
            .map(|file| FileChange {
                worktree: None,
                ..file.clone()
            })
            .collect();
        // Git commits a merge whose files all match the branch's.
        if staged.is_empty() && changes.merging.is_none() {
            bail!("nothing is staged");
        }
        let sha = self.new_sha("fa4e");
        let versions = staged
            .iter()
            .map(|file| {
                let key = FileKey {
                    source: Source::Uncommitted,
                    path: file.path.clone(),
                };
                let mut versions =
                    self.versions(worktree, Trust::Trusted, &key, file.renamed_from.as_deref())?;
                versions.new_source.origin = FileOrigin::Commit(Some(sha.to_string()));
                Ok(versions)
            })
            .collect::<Result<_>>()?;
        let description = description.trim();
        let commit = Commit {
            sha,
            title: title.trim().to_owned().into(),
            description: (!description.is_empty())
                .then(|| SharedString::from(description.to_owned())),
            pushed: false,
            files: staged.into(),
        };
        let left = changes
            .uncommitted
            .into_iter()
            .filter(|file| file.worktree.is_some())
            .map(|file| FileChange {
                index: None,
                ..file
            })
            .collect();
        let worktree = worktree.to_path_buf();
        self.commits
            .lock()
            .expect("not poisoned")
            .entry(worktree.clone())
            .or_default()
            .insert(0, MadeCommit { commit, versions });
        self.leave_uncommitted(&worktree, left);
        self.end_merge(&worktree);
        Ok(())
    }

    /// The samples' remotes have nothing new.
    fn fetch(&self, worktree: &Path, trust: Trust) -> Result<()> {
        trust.allow_write()?;
        self.sample(worktree).map(drop)
    }

    fn pull(&self, worktree: &Path, trust: Trust) -> Result<()> {
        trust.allow_write()?;
        self.refuse_mid_merge(worktree)?;
        let changes = self.changes(worktree, trust, 0, None)?;
        if changes.upstream.is_none() {
            bail!("the branch has no upstream to pull from");
        }
        self.pulled
            .lock()
            .expect("not poisoned")
            .insert(worktree.to_path_buf());
        Ok(())
    }

    fn push(&self, worktree: &Path, trust: Trust) -> Result<()> {
        trust.allow_write()?;
        let changes = self.changes(worktree, trust, 0, None)?;
        self.pushed
            .lock()
            .expect("not poisoned")
            .entry(worktree.to_path_buf())
            .or_default()
            .extend(changes.commits.into_iter().map(|commit| commit.sha));
        Ok(())
    }

    /// The worktree keeps its sample changes whichever branch it's on.
    fn check_out(&self, worktree: &Path, trust: Trust, checkout: &Checkout) -> Result<()> {
        trust.allow_write()?;
        self.refuse_mid_merge(worktree)?;
        let mut repositories = self.repositories.lock().expect("not poisoned");
        let repository = sample_mut(&mut repositories, worktree)?;
        let here = repository
            .worktrees
            .iter()
            .position(|it| it.path == worktree);
        let here = here.expect("the sample has the worktree");
        let branch = repository.branch_for(checkout, worktree, true)?;
        repository.worktrees[here].branch = Some(branch);
        Ok(())
    }

    /// The samples share one history, so a merge has nothing to bring in.
    fn merge(&self, worktree: &Path, trust: Trust, branch: &str) -> Result<Merged> {
        trust.allow_write()?;
        self.refuse_mid_merge(worktree)?;
        let repository = self.sample(worktree)?;
        let mut local = repository.branches.iter();
        let mut remote = repository.remote_branches.iter();
        if !local.any(|it| it.name == branch) && !remote.any(|it| it.full_name() == branch) {
            bail!("merge: {branch} - not something we can merge");
        }
        Ok(Merged::Done)
    }

    /// Drops the sample merge's conflicted files, as if they came with it.
    fn abort_merge(&self, worktree: &Path, trust: Trust) -> Result<()> {
        trust.allow_write()?;
        let changes = self.changes(worktree, trust, 0, None)?;
        if changes.merging.is_none() {
            bail!("there is no merge to abort (MERGE_HEAD missing)");
        }
        let left = changes.uncommitted.into_iter();
        let left = left.filter(|file| !file.is_conflicted()).collect();
        self.leave_uncommitted(worktree, left);
        self.end_merge(worktree);
        Ok(())
    }

    /// The new worktree has none of the sample changes.
    fn add_worktree(
        &self,
        worktree: &Path,
        trust: Trust,
        folder: &Path,
        checkout: &Checkout,
    ) -> Result<PathBuf> {
        trust.allow_write()?;
        let mut repositories = self.repositories.lock().expect("not poisoned");
        let repository = sample_mut(&mut repositories, worktree)?;
        if repository.worktrees.iter().any(|it| it.path == folder) {
            bail!("{} already exists and has files in it", folder.display());
        }
        let branch = repository.branch_for(checkout, worktree, false)?;
        let last_change = repository.branch_commit(&branch);
        repository.worktrees.push(Worktree {
            path: folder.to_path_buf(),
            branch: Some(branch),
            last_change,
        });
        Ok(folder.to_path_buf())
    }

    fn stash(&self, worktree: &Path, trust: Trust, message: &str) -> Result<()> {
        trust.allow_write()?;
        self.refuse_mid_merge(worktree)?;
        let repository = self.sample(worktree)?;
        let files = self.changes(worktree, trust, 0, None)?.uncommitted;
        if files.is_empty() {
            bail!("there are no changes to stash");
        }
        let files = files
            .into_iter()
            .map(|file| {
                let key = FileKey {
                    source: Source::Uncommitted,
                    path: file.path.clone(),
                };
                let versions = self.versions(worktree, trust, &key, None)?;
                self.saved_as(worktree, &file.path, versions.old);
                Ok((file, versions.new))
            })
            .collect::<Result<_>>()?;
        let branch = repository.worktrees.iter().find(|it| it.path == worktree);
        let stash = Stash {
            sha: self.new_sha("57a5"),
            branch: branch.and_then(|it| it.branch.clone()),
            message: message.to_owned().into(),
            made: crate::clock::now(),
        };
        self.stashes
            .lock()
            .expect("not poisoned")
            .entry(repository.root)
            .or_default()
            .insert(0, MadeStash { stash, files });
        self.leave_uncommitted(worktree, Vec::new());
        Ok(())
    }

    /// Never conflicts, and refuses when a file it brings back is uncommitted.
    fn restore_stash(
        &self,
        worktree: &Path,
        trust: Trust,
        sha: &str,
        restore: Restore,
    ) -> Result<Restored> {
        trust.allow_write()?;
        self.refuse_mid_merge(worktree)?;
        let root = self.sample(worktree)?.root;
        let mut uncommitted = self.changes(worktree, trust, 0, None)?.uncommitted;
        let mut stashes = self.stashes.lock().expect("not poisoned");
        let stashes = stashes.entry(root).or_default();
        let Some(index) = stashes.iter().position(|made| made.stash.sha == sha) else {
            bail!("there's no stash {sha}");
        };
        let files = &stashes[index].files;
        let uncommitted_too =
            |(file, _): &&(FileChange, Version)| uncommitted.iter().any(|it| it.path == file.path);
        if let Some((file, _)) = files.iter().find(uncommitted_too) {
            bail!("{} would be overwritten", file.path.display());
        }
        for (file, version) in files {
            self.saved_as(worktree, &file.path, version.clone());
            uncommitted.push(file.clone());
        }
        if restore == Restore::Pop {
            stashes.remove(index);
        }
        self.leave_uncommitted(worktree, uncommitted);
        Ok(Restored::Clean)
    }

    fn drop_stash(&self, worktree: &Path, trust: Trust, sha: &str) -> Result<()> {
        trust.allow_write()?;
        let root = self.sample(worktree)?.root;
        let mut stashes = self.stashes.lock().expect("not poisoned");
        let stashes = stashes.entry(root).or_default();
        let before = stashes.len();
        stashes.retain(|made| made.stash.sha != sha);
        if stashes.len() == before {
            bail!("there's no stash {sha}");
        }
        Ok(())
    }

    /// A clone of a sample, named by one of its worktrees' paths, is on that worktree's branch.
    /// Any other clone is on main, as of now. Either has its branch on origin too. Neither has
    /// files or changes.
    fn clone_repository(&self, url: &str, path: &Path) -> Result<()> {
        let worktree = self.sample(Path::new(url)).ok().and_then(|sample| {
            let mut worktrees = sample.worktrees.into_iter();
            worktrees.find(|worktree| worktree.path == Path::new(url))
        });
        let (branch, when) = worktree
            .and_then(|worktree| Some((worktree.branch?, worktree.last_change)))
            .unwrap_or_else(|| ("main".into(), clock::now()));
        let branch_at = |name: String| Branch {
            name: name.into(),
            last_commit: when,
        };
        let branches = vec![branch_at(branch.to_string())];
        let remote = vec![RemoteBranch::new("origin", &branch, when)];
        self.make(path, branch, when, branches, remote)
    }

    /// As Git makes one: on main, with no commits, so no branches yet.
    fn init(&self, path: &Path) -> Result<()> {
        let when = SystemTime::UNIX_EPOCH;
        self.make(path, "main".into(), when, Vec::new(), Vec::new())
    }
}

/// The sample repository with a worktree at `worktree`.
fn sample_mut<'a>(
    repositories: &'a mut [Repository],
    worktree: &Path,
) -> Result<&'a mut Repository> {
    repositories
        .iter_mut()
        .find(|repository| repository.worktrees.iter().any(|it| it.path == worktree))
        .ok_or_else(|| FixtureGap(format!("{} has no sample", worktree.display())).into())
}

impl Repository {
    /// The branch `checkout` checks out, run in the worktree at `here`, created if it's new, and
    /// refused as Git refuses it. A branch checked out `here` is only free when `replacing` it.
    fn branch_for(
        &mut self,
        checkout: &Checkout,
        here: &Path,
        replacing: bool,
    ) -> Result<SharedString> {
        let name = checkout.branch();
        let known = |branches: &[Branch], name: &str| branches.iter().any(|it| it.name == name);
        if let Checkout::Existing(_) = checkout {
            if !known(&self.branches, name) {
                bail!("there's no branch named {name}");
            }
            if let Some(other) = self.checked_out(name)
                && (!replacing || other != here)
            {
                bail!("{name} is checked out at {}", other.display());
            }
            return Ok(name.clone());
        }
        if name.is_empty() || name.contains(char::is_whitespace) {
            bail!("{name:?} isn't a valid branch name");
        }
        if known(&self.branches, name) {
            bail!("a branch named {name} already exists");
        }
        let last_commit = match checkout {
            Checkout::NewFrom { start, .. } => {
                let mut remote = self.remote_branches.iter();
                if !known(&self.branches, start) && !remote.any(|it| it.full_name() == start) {
                    bail!("there's no branch named {start}");
                }
                self.branch_commit(start)
            }
            _ => {
                let here = self.worktrees.iter().find(|it| it.path == here);
                here.map_or(SystemTime::UNIX_EPOCH, |here| here.last_change)
            }
        };
        self.branches.push(Branch {
            name: name.clone(),
            last_commit,
        });
        Ok(name.clone())
    }

    /// When the local or remote branch `name` was last committed to, or the epoch for none.
    fn branch_commit(&self, name: &str) -> SystemTime {
        let local = self.branches.iter().map(|it| (&it.name, it.last_commit));
        let remote = self.remote_branches.iter();
        let remote = remote.map(|it| (it.full_name(), it.last_commit));
        let mut branches = local.chain(remote);
        let branch = branches.find(|(branch, _)| *branch == name);
        branch.map_or(SystemTime::UNIX_EPOCH, |(_, last_commit)| last_commit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        FileStatus,
        fixtures::{PENSIVE_ROOT, contract, repositories},
    };

    const HARBOR_ROOT: &str = "~/code/harbor";
    const PENSIVE_LINKED: &str = "~/Projects/pensive-wt/gutter-icons";

    fn roots() -> Vec<PathBuf> {
        repositories()
            .into_iter()
            .map(|(repository, _)| repository.root)
            .collect()
    }

    #[test]
    fn keeps_the_git_contract() {
        contract::git(&FakeGit::default(), Path::new(PENSIVE_ROOT));
    }

    #[test]
    fn keeps_the_git_contract_mid_merge() {
        contract::git(&FakeGit::default(), Path::new(HARBOR_ROOT));
    }

    #[test]
    fn every_sample_project_has_changes_with_versions() {
        let git = FakeGit::default();
        for root in roots() {
            let changes = git.changes(&root, Trust::Trusted, 0, None).unwrap();
            let name = root.display();
            assert!(!changes.uncommitted.is_empty(), "{name} has no files");
            assert!(!changes.commits.is_empty(), "{name} has no commits");
            let uncommitted = changes
                .uncommitted
                .iter()
                .map(|file| (Source::Uncommitted, file));
            let committed = changes.commits.iter().flat_map(|commit| {
                let source = Source::Commit(commit.sha.clone());
                commit.files.iter().map(move |file| (source.clone(), file))
            });
            for (source, file) in uncommitted.chain(committed) {
                let key = FileKey {
                    source,
                    path: file.path.clone(),
                };
                git.versions(&root, Trust::Trusted, &key, file.renamed_from.as_deref())
                    .unwrap();
            }
        }
    }

    #[test]
    fn a_stash_pops_into_a_linked_worktree() {
        let git = FakeGit::default();
        let (main, linked) = (Path::new(PENSIVE_ROOT), Path::new(PENSIVE_LINKED));
        let paths = |worktree| -> Vec<PathBuf> {
            let changes = git.changes(worktree, Trust::Trusted, 0, None).unwrap();
            changes
                .uncommitted
                .into_iter()
                .map(|file| file.path)
                .collect()
        };
        let stashed = paths(main);
        git.stash(main, Trust::Trusted, "moved").unwrap();
        let sha = git
            .changes(linked, Trust::Trusted, 0, None)
            .unwrap()
            .stashes[0]
            .sha
            .clone();

        git.restore_stash(linked, Trust::Trusted, &sha, Restore::Pop)
            .unwrap();
        assert_eq!(paths(linked), stashed);
    }

    #[test]
    fn the_mid_merge_sample_has_a_rename_and_a_conflict() {
        let changes = FakeGit::default()
            .changes(Path::new(HARBOR_ROOT), Trust::Trusted, 0, None)
            .unwrap();
        let has = |status| {
            changes
                .uncommitted
                .iter()
                .any(|file| file.status() == status)
        };
        assert!(has(FileStatus::Renamed));
        assert!(has(FileStatus::Conflicted));
    }
}

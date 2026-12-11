//! A `GitBackend` that keeps each sample worktree's files, index and HEAD in memory, starting from
//! the samples, along with the repositories' branches and stashes.

mod leftovers;
mod removal;
mod worktree;

use std::{
    collections::HashMap,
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
use super::states::State;
use crate::{
    Base, Branch, Changes, Checkout, ConflictSides, FileKey, FileSource, FileVersions, FixtureGap,
    GitBackend, InProgress, Loss, Merged, Prompts, Rebasing, Reconcile, RemoteBranch, Repository,
    Restore, Restored, Source, Stash, TomlFile, Tracking, Trust, Unmerged, Upstream, Version,
    Worktree, WorktreeFiles, clock,
};
use worktree::git_order;
pub(super) use worktree::{Described, FakeWorktree, Recorded, SetAside, set};

/// The tarkka sample's `.tarkka/project.toml`. The other samples have none.
pub(crate) const SAMPLE_PROJECT_FILE: &str = r#"[[run]]
name = "tarkka"
command = "cargo run"

[[run]]
name = "demo"
command = "cargo run -p tarkka --features demo -- --size 1280x800"

[[run]]
name = "mocks"
command = "cargo mocks"
"#;

pub(super) const SAMPLE_THEME_FILE: &str = ".tarkka/themes/team-dusk.toml";

/// A theme the tarkka sample shares, in `SAMPLE_THEME_FILE`.
pub const SAMPLE_PROJECT_THEME: &str = r##"# The team's theme, shared in the repository.
extends = "tarkka-dark"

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
    /// Each worktree's files, index and HEAD, by its path.
    worktrees: Mutex<HashMap<PathBuf, FakeWorktree>>,
    /// Each repository's stashes by its root, newest first, with the files each set aside.
    stashes: Mutex<HashMap<PathBuf, Vec<MadeStash>>>,
    /// How many shas commits and stashes have been given, so no two share one.
    shas_made: AtomicUsize,
    /// Project ids kept in each repository's Git config, by its root.
    project_ids: Mutex<HashMap<PathBuf, String>>,
    /// Trust keys kept in each repository's Git config over the sample's, by its root. `None` is a
    /// config with none, as another repository put at the same path has.
    trust_keys: Mutex<HashMap<PathBuf, Option<String>>>,
    /// The read that fails, as Git does in a broken repository, if any.
    failing: Mutex<Option<FailingRead>>,
    /// The write Git refuses, as a remote that's ahead refuses a push, if any.
    refusing: Mutex<Option<RefusedWrite>>,
    /// The trust each worktree's changes, and each file's versions by its path, were last read
    /// with.
    read_with: Mutex<HashMap<(PathBuf, Option<PathBuf>), Trust>>,
    /// Each fetch, pull and push, in the order they ran.
    reached_remote: Mutex<Vec<RemoteCall>>,
    /// What each branch's base lacks of it, apart from its worktree's commits.
    lacked: Mutex<removal::Lacked>,
}

/// A call to [`FakeGit`] that talks to a remote.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteCall {
    Fetch(Prompts),
    Pull,
    Push,
}

/// A write that [`FakeGit`] can refuse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefusedWrite {
    /// As when the remote wants a password Git may not ask for.
    Fetch,
    Push,
    Stash,
    /// Keeping a trust key, as on a read-only mount.
    TrustKey,
}

/// A stash made in a worktree, with the files it set aside.
#[derive(Debug)]
struct MadeStash {
    stash: Stash,
    files: Vec<SetAside>,
}

/// A read that [`FakeGit`] can fail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailingRead {
    /// Every worktree's changes.
    Changes,
    /// Both versions of every file.
    Versions,
}

impl Default for FakeGit {
    fn default() -> Self {
        Self::with_samples(true)
    }
}

impl FakeGit {
    /// The sample repositories with nothing changed in any of them.
    pub fn clean() -> Self {
        Self::with_samples(false)
    }

    /// The sample repositories, where `read` fails until [`Self::fail`] says otherwise.
    pub fn failing(read: FailingRead) -> Self {
        Self {
            failing: Mutex::new(Some(read)),
            ..Self::default()
        }
    }

    /// The sample repositories, each main worktree with its sample changes when `changed` says so.
    fn with_samples(changed: bool) -> Self {
        let repositories: Vec<_> = super::repositories()
            .into_iter()
            .map(|(repository, _)| repository)
            .collect();
        let worktrees = repositories
            .iter()
            .flat_map(|repository| &repository.worktrees)
            .map(|worktree| {
                let path = worktree.path.clone();
                let state = changes::worktree(&path, changed).unwrap_or_default();
                (path, state)
            })
            .collect();
        Self {
            repositories: Mutex::new(repositories),
            worktrees: Mutex::new(worktrees),
            stashes: Mutex::default(),
            shas_made: AtomicUsize::default(),
            project_ids: Mutex::default(),
            trust_keys: Mutex::default(),
            failing: Mutex::default(),
            refusing: Mutex::default(),
            read_with: Mutex::default(),
            reached_remote: Mutex::default(),
            lacked: Mutex::new(removal::sample_lacked()),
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

    /// Refuses `write` from now on, or no write with `None`.
    pub fn refuse_writes(&self, write: Option<RefusedWrite>) {
        *self.refusing.lock().expect("not poisoned") = write;
    }

    /// Fails as Git does when `write` is the one refused.
    fn refuse_write(&self, write: RefusedWrite, worktree: &Path) -> Result<()> {
        if *self.refusing.lock().expect("not poisoned") != Some(write) {
            return Ok(());
        }
        let worktree = worktree.display();
        match write {
            RefusedWrite::Fetch => bail!(
                "`git fetch --quiet` failed in {worktree}: fatal: could not read Username for \
                 'https://github.com': terminal prompts disabled"
            ),
            RefusedWrite::Push => {
                bail!("`git push --quiet` failed in {worktree}: ! [rejected] (fetch first)")
            }
            RefusedWrite::Stash => bail!(
                "`git stash push --include-untracked` failed in {worktree}: \
                 error: could not write index"
            ),
            RefusedWrite::TrustKey => bail!(
                "`git config --local tarkka.trust` failed in {worktree}: \
                 error: could not lock config file .git/config: Read-only file system"
            ),
        }
    }

    /// The trust the changes in `worktree` were last read with, or the versions of `file`.
    /// Each fetch, pull and push so far, in the order they ran.
    pub fn reached_remote(&self) -> Vec<RemoteCall> {
        self.reached_remote.lock().expect("not poisoned").clone()
    }

    fn reach_remote(&self, call: RemoteCall) {
        self.reached_remote.lock().expect("not poisoned").push(call);
    }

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

    /// Leaves the worktree at `worktree` partway through `rebasing`, as a pull that rebases and
    /// stops on a conflict does. Its files stay as they are, conflicted ones too.
    pub fn start_rebase(&self, worktree: &Path, rebasing: Rebasing) {
        let started = self.in_worktree(worktree, |state| {
            state.before_rebase = Some(state.head.clone());
            state.in_progress = Some(InProgress::Rebase(rebasing));
            Ok(())
        });
        started.expect("a sample worktree");
    }

    /// Runs `run` on the files, index and HEAD of the worktree at `path`.
    fn in_worktree<T>(
        &self,
        path: &Path,
        run: impl FnOnce(&mut FakeWorktree) -> Result<T>,
    ) -> Result<T> {
        let mut worktrees = self.worktrees.lock().expect("not poisoned");
        let state = worktrees.get_mut(path).ok_or_else(|| {
            FixtureGap(format!("{} is not in a sample repository", path.display()))
        })?;
        run(state)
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

    /// Adds a repository at `path` with nothing in it, its worktree on `branch` as of `when`,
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
                uncommitted: 0,
                commits_only_here: 0,
            }],
            branches,
            remote_branches,
            identity: Default::default(),
            trust_key: None,
        });
        self.add_empty(path);
        Ok(())
    }

    /// Whether `folder` is one of `repository`'s worktrees, or a folder in one with files in it.
    fn has_files(&self, repository: &Repository, folder: &Path) -> bool {
        let worktrees = self.worktrees.lock().expect("not poisoned");
        repository.worktrees.iter().any(|worktree| {
            let Ok(inside) = folder.strip_prefix(&worktree.path) else {
                return false;
            };
            let state = worktrees.get(&worktree.path);
            let mut files = state.into_iter().flat_map(|state| state.disk.keys());
            inside.as_os_str().is_empty() || files.any(|file| file.starts_with(inside))
        })
    }

    /// A repository at `~/code/states` with its worktree in `state`, as the table of states has
    /// it, with branches `main` and `side`.
    pub fn in_state(state: State) -> (Self, PathBuf) {
        let git = Self::clean();
        let root = PathBuf::from("~/code/states");
        let branch = |name: &str| Branch {
            name: name.to_owned().into(),
            last_commit: SystemTime::UNIX_EPOCH,
            upstream: None,
        };
        let branches = vec![branch("main"), branch("side")];
        let when = SystemTime::UNIX_EPOCH;
        git.make(&root, "main".into(), when, branches, Vec::new())
            .expect("nothing is at the path");
        // Git detaches HEAD for as long as a rebase runs.
        if matches!(
            state,
            State::Detached | State::RebaseStopped | State::RebaseResolved
        ) {
            let mut repositories = git.repositories.lock().expect("not poisoned");
            let made = repositories.last_mut().expect("the repository was made");
            made.worktrees[0].branch = None;
        }
        let (worktree, stashes) = state.seed();
        git.worktrees
            .lock()
            .expect("not poisoned")
            .insert(root.clone(), worktree);
        let stashes = stashes.into_iter().map(|(message, files)| MadeStash {
            stash: Stash {
                sha: git.new_sha("57a5"),
                branch: Some("main".into()),
                message: message.into(),
                made: when,
            },
            files,
        });
        let stashes = stashes.collect();
        git.stashes
            .lock()
            .expect("not poisoned")
            .insert(root.clone(), stashes);
        (git, root)
    }

    /// Keeps a worktree at `path` with no files and no commits.
    fn add_empty(&self, path: &Path) {
        let mut worktrees = self.worktrees.lock().expect("not poisoned");
        worktrees.insert(path.to_path_buf(), FakeWorktree::default());
    }

    /// A sha no commit or stash has had, starting with `prefix`.
    fn new_sha(&self, prefix: &str) -> SharedString {
        let made = self.shas_made.fetch_add(1, Ordering::Relaxed);
        format!("{prefix}{made:036x}").into()
    }

    /// Refuses as Git does, saying why it's `refused`, unless the worktree's changes say it
    /// `allows` this.
    fn refuse_unless(
        &self,
        worktree: &Path,
        allows: fn(&Changes) -> bool,
        refused: &str,
    ) -> Result<()> {
        if !self.in_worktree(worktree, |state| Ok(allows(&state.changes(0))))? {
            bail!("{refused}");
        }
        Ok(())
    }
}

impl GitBackend for FakeGit {
    /// A checked-out branch compares with its upstream as its worktree's changes say, and each
    /// worktree counts the uncommitted files its changes list. A detached head's commits are on
    /// no branch.
    fn repository(&self, path: &Path, _trust: Trust) -> Result<Repository> {
        let mut repository = self.sample(path)?;
        let states = self.worktrees.lock().expect("not poisoned");
        for worktree in &mut repository.worktrees {
            let Some(state) = states.get(&worktree.path) else {
                continue;
            };
            worktree.uncommitted = state.changes(0).uncommitted.len();
            if worktree.branch.is_none() {
                worktree.commits_only_here = state.commits.len();
            }
            let mut branches = repository.branches.iter_mut();
            let name = worktree.branch.as_ref();
            if let Some(branch) = branches.find(|it| Some(&it.name) == name) {
                branch.upstream = state.tracking();
            }
        }
        Ok(repository)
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
        self.refuse_write(RefusedWrite::TrustKey, &repository.root)?;
        let key = format!("trust key made for {}", repository.root.display());
        self.trust_keys
            .lock()
            .unwrap()
            .insert(repository.root, Some(key.clone()));
        Ok(key)
    }

    /// A named base the repository has a branch for only changes the base's name, since each
    /// sample has one history.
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
        let mut changes = self.in_worktree(worktree, |state| Ok(state.changes(earlier)))?;
        let known = base.filter(|name| {
            let branches = repository.branches.iter();
            branches
                .map(|branch| &branch.name)
                .any(|branch| branch == name)
        });
        changes.unknown_base = base.filter(|_| known.is_none()).map(Into::into);
        if let Some(name) = known
            && changes.base.is_some()
        {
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
        changes.stashes = (self.stashes.lock().expect("not poisoned"))
            .get(&repository.root)
            .into_iter()
            .flatten()
            .map(|made| made.stash.clone())
            .collect();
        Ok(changes)
    }

    fn versions(
        &self,
        worktree: &Path,
        trust: Trust,
        key: &FileKey,
        renamed_from: Option<&Path>,
    ) -> Result<FileVersions> {
        self.note_read(worktree, Some(&key.path), trust);
        let revision = match &key.source {
            Source::Commit(sha) => sha.as_ref(),
            Source::Uncommitted => "HEAD",
        };
        let show = format!("show {revision}:{}", key.path.display());
        self.refuse(FailingRead::Versions, worktree, &show)?;
        let from = renamed_from.unwrap_or(&key.path);
        let editor_sample = changes::editor_sample(worktree, &key.path);
        let versions = self.in_worktree(worktree, |state| {
            let Some((old, new)) = editor_sample else {
                return Ok(state.versions(key, from));
            };
            let Some((old_origin, new_origin)) = state.origins(&key.source) else {
                return Ok(None);
            };
            let mut versions = FileVersions {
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
            };
            if let (Source::Uncommitted, Some(saved)) = (&key.source, state.disk.get(&key.path)) {
                versions.new = saved.clone();
            }
            Ok(Some(versions))
        })?;
        versions.ok_or_else(|| {
            FixtureGap(format!("{} has no sample versions", key.path.display())).into()
        })
    }

    fn conflict_sides(&self, worktree: &Path, trust: Trust, path: &Path) -> Result<ConflictSides> {
        self.note_read(worktree, Some(path), trust);
        self.in_worktree(worktree, |state| {
            let Some(theirs) = state.conflicts.get(path) else {
                bail!("{} has no conflict in the index", path.display());
            };
            let ours = state.head.get(path).cloned();
            Ok(ConflictSides {
                ours: ours.unwrap_or(Version::Missing),
                theirs: theirs.clone(),
            })
        })
    }

    fn files(&self, worktree: &Path, _trust: Trust) -> Result<WorktreeFiles> {
        self.in_worktree(worktree, |state| {
            let mut files: Vec<_> = state.disk.keys().cloned().collect();
            files.sort_by(|a, b| git_order(a).cmp(git_order(b)));
            Ok(WorktreeFiles {
                files,
                ignored_files: Vec::new(),
                ignored_folders: state.ignored_folders.clone(),
            })
        })
    }

    fn read_file(&self, worktree: &Path, path: &Path) -> Result<Version> {
        let editor_sample = changes::editor_sample(worktree, path).map(|(_, new)| new);
        self.in_worktree(worktree, |state| {
            let on_disk = state.disk.get(path).cloned();
            Ok(on_disk.or(editor_sample).unwrap_or(Version::Missing))
        })
    }

    fn toml_files(&self, worktree: &Path, folder: &Path) -> Result<Vec<TomlFile>> {
        self.in_worktree(worktree, |state| {
            let in_folder = state
                .disk
                .iter()
                .filter(|(path, _)| path.parent() == Some(folder));
            let toml = in_folder.filter_map(|(path, version)| {
                let Version::Text(text) = version else {
                    return None;
                };
                let name = path.file_name()?.to_str()?.strip_suffix(".toml")?;
                Some(TomlFile::new(name, text))
            });
            let mut toml: Vec<_> = toml.collect();
            toml.sort_by(|a, b| a.name.cmp(&b.name));
            Ok(toml)
        })
    }

    fn write_file(&self, worktree: &Path, path: &Path, text: &str) -> Result<()> {
        self.in_worktree(worktree, |state| {
            state
                .disk
                .insert(path.to_path_buf(), Version::Text(text.to_owned()));
            Ok(())
        })
    }

    fn create_file(&self, worktree: &Path, path: &Path) -> Result<()> {
        self.in_worktree(worktree, |state| state.create(path))
    }

    fn set_staged(
        &self,
        worktree: &Path,
        trust: Trust,
        paths: &[PathBuf],
        staged: bool,
    ) -> Result<()> {
        trust.allow_write()?;
        self.in_worktree(worktree, |state| state.set_staged(paths, staged))
    }

    fn commit(&self, worktree: &Path, trust: Trust, message: &str) -> Result<()> {
        trust.allow_write()?;
        let sha = self.new_sha("fa4e");
        self.in_worktree(worktree, |state| state.commit(sha, message))
    }

    /// The samples' remotes have nothing new.
    fn fetch(&self, worktree: &Path, trust: Trust, prompts: Prompts) -> Result<bool> {
        trust.allow_write()?;
        self.reach_remote(RemoteCall::Fetch(prompts));
        self.refuse_write(RefusedWrite::Fetch, worktree)?;
        self.sample(worktree).map(|_| false)
    }

    fn pull(&self, worktree: &Path, trust: Trust) -> Result<()> {
        trust.allow_write()?;
        self.reach_remote(RemoteCall::Pull);
        self.refuse_unless(
            worktree,
            Changes::can_merge,
            "a merge or a conflict is left to finish",
        )?;
        self.in_worktree(worktree, |state| {
            let Some(upstream) = &mut state.upstream else {
                bail!("the branch has no upstream to pull from");
            };
            upstream.behind = 0;
            Ok(())
        })
    }

    /// The samples' upstreams never conflict with their branches.
    fn pull_with(&self, worktree: &Path, trust: Trust, how: Reconcile) -> Result<Merged> {
        trust.allow_write()?;
        self.reach_remote(RemoteCall::Pull);
        let (allows, refused): (fn(&Changes) -> bool, _) = match how {
            Reconcile::Merge => (
                Changes::can_merge,
                "a merge or a conflict is left to finish",
            ),
            Reconcile::Rebase => (
                Changes::can_rebase,
                "cannot pull with rebase: You have unstaged changes.",
            ),
        };
        self.refuse_unless(worktree, allows, refused)?;
        self.in_worktree(worktree, |state| {
            let Some(upstream) = &mut state.upstream else {
                bail!("the branch has no upstream to pull from");
            };
            upstream.behind = 0;
            Ok(Merged::Done)
        })
    }

    fn continue_rebase(&self, worktree: &Path, trust: Trust) -> Result<Merged> {
        trust.allow_write()?;
        let refused = "no rebase to continue, or a conflict is left to resolve";
        self.refuse_unless(worktree, Changes::can_continue_rebase, refused)?;
        self.in_worktree(worktree, |state| {
            state.continue_rebase();
            Ok(Merged::Done)
        })
    }

    fn abort_rebase(&self, worktree: &Path, trust: Trust) -> Result<()> {
        trust.allow_write()?;
        let refused = "no rebase in progress";
        self.refuse_unless(worktree, Changes::can_abort_rebase, refused)?;
        self.in_worktree(worktree, |state| {
            state.abort_rebase();
            Ok(())
        })
    }

    fn push(&self, worktree: &Path, trust: Trust) -> Result<()> {
        trust.allow_write()?;
        self.reach_remote(RemoteCall::Push);
        self.refuse_write(RefusedWrite::Push, worktree)?;
        self.in_worktree(worktree, |state| {
            for recorded in &mut state.commits {
                recorded.commit.pushed = true;
            }
            state.upstream.get_or_insert(Upstream {
                remote: "origin".into(),
                behind: 0,
            });
            Ok(())
        })
    }

    /// The worktree keeps its files, index and HEAD whichever branch it's on.
    fn check_out(&self, worktree: &Path, trust: Trust, checkout: &Checkout) -> Result<()> {
        trust.allow_write()?;
        // A new branch at HEAD leaves the index as it is, so conflicts come along.
        let allows = match checkout {
            Checkout::New(_) => Changes::can_start_branch,
            _ => Changes::can_switch,
        };
        self.refuse_unless(worktree, allows, "a merge or a conflict is left to finish")?;
        let mut repositories = self.repositories.lock().expect("not poisoned");
        let repository = sample_mut(&mut repositories, worktree)?;
        let here = repository
            .worktrees
            .iter()
            .position(|it| it.path == worktree);
        let here = here.expect("the sample has the worktree");
        let branch = repository.branch_for(checkout, worktree, true)?;
        repository.worktrees[here].branch = Some(branch);
        let upstream = repository.upstream_of(checkout);
        drop(repositories);
        if !matches!(checkout, Checkout::Existing(_)) {
            self.in_worktree(worktree, |state| {
                state.upstream = upstream;
                Ok(())
            })?;
        }
        Ok(())
    }

    /// The samples share one history, so a merge has nothing to bring in.
    fn merge(&self, worktree: &Path, trust: Trust, branch: &str) -> Result<Merged> {
        trust.allow_write()?;
        self.refuse_unless(
            worktree,
            Changes::can_merge,
            "a merge or a conflict is left to finish",
        )?;
        let repository = self.sample(worktree)?;
        let mut local = repository.branches.iter();
        let mut remote = repository.remote_branches.iter();
        if !local.any(|it| it.name == branch) && !remote.any(|it| it.full_name() == branch) {
            bail!("merge: {branch} - not something we can merge");
        }
        Ok(Merged::Done)
    }

    fn abort_merge(&self, worktree: &Path, trust: Trust) -> Result<()> {
        trust.allow_write()?;
        let refused = "there is no merge to abort (MERGE_HEAD missing)";
        self.refuse_unless(worktree, Changes::can_abort_merge, refused)?;
        self.in_worktree(worktree, |state| {
            state.abort_merge();
            Ok(())
        })
    }

    /// The new worktree has no files and no commits.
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
        if self.has_files(repository, folder) {
            bail!("{} already exists and has files in it", folder.display());
        }
        let branch = repository.branch_for(checkout, worktree, false)?;
        self.note_started(repository, checkout, worktree);
        let last_change = repository.branch_commit(&branch);
        repository.worktrees.push(Worktree {
            path: folder.to_path_buf(),
            branch: Some(branch),
            last_change,
            uncommitted: 0,
            commits_only_here: 0,
        });
        let upstream = repository.upstream_of(checkout);
        drop(repositories);
        self.add_empty(folder);
        self.in_worktree(folder, |state| {
            state.upstream = upstream;
            Ok(())
        })?;
        Ok(folder.to_path_buf())
    }

    fn remove_worktree(
        &self,
        worktree: &Path,
        trust: Trust,
        folder: &Path,
        loss: Loss,
    ) -> Result<()> {
        trust.allow_write()?;
        self.remove_sample_worktree(worktree, folder, loss)
    }

    fn delete_branch(
        &self,
        worktree: &Path,
        trust: Trust,
        branch: &str,
        base: Option<&str>,
        loss: Loss,
    ) -> Result<()> {
        trust.allow_write()?;
        self.delete_sample_branch(worktree, branch, base, loss)
    }

    fn unmerged(&self, path: &Path, _trust: Trust, base: Option<&str>) -> Result<Unmerged> {
        Ok(self.unmerged_in(&self.sample(path)?, base))
    }

    fn stash(&self, worktree: &Path, trust: Trust, message: &str) -> Result<()> {
        trust.allow_write()?;
        self.refuse_write(RefusedWrite::Stash, worktree)?;
        self.refuse_unless(
            worktree,
            Changes::can_stash,
            "there are no changes to stash, or a conflict is left to resolve",
        )?;
        let repository = self.sample(worktree)?;
        let files = self.in_worktree(worktree, |state| Ok(state.set_aside()))?;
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
        self.refuse_unless(
            worktree,
            Changes::can_apply_stash,
            "a conflict is left to resolve",
        )?;
        let root = self.sample(worktree)?.root;
        let mut stashes = self.stashes.lock().expect("not poisoned");
        let stashes = stashes.entry(root).or_default();
        let Some(index) = stashes.iter().position(|made| made.stash.sha == sha) else {
            bail!("there's no stash {sha}");
        };
        self.in_worktree(worktree, |state| state.bring_back(&stashes[index].files))?;
        if restore == Restore::Pop {
            stashes.remove(index);
        }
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
    /// Any other clone is on main, as of now. Either has its branch on origin too, which it tracks.
    /// Neither has files or changes.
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
            upstream: Some(Tracking::Counts {
                ahead: 0,
                behind: 0,
            }),
        };
        let branches = vec![branch_at(branch.to_string())];
        let remote = vec![RemoteBranch::new("origin", &branch, when)];
        self.make(path, branch, when, branches, remote)?;
        self.in_worktree(path, |state| {
            state.upstream = Some(Upstream {
                remote: "origin".into(),
                behind: 0,
            });
            Ok(())
        })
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
            Checkout::NewFrom { start, .. }
            | Checkout::Track {
                upstream: start, ..
            } => {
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
        let upstream = matches!(checkout, Checkout::Track { .. }).then_some(Tracking::Counts {
            ahead: 0,
            behind: 0,
        });
        self.branches.push(Branch {
            name: name.clone(),
            last_commit,
            upstream,
        });
        Ok(name.clone())
    }

    /// What the branch `checkout` creates tracks, level with it. `None` for an existing branch,
    /// whose upstream the sample doesn't keep.
    fn upstream_of(&self, checkout: &Checkout) -> Option<Upstream> {
        let Checkout::Track { upstream, .. } = checkout else {
            return None;
        };
        let mut remote = self.remote_branches.iter();
        let remote = remote.find(|it| it.full_name() == upstream)?;
        Some(Upstream {
            remote: remote.remote().to_owned().into(),
            behind: 0,
        })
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
        FileStatus, PROJECT_FILE, PROJECT_THEMES,
        fixtures::{LANGUAGE_SAMPLE, SYNTAX_SAMPLE, TARKKA_ROOT, contract, repositories},
    };

    const HARBOR_ROOT: &str = "~/code/harbor";
    const TARKKA_LINKED: &str = "~/Projects/tarkka-wt/gutter-icons";

    fn roots() -> Vec<PathBuf> {
        repositories()
            .into_iter()
            .map(|(repository, _)| repository.root)
            .collect()
    }

    #[test]
    fn keeps_the_git_contract() {
        contract::git(&FakeGit::default(), Path::new(TARKKA_ROOT));
    }

    /// The contract's reads on the sample the Merge mocks are drawn from: a conflicted file, a
    /// staged rename and the rest, partway through a merge.
    #[test]
    fn keeps_the_git_contract_mid_merge() {
        contract::git(&FakeGit::default(), Path::new(HARBOR_ROOT));
    }

    #[test]
    fn keeps_the_table_of_states() {
        contract::states(&mut |state, check| {
            let (git, worktree) = FakeGit::in_state(state);
            check(&git, &worktree);
        });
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
    fn every_file_read_is_listed_but_the_editor_samples() {
        for git in [FakeGit::default(), FakeGit::clean()] {
            let worktrees = repositories()
                .into_iter()
                .flat_map(|(repository, _)| repository.worktrees);
            for worktree in worktrees.map(|worktree| worktree.path) {
                let listed = git.files(&worktree, Trust::Trusted).unwrap().files;
                let may_read = |path: &Path| {
                    listed.iter().any(|it| it == path)
                        || changes::editor_sample(&worktree, path).is_some()
                };
                for path in paths_read(&git, &worktree) {
                    let place = format!("{} in {}", path.display(), worktree.display());
                    let read = git.read_file(&worktree, &path).unwrap();
                    assert!(read == Version::Missing || may_read(&path), "read {place}");
                    let key = FileKey {
                        source: Source::Uncommitted,
                        path: path.clone(),
                    };
                    if let Ok(FileVersions { new, .. }) =
                        git.versions(&worktree, Trust::Trusted, &key, None)
                    {
                        assert!(
                            new == Version::Missing || may_read(&path),
                            "versions {place}"
                        );
                    }
                }
                let themes = git
                    .toml_files(&worktree, Path::new(PROJECT_THEMES))
                    .unwrap();
                for theme in themes {
                    let path = Path::new(PROJECT_THEMES).join(format!("{}.toml", theme.name));
                    assert!(may_read(&path), "theme {}", path.display());
                }
            }
        }
    }

    /// Every path Tarkka reads in `worktree`'s sample: each changed file at both its paths, the
    /// project file and the editor samples.
    fn paths_read(git: &FakeGit, worktree: &Path) -> Vec<PathBuf> {
        let changes = git
            .changes(worktree, Trust::Trusted, usize::MAX, None)
            .unwrap();
        let committed = changes.commits.iter().flat_map(|it| it.files.iter());
        let changed = changes.uncommitted.iter().chain(committed);
        let at_both = changed.flat_map(|file| [Some(&file.path), file.renamed_from.as_ref()]);
        let fixed = [PROJECT_FILE, SYNTAX_SAMPLE, LANGUAGE_SAMPLE].map(PathBuf::from);
        at_both.flatten().cloned().chain(fixed).collect()
    }

    #[test]
    fn a_stash_pops_into_a_linked_worktree() {
        let git = FakeGit::default();
        let (main, linked) = (Path::new(TARKKA_ROOT), Path::new(TARKKA_LINKED));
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

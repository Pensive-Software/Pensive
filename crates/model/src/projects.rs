//! The projects Tarkka knows about, with their worktrees and branches.

mod amend;
mod changes;
mod create;
mod discard;
mod documents;
mod language_servers;
mod operations;
mod recent;
mod removal;
mod trust;
mod writes;

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

pub use amend::Amended;
use anyhow::{Result, anyhow, bail};
use changes::ChangesRead;
pub use discard::Discarded;
pub use documents::Opened;
use futures::future::Shared;
use gpui::{Context, EventEmitter, SharedString, Task};
pub use operations::{Finished, GitWork, Operation};
#[cfg(any(test, feature = "fixtures"))]
pub(crate) use removal::sample_notices as leftover_notices;
pub use trust::{Trust, TrustedRepositories};
pub use writes::stash_conflicted;

use crate::{
    Backend, Changes, Claims, Failure, FileKey, GitBackend, Load, Notice, Notices, Origin,
    PROJECT_FILE, ProjectFile, RecentProject, Repository, RunConfig, TomlFile, Unmerged, Version,
    WorktreeFiles, clock, generation::Generation, queue::Queue,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ProjectId(pub usize);

/// A repository Tarkka has opened.
#[derive(Clone, Debug)]
pub struct Project {
    pub id: ProjectId,
    pub name: SharedString,
    /// When Tarkka last opened it.
    pub last_opened: SystemTime,
    pub repository: Repository,
}

impl Project {
    /// The name's first letter in upper case, for the letter tile that stands in for an icon.
    pub fn initial(&self) -> SharedString {
        self.name
            .chars()
            .next()
            .map(|letter| letter.to_uppercase().to_string().into())
            .unwrap_or_default()
    }
}

/// A checkout of a repository.
#[derive(Clone, Debug)]
pub struct Worktree {
    pub path: PathBuf,
    /// The checked-out branch, or `None` when the head is detached.
    pub branch: Option<SharedString>,
    /// The later of the branch's newest commit and the newest uncommitted change.
    pub last_change: SystemTime,
    /// How many files have uncommitted changes, untracked ones too.
    pub uncommitted: usize,
    /// How many commits its detached head has that no branch, remote branch or tag has, so that
    /// only this worktree keeps them. None on a branch.
    pub commits_only_here: usize,
}

impl Worktree {
    /// What deleting it would discard, such as "3 uncommitted files and 2 commits no branch has",
    /// or nothing.
    pub fn at_stake(&self) -> Option<String> {
        let files = match self.uncommitted {
            0 => None,
            1 => Some("1 uncommitted file".to_owned()),
            files => Some(format!("{files} uncommitted files")),
        };
        let commits = match self.commits_only_here {
            0 => None,
            1 => Some("1 commit no branch has".to_owned()),
            commits => Some(format!("{commits} commits no branch has")),
        };
        let at_stake: Vec<_> = files.into_iter().chain(commits).collect();
        (!at_stake.is_empty()).then(|| at_stake.join(" and "))
    }
}

#[derive(Clone, Debug)]
pub struct Branch {
    pub name: SharedString,
    pub last_commit: SystemTime,
    /// How it compares with the remote branch it tracks, or `None` when it tracks none.
    pub upstream: Option<Tracking>,
}

/// A local branch against the remote branch it tracks, as of the last fetch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tracking {
    /// Commits only the local branch has, and commits only the remote one has.
    Counts { ahead: usize, behind: usize },
    /// The remote branch was deleted, usually because its pull request merged.
    Gone,
}

/// A branch fetched from a remote. The remote's name and the branch's can both have a `/` in
/// them, so the two are kept apart and joined only here, into the name Git takes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteBranch {
    /// `remote/name`
    full_name: SharedString,
    /// Where the remote's name ends in `full_name`.
    remote_len: usize,
    pub last_commit: SystemTime,
}

impl RemoteBranch {
    pub fn new(remote: &str, name: &str, last_commit: SystemTime) -> Self {
        Self {
            full_name: format!("{remote}/{name}").into(),
            remote_len: remote.len(),
            last_commit,
        }
    }

    pub fn remote(&self) -> &str {
        &self.full_name[..self.remote_len]
    }

    /// Its name on the remote, which a local branch copying it takes.
    pub fn name(&self) -> &str {
        &self.full_name[self.remote_len + 1..]
    }

    /// The name Git knows it by, such as `origin/release/1.9`.
    pub fn full_name(&self) -> &SharedString {
        &self.full_name
    }
}

/// A branch or worktree to show as one piece of work. A branch that is checked out shows once,
/// as its worktree.
#[derive(Clone, Debug)]
pub struct Work {
    pub project: ProjectId,
    pub name: SharedString,
    pub kind: WorkKind,
    pub last_change: SystemTime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkKind {
    /// Checked out in the project's root.
    Main,
    /// Checked out in a linked worktree at this path.
    Linked(PathBuf),
    /// Not checked out anywhere.
    Branch,
}

pub enum ProjectsEvent {
    /// The themes the project shares were read, and changed.
    ThemesRead(ProjectId),
    /// The user trusted a repository or stopped trusting one, so the list is saved.
    TrustChanged,
}

impl EventEmitter<ProjectsEvent> for Projects {}

/// How long a discard or an amend can be undone once nothing holds it.
pub const UNDO_FOR: Duration = Duration::from_secs(8);

/// Where a repository shares its themes, which only apply in that project.
pub const PROJECT_THEMES: &str = ".tarkka/themes";

/// What Tarkka has read and the user has chosen for one project.
#[derive(Default)]
struct ProjectState {
    run_configs: Vec<RunConfig>,
    /// Picked by the user, over the one the project file names.
    chosen_base: Option<SharedString>,
    /// None until read.
    themes: Option<Vec<TomlFile>>,
    /// When a background fetch last started.
    fetched: Option<SystemTime>,
    /// The last background fetch, which says whether a remote branch moved, at once once done.
    fetching: Option<Shared<Task<bool>>>,
    /// The commits the base lacks of each branch. None until read.
    unmerged: Option<Arc<Unmerged>>,
}

/// What Tarkka has read and opened in one worktree.
#[derive(Default)]
struct WorktreeState {
    /// None until a read starts.
    changes: Option<Load<Arc<Changes>>>,
    reads: Generation<ChangesRead>,
    /// How many of the base's commits the changes are read with.
    earlier: usize,
    files: Option<Arc<WorktreeFiles>>,
    /// Files that have been shown. They stay open, so edits that aren't saved survive switching
    /// files, and one being opened makes a second request wait for it.
    documents: HashMap<FileKey, Load<Opened>>,
    /// Discards that can still be undone, oldest first.
    discarded: Vec<discard::Pending>,
    /// The amend that can still be undone.
    amended: Option<amend::Pending>,
}

/// Every known project, cached so that reading it never runs Git.
pub struct Projects {
    pub projects: Vec<Project>,
    /// The time ages are measured from, fixed in fixtures so mocks don't change. The clock
    /// otherwise.
    pub as_of: Option<SystemTime>,
    /// By path, once something about the worktree is asked for.
    worktrees: HashMap<PathBuf, WorktreeState>,
    /// Once something about the project is read or chosen.
    project_states: HashMap<ProjectId, ProjectState>,
    /// The languages [`Self::set_languages`] was given.
    configured_languages: Arc<language::Registry>,
    /// Those with each language server installed, which documents resolve with.
    languages: Arc<language::Registry>,
    language_servers: Option<language_servers::LanguageServers>,
    /// The repositories code may run from, once known.
    trusted: Option<TrustedRepositories>,
    git: Backend<dyn GitBackend>,
    /// Git commands that change the repository, such as staging, committing and pushing, one at
    /// a time, so each sees the one before it and two never both need the index's lock.
    writes: Queue,
    /// Work started for a view, which runs to the end even if the view goes.
    running: HashSet<Operation>,
    /// Held by the window title bars that show how clones and new repositories went.
    made_claims: Claims<operations::Made>,
    /// Held by the controls on screen that show how Git work in a worktree went.
    git_claims: Claims<(PathBuf, GitWork)>,
    /// The projects remembered for the next launch, once [`Self::launch`] gives a backend.
    recent: Option<recent::Recent>,
}

impl Projects {
    /// No projects yet, reading Git through `git`.
    pub fn new(git: Arc<dyn GitBackend>) -> Self {
        Self {
            projects: Vec::new(),
            as_of: None,
            worktrees: HashMap::new(),
            project_states: HashMap::new(),
            configured_languages: Arc::new(language::Registry::default()),
            languages: Arc::new(language::Registry::default()),
            language_servers: None,
            trusted: None,
            git: Backend::new(git, Origin::Git),
            writes: Queue::default(),
            running: HashSet::new(),
            made_claims: Claims::default(),
            git_claims: Claims::default(),
            recent: None,
        }
    }

    /// Adds the repository that contains `path`, reading it off the UI thread. Opening one that's
    /// already here reads it again.
    pub fn open(&mut self, path: PathBuf, cx: &mut Context<Self>) -> Task<Result<ProjectId>> {
        let title = format!("Couldn't open {}", path.display());
        let read = self.call_git(
            &path,
            title,
            |git, path, trust| git.repository(path, trust),
            cx,
        );
        cx.spawn(async move |this, cx| {
            let repository = read.await?;
            this.update(cx, |this, cx| {
                let (root, opened) = (repository.root.clone(), clock::now());
                let id = this.change_trust(|this| this.add(repository, opened), cx);
                let worktree = this.worktree_for(id, &path);
                this.remember(
                    RecentProject {
                        root,
                        worktree,
                        opened,
                    },
                    cx,
                );
                cx.notify();
                id
            })
        })
    }

    /// Adds `repository` as opened at `opened`, or updates the project already at its root.
    pub(crate) fn add(&mut self, repository: Repository, opened: SystemTime) -> ProjectId {
        let root = &repository.root;
        if let Some(known) = self
            .projects
            .iter_mut()
            .find(|known| &known.repository.root == root)
        {
            known.repository = repository;
            known.last_opened = opened;
            return known.id;
        }
        let id = ProjectId(
            self.projects
                .iter()
                .map(|project| project.id.0 + 1)
                .max()
                .unwrap_or(0),
        );
        let name = root
            .file_name()
            .unwrap_or(root.as_os_str())
            .to_string_lossy()
            .into_owned();
        self.projects.push(Project {
            id,
            name: name.into(),
            last_opened: opened,
            repository,
        });
        id
    }

    /// Reads again what Git may have changed outside Tarkka, as a commit or checkout in a
    /// terminal does: the project's worktrees, branches and themes, and the changes and files of
    /// the worktree at `worktree`, with its open uncommitted files. Each failure is reported.
    pub fn refresh(&mut self, project: ProjectId, worktree: PathBuf, cx: &mut Context<Self>) {
        self.read_repository(project, cx).detach();
        self.read_themes(project, cx).detach();
        self.read_changes(worktree.clone(), cx).detach();
        self.read_files(worktree, cx).detach();
    }

    /// Reads the project's worktrees, branches and identity again, so a repository put where it
    /// was stops being trusted. Unlike [`Self::open`], this leaves when it was last opened alone.
    fn read_repository(&mut self, project: ProjectId, cx: &mut Context<Self>) -> Task<Result<()>> {
        let Some(root) = self.project(project).map(|it| it.repository.root.clone()) else {
            return Task::ready(Ok(()));
        };
        let title = format!("Couldn't read {}", root.display());
        let read = self.call_git(
            &root,
            title,
            |git, root, trust| git.repository(root, trust),
            cx,
        );
        cx.spawn(async move |this, cx| {
            let repository = read.await?;
            this.update(cx, |this, cx| {
                this.change_trust(
                    |this| {
                        if let Some(known) = this.projects.iter_mut().find(|it| it.id == project) {
                            known.repository = repository;
                        }
                    },
                    cx,
                );
                this.reread_unmerged(project, cx);
                cx.notify();
            })
        })
    }

    /// The files in the worktree at `worktree`, once read. Shared, as the changes are.
    pub fn files(&self, worktree: &Path) -> Option<&Arc<WorktreeFiles>> {
        self.worktree_state(worktree)?.files.as_ref()
    }

    /// Lists the files in the worktree at `worktree` off the UI thread, replacing what's cached.
    pub fn read_files(&mut self, worktree: PathBuf, cx: &mut Context<Self>) -> Task<Result<()>> {
        let read = self.call_git(
            &worktree,
            "Couldn't list files",
            |git, path, trust| git.files(path, trust),
            cx,
        );
        cx.spawn(async move |this, cx| {
            let files = read.await?;
            this.update(cx, |this, cx| {
                this.insert_files(worktree, files);
                cx.notify();
            })
        })
    }

    /// Creates an empty file at `path` in `worktree` off the UI thread, then lists the files and
    /// reads the changes again, so it shows as untracked. Fails, leaving the file alone, when
    /// something is already there, which toasts unless `claims` is claimed then. A read that
    /// fails after the file is created reports itself, and doesn't make the creation fail.
    pub fn create_file(
        &mut self,
        worktree: PathBuf,
        path: PathBuf,
        claims: &Claims,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        let created = self.git.call(
            Failure::unless_claimed("Couldn't create file", claims, ()),
            {
                let worktree = worktree.clone();
                move |git| git.create_file(&worktree, &path)
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            created.await?;
            let (files, changes) = this.update(cx, |this, cx| {
                let files = this.read_files(worktree.clone(), cx);
                (files, this.read_changes(worktree, cx))
            })?;
            files.await.ok();
            changes.await.ok();
            Ok(())
        })
    }

    pub(crate) fn insert_files(&mut self, worktree: PathBuf, files: WorktreeFiles) {
        self.worktree_state_mut(&worktree).files = Some(Arc::new(files));
    }

    /// The themes `project` shares, once they're read.
    pub fn themes(&self, project: ProjectId) -> Option<&[TomlFile]> {
        self.project_state(project)?.themes.as_deref()
    }

    /// Reads the themes in `project`'s `PROJECT_THEMES` again, off the UI thread.
    pub fn read_themes(&mut self, project: ProjectId, cx: &mut Context<Self>) -> Task<Result<()>> {
        let Some(root) = self.project(project).map(|it| it.repository.root.clone()) else {
            return Task::ready(Ok(()));
        };
        let read = self.git.call(
            format!("Couldn't read {PROJECT_THEMES}"),
            move |git| git.toml_files(&root, Path::new(PROJECT_THEMES)),
            cx,
        );
        cx.spawn(async move |this, cx| {
            let themes = read.await?;
            this.update(cx, |this, cx| {
                if this.themes(project) != Some(themes.as_slice()) {
                    this.project_state_mut(project).themes = Some(themes);
                    cx.emit(ProjectsEvent::ThemesRead(project));
                }
            })
        })
    }

    /// Adds a theme file called `name` to the ones `project` shares, off the UI thread, then reads
    /// them again. Fails, leaving the file alone, when one by that name exists.
    pub fn add_theme(
        &mut self,
        project: ProjectId,
        name: String,
        text: String,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        let Some(root) = self.project(project).map(|it| it.repository.root.clone()) else {
            return Task::ready(Err(anyhow!("the project isn't open")));
        };
        let path = Path::new(PROJECT_THEMES).join(format!("{name}.toml"));
        let worktree = root.clone();
        let written = self.git.call(
            "Couldn't save the theme",
            move |git| {
                if git.read_file(&worktree, &path)? != Version::Missing {
                    bail!("{} already exists", path.display());
                }
                git.write_file(&worktree, &path, &text)
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            written.await?;
            let themes = this.update(cx, |this, cx| {
                this.read_changes(root, cx).detach();
                this.read_themes(project, cx)
            })?;
            themes.await
        })
    }

    /// The run configurations `project` saves, once read. None until then.
    pub fn run_configs(&self, project: ProjectId) -> &[RunConfig] {
        self.project_state(project)
            .map_or(&[], |state| state.run_configs.as_slice())
    }

    /// Reads the run configurations in the project's `.tarkka/project.toml` off the UI thread.
    /// A project without the file has none, and a file that doesn't parse posts a notice.
    pub fn read_run_configs(
        &mut self,
        project: ProjectId,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        let Some(root) = self.project(project).map(|it| it.repository.root.clone()) else {
            return Task::ready(Ok(()));
        };
        let title = format!("Couldn't read {PROJECT_FILE}");
        let read = self.git.call(
            title.clone(),
            move |git| git.read_file(&root, Path::new(PROJECT_FILE)),
            cx,
        );
        cx.spawn(async move |this, cx| {
            let configs = match read.await? {
                Version::Text(text) => ProjectFile::parse(&text).inspect_err(|error| {
                    let notice = Notice::failed(title, Origin::Config, error);
                    cx.update(|cx| Notices::post(notice, cx));
                })?,
                Version::Missing | Version::Binary => ProjectFile::default(),
            }
            .run;
            this.update(cx, |this, cx| {
                this.insert_run_configs(project, configs);
                cx.notify();
            })
        })
    }

    pub(crate) fn insert_run_configs(&mut self, project: ProjectId, configs: Vec<RunConfig>) {
        self.project_state_mut(project).run_configs = configs;
    }

    fn project_state(&self, project: ProjectId) -> Option<&ProjectState> {
        self.project_states.get(&project)
    }

    fn project_state_mut(&mut self, project: ProjectId) -> &mut ProjectState {
        self.project_states.entry(project).or_default()
    }

    fn worktree_state(&self, worktree: &Path) -> Option<&WorktreeState> {
        self.worktrees.get(worktree)
    }

    fn worktree_state_mut(&mut self, worktree: &Path) -> &mut WorktreeState {
        self.worktrees.entry(worktree.to_path_buf()).or_default()
    }

    /// Keeps `project_id` in the Git config of `id`'s repository, off the UI thread, so its settings
    /// file finds it wherever it's moved.
    pub fn set_project_id(&mut self, id: ProjectId, project_id: String, cx: &mut Context<Self>) {
        let Some(project) = self.projects.iter_mut().find(|project| project.id == id) else {
            return;
        };
        project.repository.identity.id = Some(project_id.clone());
        let root = project.repository.root.clone();
        self.call_git(
            &root,
            "Couldn't keep the project's id in its Git config",
            move |git, root, trust| git.set_project_id(root, trust, &project_id),
            cx,
        )
        .detach();
    }

    pub fn project(&self, id: ProjectId) -> Option<&Project> {
        self.projects.iter().find(|project| project.id == id)
    }

    /// Most recently opened first.
    pub fn recent(&self) -> Vec<&Project> {
        let mut projects: Vec<_> = self.projects.iter().collect();
        projects.sort_by_key(|project| std::cmp::Reverse(project.last_opened));
        projects
    }

    /// The branch checked out in the project's root.
    pub fn current_branch(&self, id: ProjectId) -> Option<&SharedString> {
        self.branch(id, &self.project(id)?.repository.root)
    }

    /// The branch checked out in the project's worktree at `worktree`, or none when its head is
    /// detached.
    pub fn branch(&self, id: ProjectId, worktree: &Path) -> Option<&SharedString> {
        self.project(id)?
            .repository
            .worktrees
            .iter()
            .find(|it| it.path == worktree)?
            .branch
            .as_ref()
    }

    /// Every worktree and branch, newest change first.
    pub fn work(&self) -> Vec<Work> {
        let mut work = Vec::new();
        for project in &self.projects {
            let Repository {
                root,
                worktrees,
                branches,
                ..
            } = &project.repository;
            work.extend(worktrees.iter().map(|worktree| Work {
                project: project.id,
                name: worktree.branch.clone().unwrap_or_else(|| "detached".into()),
                kind: if &worktree.path == root {
                    WorkKind::Main
                } else {
                    WorkKind::Linked(worktree.path.clone())
                },
                last_change: worktree.last_change,
            }));
            work.extend(
                branches
                    .iter()
                    .filter(|branch| project.repository.checked_out(&branch.name).is_none())
                    .map(|branch| Work {
                        project: project.id,
                        name: branch.name.clone(),
                        kind: WorkKind::Branch,
                        last_change: branch.last_commit,
                    }),
            );
        }
        work.sort_by_key(|work| std::cmp::Reverse(work.last_change));
        work
    }

    pub fn now(&self) -> SystemTime {
        self.as_of.unwrap_or_else(clock::now)
    }

    /// Work that changed within `window` of now, newest first.
    pub fn active(&self, window: Duration) -> Vec<Work> {
        let now = self.now();
        self.work()
            .into_iter()
            .filter(|work| {
                now.duration_since(work.last_change)
                    .is_ok_and(|age| age <= window)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext as _, TestAppContext};

    use super::*;
    use crate::{
        Notices,
        fixtures::{self, FakeGit},
    };

    #[test]
    fn a_checked_out_branch_shows_once_as_its_worktree() {
        let projects = fixtures::projects();
        let work = projects.work();
        let scopes: Vec<_> = work
            .iter()
            .filter(|work| work.name == "feat/palette-scopes")
            .collect();
        assert_eq!(scopes.len(), 1);
        assert!(matches!(scopes[0].kind, WorkKind::Linked(_)));
    }

    #[test]
    fn ages_count_from_now_not_from_when_a_project_opened() {
        let mut projects = Projects::new(Arc::new(FakeGit::default()));
        let opened = SystemTime::UNIX_EPOCH;
        let repository = Repository {
            root: "~/code/old".into(),
            worktrees: vec![Worktree {
                path: "~/code/old".into(),
                branch: Some("main".into()),
                last_change: opened,
                uncommitted: 0,
                commits_only_here: 0,
            }],
            ..Repository::default()
        };
        projects.add(repository, opened);
        let day = Duration::from_secs(24 * 60 * 60);
        assert!(projects.now() > opened + day);
        assert!(projects.active(day).is_empty());
    }

    #[test]
    fn active_leaves_out_work_older_than_the_window() {
        let projects = fixtures::projects();
        let week = Duration::from_secs(7 * 24 * 60 * 60);
        let active = projects.active(week);
        assert!(active.iter().all(|work| work.name != "hotfix/1.8.2"));
        assert!(active.iter().any(|work| work.name == "feat/palette-scopes"));
    }

    #[test]
    fn a_new_project_takes_an_unused_id() {
        let mut projects = fixtures::projects();
        let taken: Vec<_> = projects.projects.iter().map(|project| project.id).collect();
        let repository = Repository {
            root: "~/code/new".into(),
            worktrees: Vec::new(),
            ..Repository::default()
        };
        let id = projects.add(repository, SystemTime::UNIX_EPOCH);
        assert!(!taken.contains(&id), "{id:?} was taken");
        assert_eq!(projects.project(id).unwrap().name, "new");
    }

    #[gpui::test]
    async fn open_reads_the_repository_and_keeps_one_project_per_root(cx: &mut TestAppContext) {
        let projects = cx.new(|_| Projects::new(Arc::new(FakeGit::default())));
        let mut opened = Vec::new();
        for path in ["~/code/harbor", "~/code/harbor-wt/tooltip-clip"] {
            let open = projects.update(cx, |projects, cx| projects.open(path.into(), cx));
            opened.push(open.await.unwrap());
        }
        assert_eq!(opened, [ProjectId(0), ProjectId(0)]);
        projects.read_with(cx, |projects, _| {
            assert_eq!(projects.projects.len(), 1);
            assert_eq!(
                projects.current_branch(ProjectId(0)).unwrap(),
                "morgan/ui-scaling"
            );
        });
    }

    #[gpui::test]
    async fn refresh_reads_the_repository_but_leaves_when_it_was_opened(cx: &mut TestAppContext) {
        let projects = cx.new(|_| Projects::new(Arc::new(FakeGit::default())));
        let root = PathBuf::from(fixtures::TARKKA_ROOT);
        let opened = SystemTime::UNIX_EPOCH;
        // As it was before a branch was checked out in a terminal.
        let before = Repository {
            root: root.clone(),
            worktrees: Vec::new(),
            ..Repository::default()
        };
        let project = projects.update(cx, |projects, _| projects.add(before, opened));
        projects.update(cx, |projects, cx| projects.refresh(project, root, cx));
        cx.run_until_parked();
        projects.read_with(cx, |projects, _| {
            assert_eq!(
                projects.current_branch(project).unwrap(),
                "feat/command-palette"
            );
            assert_eq!(projects.project(project).unwrap().last_opened, opened);
            assert!(projects.themes(project).is_some());
        });
    }

    #[gpui::test]
    async fn adding_a_theme_never_replaces_one(cx: &mut TestAppContext) {
        let projects = cx.new(|_| fixtures::projects());
        let mut add = |name: &str| {
            projects.update(cx, |projects, cx| {
                projects.add_theme(fixtures::TARKKA, name.into(), "# new".into(), cx)
            })
        };
        assert!(add("new").await.is_ok());
        assert!(add("new").await.is_err());
        assert!(add("team-dusk").await.is_err());
    }

    #[gpui::test]
    async fn open_fails_outside_any_repository_and_reports_it(cx: &mut TestAppContext) {
        let projects = cx.new(|_| Projects::new(Arc::new(FakeGit::default())));
        let open = projects.update(cx, |projects, cx| projects.open("~/nowhere".into(), cx));
        assert!(open.await.is_err());
        projects.read_with(cx, |projects, _| assert!(projects.projects.is_empty()));
        let notices = cx.update(Notices::global);
        notices.read_with(cx, |notices, _| {
            let held = notices.held();
            assert_eq!(held.len(), 1);
            // FakeGit has no such repository, which is a gap in the samples, not a Git failure.
            assert_eq!(held[0].notice.origin, Origin::Fixture);
        });
    }
}

//! The projects Pensive knows about, with their worktrees and branches.

mod language_servers;
mod recent;
mod trust;

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

use anyhow::{Result, anyhow, bail};
use futures::channel::oneshot;
use gpui::{AppContext as _, Context, Entity, EventEmitter, SharedString, Subscription, Task};
pub use trust::{Trust, TrustedRepositories};

use crate::{
    Backend, Changes, Checkout, Document, DocumentEvent, FileKey, FileVersions, GitBackend, Load,
    Notice, Notices, Origin, PROJECT_FILE, ProjectFile, RecentProject, Repository, RunConfig,
    Severity, Source, Ticket, TomlFile, Version, WorktreeFiles, clock, document::Contents,
    generation::Generation, queue::Queue,
};

/// One read of a worktree's changes. Only the latest one's result is kept.
enum ChangesRead {}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ProjectId(pub usize);

/// A repository Pensive has opened.
#[derive(Clone, Debug)]
pub struct Project {
    pub id: ProjectId,
    pub name: SharedString,
    /// When Pensive last opened it.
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
}

#[derive(Clone, Debug)]
pub struct Branch {
    pub name: SharedString,
    pub last_commit: SystemTime,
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

/// A file [`Projects::open_document`] has read.
#[derive(Clone)]
pub enum Opened {
    Document(Entity<Document>),
    /// It has a binary version, so no lines to show.
    Binary,
}

pub enum ProjectsEvent {
    /// The themes the project shares were read, and changed.
    ThemesRead(ProjectId),
    /// The user trusted a repository or stopped trusting one, so the list is saved.
    TrustChanged,
}

impl EventEmitter<ProjectsEvent> for Projects {}

/// Where a repository shares its themes, which only apply in that project.
pub const PROJECT_THEMES: &str = ".pensive/themes";

/// What Pensive has read and the user has chosen for one project.
#[derive(Default)]
struct ProjectState {
    run_configs: Vec<RunConfig>,
    /// Picked by the user, over the one the project file names.
    chosen_base: Option<SharedString>,
    /// None until read.
    themes: Option<Vec<TomlFile>>,
}

/// What Pensive has read and opened in one worktree.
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
}

impl WorktreeState {
    fn open_documents(&self) -> impl Iterator<Item = (&FileKey, &Entity<Document>)> {
        self.documents
            .iter()
            .filter_map(|(key, opened)| match opened {
                Load::Ready(Opened::Document(document)) => Some((key, document)),
                _ => None,
            })
    }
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
    /// The projects remembered for the next launch, once [`Self::launch`] gives a backend.
    recent: Option<recent::Recent>,
    _saves: Vec<Subscription>,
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
            recent: None,
            _saves: Vec::new(),
        }
    }

    /// Adds the repository that contains `path`, reading it off the UI thread. Opening one that's
    /// already here reads it again.
    pub fn open(&mut self, path: PathBuf, cx: &mut Context<Self>) -> Task<Result<ProjectId>> {
        let title = format!("Couldn't open {}", path.display());
        let trust = self.trust(&path);
        let read = self.git.call(
            title,
            {
                let path = path.clone();
                move |git| git.repository(&path, trust)
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            let repository = read.await?;
            this.update(cx, |this, cx| {
                let (root, opened) = (repository.root.clone(), clock::now());
                let id = this.add(repository, opened);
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

    /// Reads again what Git may have changed outside Pensive, as a commit or checkout in a
    /// terminal does: the project's worktrees, branches and themes, and the changes and files of
    /// the worktree at `worktree`, with its open uncommitted files. Each failure is reported.
    pub fn refresh(&mut self, project: ProjectId, worktree: PathBuf, cx: &mut Context<Self>) {
        self.read_repository(project, cx).detach();
        self.read_themes(project, cx).detach();
        self.read_changes(worktree.clone(), cx).detach();
        self.read_files(worktree, cx).detach();
    }

    /// Reads the project's worktrees and branches again. Unlike [`Self::open`], this leaves when
    /// it was last opened alone.
    fn read_repository(&mut self, project: ProjectId, cx: &mut Context<Self>) -> Task<Result<()>> {
        let Some(root) = self.project(project).map(|it| it.repository.root.clone()) else {
            return Task::ready(Ok(()));
        };
        let title = format!("Couldn't read {}", root.display());
        let trust = self.trust(&root);
        let read = self
            .git
            .call(title, move |git| git.repository(&root, trust), cx);
        cx.spawn(async move |this, cx| {
            let repository = read.await?;
            this.update(cx, |this, cx| {
                if let Some(known) = this.projects.iter_mut().find(|it| it.id == project) {
                    known.repository = repository;
                    cx.notify();
                }
            })
        })
    }

    /// The files in the worktree at `worktree`, once read. Shared, as the changes are.
    pub fn files(&self, worktree: &Path) -> Option<&Arc<WorktreeFiles>> {
        self.worktree_state(worktree)?.files.as_ref()
    }

    /// Lists the files in the worktree at `worktree` off the UI thread, replacing what's cached.
    pub fn read_files(&mut self, worktree: PathBuf, cx: &mut Context<Self>) -> Task<Result<()>> {
        let (path, trust) = (worktree.clone(), self.trust(&worktree));
        let read = self.git.call(
            "Couldn't list files",
            move |git| git.files(&path, trust),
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

    /// Reads the run configurations in the project's `.pensive/project.toml` off the UI thread.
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

    /// The changes in the worktree at `worktree`, once read. They're shared, so a view can keep
    /// them without copying every file and commit.
    pub fn changes(&self, worktree: &Path) -> Option<&Arc<Changes>> {
        self.changes_load(worktree).and_then(Load::ready)
    }

    /// How reading the changes in the worktree at `worktree` went, or none before a read starts.
    pub fn changes_load(&self, worktree: &Path) -> Option<&Load<Arc<Changes>>> {
        self.worktree_state(worktree)?.changes.as_ref()
    }

    /// Reads `project`'s changes against `base` from now on, over the base branch its project
    /// file names, or against that again for `None`. Changes already read, or being read, are
    /// read again.
    pub fn set_base_branch(
        &mut self,
        project: ProjectId,
        base: Option<SharedString>,
        cx: &mut Context<Self>,
    ) {
        let base = base.filter(|base| !base.is_empty());
        let chosen = &mut self.project_state_mut(project).chosen_base;
        if *chosen == base {
            return;
        }
        *chosen = base;
        let worktrees = self.project(project).into_iter().flat_map(|project| {
            let worktrees = project.repository.worktrees.iter();
            worktrees.map(|worktree| worktree.path.clone())
        });
        // A read still running would finish against the old base.
        let read: Vec<_> = worktrees
            .filter(|path| {
                self.worktree_state(path)
                    .is_some_and(|state| state.changes.is_some())
            })
            .collect();
        for worktree in read {
            self.read_changes(worktree, cx).detach();
        }
    }

    /// The project with a worktree at `worktree`.
    fn project_at(&self, worktree: &Path) -> Option<ProjectId> {
        let project = self.projects.iter().find(|project| {
            let worktrees = &project.repository.worktrees;
            worktrees.iter().any(|it| it.path == worktree)
        });
        project.map(|project| project.id)
    }

    /// Reads the changes in the worktree at `worktree` off the UI thread, replacing what's
    /// cached, against the base branch picked for its project, else the one its project file
    /// names. Until the first read succeeds they're loading, and a failure keeps why. After that,
    /// the last changes read stay while another read runs, and when it fails, since its notice
    /// says so. Open uncommitted files are read again too, since they may have changed. A commit's
    /// files never change. Reads can finish in any order, so one that finishes after a newer one
    /// started is dropped.
    pub fn read_changes(&mut self, worktree: PathBuf, cx: &mut Context<Self>) -> Task<Result<()>> {
        let ticket = self.start_read(&worktree);
        if self.changes(&worktree).is_none() {
            self.worktree_state_mut(&worktree).changes = Some(Load::Loading);
            cx.notify();
        }
        let path = worktree.clone();
        let earlier = self
            .worktree_state(&worktree)
            .map_or(0, |state| state.earlier);
        let chosen = self
            .project_at(&worktree)
            .and_then(|project| self.project_state(project)?.chosen_base.clone());
        let trust = self.trust(&worktree);
        let read = self.git.call(
            "Couldn't read changes",
            move |git| {
                let named = match chosen {
                    Some(chosen) => Ok(Some(chosen.to_string())),
                    None => ProjectFile::base_branch_in(git, &path),
                };
                let base = named.as_ref().ok().cloned().flatten();
                let changes = git.changes(&path, trust, earlier, base.as_deref())?;
                Ok((changes, named.err()))
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            let (read, result) = match read.await {
                Ok((changes, unread)) => {
                    if let Some(error) = unread {
                        let title = format!("Couldn't read the base branch in {PROJECT_FILE}");
                        let mut notice = Notice::failed(title, Origin::Config, &error);
                        // The changes were still read, against a guess.
                        notice.severity = Severity::Warning;
                        cx.update(|cx| Notices::post(notice, cx));
                    }
                    (Load::Ready(changes), Ok(()))
                }
                Err(error) => (Load::failed(&error), Err(error)),
            };
            this.update(cx, |this, cx| {
                // Every read finds it again, so only a change warns.
                let notice = read.ready().and_then(|changes| {
                    let before = this.changes(&worktree).map(|it| it.unknown_base.clone());
                    unknown_base_notice(changes)
                        .filter(|_| before.as_ref() != Some(&changes.unknown_base))
                });
                if this.finish_read(&worktree, ticket, read) {
                    if let Some(notice) = notice {
                        Notices::post(notice, cx);
                    }
                    if result.is_ok() {
                        this.refresh_documents(&worktree, cx);
                    }
                    cx.notify();
                }
            })?;
            result
        })
    }

    /// Reads the changes in the worktree at `worktree` with `count` of the base's commits from
    /// where the branch started, from now on. They're read again only when that's more than
    /// before: with fewer, the extra ones stay until the next read.
    pub fn set_earlier(&mut self, worktree: PathBuf, count: usize, cx: &mut Context<Self>) {
        if self.want_earlier(worktree.clone(), count) && self.changes(&worktree).is_some() {
            // A failure leaves the earlier commits as they were, and is reported.
            self.read_changes(worktree, cx).detach();
        }
    }

    /// Notes that reads of `worktree` want `count` earlier commits, and returns whether that's
    /// more than before.
    pub(crate) fn want_earlier(&mut self, worktree: PathBuf, count: usize) -> bool {
        let before = std::mem::replace(&mut self.worktree_state_mut(&worktree).earlier, count);
        count > before
    }

    fn start_read(&mut self, worktree: &Path) -> Ticket<ChangesRead> {
        self.worktree_state_mut(worktree).reads.advance()
    }

    /// Caches what read `ticket` found, unless a newer read started since, or it failed after
    /// changes were read. Returns whether it did.
    fn finish_read(
        &mut self,
        worktree: &Path,
        ticket: Ticket<ChangesRead>,
        read: Load<Changes>,
    ) -> bool {
        let replaced = self
            .worktree_state(worktree)
            .map(|state| state.reads.current())
            != Some(ticket);
        let failed_again = matches!(read, Load::Failed(_)) && self.changes(worktree).is_some();
        if replaced || failed_again {
            return false;
        }
        self.insert_changes(worktree.to_path_buf(), read);
        true
    }

    pub(crate) fn insert_changes(&mut self, worktree: PathBuf, changes: Load<Changes>) {
        self.worktree_state_mut(&worktree).changes = Some(changes.map(Arc::new));
    }

    /// The file `key` names, once [`Self::open_document`] has read it as a document.
    pub fn document(&self, worktree: &Path, key: &FileKey) -> Option<&Entity<Document>> {
        match self.opened(worktree, key)? {
            Load::Ready(Opened::Document(document)) => Some(document),
            _ => None,
        }
    }

    /// How opening the file `key` names went, or none before [`Self::open_document`] is asked.
    pub fn opened(&self, worktree: &Path, key: &FileKey) -> Option<&Load<Opened>> {
        self.worktree_state(worktree)?.documents.get(key)
    }

    /// The documents open, with the worktree each is in.
    fn open_documents(&self) -> impl Iterator<Item = (&Path, &FileKey, &Entity<Document>)> {
        self.worktrees.iter().flat_map(|(worktree, state)| {
            state
                .open_documents()
                .map(|(key, document)| (worktree.as_path(), key, document))
        })
    }

    fn insert_opened(&mut self, worktree: &Path, key: FileKey, opened: Load<Opened>) {
        self.worktree_state_mut(worktree)
            .documents
            .insert(key, opened);
    }

    /// Reads both versions of the file `key` names, off the UI thread, as a document: editable
    /// when it's uncommitted, read-only in a commit. Does nothing when it's open or being opened,
    /// and tries again when opening it failed.
    pub fn open_document(
        &mut self,
        worktree: PathBuf,
        key: FileKey,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        if matches!(
            self.opened(&worktree, &key),
            Some(Load::Loading | Load::Ready(_))
        ) {
            return Task::ready(Ok(()));
        }
        self.insert_opened(&worktree, key.clone(), Load::Loading);
        cx.notify();
        let read = self.read_versions(&worktree, &key, cx);
        cx.spawn(async move |this, cx| {
            let contents = match read.await {
                Ok(versions) => Ok(cx
                    .background_executor()
                    .spawn(async move { Contents::new(versions) })
                    .await),
                Err(error) => Err(error),
            };
            this.update(cx, |this, cx| {
                cx.notify();
                let contents = match contents {
                    Ok(contents) => contents,
                    Err(error) => {
                        this.insert_opened(&worktree, key, Load::failed(&error));
                        return Err(error);
                    }
                };
                let Some(contents) = contents else {
                    this.insert_opened(&worktree, key, Load::Ready(Opened::Binary));
                    return Ok(());
                };
                let git = this.git.clone();
                let document = cx.new(|cx| {
                    let mut document = Document::new(worktree.clone(), key.clone(), contents, git);
                    document.set_languages(this.languages.clone(), cx);
                    document
                });
                let changes_in = worktree.clone();
                let saved = cx.subscribe(&document, move |this, _, event, cx| match event {
                    DocumentEvent::Saved => this.read_changes(changes_in.clone(), cx).detach(),
                    DocumentEvent::Changed(_) => {}
                });
                this._saves.push(saved);
                let opened = Load::Ready(Opened::Document(document.clone()));
                this.insert_opened(&worktree, key, opened);
                this.attach_language_server(&worktree, &document, cx);
                Ok(())
            })?
        })
    }

    /// Replaces the programmatic catalog for existing and future documents,
    /// including commits. In-flight opens use the latest catalog when published.
    pub fn set_languages(&mut self, languages: Arc<language::Registry>, cx: &mut Context<Self>) {
        self.languages = self.with_language_servers(&languages);
        self.configured_languages = languages;
        for (_, _, document) in self.open_documents() {
            document.update(cx, |document, cx| {
                document.set_languages(self.languages.clone(), cx)
            });
        }
        self.attach_language_servers(cx);
        cx.notify();
    }

    /// Both versions of the file `key` names, following a rename in the changes list.
    fn read_versions(
        &self,
        worktree: &Path,
        key: &FileKey,
        cx: &mut Context<Self>,
    ) -> Task<Result<FileVersions>> {
        let renamed_from = self
            .changes(worktree)
            .and_then(|changes| changes.find(key))
            .and_then(|file| file.renamed_from.clone());
        let trust = self.trust(worktree);
        let (worktree, key) = (worktree.to_path_buf(), key.clone());
        let title = format!("Couldn't open {}", key.path.display());
        self.git.call(
            title,
            move |git| git.versions(&worktree, trust, &key, renamed_from.as_deref()),
            cx,
        )
    }

    /// Reads each open uncommitted file in `worktree` again, for its document to follow the disk.
    fn refresh_documents(&mut self, worktree: &Path, cx: &mut Context<Self>) {
        let Some(state) = self.worktree_state(worktree) else {
            return;
        };
        let open: Vec<_> = state
            .open_documents()
            .filter(|(key, _)| key.source == Source::Uncommitted)
            .map(|(key, document)| {
                let stamp = document.update(cx, |document, _| document.start_refresh());
                (key.clone(), document.downgrade(), stamp)
            })
            .collect();
        for (key, document, stamp) in open {
            let read = self.read_versions(worktree, &key, cx);
            let worktree = worktree.to_path_buf();
            cx.spawn(async move |this, cx| {
                let Ok(versions) = read.await else {
                    return;
                };
                let Some(document) = document.upgrade() else {
                    return;
                };
                document.update(cx, |document, cx| document.refresh(stamp, versions, cx));
                // A file that's back on disk is analyzed again.
                this.update(cx, |this, cx| {
                    this.attach_language_server(&worktree, &document, cx)
                })
                .ok();
            })
            .detach();
        }
    }

    /// Stages all of the uncommitted file at `path`, or unstages it. The cached changes show it
    /// at once. Then Git's index is written, after any write before it, and the changes are read
    /// again, so they end up as Git has them even when the write fails.
    pub fn set_staged(
        &mut self,
        worktree: &Path,
        path: &Path,
        staged: bool,
        cx: &mut Context<Self>,
    ) {
        self.write_staging(worktree, vec![path.to_path_buf()], staged, cx);
    }

    /// [`Self::set_staged`] for every uncommitted file.
    pub fn set_all_staged(&mut self, worktree: &Path, staged: bool, cx: &mut Context<Self>) {
        let paths = self.changes(worktree).map_or_else(Vec::new, |changes| {
            changes
                .uncommitted
                .iter()
                .map(|file| file.path.clone())
                .collect()
        });
        self.write_staging(worktree, paths, staged, cx);
    }

    fn write_staging(
        &mut self,
        worktree: &Path,
        paths: Vec<PathBuf>,
        staged: bool,
        cx: &mut Context<Self>,
    ) {
        let changes = self.worktrees.get_mut(worktree);
        let Some(Load::Ready(changes)) = changes.and_then(|state| state.changes.as_mut()) else {
            return;
        };
        let changes = Arc::make_mut(changes);
        changes.set_staged_paths(&paths, staged);
        // A rename unstages with the path it came from. Git refuses that path when staging,
        // since the index no longer has it.
        let renamed: HashMap<&Path, &Path> = if staged {
            HashMap::new()
        } else {
            changes
                .uncommitted
                .iter()
                .filter_map(|file| Some((file.path.as_path(), file.renamed_from.as_deref()?)))
                .collect()
        };
        let mut pathspecs = Vec::with_capacity(paths.len());
        for path in &paths {
            if let Some(from) = renamed.get(path.as_path()) {
                pathspecs.push(from.to_path_buf());
            }
            pathspecs.push(path.clone());
        }
        cx.notify();

        let title = if staged {
            "Couldn't stage"
        } else {
            "Couldn't unstage"
        };
        let worktree = worktree.to_path_buf();
        self.writes.push(
            async move |this, cx| {
                let path = worktree.clone();
                let Ok(write) = this.update(cx, |this, cx| {
                    let trust = this.trust(&path);
                    this.git.call(
                        title,
                        move |git| git.set_staged(&path, trust, &pathspecs, staged),
                        cx,
                    )
                }) else {
                    return;
                };
                // The backend reports a write Git refused. The read shows what Git has either way.
                write.await.ok();
                if let Ok(read) = this.update(cx, |this, cx| this.read_changes(worktree, cx)) {
                    read.await.ok();
                }
            },
            cx,
        );
    }

    /// Commits what's staged in `worktree` with `message`. A failure, such as nothing staged, is
    /// reported and returned.
    pub fn commit(
        &mut self,
        worktree: &Path,
        message: String,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        self.write(
            worktree,
            "Couldn't commit",
            cx,
            move |git, worktree, trust| git.commit(worktree, trust, &message),
        )
    }

    /// Downloads what `worktree`'s remotes have, so its changes say how far behind it is.
    pub fn fetch(&mut self, worktree: &Path, cx: &mut Context<Self>) -> Task<Result<()>> {
        self.write(worktree, "Couldn't fetch", cx, |git, worktree, trust| {
            git.fetch(worktree, trust)
        })
    }

    /// Moves `worktree`'s branch up to its upstream, refusing to merge or rebase.
    pub fn pull(&mut self, worktree: &Path, cx: &mut Context<Self>) -> Task<Result<()>> {
        self.write(worktree, "Couldn't pull", cx, |git, worktree, trust| {
            git.pull(worktree, trust)
        })
    }

    /// Sends `worktree`'s commits to its upstream, setting one up when there's none.
    pub fn push(&mut self, worktree: &Path, cx: &mut Context<Self>) -> Task<Result<()>> {
        self.write(worktree, "Couldn't push", cx, |git, worktree, trust| {
            git.push(worktree, trust)
        })
    }

    /// Checks out a branch in `worktree`, then reads the project's branches and themes and the
    /// worktree's files again. Git refuses rather than overwrite uncommitted changes.
    pub fn check_out(
        &mut self,
        project: ProjectId,
        worktree: &Path,
        checkout: Checkout,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        let title = match checkout {
            Checkout::Existing(_) => "Couldn't switch branch",
            Checkout::New(_) => "Couldn't create branch",
        };
        let write = self.write(worktree, title, cx, move |git, worktree, trust| {
            git.check_out(worktree, trust, &checkout)
        });
        let worktree = worktree.to_path_buf();
        cx.spawn(async move |this, cx| {
            let result = write.await;
            this.update(cx, |this, cx| {
                this.read_repository(project, cx).detach();
                this.read_themes(project, cx).detach();
                this.read_files(worktree, cx).detach();
            })?;
            result
        })
    }

    /// Runs `work` on `worktree` after every write before it, so a push sees the commit just
    /// made, then reads the changes again whether or not Git accepted it. A failure is reported
    /// under `title` and returned.
    fn write(
        &mut self,
        worktree: &Path,
        title: &'static str,
        cx: &mut Context<Self>,
        work: impl FnOnce(&dyn GitBackend, &Path, Trust) -> Result<()> + Send + 'static,
    ) -> Task<Result<()>> {
        let (done, written) = oneshot::channel();
        let worktree = worktree.to_path_buf();
        self.writes.push(
            async move |this, cx| {
                let path = worktree.clone();
                let Ok(write) = this.update(cx, |this, cx| {
                    let trust = this.trust(&path);
                    this.git.call(title, move |git| work(git, &path, trust), cx)
                }) else {
                    return;
                };
                let result = write.await;
                if let Ok(read) = this.update(cx, |this, cx| this.read_changes(worktree, cx)) {
                    read.await.ok();
                }
                done.send(result).ok();
            },
            cx,
        );
        cx.background_executor()
            .spawn(async move { written.await? })
    }

    /// Keeps `project_id` in the Git config of `id`'s repository, off the UI thread, so its settings
    /// file finds it wherever it's moved.
    pub fn set_project_id(&mut self, id: ProjectId, project_id: String, cx: &mut Context<Self>) {
        let Some(project) = self.projects.iter_mut().find(|project| project.id == id) else {
            return;
        };
        project.repository.identity.id = Some(project_id.clone());
        let root = project.repository.root.clone();
        let trust = self.trust(&root);
        self.git
            .call(
                "Couldn't keep the project's id in its Git config",
                move |git| git.set_project_id(&root, trust, &project_id),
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
            let checked_out = |branch: &Branch| {
                worktrees
                    .iter()
                    .any(|worktree| worktree.branch.as_ref() == Some(&branch.name))
            };
            work.extend(
                branches
                    .iter()
                    .filter(|branch| !checked_out(branch))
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

/// A warning that the base branch the project names isn't in the repository, so `changes` were
/// read against a guess.
fn unknown_base_notice(changes: &Changes) -> Option<Notice> {
    let name = changes.unknown_base.as_ref()?;
    Some(Notice {
        severity: Severity::Warning,
        origin: Origin::Config,
        title: format!("Base branch {name} isn't in this repository").into(),
        detail: changes
            .base
            .as_ref()
            .map(|base| format!("Changes are compared with {} instead", base.branch).into()),
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use gpui::TestAppContext;

    use super::*;
    use crate::{
        Identity, Notices, Staging,
        fixtures::{self, FailingRead, FakeGit},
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
            }],
            branches: Vec::new(),
            identity: Identity::default(),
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
            branches: Vec::new(),
            identity: Identity::default(),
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
        let root = PathBuf::from(fixtures::PENSIVE_ROOT);
        let opened = SystemTime::UNIX_EPOCH;
        // As it was before a branch was checked out in a terminal.
        let before = Repository {
            root: root.clone(),
            worktrees: Vec::new(),
            branches: Vec::new(),
            identity: Identity::default(),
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
                projects.add_theme(fixtures::PENSIVE, name.into(), "# new".into(), cx)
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

    /// No projects yet, on the samples, which are trusted so they can be changed.
    fn trusting_the_samples() -> Projects {
        let mut projects = Projects::new(Arc::new(FakeGit::default()));
        projects.insert_trusted(fixtures::trusted());
        projects
    }

    #[gpui::test]
    async fn staging_is_written_to_git_and_survives_the_next_read(cx: &mut TestAppContext) {
        let root = PathBuf::from(fixtures::PENSIVE_ROOT);
        let projects = cx.new(|_| trusting_the_samples());
        let staging = |cx: &mut TestAppContext, path: &Path| {
            projects.read_with(cx, |projects, _| {
                projects
                    .changes(&root)
                    .unwrap()
                    .file(path)
                    .unwrap()
                    .staging()
            })
        };
        projects
            .update(cx, |projects, cx| projects.read_changes(root.clone(), cx))
            .await
            .unwrap();
        let path = projects.read_with(cx, |projects, _| {
            let changes = projects.changes(&root).unwrap();
            let unstaged = changes.uncommitted.iter();
            let mut unstaged = unstaged.filter(|file| file.staging() == Staging::Unstaged);
            unstaged.next().unwrap().path.clone()
        });

        projects.update(cx, |projects, cx| {
            projects.set_staged(&root, &path, true, cx)
        });
        assert_eq!(staging(cx, &path), Staging::Staged);
        cx.run_until_parked();
        // Saving a file reads the changes again, as here.
        projects
            .update(cx, |projects, cx| projects.read_changes(root.clone(), cx))
            .await
            .unwrap();
        assert_eq!(staging(cx, &path), Staging::Staged);
    }

    #[gpui::test]
    async fn a_commit_waits_for_the_staging_before_it(cx: &mut TestAppContext) {
        let root = PathBuf::from(fixtures::PENSIVE_ROOT);
        let projects = cx.new(|_| trusting_the_samples());
        projects
            .update(cx, |projects, cx| projects.read_changes(root.clone(), cx))
            .await
            .unwrap();
        let path = projects.read_with(cx, |projects, _| {
            let changes = projects.changes(&root).unwrap();
            let mut uncommitted = changes.uncommitted.iter();
            let unstaged = uncommitted.find(|file| file.staging() == Staging::Unstaged);
            unstaged.unwrap().path.clone()
        });
        projects.update(cx, |projects, cx| {
            projects.set_all_staged(&root, false, cx);
            projects.set_staged(&root, &path, true, cx);
        });
        let commit = projects.update(cx, |projects, cx| {
            projects.commit(&root, "Stage, then commit".into(), cx)
        });
        commit.await.unwrap();
        projects.read_with(cx, |projects, _| {
            let changes = projects.changes(&root).unwrap();
            assert_eq!(changes.commits[0].title, "Stage, then commit");
            assert!(changes.file(&path).is_none());
        });
    }

    #[test]
    fn a_read_that_finishes_after_a_newer_one_started_is_dropped() {
        let mut projects = Projects::new(Arc::new(FakeGit::default()));
        let root = Path::new(fixtures::PENSIVE_ROOT);
        let oldest = projects.start_read(root);
        let older = projects.start_read(root);
        let newer = projects.start_read(root);
        let mut staged = fixtures::changes();
        staged.set_all_staged(true);

        let failed = Load::Failed("fatal: unable to read tree".into());
        assert!(!projects.finish_read(root, oldest, failed));
        assert!(projects.changes_load(root).is_none());
        assert!(projects.finish_read(root, newer, Load::Ready(staged)));
        let unstaged = Load::Ready(fixtures::changes());
        assert!(!projects.finish_read(root, older, unstaged));
        let cached = projects.changes(root).unwrap();
        assert_eq!(cached.staging(), Staging::Staged);
    }

    #[test]
    fn a_read_that_fails_after_changes_were_read_keeps_them() {
        let mut projects = Projects::new(Arc::new(FakeGit::default()));
        let root = Path::new(fixtures::PENSIVE_ROOT);
        let first = projects.start_read(root);
        assert!(projects.finish_read(root, first, Load::Ready(fixtures::changes())));

        let again = projects.start_read(root);
        let failed = Load::Failed("fatal: index file corrupt".into());
        assert!(!projects.finish_read(root, again, failed));
        assert!(matches!(projects.changes_load(root), Some(Load::Ready(_))));
    }

    #[gpui::test]
    async fn a_failed_read_says_why_and_reading_again_loads(cx: &mut TestAppContext) {
        let git = Arc::new(FakeGit::failing(FailingRead::Changes));
        let projects = cx.new(|_| Projects::new(git.clone()));
        let root = PathBuf::from(fixtures::PENSIVE_ROOT);
        let read = |cx: &mut TestAppContext| {
            projects.update(cx, |projects, cx| projects.read_changes(root.clone(), cx))
        };
        let load = |cx: &mut TestAppContext| {
            projects.read_with(cx, |projects, _| projects.changes_load(&root).cloned())
        };

        let first = read(cx);
        assert!(matches!(load(cx), Some(Load::Loading)));
        assert!(first.await.is_err());
        let Some(Load::Failed(why)) = load(cx) else {
            panic!("the failed read isn't kept");
        };
        assert!(why.contains("unable to read tree"), "{why}");

        git.fail(None);
        let again = read(cx);
        assert!(matches!(load(cx), Some(Load::Loading)));
        again.await.unwrap();
        assert!(matches!(load(cx), Some(Load::Ready(_))));
    }

    #[gpui::test]
    async fn a_file_that_failed_to_open_opens_when_asked_again(cx: &mut TestAppContext) {
        let git = Arc::new(FakeGit::failing(FailingRead::Versions));
        let projects = cx.new(|_| Projects::new(git.clone()));
        let root = PathBuf::from(fixtures::PENSIVE_ROOT);
        let key = FileKey {
            source: Source::Uncommitted,
            path: "crates/theme/src/colors.rs".into(),
        };
        let open = |cx: &mut TestAppContext| {
            projects.update(cx, |projects, cx| {
                projects.open_document(root.clone(), key.clone(), cx)
            })
        };
        let opened = |cx: &mut TestAppContext| {
            projects.read_with(cx, |projects, _| match projects.opened(&root, &key) {
                Some(Load::Loading) => "loading",
                Some(Load::Ready(Opened::Document(_))) => "document",
                Some(Load::Ready(Opened::Binary)) => "binary",
                Some(Load::Failed(_)) => "failed",
                None => "never asked",
            })
        };

        assert!(open(cx).await.is_err());
        assert_eq!(opened(cx), "failed");
        git.fail(None);
        let again = open(cx);
        assert_eq!(opened(cx), "loading");
        again.await.unwrap();
        assert_eq!(opened(cx), "document");
    }

    #[gpui::test]
    async fn opening_a_committed_rename_uses_the_changes_original_path(cx: &mut TestAppContext) {
        let root = PathBuf::from(fixtures::PENSIVE_ROOT);
        let projects = cx.new(|_| Projects::new(Arc::new(FakeGit::default())));
        projects
            .update(cx, |projects, cx| projects.read_changes(root.clone(), cx))
            .await
            .unwrap();
        let key = FileKey {
            source: Source::Commit("6284693".into()),
            path: "crates/model/src/projects.rs".into(),
        };
        projects
            .update(cx, |projects, cx| {
                projects.open_document(root.clone(), key.clone(), cx)
            })
            .await
            .unwrap();
        let document = projects.read_with(cx, |projects, _| {
            projects.document(&root, &key).unwrap().clone()
        });
        document.read_with(cx, |document, _| {
            let old = document.source_snapshot(crate::DocumentSide::Base);
            let new = document.source_snapshot(crate::DocumentSide::New);
            assert_eq!(old.source.path, Path::new("crates/model/src/workspace.rs"));
            assert_eq!(new.source.path, Path::new("crates/model/src/projects.rs"));
            assert!(old.present && new.present);
            assert!(!document.is_editable());
            assert_eq!(
                old.source.origin,
                crate::FileOrigin::Commit(Some("ef032a6".into()))
            );
            assert_eq!(
                new.source.origin,
                crate::FileOrigin::Commit(Some("6284693".into()))
            );
        });
    }

    #[gpui::test]
    async fn catalog_changes_reach_open_pending_and_future_documents(cx: &mut TestAppContext) {
        use crate::DocumentSide;
        let root = PathBuf::from(fixtures::PENSIVE_ROOT);
        let projects = cx.new(|_| Projects::new(Arc::new(FakeGit::default())));
        let key = FileKey {
            source: Source::Uncommitted,
            path: "crates/theme/src/colors.rs".into(),
        };
        let pending = projects.update(cx, |projects, cx| {
            projects.open_document(root.clone(), key.clone(), cx)
        });
        let mut registry = language::Registry::default();
        registry
            .associate(language::Association::Extension("rs".into()), "text")
            .unwrap();
        projects.update(cx, |projects, cx| {
            projects.set_languages(Arc::new(registry), cx)
        });
        pending.await.unwrap();
        let document = projects.read_with(cx, |projects, _| {
            projects.document(&root, &key).unwrap().clone()
        });
        let before = document.read_with(cx, |document, _| {
            document.source_snapshot(DocumentSide::New)
        });
        assert_eq!(before.language.language.as_str(), "text");
        projects.update(cx, |projects, cx| {
            projects.set_languages(Arc::new(language::Registry::default()), cx)
        });
        let after = document.read_with(cx, |document, _| {
            document.source_snapshot(DocumentSide::New)
        });
        assert_eq!(after.language.language.as_str(), "rust");
        assert_eq!(after.text.stamp(), before.text.stamp());
        assert!(!after.same_input(&before));
        let committed = FileKey {
            source: Source::Commit("5e35ea9".into()),
            path: "crates/ui/src/root.rs".into(),
        };
        projects
            .update(cx, |projects, cx| {
                projects.open_document(root.clone(), committed.clone(), cx)
            })
            .await
            .unwrap();
        let committed = projects.read_with(cx, |projects, _| {
            projects.document(&root, &committed).unwrap().clone()
        });
        committed.read_with(cx, |document, _| {
            assert!(!document.is_editable());
            assert_eq!(
                document
                    .source_snapshot(DocumentSide::New)
                    .language
                    .language
                    .as_str(),
                "rust"
            );
        });
    }

    #[gpui::test]
    async fn asking_for_more_earlier_commits_reads_again_but_fewer_doesnt(cx: &mut TestAppContext) {
        let projects = cx.new(|_| Projects::new(Arc::new(FakeGit::default())));
        let root = PathBuf::from(fixtures::PENSIVE_ROOT);
        let earlier = |count, cx: &mut TestAppContext| {
            projects.update(cx, |projects, cx| {
                projects.set_earlier(root.clone(), count, cx)
            });
            cx.run_until_parked();
            projects.read_with(cx, |projects, _| {
                projects.changes(&root).map(|changes| changes.earlier.len())
            })
        };
        assert_eq!(earlier(2, cx), None, "nothing reads before the changes do");
        let read = projects.update(cx, |projects, cx| projects.read_changes(root.clone(), cx));
        read.await.unwrap();
        assert_eq!(earlier(2, cx), Some(2));
        let all = earlier(usize::MAX, cx).unwrap();
        assert!(all > 2);
        assert_eq!(earlier(2, cx), Some(all));
    }

    #[gpui::test]
    async fn changes_are_read_against_the_base_the_project_file_names_and_warns_once_when_it_lacks_it(
        cx: &mut TestAppContext,
    ) {
        let git = Arc::new(FakeGit::default());
        let projects = cx.new(|_| Projects::new(git.clone()));
        let root = PathBuf::from(fixtures::PENSIVE_ROOT);
        let open = projects.update(cx, |projects, cx| projects.open(root.clone(), cx));
        open.await.unwrap();
        let read = |base: &str, cx: &mut TestAppContext| {
            let file = format!("base_branch = \"{base}\"\n");
            git.write_file(&root, Path::new(PROJECT_FILE), &file)
                .unwrap();
            projects.update(cx, |projects, cx| {
                projects.read_changes(root.clone(), cx).detach();
            });
            cx.run_until_parked();
            projects.read_with(cx, |projects, _| {
                let base = projects.changes(&root).unwrap().base.clone();
                base.map(|base| base.branch.to_string())
            })
        };
        let warnings = |cx: &mut TestAppContext| {
            cx.update(|cx| {
                let notices = Notices::global(cx);
                let held = notices.read(cx).held();
                held.iter().map(|held| held.count).collect::<Vec<_>>()
            })
        };
        assert_eq!(
            read("feat/command-palette", cx),
            None,
            "checked out, so it's the base"
        );
        assert!(warnings(cx).is_empty());
        assert_eq!(read("no-such-branch", cx).as_deref(), Some("master"));
        read("no-such-branch", cx);
        assert_eq!(
            warnings(cx),
            [1],
            "a read that finds it again doesn't warn again"
        );
    }

    #[gpui::test]
    async fn a_project_file_that_doesnt_parse_warns_and_changes_still_read(
        cx: &mut TestAppContext,
    ) {
        let git = Arc::new(FakeGit::default());
        let projects = cx.new(|_| Projects::new(git.clone()));
        let root = PathBuf::from(fixtures::PENSIVE_ROOT);
        git.write_file(&root, Path::new(PROJECT_FILE), "base_branch = dev\n")
            .unwrap();
        let read = projects.update(cx, |projects, cx| projects.read_changes(root.clone(), cx));
        read.await.unwrap();
        projects.read_with(cx, |projects, _| {
            let base = projects.changes(&root).unwrap().base.as_ref().unwrap();
            assert_eq!(base.branch, "master");
        });
        cx.update(|cx| {
            let notices = Notices::global(cx);
            let held = notices.read(cx).held();
            let held: Vec<_> = held
                .iter()
                .map(|held| (held.notice.severity, held.notice.origin))
                .collect();
            assert_eq!(held, [(Severity::Warning, Origin::Config)]);
        });
    }

    #[gpui::test]
    async fn a_base_picked_while_the_first_read_runs_is_read_against(cx: &mut TestAppContext) {
        let projects = cx.new(|_| Projects::new(Arc::new(FakeGit::default())));
        let root = PathBuf::from(fixtures::PENSIVE_ROOT);
        let open = projects.update(cx, |projects, cx| projects.open(root.clone(), cx));
        let project = open.await.unwrap();
        projects.update(cx, |projects, cx| {
            projects.read_changes(root.clone(), cx).detach();
            // Checked out in the root, so it has no base of its own.
            projects.set_base_branch(project, Some("feat/command-palette".into()), cx);
        });
        cx.run_until_parked();
        projects.read_with(cx, |projects, _| {
            assert!(projects.changes(&root).unwrap().base.is_none());
        });
    }
}

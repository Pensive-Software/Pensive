//! Sample projects and changes for mocks and tests: tarkka's are the ones drawn on the design
//! canvases.

mod changes;
pub mod contract;
mod fake_config;
mod fake_git;
mod fake_language_server;
mod fake_recent;
pub mod states;

pub use changes::changes;
pub use fake_config::FakeConfig;
pub use fake_git::{FailingRead, FakeGit, RefusedWrite, RemoteCall, SAMPLE_PROJECT_THEME};
pub use fake_language_server::{FAKE_SERVER, FakeLanguageServers};
pub use fake_recent::FakeRecent;

use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, SystemTime},
};

use crate::{
    Branch, Changes, FileChange, GitBackend, Identity, InProgress, Load, Merging, ProjectId,
    Projects, RemoteBranch, Repository, Stash, Tracking, Trust, TrustedRepositories, Worktree,
    WorktreeFiles,
};

const MINUTE: u64 = 60;
const HOUR: u64 = 60 * MINUTE;
const DAY: u64 = 24 * HOUR;
const WEEK: u64 = 7 * DAY;

pub const TARKKA: ProjectId = ProjectId(0);
/// The tarkka project's main worktree.
pub const TARKKA_ROOT: &str = "~/Projects/tarkka";
/// A tarkka worktree whose head is detached, as `git bisect` leaves it.
pub const TARKKA_DETACHED: &str = "~/Projects/tarkka-wt/bisect-scroll";
/// A portable syntax sample for editor mocks and tests, outside the sidebar timeline.
pub const SYNTAX_SAMPLE: &str = "review/Greeting.java";
/// A Rust sample that [`FakeLanguageServers`] reports problems, hints and hovers in, also outside
/// the timeline.
pub const LANGUAGE_SAMPLE: &str = "review/greeting.rs";
pub const HARBOR: ProjectId = ProjectId(1);
pub const LANTERN: ProjectId = ProjectId(2);
pub const GLYPH_UI: ProjectId = ProjectId(3);
pub const DOTFILES: ProjectId = ProjectId(4);
pub const ZED: ProjectId = ProjectId(5);

/// Six projects with worktrees and branches of every age the palette groups by, read through
/// `FakeGit`. Each main worktree's sample changes and files are already read.
pub fn projects() -> Projects {
    with_samples_read(projects_on(FakeGit::default()))
}

/// The same projects, with the worktrees agents left behind in harbor, and the commits harbor's
/// base lacks of each branch counted.
pub fn leftover_projects() -> Projects {
    let git = FakeGit::with_leftovers();
    let unmerged = git
        .unmerged("~/code/harbor".as_ref(), Trust::Trusted, None)
        .expect("a sample repository");
    let mut projects = with_samples_read(projects_on(git));
    projects.insert_unmerged(HARBOR, unmerged);
    projects
}

/// What deleting two of those worktrees says, as [`Projects::remove_worktree`] posts it.
pub fn leftover_notices() -> [crate::Notice; 2] {
    crate::projects::leftover_notices()
}

/// `projects` with each main worktree's sample changes and files read.
fn with_samples_read(mut projects: Projects) -> Projects {
    let samples = FakeGit::default();
    for (repository, _) in repositories() {
        let root = repository.root;
        let changes = samples
            .changes(&root, Trust::Trusted, usize::MAX, None)
            .expect("a sample repository");
        projects.want_earlier(root.clone(), usize::MAX);
        let files = samples
            .files(&root, Trust::Trusted)
            .expect("a sample repository");
        projects.insert_changes(root.clone(), Load::Ready(changes));
        projects.insert_files(root, files);
    }
    let file = crate::ProjectFile::parse(fake_git::SAMPLE_PROJECT_FILE).expect("the sample parses");
    projects.insert_run_configs(TARKKA, file.run);
    projects
}

/// The tarkka sample's files: its changed files that are on disk, and enough around them for a
/// tree.
pub fn worktree_files() -> WorktreeFiles {
    let paths = |paths: &[&str]| paths.iter().map(PathBuf::from).collect();
    WorktreeFiles {
        files: paths(&[
            ".gitignore",
            ".tarkka/project.toml",
            ".tarkka/themes/team-dusk.toml",
            "AGENTS.md",
            "Cargo.lock",
            "Cargo.toml",
            "README.md",
            "assets/icons/check.svg",
            "assets/icons/search.svg",
            "crates/components/Cargo.toml",
            "crates/components/src/icon.rs",
            "crates/components/src/lib.rs",
            "crates/components/src/palette.rs",
            "crates/components/src/palette/row.rs",
            "crates/components/src/palette/scope.rs",
            "crates/model/src/lib.rs",
            "crates/model/src/projects.rs",
            "crates/theme/src/colors.rs",
            "crates/theme/src/lib.rs",
            "crates/ui/src/lib.rs",
            "crates/ui/src/palette/mod.rs",
            "crates/ui/src/root.rs",
            "docs/architecture.md",
            "docs/design.md",
            "script/check",
        ]),
        ignored_files: Vec::new(),
        ignored_folders: paths(&["target"]),
    }
}

/// The same projects, with tarkka's [`stashes`] and its uncommitted files as `uncommitted`
/// leaves them, such as none right after a stash.
pub fn stashed_projects(uncommitted: fn(&mut Vec<FileChange>)) -> Projects {
    let mut projects = projects();
    let root = PathBuf::from(TARKKA_ROOT);
    let mut changes = Changes::clone(projects.changes(&root).expect("the samples are read"));
    changes.stashes = stashes();
    uncommitted(&mut changes.uncommitted);
    projects.insert_changes(root, Load::Ready(changes));
    projects
}

/// The same projects, with tarkka's changes as `change` leaves them.
pub fn changed_projects(change: fn(&mut Changes)) -> Projects {
    let mut projects = projects();
    let root = PathBuf::from(TARKKA_ROOT);
    let mut changes = Changes::clone(projects.changes(&root).expect("the samples are read"));
    change(&mut changes);
    projects.insert_changes(root, Load::Ready(changes));
    projects
}

/// The same projects, with tarkka's newest commit just amended under another title.
pub fn amended_projects() -> Projects {
    let mut projects = changed_projects(|changes| {
        let amended = &mut changes.commits[0];
        amended.title = "feat: open the palette with Ctrl K".into();
        amended.sha = "9c41d07".into();
    });
    projects.show_amended(&PathBuf::from(TARKKA_ROOT), "5e35ea9");
    projects
}

/// The same projects, with what `discarded` picks of tarkka's uncommitted files just discarded.
pub fn discarded_projects(discarded: fn(&FileChange) -> bool) -> Projects {
    let mut projects = projects();
    let root = PathBuf::from(TARKKA_ROOT);
    let files = &projects
        .changes(&root)
        .expect("the samples are read")
        .uncommitted;
    let paths: Vec<_> = files.iter().filter(|file| discarded(file)).collect();
    let paths: Vec<_> = paths.into_iter().map(|file| file.path.clone()).collect();
    projects.show_discarded(&root, &paths);
    projects
}

/// The same projects with tarkka's detached worktree read. It has the main worktree's changes,
/// partway through merging master when `merging` is set.
pub fn detached_projects(merging: bool) -> Projects {
    let mut projects = projects();
    let root = PathBuf::from(TARKKA_ROOT);
    let mut changes = Changes::clone(projects.changes(&root).expect("the samples are read"));
    changes.in_progress = merging.then(|| {
        InProgress::Merge(Merging {
            from: "master".into(),
            message: "Merge branch 'master'".into(),
        })
    });
    projects.insert_changes(TARKKA_DETACHED.into(), Load::Ready(changes));
    projects
}

/// Tarkka's stashes, newest first: two on its branch, then one on a linked worktree's branch
/// and one made outside Tarkka, which Git named after its commit.
pub fn stashes() -> Vec<Stash> {
    let stash = |sha: &str, branch: &str, message: &str, seconds| Stash {
        sha: sha.to_string().into(),
        branch: Some(branch.to_string().into()),
        message: message.to_string().into(),
        made: as_of() - Duration::from_secs(seconds),
    };
    vec![
        stash(
            "57a5c0de1",
            "feat/command-palette",
            "palette.rs, row.rs and 3 more",
            12 * MINUTE,
        ),
        stash("57a5c0de2", "feat/command-palette", "design.md", DAY),
        stash(
            "57a5c0de3",
            "fix/gutter-icons",
            "gutter.rs, icon.rs",
            3 * DAY,
        ),
        stash(
            "57a5c0de4",
            "master",
            "6284693 feat: add projects, worktrees",
            2 * WEEK,
        ),
    ]
}

/// The same projects with nothing changed in any worktree.
pub fn clean_projects() -> Projects {
    projects_on(FakeGit::clean())
}

/// The same projects with each main worktree's changes still being read.
pub fn loading_projects() -> Projects {
    let mut projects = projects_on(FakeGit::default());
    for (repository, _) in repositories() {
        projects.insert_changes(repository.root, Load::Loading);
    }
    projects
}

/// The same projects, where Git fails `read`.
pub fn failing_projects(read: FailingRead) -> Projects {
    projects_on(FakeGit::failing(read))
}

/// Every sample repository, which the sample projects trust so their servers start.
pub fn trusted() -> TrustedRepositories {
    TrustedRepositories::new(repositories().into_iter().map(|(repository, _)| {
        let key = trust_key(&repository.root.to_string_lossy());
        (repository.root, key)
    }))
}

/// The trust key the sample repository at `root` keeps in its Git config.
pub fn trust_key(root: &str) -> String {
    format!("trust key of {root}")
}

/// The sample projects, reading through `git`, with every sample repository trusted. Trust needs
/// the key a project's repository keeps, so a worktree no project holds is never trusted.
pub fn trusting(git: Arc<FakeGit>) -> Projects {
    let mut projects = Projects::new(git.clone());
    projects.insert_trusted(trusted());
    for (repository, opened) in repositories() {
        // As `git` reads it, so a checked-out branch's upstream agrees with its changes.
        let read = git.repository(&repository.root, Trust::Trusted);
        projects.add(read.unwrap_or(repository), opened);
    }
    projects
}

fn projects_on(git: FakeGit) -> Projects {
    let mut projects = trusting(Arc::new(git));
    projects.as_of = Some(as_of());
    projects
}

/// The time the samples are as of, which the projects' and notices' clocks read in place of the
/// real one so that mocks draw the same every time.
pub fn as_of() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

/// The sample repositories in `ProjectId` order, each with when it was last opened.
fn repositories() -> Vec<(Repository, SystemTime)> {
    let ago = |seconds: u64| as_of() - Duration::from_secs(seconds);
    let detached = |path: &str, changed| Worktree {
        path: path.into(),
        branch: None,
        last_change: ago(changed),
        // `FakeGit` counts both when it reads the repository.
        uncommitted: 0,
        commits_only_here: 0,
    };
    let worktree = |path: &str, branch: &str, changed| Worktree {
        branch: Some(branch.to_string().into()),
        ..detached(path, changed)
    };
    let branch = |name: &str, committed| Branch {
        name: name.to_string().into(),
        last_commit: ago(committed),
        upstream: None,
    };
    let tracking = |name: &str, committed, upstream| Branch {
        upstream: Some(upstream),
        ..branch(name, committed)
    };
    let counts = |ahead, behind| Tracking::Counts { ahead, behind };
    let remote = |remote: &str, branches: &[(&str, u64)]| -> Vec<RemoteBranch> {
        let branch = |&(name, committed)| RemoteBranch::new(remote, name, ago(committed));
        branches.iter().map(branch).collect()
    };
    let repository = |root: &str, worktrees, branches, remote_branches, opened| {
        let repository = Repository {
            root: root.into(),
            worktrees,
            branches,
            remote_branches,
            identity: Identity {
                first_commits: vec![format!("first commit of {root}")],
                ..Identity::default()
            },
            trust_key: Some(trust_key(root)),
        };
        (repository, ago(opened))
    };

    vec![
        repository(
            "~/Projects/tarkka",
            vec![
                worktree("~/Projects/tarkka", "feat/command-palette", 3 * HOUR),
                worktree(
                    "~/Projects/tarkka-wt/palette-scopes",
                    "feat/palette-scopes",
                    4 * MINUTE,
                ),
                worktree(
                    "~/Projects/tarkka-wt/fuzzy-ranking",
                    "fix/fuzzy-ranking",
                    11 * MINUTE,
                ),
                worktree(
                    "~/Projects/tarkka-wt/gutter-icons",
                    "fix/gutter-icons",
                    2 * DAY,
                ),
                detached(TARKKA_DETACHED, 35 * MINUTE),
            ],
            vec![
                branch("feat/command-palette", 3 * HOUR),
                tracking("master", 2 * WEEK, counts(0, 5)),
            ],
            remote(
                "origin",
                &[
                    ("master", 40 * MINUTE),
                    ("feat/command-palette", 3 * HOUR),
                    ("morgan/devtools-panel", 6 * DAY),
                ],
            ),
            2 * MINUTE,
        ),
        repository(
            "~/code/harbor",
            vec![
                worktree("~/code/harbor", "morgan/ui-scaling", 26 * MINUTE),
                worktree(
                    "~/code/harbor-wt/settings-search",
                    "agent/settings-search",
                    HOUR + 5 * MINUTE,
                ),
                worktree(
                    "~/code/harbor-wt/tooltip-clip",
                    "fix/tooltip-clip",
                    5 * HOUR,
                ),
            ],
            vec![
                branch("morgan/ui-scaling", 26 * MINUTE),
                tracking("morgan/gui-tooltips", DAY, counts(2, 0)),
                tracking("morgan/fix-locale-fallback", 3 * DAY, counts(1, 3)),
                tracking("fix/crash-on-resize", WEEK, Tracking::Gone),
                branch("hotfix/1.8.2", 2 * WEEK),
                tracking("master", 2 * WEEK, counts(0, 12)),
            ],
            [
                remote(
                    "origin",
                    &[
                        ("master", 40 * MINUTE),
                        ("morgan/fix-locale-fallback", 2 * DAY),
                        ("morgan/gui-tooltips", 4 * DAY),
                        ("morgan/ui-scaling", 26 * MINUTE),
                        ("release/1.9", 2 * DAY),
                    ],
                ),
                remote("fork", &[("master", 3 * WEEK), ("release/1.9", 3 * WEEK)]),
                remote(
                    "team/mirror",
                    &[("release/1.9", 4 * WEEK), ("feat/offline-sync", 5 * DAY)],
                ),
            ]
            .concat(),
            26 * MINUTE,
        ),
        repository(
            "~/code/lantern",
            vec![
                worktree("~/code/lantern", "feat/thumbnail-batch", 3 * DAY),
                worktree(
                    "~/code/lantern-wt/thumbnail-manifest",
                    "agent/thumbnail-manifest",
                    48 * MINUTE,
                ),
            ],
            Vec::new(),
            Vec::new(),
            48 * MINUTE,
        ),
        repository(
            "~/code/glyph-ui",
            vec![
                worktree("~/code/glyph-ui", "main", 4 * WEEK),
                worktree("~/code/glyph-ui-wt/lint-pass", "chore/lint-pass", 2 * HOUR),
            ],
            vec![branch("feat/gpu-instancing", 3 * WEEK)],
            Vec::new(),
            2 * HOUR,
        ),
        repository(
            "~/dotfiles",
            vec![worktree("~/dotfiles", "main", 6 * WEEK)],
            Vec::new(),
            Vec::new(),
            3 * DAY,
        ),
        repository(
            "~/src/zed",
            vec![worktree("~/src/zed", "main", 5 * WEEK)],
            Vec::new(),
            Vec::new(),
            5 * WEEK,
        ),
    ]
}

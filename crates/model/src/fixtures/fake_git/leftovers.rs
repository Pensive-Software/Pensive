//! Harbor with the worktrees agents leave behind, one in each state the worktree list tells
//! apart.

use std::{path::Path, sync::Arc, time::Duration};

use super::{FakeGit, FakeWorktree, Recorded, sample_mut};
use crate::{
    Base, Branch, Commit, Upstream, Worktree,
    fixtures::{DAY, HOUR, MINUTE, as_of},
};

const HARBOR_ROOT: &str = "~/code/harbor";

/// A linked worktree of harbor's: the folder it's in beside the repository, its branch unless
/// its head is detached, how long ago it changed, its uncommitted files, how many commits its
/// base lacks, and whether its branch has an upstream.
struct Leftover {
    folder: &'static str,
    branch: Option<&'static str>,
    changed: u64,
    uncommitted: &'static [&'static str],
    commits: usize,
    pushed: bool,
}

const LEFTOVERS: [Leftover; 5] = [
    Leftover {
        folder: "settings-search",
        branch: Some("agent/settings-search"),
        changed: HOUR + 5 * MINUTE,
        uncommitted: &[
            "notes.md",
            "src/settings/index.rs",
            "src/settings/search.rs",
        ],
        commits: 4,
        pushed: false,
    },
    Leftover {
        folder: "tooltip-clip",
        branch: Some("fix/tooltip-clip"),
        changed: 5 * HOUR,
        uncommitted: &[],
        commits: 0,
        pushed: true,
    },
    Leftover {
        folder: "keymap-export",
        branch: Some("agent/keymap-export"),
        changed: 2 * DAY,
        uncommitted: &["keymap.json"],
        commits: 0,
        pushed: true,
    },
    Leftover {
        folder: "retry-backoff",
        branch: Some("agent/retry-backoff"),
        changed: 3 * DAY,
        uncommitted: &[],
        commits: 2,
        pushed: true,
    },
    Leftover {
        folder: "bisect-1.8",
        branch: None,
        changed: 6 * DAY,
        uncommitted: &[],
        commits: 0,
        pushed: false,
    },
];

impl Leftover {
    fn worktree(&self) -> Worktree {
        Worktree {
            path: Path::new("~/code/harbor-wt").join(self.folder),
            branch: self.branch.map(Into::into),
            last_change: as_of() - Duration::from_secs(self.changed),
            // `FakeGit` counts both when it reads the repository.
            uncommitted: 0,
            commits_only_here: 0,
        }
    }

    /// Its files and commits. None of its commits is pushed.
    fn state(&self) -> FakeWorktree {
        let mut state = FakeWorktree::default();
        for file in self.uncommitted {
            state
                .create(Path::new(file))
                .expect("the worktree is empty");
        }
        let commit = |number| Recorded {
            commit: Commit {
                sha: format!("1ef70{number:035x}").into(),
                title: format!("Step {}", number + 1).into(),
                description: None,
                pushed: false,
                merge: false,
                files: Arc::default(),
            },
            versions: Vec::new(),
        };
        state.commits = (0..self.commits).rev().map(commit).collect();
        state.base = Some(Base {
            branch: "master".into(),
            named: false,
        });
        state.upstream = self.pushed.then(|| Upstream {
            remote: "origin".into(),
            behind: 0,
        });
        state
    }
}

impl FakeGit {
    /// The samples, with harbor's linked worktrees as agents left them: merged or not, with and
    /// without uncommitted files, and one on a detached head.
    pub fn with_leftovers() -> Self {
        let git = Self::default();
        let mut repositories = git.repositories.lock().expect("not poisoned");
        let harbor = sample_mut(&mut repositories, Path::new(HARBOR_ROOT)).expect("a sample");
        let mut worktrees = git.worktrees.lock().expect("not poisoned");
        harbor.worktrees.truncate(1);
        for leftover in &LEFTOVERS {
            let worktree = leftover.worktree();
            // The samples list a linked worktree's branch only as its worktree.
            harbor
                .branches
                .extend(worktree.branch.iter().map(|name| Branch {
                    name: name.clone(),
                    last_commit: worktree.last_change,
                    upstream: None,
                }));
            worktrees.insert(worktree.path.clone(), leftover.state());
            harbor.worktrees.push(worktree);
        }
        drop((repositories, worktrees));
        git
    }
}

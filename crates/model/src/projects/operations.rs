//! Git work that `Projects` runs for the views, which they watch rather than own: what's running,
//! one of each at a time, and how each one went, for every window to show.

use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow};
use futures::channel::oneshot;
use gpui::{Context, EventEmitter, SharedString, Task};

use super::Projects;
use crate::{Claim, Failure, Notice, Notices, Origin};

/// Git work a control in a worktree starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GitWork {
    Fetch,
    Pull,
    Push,
    Commit,
    Stash,
    PopStash,
    ApplyStash,
    DropStash,
    ContinueRebase,
    AbortMerge,
    AbortRebase,
}

impl GitWork {
    pub const ALL: [GitWork; 11] = [
        GitWork::Fetch,
        GitWork::Pull,
        GitWork::Push,
        GitWork::Commit,
        GitWork::Stash,
        GitWork::PopStash,
        GitWork::ApplyStash,
        GitWork::DropStash,
        GitWork::ContinueRebase,
        GitWork::AbortMerge,
        GitWork::AbortRebase,
    ];

    /// Whether it talks to the remotes, which two at once of in one repository can make fail.
    pub(super) fn reaches_remote(self) -> bool {
        matches!(self, GitWork::Fetch | GitWork::Pull | GitWork::Push)
    }

    /// What it says when Git refused, such as "Couldn't push".
    pub fn failed(self) -> &'static str {
        match self {
            GitWork::Fetch => "Couldn't fetch",
            GitWork::Pull => "Couldn't pull",
            GitWork::Push => "Couldn't push",
            GitWork::Commit => "Couldn't commit",
            GitWork::Stash => "Couldn't stash",
            GitWork::PopStash => "Couldn't pop stash",
            GitWork::ApplyStash => "Couldn't apply stash",
            GitWork::DropStash => "Couldn't drop stash",
            GitWork::ContinueRebase => "Couldn't continue the rebase",
            GitWork::AbortMerge => "Couldn't abort the merge",
            GitWork::AbortRebase => "Couldn't abort the rebase",
        }
    }

    /// What Git is doing while it runs, such as "pushing".
    fn doing(self) -> &'static str {
        match self {
            GitWork::Fetch => "fetching",
            GitWork::Pull => "pulling",
            GitWork::Push => "pushing",
            GitWork::Commit => "committing",
            GitWork::Stash => "stashing",
            GitWork::PopStash => "popping a stash",
            GitWork::ApplyStash => "applying a stash",
            GitWork::DropStash => "dropping a stash",
            GitWork::ContinueRebase => "continuing a rebase",
            GitWork::AbortMerge => "aborting a merge",
            GitWork::AbortRebase => "aborting a rebase",
        }
    }

    /// What it says once Git did it, such as "Pushed".
    pub fn done(self) -> &'static str {
        match self {
            GitWork::Fetch => "Fetched",
            GitWork::Pull => "Pulled",
            GitWork::Push => "Pushed",
            GitWork::Commit => "Committed",
            GitWork::Stash => "Stashed",
            GitWork::PopStash => "Popped",
            GitWork::ApplyStash => "Applied",
            GitWork::DropStash => "Dropped",
            GitWork::ContinueRebase => "Rebased",
            GitWork::AbortMerge | GitWork::AbortRebase => "Aborted",
        }
    }
}

/// Work that runs to the end whatever happens to the window that started it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Operation {
    /// Cloning `url` into `path`. One runs at a time.
    Clone { url: String, path: PathBuf },
    /// Making an empty repository at `path`.
    Create { path: PathBuf },
    /// `work` in the worktree at `worktree`. Each runs once at a time in each worktree.
    Git { worktree: PathBuf, work: GitWork },
    /// Deleting the linked worktree at `folder`.
    RemoveWorktree { folder: PathBuf },
    /// Deleting the branch `branch` of the repository at `root`.
    DeleteBranch { root: PathBuf, branch: SharedString },
}

impl Operation {
    pub fn git(worktree: &Path, work: GitWork) -> Self {
        Operation::Git {
            worktree: worktree.to_path_buf(),
            work,
        }
    }

    /// What it says once it's done, such as "Pushed" or "Cloned zed".
    pub fn done(&self) -> Notice {
        let title: SharedString = match self {
            Operation::Clone { path, .. } => format!("Cloned {}", folder_name(path)).into(),
            Operation::Create { path } => format!("Created {}", folder_name(path)).into(),
            Operation::Git { work, .. } => work.done().into(),
            Operation::RemoveWorktree { .. } => "Worktree deleted".into(),
            Operation::DeleteBranch { .. } => "Branch deleted".into(),
        };
        Notice::done(title, Origin::Git)
    }

    /// What it says when it failed with `error`, titled as the notices hold the failure.
    pub fn failed(&self, error: &anyhow::Error) -> Notice {
        Notice::failed(self.failed_title(), Origin::Git, error)
    }

    fn failed_title(&self) -> SharedString {
        match self {
            Operation::Clone { url, .. } => format!("Couldn't clone {url}").into(),
            Operation::Create { path } => format!("Couldn't create {}", path.display()).into(),
            Operation::Git { work, .. } => work.failed().into(),
            Operation::RemoveWorktree { .. } => "Couldn't delete worktree".into(),
            Operation::DeleteBranch { .. } => "Couldn't delete branch".into(),
        }
    }
}

/// The last part of `path`, such as zed for ~/Projects/zed.
pub(super) fn folder_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// What a title bar claims about repositories being made.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Made {
    Clones,
    Create(PathBuf),
}

/// An operation finished, with what it says about how it went.
#[derive(Clone, Debug)]
pub struct Finished {
    pub operation: Operation,
    pub notice: Notice,
}

impl EventEmitter<Finished> for Projects {}

impl Projects {
    pub fn running(&self, operation: &Operation) -> bool {
        self.running.contains(operation)
    }

    /// The name of the repository being cloned, if one is.
    pub fn cloning(&self) -> Option<String> {
        self.running.iter().find_map(|operation| match operation {
            Operation::Clone { path, .. } => Some(folder_name(path)),
            _ => None,
        })
    }

    /// Starts `operation` with `start`, which gets how to report a failure, unless it's already
    /// running, or it's a clone and another is. A refused start fails without a report, since the
    /// operation already running reports how it went. Once it's done, what `said` gives for the
    /// result is posted, and [`Finished`] carries it, or else the operation's success or failure.
    pub(super) fn run<T: Send + 'static>(
        &mut self,
        operation: Operation,
        start: impl FnOnce(&mut Self, Failure, &mut Context<Self>) -> Task<Result<T>>,
        said: impl FnOnce(&T) -> Option<Notice> + 'static,
        cx: &mut Context<Self>,
    ) -> Task<Result<T>> {
        if let Some(refused) = self.refuse(&operation) {
            return Task::ready(Err(anyhow!(refused)));
        }
        self.running.insert(operation.clone());
        cx.notify();
        let failure = self.failure(&operation);
        let work = start(self, failure, cx);
        let (done, result) = oneshot::channel();
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let said = result.as_ref().ok().and_then(said);
            let notice = match (&said, &result) {
                (Some(said), _) => said.clone(),
                (None, Ok(_)) => operation.done(),
                (None, Err(error)) => operation.failed(error),
            };
            this.update(cx, |this, cx| {
                this.running.remove(&operation);
                if let Some(said) = said {
                    Notices::post(said, cx);
                }
                cx.emit(Finished { operation, notice });
                cx.notify();
            })
            .ok();
            done.send(result).ok();
        })
        .detach();
        cx.background_executor().spawn(async move { result.await? })
    }

    /// A claim on how every clone went, for a title bar, which shows each one.
    pub fn claim_clones(&self) -> Claim {
        self.made_claims.claim(Made::Clones)
    }

    /// A claim on how making a repository at `path` went, for the title bar of the window that
    /// asked, which is the one that shows it.
    pub fn claim_create(&self, path: &Path) -> Claim {
        self.made_claims.claim(Made::Create(path.to_path_buf()))
    }

    /// A claim on how `work` in `worktree` went, for a control that shows it.
    pub fn claim(&self, worktree: &Path, work: GitWork) -> Claim {
        self.git_claims.claim((worktree.to_path_buf(), work))
    }

    /// How `operation` reports a failure: held without a toast while something claims it.
    fn failure(&self, operation: &Operation) -> Failure {
        let title = operation.failed_title();
        match operation {
            Operation::Clone { .. } => {
                Failure::unless_claimed(title, &self.made_claims, Made::Clones)
            }
            Operation::Create { path } => {
                Failure::unless_claimed(title, &self.made_claims, Made::Create(path.clone()))
            }
            Operation::Git { worktree, work } => {
                Failure::unless_claimed(title, &self.git_claims, (worktree.clone(), *work))
            }
            // No control shows how a delete went, so a refused one toasts.
            Operation::RemoveWorktree { .. } | Operation::DeleteBranch { .. } => title.into(),
        }
    }

    /// Why `operation` can't start now, such as "Already pushing in ~/Projects/tarkka".
    fn refuse(&self, operation: &Operation) -> Option<String> {
        match operation {
            Operation::Clone { .. } => self.cloning().map(|name| format!("Already cloning {name}")),
            _ if !self.running(operation) => None,
            Operation::Create { path } => Some(format!("Already creating {}", path.display())),
            Operation::Git { worktree, work } => Some(format!(
                "Already {} in {}",
                work.doing(),
                worktree.display()
            )),
            Operation::RemoveWorktree { folder } => {
                Some(format!("Already deleting {}", folder.display()))
            }
            Operation::DeleteBranch { branch, .. } => Some(format!("Already deleting {branch}")),
        }
    }

    /// Shows `operation` running, as if it had just started.
    #[cfg(any(test, feature = "fixtures"))]
    pub fn show_running(&mut self, operation: Operation) {
        self.running.insert(operation);
    }
}

#[cfg(test)]
mod tests {
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
        sync::Arc,
    };

    use gpui::{AppContext as _, Entity, TestAppContext};

    use super::*;
    use crate::{TrustedRepositories, fixtures};

    fn projects(cx: &mut TestAppContext) -> Entity<Projects> {
        cx.new(|_| fixtures::trusting(Arc::default()))
    }

    #[gpui::test]
    async fn a_second_commit_while_one_runs_is_refused(cx: &mut TestAppContext) {
        let projects = projects(cx);
        let root = PathBuf::from(fixtures::TARKKA_ROOT);
        projects
            .update(cx, |projects, cx| projects.read_changes(root.clone(), cx))
            .await
            .unwrap();
        let (first, second) = projects.update(cx, |projects, cx| {
            let first = projects.commit(&root, "First".into(), cx);
            (first, projects.commit(&root, "Second".into(), cx))
        });
        let refused = second.await.unwrap_err().to_string();
        assert_eq!(refused, "Already committing in ~/Projects/tarkka");
        first.await.unwrap();
        projects.read_with(cx, |projects, _| {
            let commits = &projects.changes(&root).unwrap().commits;
            assert_eq!(commits[0].title, "First");
            assert!(commits.iter().all(|commit| commit.title != "Second"));
        });
        // The refusal isn't news: the commit running says how it went.
        let notices = cx.update(Notices::global);
        notices.read_with(cx, |notices, _| assert_eq!(notices.counts(), (0, 0)));
    }

    #[gpui::test]
    async fn one_clone_runs_at_a_time(cx: &mut TestAppContext) {
        let projects = cx.new(|_| {
            let mut projects = Projects::new(Arc::new(fixtures::FakeGit::default()));
            projects.insert_trusted(TrustedRepositories::default());
            projects
        });
        let clone = |name: &str, projects: &mut Projects, cx: &mut Context<Projects>| {
            let path = PathBuf::from("~/Projects").join(name);
            projects.clone_repository(fixtures::TARKKA_ROOT.into(), path, cx)
        };
        let (first, second) = projects.update(cx, |projects, cx| {
            let first = clone("tarkka-copy", projects, cx);
            assert_eq!(projects.cloning().as_deref(), Some("tarkka-copy"));
            (first, clone("tarkka-other", projects, cx))
        });
        let refused = second.await.unwrap_err().to_string();
        assert_eq!(refused, "Already cloning tarkka-copy");
        first.await.unwrap();
        projects.read_with(cx, |projects, _| assert_eq!(projects.cloning(), None));
    }

    #[gpui::test]
    async fn finishing_says_how_it_went_after_the_changes_are_read(cx: &mut TestAppContext) {
        let projects = projects(cx);
        let root = PathBuf::from(fixtures::TARKKA_ROOT);
        projects
            .update(cx, |projects, cx| projects.read_changes(root.clone(), cx))
            .await
            .unwrap();
        let said = Rc::new(RefCell::new(Vec::new()));
        let ahead = Rc::new(Cell::new(None));
        cx.update(|cx| {
            let (said, ahead) = (said.clone(), ahead.clone());
            cx.subscribe(&projects, move |projects, finished: &Finished, cx| {
                let changes = projects.read(cx).changes(Path::new(fixtures::TARKKA_ROOT));
                ahead.set(changes.map(|changes| changes.ahead_of_upstream()));
                said.borrow_mut().push(finished.clone());
            })
            .detach()
        });
        let push = projects.update(cx, |projects, cx| {
            let push = projects.push(&root, cx);
            assert!(projects.running(&Operation::git(&root, GitWork::Push)));
            push
        });
        push.await.unwrap();
        let said = said.borrow();
        assert_eq!(said.len(), 1);
        assert_eq!(said[0].operation, Operation::git(&root, GitWork::Push));
        assert_eq!(said[0].notice.title, "Pushed");
        assert_eq!(ahead.get(), Some(0));
        projects.read_with(cx, |projects, _| {
            assert!(!projects.running(&Operation::git(&root, GitWork::Push)))
        });
    }
}

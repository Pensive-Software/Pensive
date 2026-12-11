//! Git commands that change a repository, one at a time, each followed by a read of the changes.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use anyhow::Result;
use futures::{FutureExt as _, channel::oneshot, future::Shared};
use gpui::{Context, SharedString, Task};

use super::{GitWork, Operation, ProjectId, Projects, Trust, WorktreeState};
use crate::{
    Checkout, Failure, FileChange, GitBackend, Load, Merged, Notice, Origin, Prompts, Reconcile,
    Restore, Restored, Severity,
};

/// How long a fetch in the background waits after the last one.
const BACKGROUND_FETCH_EVERY: Duration = Duration::from_secs(5 * 60);

impl WorktreeState {
    /// Stages `paths` in the cached changes, or unstages them, and returns the pathspecs that
    /// do the same in Git's index. None before changes are read.
    fn set_staged(&mut self, paths: &[PathBuf], staged: bool) -> Option<Vec<PathBuf>> {
        let Some(Load::Ready(changes)) = self.changes.as_mut() else {
            return None;
        };
        let changes = Arc::make_mut(changes);
        changes.set_staged_paths(paths, staged);
        Some(changes.staging_pathspecs(paths, staged))
    }
}

impl Projects {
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
        self.write_staging(worktree, &[path.to_path_buf()], staged, cx);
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
        self.write_staging(worktree, &paths, staged, cx);
    }

    fn write_staging(
        &mut self,
        worktree: &Path,
        paths: &[PathBuf],
        staged: bool,
        cx: &mut Context<Self>,
    ) {
        let state = self.worktrees.get_mut(worktree);
        let Some(pathspecs) = state.and_then(|state| state.set_staged(paths, staged)) else {
            return;
        };
        cx.notify();

        let title = if staged {
            "Couldn't stage"
        } else {
            "Couldn't unstage"
        };
        let worktree = worktree.to_path_buf();
        self.writes.push(
            async move |this, cx| {
                let Ok(write) = this.update(cx, |this, cx| {
                    this.call_git(
                        &worktree,
                        title,
                        move |git, path, trust| git.set_staged(path, trust, &pathspecs, staged),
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
    /// reported and returned. A second commit while one runs is refused, so its message is never
    /// taken for the first's.
    pub fn commit(
        &mut self,
        worktree: &Path,
        message: String,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        self.write_work(
            worktree,
            GitWork::Commit,
            cx,
            move |git, worktree, trust| git.commit(worktree, trust, &message),
        )
    }

    /// Downloads what `worktree`'s remotes have, so its changes and its project's branches say
    /// how far behind they are. Git may ask for a password.
    pub fn fetch(&mut self, worktree: &Path, cx: &mut Context<Self>) -> Task<Result<()>> {
        let project = self.project_at(worktree);
        let fetch = self.write_work(worktree, GitWork::Fetch, cx, |git, worktree, trust| {
            git.fetch(worktree, trust, Prompts::Allowed)
        });
        cx.spawn(async move |this, cx| {
            if fetch.await?
                && let Some(project) = project
            {
                let read = this.update(cx, |this, cx| this.read_repository(project, cx))?;
                read.await.ok();
            }
            Ok(())
        })
    }

    /// [`Self::fetch`] that the user didn't ask for, skipped in a repository that isn't trusted,
    /// that Tarkka fetched in the last five minutes, or where the user's own work is talking to
    /// the remotes. It runs beside the writes rather than in line with them, so a slow remote
    /// never holds up a commit, but the user's fetch, pull or push waits for it. Git asks for no
    /// password, and a failure is held for the badge without a toast, in place of the last one.
    /// The changes and branches are only read again when a remote branch moved.
    pub fn fetch_in_background(&mut self, worktree: &Path, cx: &mut Context<Self>) {
        let Some(project) = self.project_at(worktree) else {
            return;
        };
        if self.trust(worktree) != Trust::Trusted || self.reaching_remote(project) {
            return;
        }
        let now = self.now();
        let state = self.project_states.entry(project).or_default();
        let since = state.fetched.and_then(|at| now.duration_since(at).ok());
        if since.is_some_and(|since| since < BACKGROUND_FETCH_EVERY) {
            return;
        }
        state.fetched = Some(now);
        let fetch = self.call_git(
            worktree,
            Failure::quiet("Couldn't fetch in the background"),
            |git, worktree, trust| git.fetch(worktree, trust, Prompts::Never),
            cx,
        );
        let fetching = cx
            .spawn(async move |_, _| fetch.await.unwrap_or(false))
            .shared();
        let state = self.project_states.entry(project).or_default();
        state.fetching = Some(fetching.clone());
        let worktree = worktree.to_path_buf();
        cx.spawn(async move |this, cx| {
            if !fetching.await {
                return;
            }
            let reads = this.update(cx, |this, cx| {
                (
                    this.read_changes(worktree, cx),
                    this.read_repository(project, cx),
                )
            });
            if let Ok((changes, branches)) = reads {
                changes.await.ok();
                branches.await.ok();
            }
        })
        .detach();
    }

    /// Whether the user's fetch, pull or push is running or waiting in one of `project`'s
    /// worktrees.
    fn reaching_remote(&self, project: ProjectId) -> bool {
        let Some(project) = self.project(project) else {
            return false;
        };
        let worktrees = &project.repository.worktrees;
        self.running.iter().any(|operation| match operation {
            Operation::Git { worktree, work } => {
                work.reaches_remote() && worktrees.iter().any(|it| &it.path == worktree)
            }
            _ => false,
        })
    }

    /// Moves `worktree`'s branch up to its upstream, refusing to merge or rebase.
    pub fn pull(&mut self, worktree: &Path, cx: &mut Context<Self>) -> Task<Result<()>> {
        self.write_work(worktree, GitWork::Pull, cx, |git, worktree, trust| {
            git.pull(worktree, trust)
        })
    }

    /// Brings an upstream `worktree`'s branch has diverged from into it, by a merge or a rebase.
    /// Stopping on conflicts isn't a failure: it's posted as a warning, and the changes then show
    /// what's left to finish.
    pub fn pull_with(
        &mut self,
        worktree: &Path,
        how: Reconcile,
        cx: &mut Context<Self>,
    ) -> Task<Result<Merged>> {
        let stopped = move |merged: &Merged| {
            (*merged == Merged::Conflicted).then(|| stopped_on_conflicts(how))
        };
        self.write_work_saying(
            worktree,
            GitWork::Pull,
            stopped,
            cx,
            move |git, at, trust| git.pull_with(at, trust, how),
        )
    }

    /// Goes on with the rebase left to finish in `worktree`. Stopping again on the next commit
    /// that conflicts isn't a failure, and is posted as a warning.
    pub fn continue_rebase(
        &mut self,
        worktree: &Path,
        cx: &mut Context<Self>,
    ) -> Task<Result<Merged>> {
        let stopped = |merged: &Merged| {
            (*merged == Merged::Conflicted).then(|| stopped_on_conflicts(Reconcile::Rebase))
        };
        let work = GitWork::ContinueRebase;
        self.write_work_saying(worktree, work, stopped, cx, |git, worktree, trust| {
            git.continue_rebase(worktree, trust)
        })
    }

    /// Puts `worktree` and its branch back as they were before the rebase left to finish.
    pub fn abort_rebase(&mut self, worktree: &Path, cx: &mut Context<Self>) -> Task<Result<()>> {
        self.write_work(
            worktree,
            GitWork::AbortRebase,
            cx,
            |git, worktree, trust| git.abort_rebase(worktree, trust),
        )
    }

    /// Sends `worktree`'s commits to its upstream, setting one up when there's none.
    pub fn push(&mut self, worktree: &Path, cx: &mut Context<Self>) -> Task<Result<()>> {
        self.write_work(worktree, GitWork::Push, cx, |git, worktree, trust| {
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
            Checkout::New(_) | Checkout::NewFrom { .. } | Checkout::Track { .. } => {
                "Couldn't create branch"
            }
        };
        // No control shows a refused checkout, so it toasts.
        let write = self.write(worktree, title.into(), cx, move |git, worktree, trust| {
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

    /// Adds a worktree at `folder` with a branch checked out, a new one starting where `worktree`
    /// is, then reads the project's worktrees and branches again, whether or not Git added it.
    /// Returns its path as the repository lists it, for showing it.
    pub fn add_worktree(
        &mut self,
        project: ProjectId,
        worktree: &Path,
        folder: PathBuf,
        checkout: Checkout,
        cx: &mut Context<Self>,
    ) -> Task<Result<PathBuf>> {
        let write = self.write(
            worktree,
            "Couldn't create worktree".into(),
            cx,
            move |git, worktree, trust| git.add_worktree(worktree, trust, &folder, &checkout),
        );
        cx.spawn(async move |this, cx| {
            let added = write.await;
            let read = this.update(cx, |this, cx| this.read_repository(project, cx))?;
            read.await.ok();
            added
        })
    }

    /// Merges the local or remote branch `branch` into `worktree`'s. Stopping on conflicts isn't
    /// a failure: the changes then show the merge left to finish.
    pub fn merge(
        &mut self,
        worktree: &Path,
        branch: SharedString,
        cx: &mut Context<Self>,
    ) -> Task<Result<Merged>> {
        self.write(
            worktree,
            "Couldn't merge".into(),
            cx,
            move |git, worktree, trust| git.merge(worktree, trust, &branch),
        )
    }

    /// Puts `worktree` back as it was before the merge left to finish.
    pub fn abort_merge(&mut self, worktree: &Path, cx: &mut Context<Self>) -> Task<Result<()>> {
        self.write_work(worktree, GitWork::AbortMerge, cx, |git, worktree, trust| {
            git.abort_merge(worktree, trust)
        })
    }

    /// Sets aside every uncommitted change in `worktree`, untracked files too, as a stash named
    /// after its files, unless the changes say Tarkka doesn't offer one.
    pub fn stash(&mut self, worktree: &Path, cx: &mut Context<Self>) -> Task<Result<()>> {
        let changes = self.changes(worktree);
        let offered = changes.is_none_or(|changes| changes.offers_stash());
        let files = changes.map(|changes| &changes.uncommitted[..]);
        let message = stash_message(files.unwrap_or_default());
        self.write_work(worktree, GitWork::Stash, cx, move |git, worktree, trust| {
            // Git would stash a merge whose conflicts are resolved, and drop the merge.
            if !offered {
                anyhow::bail!("Finish or abort the merge first");
            }
            git.stash(worktree, trust, &message)
        })
    }

    /// Brings back the stash at `sha` into `worktree`, dropping it once it's back unless
    /// `restore` keeps it or it conflicts, which is posted as a warning.
    pub fn restore_stash(
        &mut self,
        worktree: &Path,
        sha: SharedString,
        restore: Restore,
        cx: &mut Context<Self>,
    ) -> Task<Result<Restored>> {
        let work = match restore {
            Restore::Pop => GitWork::PopStash,
            Restore::Apply => GitWork::ApplyStash,
        };
        self.run(
            Operation::git(worktree, work),
            |this, failure, cx| {
                this.write(worktree, failure, cx, move |git, worktree, trust| {
                    git.restore_stash(worktree, trust, &sha, restore)
                })
            },
            move |restored| (*restored == Restored::Conflicted).then(|| stash_conflicted(restore)),
            cx,
        )
    }

    /// Deletes the stash at `sha` without bringing it back.
    pub fn drop_stash(
        &mut self,
        worktree: &Path,
        sha: SharedString,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        self.write_work(
            worktree,
            GitWork::DropStash,
            cx,
            move |git, worktree, trust| git.drop_stash(worktree, trust, &sha),
        )
    }

    /// [`Self::write`] as `work`, which runs once at a time in `worktree` and reports how it
    /// went to every view. Work that talks to the remotes also waits for a background fetch,
    /// since Git fails one of two fetches that overlap when a remote branch moved.
    fn write_work<T: Send + 'static>(
        &mut self,
        worktree: &Path,
        work: GitWork,
        cx: &mut Context<Self>,
        git_work: impl FnOnce(&dyn GitBackend, &Path, Trust) -> Result<T> + Send + 'static,
    ) -> Task<Result<T>> {
        self.write_work_saying(worktree, work, |_| None, cx, git_work)
    }

    /// [`Self::write_work`], posting what `said` gives for the result in place of the work's own
    /// word for done.
    fn write_work_saying<T: Send + 'static>(
        &mut self,
        worktree: &Path,
        work: GitWork,
        said: impl FnOnce(&T) -> Option<Notice> + 'static,
        cx: &mut Context<Self>,
        git_work: impl FnOnce(&dyn GitBackend, &Path, Trust) -> Result<T> + Send + 'static,
    ) -> Task<Result<T>> {
        let project = self.project_at(worktree).filter(|_| work.reaches_remote());
        let state = project.and_then(|project| self.project_states.get(&project));
        let fetching = state.and_then(|state| state.fetching.clone());
        self.run(
            Operation::git(worktree, work),
            |this, failure, cx| this.write_after(fetching, worktree, failure, cx, git_work),
            said,
            cx,
        )
    }

    /// Runs `work` on `worktree` after every write before it, so a push sees the commit just
    /// made, then reads the changes again whether or not Git accepted it. A failure is reported as
    /// `failure` says and returned.
    pub(super) fn write<T: Send + 'static>(
        &mut self,
        worktree: &Path,
        failure: Failure,
        cx: &mut Context<Self>,
        work: impl FnOnce(&dyn GitBackend, &Path, Trust) -> Result<T> + Send + 'static,
    ) -> Task<Result<T>> {
        self.write_after(None, worktree, failure, cx, work)
    }

    /// [`Self::write`], starting once `after` ends too.
    fn write_after<T: Send + 'static>(
        &mut self,
        after: Option<Shared<Task<bool>>>,
        worktree: &Path,
        failure: Failure,
        cx: &mut Context<Self>,
        work: impl FnOnce(&dyn GitBackend, &Path, Trust) -> Result<T> + Send + 'static,
    ) -> Task<Result<T>> {
        let (done, written) = oneshot::channel();
        let worktree = worktree.to_path_buf();
        self.writes.push(
            async move |this, cx| {
                if let Some(after) = after {
                    after.await;
                }
                let Ok(write) =
                    this.update(cx, |this, cx| this.call_git(&worktree, failure, work, cx))
                else {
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
}

/// The warning that a pull stopped on conflicts, with a merge or a rebase left to finish.
pub fn stopped_on_conflicts(how: Reconcile) -> Notice {
    let (title, detail) = match how {
        Reconcile::Merge => (
            "Merge stopped on conflicts",
            "Settle each file's conflicts, then commit the merge",
        ),
        Reconcile::Rebase => (
            "Rebase stopped on conflicts",
            "Settle each file's conflicts, then continue",
        ),
    };
    Notice {
        severity: Severity::Warning,
        origin: Origin::Git,
        title: title.into(),
        detail: Some(detail.into()),
    }
}

/// The warning that a stash came back with conflicts to resolve, and was kept.
pub fn stash_conflicted(restore: Restore) -> Notice {
    let title = match restore {
        Restore::Pop => "Popped with conflicts",
        Restore::Apply => "Applied with conflicts",
    };
    Notice {
        severity: Severity::Warning,
        origin: Origin::Git,
        title: title.into(),
        detail: Some("Resolve them, then drop the stash. It was kept.".into()),
    }
}

/// The names of the first two `files`, and how many more there are.
fn stash_message(files: &[FileChange]) -> String {
    let names: Vec<_> = files.iter().take(2).map(FileChange::name).collect();
    let names = names.join(", ");
    match files.len() {
        0..=2 => names,
        count => format!("{names} and {} more", count - 2),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use gpui::{AppContext as _, TestAppContext};

    use super::*;
    use crate::{
        Notices, Staging, TrustedRepositories,
        fixtures::{self, FakeGit, RefusedWrite, RemoteCall},
    };

    #[gpui::test]
    async fn staging_is_written_to_git_and_survives_the_next_read(cx: &mut TestAppContext) {
        let root = PathBuf::from(fixtures::TARKKA_ROOT);
        let projects = cx.new(|_| fixtures::trusting(Arc::default()));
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

    #[test]
    fn a_stash_is_named_after_its_first_two_files() {
        let files = fixtures::changes().uncommitted;
        assert_eq!(stash_message(&files[1..2]), "row.rs");
        assert_eq!(stash_message(&files[1..3]), "row.rs, scope.rs");
        assert_eq!(stash_message(&files[1..6]), "row.rs, scope.rs and 3 more");
    }

    #[gpui::test]
    async fn a_commit_waits_for_the_staging_before_it(cx: &mut TestAppContext) {
        let root = PathBuf::from(fixtures::TARKKA_ROOT);
        let projects = cx.new(|_| fixtures::trusting(Arc::default()));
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

    /// Git would stash harbor's merge once its conflict is resolved, and drop the merge.
    #[gpui::test]
    async fn a_merge_left_to_finish_is_kept_from_a_stash(cx: &mut TestAppContext) {
        let root = PathBuf::from("~/code/harbor");
        let git = Arc::new(fixtures::FakeGit::default());
        let projects = cx.new(|_| fixtures::trusting(git.clone()));
        let conflicted = [PathBuf::from("src/gui/scale.rs")];
        GitBackend::set_staged(&*git, &root, Trust::Trusted, &conflicted, true).unwrap();
        let read = |cx: &mut TestAppContext| {
            projects.update(cx, |projects, cx| projects.read_changes(root.clone(), cx))
        };
        read(cx).await.unwrap();
        let stashed = projects.update(cx, |projects, cx| projects.stash(&root, cx));
        assert!(stashed.await.is_err(), "stashed a merge left to finish");
        read(cx).await.unwrap();
        projects.read_with(cx, |projects, _| {
            assert!(projects.changes(&root).unwrap().merging().is_some());
        });
    }

    /// Every fetch that runs fails, so each shows in the notices: held without a toast, and in
    /// place of the one before.
    #[gpui::test]
    async fn a_background_fetch_waits_five_minutes_and_fails_quietly(cx: &mut TestAppContext) {
        let root = PathBuf::from(fixtures::TARKKA_ROOT);
        let git = Arc::new(FakeGit::default());
        git.refuse_writes(Some(RefusedWrite::Fetch));
        let projects = cx.new(|_| fixtures::trusting(git));
        let at = fixtures::as_of();
        let fetch_at = |minutes: u64, cx: &mut TestAppContext| {
            projects.update(cx, |projects, cx| {
                projects.as_of = Some(at + Duration::from_secs(minutes * 60));
                projects.fetch_in_background(&root, cx);
            });
            cx.run_until_parked();
            cx.update(|cx| {
                let notices = Notices::global(cx).read(cx);
                let counts = notices
                    .held()
                    .iter()
                    .map(|held| held.count)
                    .collect::<Vec<_>>();
                (notices.errors_reported(), counts, notices.toasts().len())
            })
        };

        assert_eq!(fetch_at(0, cx), (1, vec![1], 0));
        assert_eq!(
            fetch_at(4, cx),
            (1, vec![1], 0),
            "fetched again within five minutes"
        );
        assert_eq!(fetch_at(5, cx), (2, vec![1], 0));

        projects.update(cx, |projects, cx| {
            projects.set_trusted_repositories(TrustedRepositories::default(), cx)
        });
        assert_eq!(
            fetch_at(10, cx),
            (2, vec![1], 0),
            "fetched in a repository that isn't trusted"
        );
        projects.update(cx, |projects, cx| {
            projects.set_trusted_repositories(fixtures::trusted(), cx)
        });
        assert_eq!(
            fetch_at(11, cx),
            (3, vec![1], 0),
            "the skipped fetch started the five minutes"
        );
    }

    /// A commit clicked while a background fetch runs waits for nothing but the writes before it.
    /// The fake answers at once, so this checks the fetch takes no place in that line.
    #[gpui::test]
    async fn a_background_fetch_never_holds_up_a_write(cx: &mut TestAppContext) {
        let root = PathBuf::from(fixtures::TARKKA_ROOT);
        let projects = cx.new(|_| fixtures::trusting(Arc::default()));
        projects.update(cx, |projects, cx| {
            projects.fetch_in_background(&root, cx);
            assert!(
                !projects.writes.is_busy(),
                "the fetch is in line with the writes"
            );
        });
    }

    /// Git fails one of two fetches of a remote that overlap, so the user's pull waits for the
    /// background fetch, and a background fetch never starts beside the user's pull. The test
    /// executor never runs two Git calls at once, so the first half only checks the order.
    #[gpui::test]
    async fn a_pull_and_a_background_fetch_never_overlap(cx: &mut TestAppContext) {
        let root = PathBuf::from(fixtures::TARKKA_ROOT);
        let git = Arc::new(FakeGit::default());
        let projects = cx.new(|_| fixtures::trusting(git.clone()));
        let pull = projects.update(cx, |projects, cx| {
            projects.as_of = Some(fixtures::as_of());
            projects.fetch_in_background(&root, cx);
            projects.pull(&root, cx)
        });
        pull.await.unwrap();
        let background = RemoteCall::Fetch(Prompts::Never);
        assert_eq!(git.reached_remote(), [background, RemoteCall::Pull]);

        let pull = projects.update(cx, |projects, cx| {
            projects.as_of = Some(fixtures::as_of() + BACKGROUND_FETCH_EVERY);
            let pull = projects.pull(&root, cx);
            projects.fetch_in_background(&root, cx);
            pull
        });
        pull.await.unwrap();
        cx.run_until_parked();
        let calls = git.reached_remote();
        assert_eq!(calls[2..], [RemoteCall::Pull], "fetched beside the pull");
    }
}

//! Git commands that change a repository, one at a time, each followed by a read of the changes.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::Result;
use futures::channel::oneshot;
use gpui::{Context, SharedString, Task};

use super::{GitWork, Operation, ProjectId, Projects, Trust, WorktreeState};
use crate::{
    Checkout, Failure, FileChange, GitBackend, Load, Merged, Notice, Origin, Restore, Restored,
    Severity,
};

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

    /// Downloads what `worktree`'s remotes have, so its changes say how far behind it is.
    pub fn fetch(&mut self, worktree: &Path, cx: &mut Context<Self>) -> Task<Result<()>> {
        self.write_work(worktree, GitWork::Fetch, cx, |git, worktree, trust| {
            git.fetch(worktree, trust)
        })
    }

    /// Moves `worktree`'s branch up to its upstream, refusing to merge or rebase.
    pub fn pull(&mut self, worktree: &Path, cx: &mut Context<Self>) -> Task<Result<()>> {
        self.write_work(worktree, GitWork::Pull, cx, |git, worktree, trust| {
            git.pull(worktree, trust)
        })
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
        self.write(
            worktree,
            "Couldn't abort the merge".into(),
            cx,
            |git, worktree, trust| git.abort_merge(worktree, trust),
        )
    }

    /// Sets aside every uncommitted change in `worktree`, untracked files too, as a stash named
    /// after its files, unless the changes say Pensive doesn't offer one.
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
    /// went to every view.
    fn write_work<T: Send + 'static>(
        &mut self,
        worktree: &Path,
        work: GitWork,
        cx: &mut Context<Self>,
        git_work: impl FnOnce(&dyn GitBackend, &Path, Trust) -> Result<T> + Send + 'static,
    ) -> Task<Result<T>> {
        self.run(
            Operation::git(worktree, work),
            |this, failure, cx| this.write(worktree, failure, cx, git_work),
            |_| None,
            cx,
        )
    }

    /// Runs `work` on `worktree` after every write before it, so a push sees the commit just
    /// made, then reads the changes again whether or not Git accepted it. A failure is reported as
    /// `failure` says and returned.
    fn write<T: Send + 'static>(
        &mut self,
        worktree: &Path,
        failure: Failure,
        cx: &mut Context<Self>,
        work: impl FnOnce(&dyn GitBackend, &Path, Trust) -> Result<T> + Send + 'static,
    ) -> Task<Result<T>> {
        let (done, written) = oneshot::channel();
        let worktree = worktree.to_path_buf();
        self.writes.push(
            async move |this, cx| {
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
    use crate::{Staging, fixtures};

    #[gpui::test]
    async fn staging_is_written_to_git_and_survives_the_next_read(cx: &mut TestAppContext) {
        let root = PathBuf::from(fixtures::PENSIVE_ROOT);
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
        let root = PathBuf::from(fixtures::PENSIVE_ROOT);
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
}

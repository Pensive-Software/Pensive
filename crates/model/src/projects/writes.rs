//! Git commands that change a repository, one at a time, each followed by a read of the changes.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::Result;
use futures::channel::oneshot;
use gpui::{Context, Task};

use super::{ProjectId, Projects, WorktreeState};
use crate::{Checkout, GitBackend, Load};

impl WorktreeState {
    /// Stages `paths` in the cached changes, or unstages them, and returns the pathspecs that
    /// do the same in Git's index. None before changes are read.
    fn set_staged(&mut self, paths: &[PathBuf], staged: bool) -> Option<Vec<PathBuf>> {
        let Some(Load::Ready(changes)) = self.changes.as_mut() else {
            return None;
        };
        let changes = Arc::make_mut(changes);
        changes.set_staged_paths(paths, staged);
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
        for path in paths {
            if let Some(from) = renamed.get(path.as_path()) {
                pathspecs.push(from.to_path_buf());
            }
            pathspecs.push(path.clone());
        }
        Some(pathspecs)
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
        let state = self.worktrees.get_mut(worktree);
        let Some(pathspecs) = state.and_then(|state| state.set_staged(&paths, staged)) else {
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
                let path = worktree.clone();
                let Ok(write) = this.update(cx, |this, cx| {
                    this.git.call(
                        title,
                        move |git| git.set_staged(&path, &pathspecs, staged),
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
        self.write(worktree, "Couldn't commit", cx, move |git, worktree| {
            git.commit(worktree, &message)
        })
    }

    /// Downloads what `worktree`'s remotes have, so its changes say how far behind it is.
    pub fn fetch(&mut self, worktree: &Path, cx: &mut Context<Self>) -> Task<Result<()>> {
        self.write(worktree, "Couldn't fetch", cx, |git, worktree| {
            git.fetch(worktree)
        })
    }

    /// Moves `worktree`'s branch up to its upstream, refusing to merge or rebase.
    pub fn pull(&mut self, worktree: &Path, cx: &mut Context<Self>) -> Task<Result<()>> {
        self.write(worktree, "Couldn't pull", cx, |git, worktree| {
            git.pull(worktree)
        })
    }

    /// Sends `worktree`'s commits to its upstream, setting one up when there's none.
    pub fn push(&mut self, worktree: &Path, cx: &mut Context<Self>) -> Task<Result<()>> {
        self.write(worktree, "Couldn't push", cx, |git, worktree| {
            git.push(worktree)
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
        let write = self.write(worktree, title, cx, move |git, worktree| {
            git.check_out(worktree, &checkout)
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
        work: impl FnOnce(&dyn GitBackend, &Path) -> Result<()> + Send + 'static,
    ) -> Task<Result<()>> {
        let (done, written) = oneshot::channel();
        let worktree = worktree.to_path_buf();
        self.writes.push(
            async move |this, cx| {
                let path = worktree.clone();
                let Ok(write) = this.update(cx, |this, cx| {
                    this.git.call(title, move |git| work(git, &path), cx)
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
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use gpui::{AppContext as _, TestAppContext};

    use super::*;
    use crate::{
        Staging,
        fixtures::{self, FakeGit},
    };

    #[gpui::test]
    async fn staging_is_written_to_git_and_survives_the_next_read(cx: &mut TestAppContext) {
        let root = PathBuf::from(fixtures::PENSIVE_ROOT);
        let projects = cx.new(|_| Projects::new(Arc::new(FakeGit::default())));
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
        let projects = cx.new(|_| Projects::new(Arc::new(FakeGit::default())));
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
}

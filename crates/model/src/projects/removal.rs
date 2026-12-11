//! Deleting a project's worktrees and branches, and reading which branches its base has merged.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context as _, Result};
use gpui::{Context, SharedString, Task};

use super::{Operation, ProjectId, Projects, operations::folder_name};
use crate::{GitBackend, Loss, Notice, Origin, ProjectFile, Unmerged};

/// What deleting a worktree did with the branch it had checked out.
#[derive(Debug, PartialEq, Eq)]
enum Removed {
    /// Its head was detached.
    NoBranch,
    BranchDeleted(SharedString),
    /// The base lacks `commits` of it, or it's the base itself, or there's no `base`.
    BranchKept {
        branch: SharedString,
        base: Option<SharedString>,
        commits: usize,
    },
}

impl Projects {
    /// The commits the base lacks of each of `project`'s branches, once read.
    pub fn unmerged(&self, project: ProjectId) -> Option<&Arc<Unmerged>> {
        self.project_state(project)?.unmerged.as_ref()
    }

    /// Counts the commits the base lacks of each of `project`'s branches, off the UI thread,
    /// against the base branch picked for the project, else the one its project file names.
    pub fn read_unmerged(
        &mut self,
        project: ProjectId,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        let Some(root) = self.root(project) else {
            return Task::ready(Ok(()));
        };
        let chosen = self.chosen_base(project);
        let read = self.call_git(
            &root,
            "Couldn't compare the branches with the base",
            move |git, root, trust| {
                git.unmerged(root, trust, named_base(chosen, git, root).as_deref())
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            let unmerged = read.await?;
            this.update(cx, |this, cx| {
                this.project_state_mut(project).unmerged = Some(Arc::new(unmerged));
                cx.notify();
            })
        })
    }

    /// Counts them again when something has asked for them before, since a commit, a fetch or a
    /// new base moves them.
    pub(super) fn reread_unmerged(&mut self, project: ProjectId, cx: &mut Context<Self>) {
        if self.unmerged(project).is_some() {
            self.read_unmerged(project, cx).detach();
        }
    }

    /// Deletes `project`'s linked worktree at `folder`, running Git in its worktree at `from`,
    /// then deletes the branch it had checked out when the base has every commit of it. Its
    /// uncommitted files go only when `loss` accepts that. A notice says what went and what was
    /// kept, and the project's worktrees and branches are read again before it's done.
    pub fn remove_worktree(
        &mut self,
        project: ProjectId,
        from: &Path,
        folder: PathBuf,
        loss: Loss,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        let repository = self.project(project).map(|project| &project.repository);
        let mut worktrees = repository.into_iter().flat_map(|it| &it.worktrees);
        let removed = worktrees.find(|worktree| worktree.path == folder);
        let branch = removed.and_then(|worktree| worktree.branch.clone());
        let discarded = removed.and_then(|worktree| worktree.at_stake());
        let chosen = self.chosen_base(project);
        let (from, name, cached) = (from.to_path_buf(), folder_name(&folder), folder.clone());
        let operation = Operation::RemoveWorktree {
            folder: folder.clone(),
        };
        let done = self.run(
            operation,
            |this, failure, cx| {
                let write = this.write(&from, failure, cx, move |git, from, trust| {
                    git.remove_worktree(from, trust, &folder, loss)?;
                    let Some(branch) = branch else {
                        return Ok(Removed::NoBranch);
                    };
                    let base = named_base(chosen, git, from);
                    let unmerged = git.unmerged(from, trust, base.as_deref())?;
                    if !unmerged.is_merged(&branch) || unmerged.is_base(&branch) {
                        return Ok(Removed::BranchKept {
                            commits: unmerged.commits.get(&branch).copied().unwrap_or(0),
                            base: unmerged.base,
                            branch,
                        });
                    }
                    git.delete_branch(from, trust, &branch, base.as_deref(), Loss::Refuse)
                        .context("The worktree is deleted, but its branch isn't")?;
                    Ok(Removed::BranchDeleted(branch))
                });
                this.then_read_repository(project, write, cx)
            },
            move |removed| Some(removed.notice(&name, discarded.as_deref())),
            cx,
        );
        cx.spawn(async move |this, cx| {
            done.await?;
            // Another worktree added there later starts with nothing read.
            this.update(cx, |this, _| drop(this.worktrees.remove(&cached)))
        })
    }

    /// Deletes `project`'s branch `branch`, running Git in its worktree at `from`. The commits
    /// the base lacks of it go only when `loss` accepts that. The project's branches are read
    /// again before it's done.
    pub fn delete_branch(
        &mut self,
        project: ProjectId,
        from: &Path,
        branch: SharedString,
        loss: Loss,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        let Some(root) = self.root(project) else {
            return Task::ready(Ok(()));
        };
        let chosen = self.chosen_base(project);
        let from = from.to_path_buf();
        let operation = Operation::DeleteBranch {
            root,
            branch: branch.clone(),
        };
        let deleted = Notice {
            detail: Some(branch.clone()),
            ..Notice::done("Branch deleted", Origin::Git)
        };
        self.run(
            operation,
            |this, failure, cx| {
                let write = this.write(&from, failure, cx, move |git, from, trust| {
                    let base = named_base(chosen, git, from);
                    git.delete_branch(from, trust, &branch, base.as_deref(), loss)
                });
                this.then_read_repository(project, write, cx)
            },
            move |()| Some(deleted),
            cx,
        )
    }

    /// Keeps `unmerged` as what the base lacks of `project`'s branches, as read.
    #[cfg(any(test, feature = "fixtures"))]
    pub(crate) fn insert_unmerged(&mut self, project: ProjectId, unmerged: Unmerged) {
        self.project_state_mut(project).unmerged = Some(Arc::new(unmerged));
    }

    /// Drops the worktree at `folder` from what's read of `project`, as reading the repository
    /// does once something has deleted it.
    #[cfg(any(test, feature = "fixtures"))]
    pub fn forget_worktree(&mut self, project: ProjectId, folder: &Path) {
        if let Some(known) = self.projects.iter_mut().find(|it| it.id == project) {
            known.repository.worktrees.retain(|it| it.path != folder);
        }
    }

    fn root(&self, project: ProjectId) -> Option<PathBuf> {
        Some(self.project(project)?.repository.root.clone())
    }

    fn chosen_base(&self, project: ProjectId) -> Option<SharedString> {
        self.project_state(project)?.chosen_base.clone()
    }

    /// `write`'s result, once `project`'s worktrees and branches are read again, whether or not
    /// Git accepted the write.
    fn then_read_repository<T: 'static>(
        &mut self,
        project: ProjectId,
        write: Task<Result<T>>,
        cx: &mut Context<Self>,
    ) -> Task<Result<T>> {
        cx.spawn(async move |this, cx| {
            let result = write.await;
            let read = this.update(cx, |this, cx| this.read_repository(project, cx))?;
            read.await.ok();
            result
        })
    }
}

impl Removed {
    /// What the toast says about the worktree in the folder named `folder`, with what went with
    /// it as [`crate::Worktree::at_stake`] put it.
    fn notice(&self, folder: &str, discarded: Option<&str>) -> Notice {
        let (title, said): (_, SharedString) = match self {
            Removed::NoBranch => ("Worktree deleted", folder.to_owned().into()),
            Removed::BranchDeleted(branch) => ("Worktree and branch deleted", branch.clone()),
            Removed::BranchKept {
                branch,
                base,
                commits,
            } => {
                let why = match (base, commits) {
                    (None, _) => "with no base branch to compare it with".to_owned(),
                    (Some(_), 0) => "the base branch".to_owned(),
                    (Some(base), 1) => format!("1 commit isn't in {base}"),
                    (Some(base), commits) => format!("{commits} commits aren't in {base}"),
                };
                ("Worktree deleted", format!("Kept {branch}, {why}").into())
            }
        };
        let discarded = discarded.map(|lost| format!("\nDiscarded {lost}"));
        Notice {
            detail: Some(format!("{said}{}", discarded.unwrap_or_default()).into()),
            ..Notice::done(title, Origin::Git)
        }
    }
}

/// What deleting two of harbor's leftover worktrees says: one whose branch went with it, and one
/// with uncommitted files whose branch stayed.
#[cfg(any(test, feature = "fixtures"))]
pub(crate) fn sample_notices() -> [Notice; 2] {
    let kept = Removed::BranchKept {
        branch: "agent/settings-search".into(),
        base: Some("master".into()),
        commits: 4,
    };
    [
        Removed::BranchDeleted("fix/tooltip-clip".into()).notice("tooltip-clip", None),
        kept.notice("settings-search", Some("3 uncommitted files")),
    ]
}

/// The base branch named for a project: the one `chosen` for it, else the one the project file
/// in the worktree at `worktree` names. A file that can't be read names none, as the changes
/// read then says.
fn named_base(
    chosen: Option<SharedString>,
    git: &dyn GitBackend,
    worktree: &Path,
) -> Option<String> {
    match chosen {
        Some(chosen) => Some(chosen.to_string()),
        None => ProjectFile::base_branch_in(git, worktree).ok().flatten(),
    }
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext as _, Entity, TestAppContext};

    use super::*;
    use crate::{
        Notices, Trust,
        fixtures::{self, FakeGit, HARBOR},
    };

    const ROOT: &str = "~/code/harbor";
    /// On `fix/tooltip-clip`, which has no commit the base lacks.
    const MERGED: &str = "~/code/harbor-wt/tooltip-clip";
    const SEARCH: &str = "~/code/harbor-wt/settings-search";

    fn harbor(git: FakeGit, cx: &mut TestAppContext) -> Entity<Projects> {
        cx.new(|_| fixtures::trusting(Arc::new(git)))
    }

    /// Adds an untracked file to the sample worktree at `worktree`.
    fn create_file(git: &FakeGit, worktree: &str) -> PathBuf {
        let file = PathBuf::from("notes.md");
        git.create_file(Path::new(worktree), &file).unwrap();
        file
    }

    fn remove(
        projects: &Entity<Projects>,
        folder: &str,
        loss: Loss,
        cx: &mut TestAppContext,
    ) -> Task<Result<()>> {
        projects.update(cx, |projects, cx| {
            projects.remove_worktree(HARBOR, Path::new(ROOT), folder.into(), loss, cx)
        })
    }

    /// The newest toast's title and detail.
    fn said(cx: &mut TestAppContext) -> (String, String) {
        let notices = cx.update(Notices::global);
        notices.read_with(cx, |notices, _| {
            let (_, notice) = notices.toasts().last().expect("a toast");
            let detail = notice.detail.clone().unwrap_or_default();
            (notice.title.to_string(), detail.to_string())
        })
    }

    fn branches(projects: &Entity<Projects>, cx: &mut TestAppContext) -> Vec<SharedString> {
        projects.read_with(cx, |projects, _| {
            let repository = &projects.project(HARBOR).unwrap().repository;
            repository
                .branches
                .iter()
                .map(|it| it.name.clone())
                .collect()
        })
    }

    #[gpui::test]
    async fn a_merged_branch_goes_with_its_worktree_and_an_unmerged_one_stays(
        cx: &mut TestAppContext,
    ) {
        let git = FakeGit::default();
        let committed = create_file(&git, SEARCH);
        git.set_staged(Path::new(SEARCH), Trust::Trusted, &[committed], true)
            .unwrap();
        git.commit(Path::new(SEARCH), Trust::Trusted, "Search settings")
            .unwrap();
        let projects = harbor(git, cx);

        remove(&projects, MERGED, Loss::Refuse, cx).await.unwrap();
        let deleted = (
            "Worktree and branch deleted".into(),
            "fix/tooltip-clip".into(),
        );
        assert_eq!(said(cx), deleted);
        assert!(!branches(&projects, cx).contains(&"fix/tooltip-clip".into()));

        remove(&projects, SEARCH, Loss::Refuse, cx).await.unwrap();
        let kept = "Kept agent/settings-search, 1 commit isn't in master";
        assert_eq!(said(cx), ("Worktree deleted".into(), kept.into()));
        assert!(branches(&projects, cx).contains(&"agent/settings-search".into()));
        projects.read_with(cx, |projects, _| {
            let worktrees = &projects.project(HARBOR).unwrap().repository.worktrees;
            let paths: Vec<_> = worktrees.iter().map(|it| it.path.clone()).collect();
            assert_eq!(paths, [PathBuf::from(ROOT)]);
        });
    }

    #[gpui::test]
    async fn uncommitted_files_keep_a_worktree_until_losing_them_is_accepted(
        cx: &mut TestAppContext,
    ) {
        let git = FakeGit::default();
        create_file(&git, MERGED);
        let projects = harbor(git, cx);

        remove(&projects, MERGED, Loss::Refuse, cx)
            .await
            .unwrap_err();
        assert_eq!(said(cx).0, "Couldn't delete worktree");
        projects.read_with(cx, |projects, _| {
            let repository = &projects.project(HARBOR).unwrap().repository;
            assert!(repository.checked_out("fix/tooltip-clip").is_some());
        });

        remove(&projects, MERGED, Loss::Accept, cx).await.unwrap();
        let detail = "fix/tooltip-clip\nDiscarded 1 uncommitted file";
        assert_eq!(
            said(cx),
            ("Worktree and branch deleted".into(), detail.into())
        );
    }

    /// Tarkka's sample has a worktree on a detached head, as `git bisect` leaves one.
    #[gpui::test]
    async fn a_detached_heads_commits_keep_its_worktree_until_losing_them_is_accepted(
        cx: &mut TestAppContext,
    ) {
        let (root, detached) = (fixtures::TARKKA_ROOT, fixtures::TARKKA_DETACHED);
        let git = FakeGit::default();
        let committed = create_file(&git, detached);
        git.set_staged(Path::new(detached), Trust::Trusted, &[committed], true)
            .unwrap();
        git.commit(Path::new(detached), Trust::Trusted, "Found it")
            .unwrap();
        let projects = harbor(git, cx);
        let remove = |loss, cx: &mut TestAppContext| {
            projects.update(cx, |projects, cx| {
                let from = Path::new(root);
                projects.remove_worktree(fixtures::TARKKA, from, detached.into(), loss, cx)
            })
        };
        remove(Loss::Refuse, cx).await.unwrap_err();
        remove(Loss::Accept, cx).await.unwrap();
        let detail = "bisect-scroll\nDiscarded 1 commit no branch has";
        assert_eq!(said(cx), ("Worktree deleted".into(), detail.into()));
    }

    #[gpui::test]
    async fn a_worktree_being_deleted_isnt_deleted_twice(cx: &mut TestAppContext) {
        let projects = harbor(FakeGit::default(), cx);
        let first = remove(&projects, MERGED, Loss::Refuse, cx);
        let second = remove(&projects, MERGED, Loss::Refuse, cx);
        let refused = second.await.unwrap_err().to_string();
        assert_eq!(refused, format!("Already deleting {MERGED}"));
        first.await.unwrap();
        // Only the delete that ran has anything to say.
        let notices = cx.update(Notices::global);
        notices.read_with(cx, |notices, _| assert_eq!(notices.toasts().len(), 1));
    }

    #[gpui::test]
    async fn an_unmerged_branch_goes_only_when_losing_its_commits_is_accepted(
        cx: &mut TestAppContext,
    ) {
        let projects = harbor(FakeGit::default(), cx);
        let branch: SharedString = "hotfix/1.8.2".into();
        let lacked = |cx: &mut TestAppContext| {
            projects.read_with(cx, |projects, _| {
                let unmerged = projects.unmerged(HARBOR).expect("read");
                unmerged.commits.get(&branch).copied()
            })
        };
        let delete = |loss, cx: &mut TestAppContext| {
            projects.update(cx, |projects, cx| {
                projects.delete_branch(HARBOR, Path::new(ROOT), branch.clone(), loss, cx)
            })
        };
        projects
            .update(cx, |projects, cx| projects.read_unmerged(HARBOR, cx))
            .await
            .unwrap();
        assert_eq!(lacked(cx), Some(3));

        delete(Loss::Refuse, cx).await.unwrap_err();
        assert!(branches(&projects, cx).contains(&branch));

        delete(Loss::Accept, cx).await.unwrap();
        assert_eq!(said(cx), ("Branch deleted".into(), branch.to_string()));
        assert!(!branches(&projects, cx).contains(&branch));
        cx.run_until_parked();
        assert_eq!(lacked(cx), None, "the count wasn't read again");
    }
}

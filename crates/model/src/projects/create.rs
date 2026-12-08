//! Repositories Pensive makes, a clone or a new one, opened once Git has made them.

use std::path::PathBuf;

use anyhow::{Result, anyhow};
use gpui::{Context, Task};

use super::{Operation, ProjectId, Projects};

impl Projects {
    /// Clones `url` into `path` and opens it. Nothing cloned is trusted, so Git only reads it
    /// until the user says otherwise. One clone runs at a time. A failure is returned for the
    /// title bar to show, and held without a toast.
    pub fn clone_repository(
        &mut self,
        url: String,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) -> Task<Result<ProjectId>> {
        let operation = Operation::Clone {
            url: url.clone(),
            path: path.clone(),
        };
        let start = |this: &mut Self, failure, cx: &mut Context<Self>| {
            if this.trusted_repositories().is_none() {
                return Task::ready(Err(trust_unknown()));
            }
            let target = path.clone();
            let made = this
                .git
                .call(failure, move |git| git.clone_repository(&url, &target), cx);
            this.open_made(made, path, false, cx)
        };
        self.run(operation, start, |_| None, cx)
    }

    /// Makes an empty repository at `path` and opens it, trusted, since the user just made it. A
    /// failure is returned and held as [`Self::clone_repository`]'s is.
    pub fn create(&mut self, path: PathBuf, cx: &mut Context<Self>) -> Task<Result<ProjectId>> {
        let operation = Operation::Create { path: path.clone() };
        let start = |this: &mut Self, failure, cx: &mut Context<Self>| {
            if this.trusted_repositories().is_none() {
                return Task::ready(Err(trust_unknown()));
            }
            let target = path.clone();
            let made = this.git.call(failure, move |git| git.init(&target), cx);
            this.open_made(made, path, true, cx)
        };
        self.run(operation, start, |_| None, cx)
    }

    /// Opens the repository at `path` once `made` has made it, and trusts it if `trusted`, or
    /// else stops trusting a repository that was once at the same path.
    fn open_made(
        &mut self,
        made: Task<Result<()>>,
        path: PathBuf,
        trusted: bool,
        cx: &mut Context<Self>,
    ) -> Task<Result<ProjectId>> {
        cx.spawn(async move |this, cx| {
            made.await?;
            let project = this.update(cx, |this, cx| this.open(path, cx))?.await?;
            this.update(cx, |this, cx| this.set_trust(project, trusted, cx))?
                .await?;
            Ok(project)
        })
    }
}

/// Why nothing is made before the trusted list is read: trusting what's made, or not, would
/// replace the list.
fn trust_unknown() -> anyhow::Error {
    anyhow!("Pensive hasn't read which repositories are trusted yet")
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui::{AppContext as _, Entity, TestAppContext};

    use super::*;
    use crate::{
        Notices, TrustedRepositories,
        fixtures::{FakeGit, PENSIVE_ROOT},
    };

    fn projects(cx: &mut TestAppContext) -> Entity<Projects> {
        cx.new(|_| {
            let mut projects = Projects::new(Arc::new(FakeGit::default()));
            projects.insert_trusted(TrustedRepositories::default());
            projects
        })
    }

    #[gpui::test]
    async fn a_clone_opens_untrusted(cx: &mut TestAppContext) {
        let projects = projects(cx);
        let path = PathBuf::from("~/Projects/pensive-copy");
        let clone = projects.update(cx, |projects, cx| {
            projects.clone_repository(PENSIVE_ROOT.into(), path.clone(), cx)
        });
        let project = clone.await.unwrap();
        projects.read_with(cx, |projects, _| {
            assert_eq!(projects.project(project).unwrap().repository.root, path);
            assert!(projects.untrusted(project));
        });
    }

    #[gpui::test]
    async fn a_new_repository_opens_trusted(cx: &mut TestAppContext) {
        let projects = projects(cx);
        let path = PathBuf::from("~/Projects/lantern-docs");
        let create = projects.update(cx, |projects, cx| projects.create(path.clone(), cx));
        let project = create.await.unwrap();
        projects.read_with(cx, |projects, _| assert!(!projects.untrusted(project)));
    }

    #[gpui::test]
    async fn a_clone_where_a_trusted_repository_was_opens_untrusted(cx: &mut TestAppContext) {
        let path = PathBuf::from("~/Projects/pensive-copy");
        let projects = cx.new(|_| {
            let mut projects = Projects::new(Arc::new(FakeGit::default()));
            projects.insert_trusted(TrustedRepositories::new([(path.clone(), "the old key")]));
            projects
        });
        let clone = projects.update(cx, |projects, cx| {
            projects.clone_repository(PENSIVE_ROOT.into(), path, cx)
        });
        let project = clone.await.unwrap();
        projects.read_with(cx, |projects, _| assert!(projects.untrusted(project)));
    }

    #[gpui::test]
    async fn nothing_is_made_before_the_trusted_list_is_read(cx: &mut TestAppContext) {
        let projects = cx.new(|_| Projects::new(Arc::new(FakeGit::default())));
        let path = PathBuf::from("~/Projects/lantern-docs");
        let create = projects.update(cx, |projects, cx| projects.create(path, cx));
        assert!(create.await.is_err());
        projects.read_with(cx, |projects, _| assert!(projects.projects.is_empty()));
    }

    #[gpui::test]
    async fn a_refused_clone_toasts_unless_a_title_bar_claims_it(cx: &mut TestAppContext) {
        let projects = projects(cx);
        // A sample is already there.
        let refused_clone = |cx: &mut TestAppContext| {
            projects.update(cx, |projects, cx| {
                projects.clone_repository(PENSIVE_ROOT.into(), PENSIVE_ROOT.into(), cx)
            })
        };
        let notices = cx.update(Notices::global);
        let toasts = |cx: &mut TestAppContext| notices.read_with(cx, |it, _| it.toasts().len());

        let claim = projects.read_with(cx, |projects, _| projects.claim_clones());
        assert!(refused_clone(cx).await.is_err());
        assert_eq!(toasts(cx), 0);
        drop(claim);
        assert!(refused_clone(cx).await.is_err());
        assert_eq!(toasts(cx), 1);
        notices.read_with(cx, |notices, _| assert_eq!(notices.held()[0].count, 2));
    }
}

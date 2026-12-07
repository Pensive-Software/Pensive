//! Repositories Pensive makes, a clone or a new one, opened once Git has made them.

use std::path::PathBuf;

use anyhow::Result;
use gpui::{Context, Task};

use super::{ProjectId, Projects};
use crate::Failure;

impl Projects {
    /// Clones `url` into `path` and opens it. Nothing cloned is trusted, so Git only reads it
    /// until the user says otherwise. A failure is returned for the control that started the clone
    /// to show, and held without a toast.
    pub fn clone_repository(
        &mut self,
        url: String,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) -> Task<Result<ProjectId>> {
        let failure = Failure::shown(format!("Couldn't clone {url}"));
        let target = path.clone();
        let made = self
            .git
            .call(failure, move |git| git.clone_repository(&url, &target), cx);
        self.open_made(made, path, false, cx)
    }

    /// Makes an empty repository at `path` and opens it, trusted, since the user just made it. A
    /// failure is returned and held as [`Self::clone_repository`]'s is.
    pub fn create(&mut self, path: PathBuf, cx: &mut Context<Self>) -> Task<Result<ProjectId>> {
        let failure = Failure::shown(format!("Couldn't make {}", path.display()));
        let target = path.clone();
        let made = self.git.call(failure, move |git| git.init(&target), cx);
        self.open_made(made, path, true, cx)
    }

    /// Opens the repository at `path` once `made` has made it, trusting it if `trusted`.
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
            if trusted {
                this.update(cx, |this, cx| this.set_trust(project, true, cx))?;
            }
            Ok(project)
        })
    }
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
    async fn a_refused_clone_is_held_without_a_toast(cx: &mut TestAppContext) {
        let projects = projects(cx);
        // A sample is already there.
        let clone = projects.update(cx, |projects, cx| {
            projects.clone_repository(PENSIVE_ROOT.into(), PENSIVE_ROOT.into(), cx)
        });
        assert!(clone.await.is_err());
        let notices = cx.update(Notices::global);
        notices.read_with(cx, |notices, _| {
            assert!(notices.toasts().is_empty());
            assert_eq!(notices.counts(), (1, 0));
        });
    }
}

//! Which repositories Pensive may run code from, as `trusted.toml` in the config folder lists
//! them. Language servers start only in a trusted repository, since one like rust-analyzer runs
//! the repository's build scripts and macros.
//!
//! A repository is trusted by the path of its root alone. Project settings follow a repository
//! by its id, first commit or remote, but a fork or a copied folder can match those, so trust
//! never does.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use anyhow::{Result, bail};
use gpui::{App, Context, Task};
use serde::Deserialize;

use super::{ProjectId, Projects, ProjectsEvent};
use crate::{Failure, GitBackend};

/// What Pensive may run from a repository, and whether it may change it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trust {
    /// The user trusts it, so its language servers start and Git runs as it's set up to.
    Trusted,
    /// Pensive only reads it, and Git runs nothing its config names.
    Restricted,
}

impl Trust {
    /// Fails for a restricted repository, which Pensive doesn't change.
    pub fn allow_write(self) -> Result<()> {
        match self {
            Self::Trusted => Ok(()),
            Self::Restricted => bail!("the repository isn't trusted, so Pensive only reads it"),
        }
    }
}

/// The roots of the repositories the user trusts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrustedRepositories {
    roots: BTreeSet<PathBuf>,
}

#[derive(Deserialize)]
struct TrustedFile {
    #[serde(default)]
    repositories: Vec<PathBuf>,
}

impl TrustedRepositories {
    pub fn new(roots: impl IntoIterator<Item = impl Into<PathBuf>>) -> Self {
        Self {
            roots: roots.into_iter().map(Into::into).collect(),
        }
    }

    /// The text of `trusted.toml`. Empty text trusts nothing.
    pub fn parse(text: &str) -> Result<Self> {
        let file: TrustedFile = toml::from_str(text)?;
        Ok(Self::new(file.repositories))
    }

    /// The text `parse` reads back.
    pub fn to_text(&self) -> String {
        let mut text = String::from(
            "# The repositories Pensive may run code from, by the path of each one's root.\n\
             repositories = [\n",
        );
        for root in &self.roots {
            let root = toml::Value::String(root.to_string_lossy().into_owned());
            text.push_str(&format!("    {root},\n"));
        }
        text.push_str("]\n");
        text
    }

    pub fn contains(&self, root: &Path) -> bool {
        self.roots.contains(root)
    }

    /// Sorted by path.
    pub fn roots(&self) -> impl Iterator<Item = &Path> {
        self.roots.iter().map(PathBuf::as_path)
    }
}

impl Projects {
    /// Whether `project` is trusted, or `None` until the list of trusted repositories is known.
    pub fn trusts(&self, project: ProjectId) -> Option<bool> {
        let trusted = self.trusted.as_ref()?;
        let project = self.project(project)?;
        Some(trusted.contains(&project.repository.root))
    }

    /// Whether `project` is known not to be trusted, which it isn't until the list is read.
    pub fn untrusted(&self, project: ProjectId) -> bool {
        self.trusts(project) == Some(false)
    }

    /// The repositories trusted, once known.
    pub fn trusted_repositories(&self) -> Option<&TrustedRepositories> {
        self.trusted.as_ref()
    }

    /// Takes `trusted` as the list, as read from `trusted.toml`. Servers start for the documents
    /// open in repositories it adds, and stop in those it leaves out. Git runs a repository's
    /// filters only once it's trusted, so what it read before is read again.
    pub fn set_trusted_repositories(
        &mut self,
        trusted: TrustedRepositories,
        cx: &mut Context<Self>,
    ) {
        if self.trusted.as_ref() == Some(&trusted) {
            return;
        }
        let before: Vec<_> = self
            .worktrees
            .keys()
            .map(|worktree| (worktree.clone(), self.trust(worktree)))
            .collect();
        self.insert_trusted(trusted);
        self.stop_untrusted_language_servers(cx);
        self.attach_language_servers(cx);
        for (worktree, trust) in before {
            if self.trust(&worktree) != trust {
                if self.changes(&worktree).is_some() {
                    self.read_changes(worktree.clone(), cx).detach();
                }
                self.refresh_documents(&worktree, |_| true, cx);
            }
        }
        cx.notify();
    }

    /// Trusts `project`'s repository, or stops trusting it, and says so for the list to be saved.
    pub fn set_trust(&mut self, project: ProjectId, trusted: bool, cx: &mut Context<Self>) {
        let Some(root) = self
            .project(project)
            .map(|project| project.repository.root.clone())
        else {
            return;
        };
        let mut list = self.trusted.clone().unwrap_or_default();
        let changed = if trusted {
            list.roots.insert(root)
        } else {
            list.roots.remove(&root)
        };
        if changed {
            self.set_trusted_repositories(list, cx);
            cx.emit(ProjectsEvent::TrustChanged);
        }
    }

    pub(crate) fn insert_trusted(&mut self, trusted: TrustedRepositories) {
        self.trusted = Some(trusted);
    }

    /// How far the worktree at `worktree` is trusted: as far as its repository's root. A worktree
    /// of no known project counts as its own root, and nothing is trusted before the list is
    /// known.
    pub(super) fn trust(&self, worktree: &Path) -> Trust {
        let Some(trusted) = &self.trusted else {
            return Trust::Restricted;
        };
        let root = self
            .projects
            .iter()
            .map(|project| &project.repository)
            .find(|repository| {
                repository.root == worktree
                    || repository.worktrees.iter().any(|it| it.path == worktree)
            })
            .map_or(worktree, |repository| repository.root.as_path());
        match trusted.contains(root) {
            true => Trust::Trusted,
            false => Trust::Restricted,
        }
    }

    /// Runs `work` with Git off the UI thread, for the worktree at `worktree` as far as it's
    /// trusted. A failure is reported as `failure` says and returned.
    pub(super) fn call_git<T: Send + 'static>(
        &self,
        worktree: &Path,
        failure: impl Into<Failure>,
        work: impl FnOnce(&dyn GitBackend, &Path, Trust) -> Result<T> + Send + 'static,
        cx: &mut App,
    ) -> Task<Result<T>> {
        let (worktree, trust) = (worktree.to_path_buf(), self.trust(worktree));
        self.git
            .call(failure, move |git| work(git, &worktree, trust), cx)
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, rc::Rc, sync::Arc};

    use gpui::{AppContext as _, Entity, TestAppContext};

    use super::*;
    use crate::{
        FileChange, FileKey, Source,
        fixtures::{
            self, FAKE_SERVER, FakeLanguageServers, LANGUAGE_SAMPLE, PENSIVE, PENSIVE_ROOT,
        },
    };

    #[test]
    fn the_file_reads_back_what_it_wrote() {
        let trusted = TrustedRepositories::new(["/code/b \"quoted\"", "/code/a", "C:\\code\\c"]);
        assert_eq!(
            TrustedRepositories::parse(&trusted.to_text()).unwrap(),
            trusted
        );
        assert_eq!(
            TrustedRepositories::parse("").unwrap(),
            TrustedRepositories::default()
        );
        assert!(TrustedRepositories::parse("repositories = \"/code/a\"").is_err());
    }

    /// The pensive sample with the fake server, and the sample Rust file open in its root.
    async fn open_sample(
        trusted: TrustedRepositories,
        cx: &mut TestAppContext,
    ) -> (Entity<Projects>, Entity<crate::Document>) {
        let projects = cx.new(|cx| {
            let mut projects = fixtures::projects();
            projects.insert_trusted(trusted);
            projects.set_language_servers(Arc::new(FakeLanguageServers), cx);
            projects
        });
        let key = FileKey {
            source: Source::Uncommitted,
            path: LANGUAGE_SAMPLE.into(),
        };
        projects
            .update(cx, |projects, cx| {
                projects.open_document(PENSIVE_ROOT.into(), key.clone(), cx)
            })
            .await
            .unwrap();
        cx.run_until_parked();
        let document = projects.read_with(cx, |projects, _| {
            projects
                .document(Path::new(PENSIVE_ROOT), &key)
                .unwrap()
                .clone()
        });
        (projects, document)
    }

    fn server(document: &Entity<crate::Document>, cx: &TestAppContext) -> Option<String> {
        document.read_with(cx, |document, _| document.language_server().map(Into::into))
    }

    #[gpui::test]
    async fn no_server_starts_until_the_repository_is_trusted(cx: &mut TestAppContext) {
        let (projects, document) = open_sample(TrustedRepositories::default(), cx).await;
        assert_eq!(server(&document, cx), None);
        projects.read_with(cx, |projects, _| {
            assert_eq!(projects.trusts(PENSIVE), Some(false))
        });

        projects.update(cx, |projects, cx| projects.set_trust(PENSIVE, true, cx));
        cx.run_until_parked();
        assert_eq!(server(&document, cx).as_deref(), Some(FAKE_SERVER));
    }

    #[gpui::test]
    async fn stopping_trust_stops_the_server_and_forgets_what_it_said(cx: &mut TestAppContext) {
        let (projects, document) = open_sample(fixtures::trusted(), cx).await;
        assert_eq!(server(&document, cx).as_deref(), Some(FAKE_SERVER));

        projects.update(cx, |projects, cx| projects.set_trust(PENSIVE, false, cx));
        cx.run_until_parked();
        assert_eq!(server(&document, cx), None);
        document.read_with(cx, |document, _| assert!(document.diagnostics().is_empty()));
    }

    #[test]
    fn nothing_is_trusted_before_the_list_is_known() {
        let pensive = fixtures::projects()
            .project(PENSIVE)
            .unwrap()
            .repository
            .clone();
        let mut projects = Projects::new(Arc::new(fixtures::FakeGit::default()));
        let project = projects.add(pensive, std::time::SystemTime::UNIX_EPOCH);
        assert_eq!(projects.trusts(project), None);
        assert_eq!(projects.trust(Path::new(PENSIVE_ROOT)), Trust::Restricted);
    }

    #[test]
    fn every_worktree_of_a_trusted_repository_is_trusted_and_nothing_else() {
        let mut projects = fixtures::projects();
        projects.insert_trusted(TrustedRepositories::new([PENSIVE_ROOT]));
        let pensive = projects.project(PENSIVE).unwrap().repository.clone();
        assert!(
            pensive.worktrees.len() > 1,
            "the sample needs a linked worktree"
        );
        for worktree in &pensive.worktrees {
            assert_eq!(
                projects.trust(&worktree.path),
                Trust::Trusted,
                "{}",
                worktree.path.display()
            );
        }
        // A copy of it elsewhere, or a folder under it that isn't a worktree, isn't trusted.
        let elsewhere = Path::new("/elsewhere/pensive");
        assert_eq!(projects.trust(elsewhere), Trust::Restricted);
        let folder = Path::new(PENSIVE_ROOT).join("crates");
        assert_eq!(projects.trust(&folder), Trust::Restricted);
    }

    #[gpui::test]
    async fn an_untrusted_repository_is_read_but_never_changed(cx: &mut TestAppContext) {
        let root = PathBuf::from(PENSIVE_ROOT);
        let projects = cx.new(|_| {
            let mut projects = Projects::new(Arc::new(fixtures::FakeGit::default()));
            projects.insert_trusted(TrustedRepositories::default());
            projects
        });
        let read = projects.update(cx, |projects, cx| projects.read_changes(root.clone(), cx));
        read.await.unwrap();
        let staging = |cx: &mut TestAppContext| -> Vec<_> {
            projects.read_with(cx, |projects, _| {
                let changes = projects.changes(&root).unwrap();
                changes
                    .uncommitted
                    .iter()
                    .map(FileChange::staging)
                    .collect()
            })
        };
        let before = staging(cx);

        let commit = projects.update(cx, |projects, cx| {
            projects.set_all_staged(&root, true, cx);
            projects.commit(&root, "Untrusted".into(), cx)
        });
        let error = commit.await.unwrap_err();
        assert!(error.to_string().contains("isn't trusted"), "{error}");
        cx.run_until_parked();
        assert_eq!(staging(cx), before);
    }

    #[gpui::test]
    async fn what_was_read_before_trust_is_read_again_with_it(cx: &mut TestAppContext) {
        let root = PathBuf::from(PENSIVE_ROOT);
        let git = Arc::new(fixtures::FakeGit::default());
        // Before the list is read, nothing is trusted.
        let projects = cx.new(|_| Projects::new(git.clone()));
        let read = projects.update(cx, |projects, cx| projects.read_changes(root.clone(), cx));
        read.await.unwrap();
        let committed = FileKey {
            source: Source::Commit("6284693".into()),
            path: "crates/model/src/projects.rs".into(),
        };
        let open = projects.update(cx, |projects, cx| {
            projects.open_document(root.clone(), committed.clone(), cx)
        });
        open.await.unwrap();
        let read_with =
            || [None, Some(committed.path.as_path())].map(|file| git.read_with(&root, file));
        assert_eq!(read_with(), [Some(Trust::Restricted); 2]);

        projects.update(cx, |projects, cx| {
            projects.set_trusted_repositories(fixtures::trusted(), cx)
        });
        cx.run_until_parked();
        assert_eq!(read_with(), [Some(Trust::Trusted); 2]);
    }

    #[gpui::test]
    fn only_a_change_of_trust_is_announced(cx: &mut TestAppContext) {
        let projects = cx.new(|_| fixtures::projects());
        let announced = Rc::new(Cell::new(0));
        cx.update(|cx| {
            let announced = announced.clone();
            cx.subscribe(&projects, move |_, event, _| {
                if let ProjectsEvent::TrustChanged = event {
                    announced.set(announced.get() + 1);
                }
            })
            .detach();
        });
        // The samples are trusted already.
        projects.update(cx, |projects, cx| projects.set_trust(PENSIVE, true, cx));
        cx.run_until_parked();
        assert_eq!(announced.get(), 0);
        projects.update(cx, |projects, cx| projects.set_trust(PENSIVE, false, cx));
        cx.run_until_parked();
        assert_eq!(announced.get(), 1);
    }
}

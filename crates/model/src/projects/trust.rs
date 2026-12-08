//! Which repositories Pensive may run code from, as `trusted.toml` in the config folder lists
//! them. Language servers start only in a trusted repository, since one like rust-analyzer runs
//! the repository's build scripts and macros.
//!
//! A repository is trusted by the path of its root, and by a key Pensive keeps in its own Git
//! config when the user trusts it. Project settings follow a repository by its id, first commit or
//! remote, but a fork or a copied folder can match those, so trust never does. A clone never
//! copies Git config, so another repository put where a trusted one was has no key and is asked
//! about again.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use anyhow::{Result, bail};
use gpui::{App, Context, Task};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::{ProjectId, Projects, ProjectsEvent};
use crate::{Failure, GitBackend, Repository};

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

/// The roots of the repositories the user trusts, each with a hash of the trust key its repository
/// keeps. The file holds the hash, so whoever reads it can't put the key in another repository. A
/// root listed before keys has none, and trusts nothing until the user trusts it again.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrustedRepositories {
    roots: BTreeMap<PathBuf, Option<String>>,
}

/// An older Pensive reads `repositories` alone and trusts by path, as it did before keys.
#[derive(Deserialize)]
struct TrustedFile {
    #[serde(default)]
    repositories: Vec<PathBuf>,
    #[serde(default)]
    keys: BTreeMap<PathBuf, String>,
}

impl TrustedRepositories {
    /// Trusts each root with the trust key its repository keeps.
    pub fn new(roots: impl IntoIterator<Item = (impl Into<PathBuf>, impl AsRef<str>)>) -> Self {
        Self {
            roots: roots
                .into_iter()
                .map(|(root, key)| (root.into(), Some(hash(key.as_ref()))))
                .collect(),
        }
    }

    /// The text of `trusted.toml`. Empty text trusts nothing.
    pub fn parse(text: &str) -> Result<Self> {
        let TrustedFile {
            repositories,
            mut keys,
        } = toml::from_str(text)?;
        let roots = repositories
            .into_iter()
            .map(|root| {
                let hash = keys.remove(&root);
                (root, hash)
            })
            .collect();
        Ok(Self { roots })
    }

    /// The text `parse` reads back.
    pub fn to_text(&self) -> String {
        let quoted = |text: &str| toml::Value::String(text.to_string()).to_string();
        let mut text = String::from(
            "# The repositories Pensive may run code from, by the path of each one's root.\n\
             repositories = [\n",
        );
        for root in self.roots.keys() {
            text.push_str(&format!("    {},\n", quoted(&root.to_string_lossy())));
        }
        text.push_str("]\n");
        let hashes: Vec<_> = self
            .roots
            .iter()
            .filter_map(|(root, hash)| Some((root, hash.as_ref()?)))
            .collect();
        if !hashes.is_empty() {
            text.push_str(
                "\n# A hash of the key each one keeps in its Git config. A repository without the \
                 key is asked about again.\n[keys]\n",
            );
            for (root, hash) in hashes {
                text.push_str(&format!(
                    "{} = {}\n",
                    quoted(&root.to_string_lossy()),
                    quoted(hash)
                ));
            }
        }
        text
    }

    /// Whether `repository` is at a trusted root and keeps that root's key.
    pub fn contains(&self, repository: &Repository) -> bool {
        let Some(Some(trusted)) = self.roots.get(&repository.root) else {
            return false;
        };
        let key = repository.trust_key.as_deref();
        key.is_some_and(|key| hash(key) == *trusted)
    }
}

/// SHA-256 of `key`, in hex.
fn hash(key: &str) -> String {
    Sha256::digest(key)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

impl Projects {
    /// Whether `project` is trusted, or `None` until the list of trusted repositories is known.
    pub fn trusts(&self, project: ProjectId) -> Option<bool> {
        let trusted = self.trusted.as_ref()?;
        let project = self.project(project)?;
        Some(trusted.contains(&project.repository))
    }

    /// Whether `project` is known not to be trusted, which it isn't until the list is read.
    pub fn untrusted(&self, project: ProjectId) -> bool {
        self.trusts(project) == Some(false)
    }

    /// The repositories trusted, once known.
    pub fn trusted_repositories(&self) -> Option<&TrustedRepositories> {
        self.trusted.as_ref()
    }

    /// Takes `trusted` as the list, as read from `trusted.toml`.
    pub fn set_trusted_repositories(
        &mut self,
        trusted: TrustedRepositories,
        cx: &mut Context<Self>,
    ) {
        if self.trusted.as_ref() == Some(&trusted) {
            return;
        }
        self.change_trust(|this| this.insert_trusted(trusted), cx);
        cx.notify();
    }

    /// Trusts `project`'s repository, or stops trusting it, and says so for the list to be saved.
    /// Trusting it first keeps a trust key in its Git config, and fails if that can't be kept.
    pub fn set_trust(
        &mut self,
        project: ProjectId,
        trusted: bool,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        let Some(root) = self
            .project(project)
            .map(|project| project.repository.root.clone())
        else {
            return Task::ready(Ok(()));
        };
        if !trusted {
            let mut list = self.trusted.clone().unwrap_or_default();
            if list.roots.remove(&root).is_some() {
                self.set_trusted_repositories(list, cx);
                cx.emit(ProjectsEvent::TrustChanged);
            }
            return Task::ready(Ok(()));
        }
        let key = self.call_git(
            &root,
            "Couldn't trust the repository",
            |git, root, trust| git.make_trust_key(root, trust),
            cx,
        );
        cx.spawn(async move |this, cx| {
            let key = key.await?;
            this.update(cx, |this, cx| {
                let mut list = this.trusted.clone().unwrap_or_default();
                list.roots.insert(root, Some(hash(&key)));
                let changed = this.trusted.as_ref() != Some(&list);
                this.change_trust(
                    |this| {
                        if let Some(project) = this.projects.iter_mut().find(|it| it.id == project)
                        {
                            project.repository.trust_key = Some(key);
                        }
                        this.insert_trusted(list);
                    },
                    cx,
                );
                if changed {
                    cx.emit(ProjectsEvent::TrustChanged);
                }
                cx.notify();
            })
        })
    }

    pub(crate) fn insert_trusted(&mut self, trusted: TrustedRepositories) {
        self.trusted = Some(trusted);
    }

    /// Runs `change` on what trust is decided from: the list, or a repository read again. Servers
    /// then start for the documents open in worktrees it trusts, and stop in those it no longer
    /// does. Git runs a repository's filters only once it's trusted, so what it read before in a
    /// worktree whose trust changed is read again.
    pub(super) fn change_trust<T>(
        &mut self,
        change: impl FnOnce(&mut Self) -> T,
        cx: &mut Context<Self>,
    ) -> T {
        let before: Vec<_> = self
            .worktrees
            .keys()
            .map(|worktree| (worktree.clone(), self.trust(worktree)))
            .collect();
        let result = change(self);
        let changed: Vec<_> = before
            .into_iter()
            .filter(|(worktree, trust)| self.trust(worktree) != *trust)
            .map(|(worktree, _)| worktree)
            .collect();
        if changed.is_empty() {
            return result;
        }
        self.stop_untrusted_language_servers(cx);
        self.attach_language_servers(cx);
        for worktree in changed {
            if self.changes(&worktree).is_some() {
                self.read_changes(worktree.clone(), cx).detach();
            }
            self.refresh_documents(&worktree, |_| true, cx);
        }
        result
    }

    /// How far the worktree at `worktree` is trusted: as far as the repository it belongs to. A
    /// worktree of no known project isn't trusted, since its key hasn't been read, and nothing is
    /// trusted before the list is known.
    pub(super) fn trust(&self, worktree: &Path) -> Trust {
        let Some(trusted) = &self.trusted else {
            return Trust::Restricted;
        };
        let repository = self
            .projects
            .iter()
            .map(|project| &project.repository)
            .find(|repository| {
                repository.root == worktree
                    || repository.worktrees.iter().any(|it| it.path == worktree)
            });
        match repository.is_some_and(|repository| trusted.contains(repository)) {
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
            self, FAKE_SERVER, FakeGit, FakeLanguageServers, LANGUAGE_SAMPLE, PENSIVE,
            PENSIVE_ROOT, RefusedWrite,
        },
    };

    #[test]
    fn the_file_reads_back_what_it_wrote() {
        let trusted = TrustedRepositories::new([
            ("/code/b \"quoted\"", "b key"),
            ("/code/a", "a key"),
            ("C:\\code\\c", "c key"),
        ]);
        let text = trusted.to_text();
        assert_eq!(TrustedRepositories::parse(&text).unwrap(), trusted);
        assert!(
            !text.contains("a key"),
            "the file holds a hash, not the key"
        );
        assert_eq!(
            TrustedRepositories::parse("").unwrap(),
            TrustedRepositories::default()
        );
        assert!(TrustedRepositories::parse("repositories = \"/code/a\"").is_err());
    }

    #[test]
    fn a_root_listed_before_keys_trusts_nothing() {
        let old = TrustedRepositories::parse("repositories = [\"~/Projects/pensive\"]").unwrap();
        let mut projects = fixtures::projects();
        projects.insert_trusted(old.clone());
        assert_eq!(projects.trusts(PENSIVE), Some(false));
        assert_eq!(TrustedRepositories::parse(&old.to_text()).unwrap(), old);
    }

    #[test]
    fn an_older_pensive_still_finds_every_root() {
        let text = TrustedRepositories::new([("/code/a", "a key")]).to_text();
        let table: toml::Table = text.parse().unwrap();
        assert_eq!(table["repositories"], toml::Value::from(vec!["/code/a"]));
    }

    /// The pensive sample opened on `git` with the fake server, and the sample Rust file open in
    /// its root.
    async fn open_sample(
        git: Arc<FakeGit>,
        trusted: TrustedRepositories,
        cx: &mut TestAppContext,
    ) -> (Entity<Projects>, Entity<crate::Document>) {
        let projects = cx.new(|cx| {
            let mut projects = Projects::new(git);
            projects.insert_trusted(trusted);
            projects.set_language_servers(Arc::new(FakeLanguageServers), cx);
            projects
        });
        let open = projects.update(cx, |projects, cx| projects.open(PENSIVE_ROOT.into(), cx));
        open.await.unwrap();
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
        let (projects, document) =
            open_sample(Arc::default(), TrustedRepositories::default(), cx).await;
        assert_eq!(server(&document, cx), None);
        projects.read_with(cx, |projects, _| {
            assert_eq!(projects.trusts(PENSIVE), Some(false))
        });

        let trust = projects.update(cx, |projects, cx| projects.set_trust(PENSIVE, true, cx));
        trust.await.unwrap();
        cx.run_until_parked();
        assert_eq!(server(&document, cx).as_deref(), Some(FAKE_SERVER));
    }

    #[gpui::test]
    async fn another_repository_where_a_trusted_one_was_isnt_trusted(cx: &mut TestAppContext) {
        // The sample was trusted, then deleted, and something else cloned in its place.
        let git = Arc::new(FakeGit::default());
        git.replace(Path::new(PENSIVE_ROOT));
        let (projects, document) = open_sample(git, fixtures::trusted(), cx).await;
        projects.read_with(cx, |projects, _| {
            assert_eq!(projects.trusts(PENSIVE), Some(false))
        });
        assert_eq!(server(&document, cx), None);
    }

    #[gpui::test]
    async fn a_repository_replaced_while_open_stops_being_trusted(cx: &mut TestAppContext) {
        let git = Arc::new(FakeGit::default());
        let (projects, document) = open_sample(git.clone(), fixtures::trusted(), cx).await;
        assert_eq!(server(&document, cx).as_deref(), Some(FAKE_SERVER));

        git.replace(Path::new(PENSIVE_ROOT));
        projects.update(cx, |projects, cx| {
            projects.refresh(PENSIVE, PENSIVE_ROOT.into(), cx)
        });
        cx.run_until_parked();
        projects.read_with(cx, |projects, _| {
            assert_eq!(projects.trusts(PENSIVE), Some(false))
        });
        assert_eq!(server(&document, cx), None);
        let read_with = git.read_with(Path::new(PENSIVE_ROOT), None);
        assert_eq!(read_with, Some(Trust::Restricted));
    }

    #[gpui::test]
    async fn a_key_that_cant_be_kept_leaves_the_repository_restricted(cx: &mut TestAppContext) {
        let git = Arc::new(FakeGit::default());
        git.replace(Path::new(PENSIVE_ROOT));
        git.refuse_writes(Some(RefusedWrite::TrustKey));
        let (projects, document) = open_sample(git, TrustedRepositories::default(), cx).await;
        let trust = projects.update(cx, |projects, cx| projects.set_trust(PENSIVE, true, cx));
        assert!(trust.await.is_err());
        cx.run_until_parked();
        projects.read_with(cx, |projects, _| {
            assert_eq!(projects.trusts(PENSIVE), Some(false));
            assert_eq!(
                projects.trusted_repositories(),
                Some(&TrustedRepositories::default())
            );
        });
        assert_eq!(server(&document, cx), None);
    }

    #[gpui::test]
    async fn a_repository_stays_trusted_after_a_restart(cx: &mut TestAppContext) {
        // Without a key yet, as a repository the user hasn't trusted has.
        let git = Arc::new(FakeGit::default());
        git.replace(Path::new(PENSIVE_ROOT));
        let (projects, _) = open_sample(git.clone(), TrustedRepositories::default(), cx).await;
        let trust = projects.update(cx, |projects, cx| projects.set_trust(PENSIVE, true, cx));
        trust.await.unwrap();
        let saved = projects.read_with(cx, |projects, _| {
            projects.trusted_repositories().unwrap().to_text()
        });

        let restarted = TrustedRepositories::parse(&saved).unwrap();
        let (projects, document) = open_sample(git, restarted, cx).await;
        projects.read_with(cx, |projects, _| {
            assert_eq!(projects.trusts(PENSIVE), Some(true))
        });
        assert_eq!(server(&document, cx).as_deref(), Some(FAKE_SERVER));
    }

    #[gpui::test]
    async fn stopping_trust_stops_the_server_and_forgets_what_it_said(cx: &mut TestAppContext) {
        let (projects, document) = open_sample(Arc::default(), fixtures::trusted(), cx).await;
        assert_eq!(server(&document, cx).as_deref(), Some(FAKE_SERVER));

        let trust = projects.update(cx, |projects, cx| projects.set_trust(PENSIVE, false, cx));
        trust.await.unwrap();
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
        let mut projects = Projects::new(Arc::new(FakeGit::default()));
        let project = projects.add(pensive, std::time::SystemTime::UNIX_EPOCH);
        assert_eq!(projects.trusts(project), None);
        assert_eq!(projects.trust(Path::new(PENSIVE_ROOT)), Trust::Restricted);
    }

    #[test]
    fn every_worktree_of_a_trusted_repository_is_trusted_and_nothing_else() {
        let mut projects = fixtures::projects();
        projects.insert_trusted(TrustedRepositories::new([(
            PENSIVE_ROOT,
            fixtures::trust_key(PENSIVE_ROOT),
        )]));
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
            let mut projects = Projects::new(Arc::new(FakeGit::default()));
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
        let git = Arc::new(FakeGit::default());
        // Before the list is read, nothing is trusted.
        let pensive = git.repository(&root, Trust::Restricted).unwrap();
        let projects = cx.new(|_| {
            let mut projects = Projects::new(git.clone());
            projects.add(pensive, std::time::SystemTime::UNIX_EPOCH);
            projects
        });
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
    async fn only_a_change_of_trust_is_announced(cx: &mut TestAppContext) {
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
        let set = |trusted, cx: &mut TestAppContext| {
            projects.update(cx, |projects, cx| projects.set_trust(PENSIVE, trusted, cx))
        };
        set(true, cx).await.unwrap();
        cx.run_until_parked();
        assert_eq!(announced.get(), 0);
        set(false, cx).await.unwrap();
        cx.run_until_parked();
        assert_eq!(announced.get(), 1);
    }
}

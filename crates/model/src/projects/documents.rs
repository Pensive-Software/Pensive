//! The files each worktree has opened as documents, kept in step with the disk and the languages.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::Result;
use gpui::{AppContext as _, Context, Entity, Task};

use super::{Projects, WorktreeState};
use crate::{Document, DocumentEvent, FileKey, FileVersions, Load, Source, document::Contents};

/// A file [`Projects::open_document`] has read.
#[derive(Clone)]
pub enum Opened {
    Document(Entity<Document>),
    /// It has a binary version, so no lines to show.
    Binary,
}

impl WorktreeState {
    fn open_documents(&self) -> impl Iterator<Item = (&FileKey, &Entity<Document>)> {
        self.documents
            .iter()
            .filter_map(|(key, opened)| match opened {
                Load::Ready(Opened::Document(document)) => Some((key, document)),
                _ => None,
            })
    }
}

impl Projects {
    /// The file `key` names, once [`Self::open_document`] has read it as a document.
    pub fn document(&self, worktree: &Path, key: &FileKey) -> Option<&Entity<Document>> {
        match self.opened(worktree, key)? {
            Load::Ready(Opened::Document(document)) => Some(document),
            _ => None,
        }
    }

    /// How opening the file `key` names went, or none before [`Self::open_document`] is asked.
    pub fn opened(&self, worktree: &Path, key: &FileKey) -> Option<&Load<Opened>> {
        self.worktree_state(worktree)?.documents.get(key)
    }

    /// The documents open, with the worktree each is in.
    pub(super) fn open_documents(
        &self,
    ) -> impl Iterator<Item = (&Path, &FileKey, &Entity<Document>)> {
        self.worktrees.iter().flat_map(|(worktree, state)| {
            state
                .open_documents()
                .map(|(key, document)| (worktree.as_path(), key, document))
        })
    }

    fn insert_opened(&mut self, worktree: &Path, key: FileKey, opened: Load<Opened>) {
        self.worktree_state_mut(worktree)
            .documents
            .insert(key, opened);
    }

    /// Reads both versions of the file `key` names, off the UI thread, as a document: editable
    /// when it's uncommitted, read-only in a commit. Does nothing when it's open or being opened,
    /// and tries again when opening it failed.
    pub fn open_document(
        &mut self,
        worktree: PathBuf,
        key: FileKey,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        if matches!(
            self.opened(&worktree, &key),
            Some(Load::Loading | Load::Ready(_))
        ) {
            return Task::ready(Ok(()));
        }
        self.insert_opened(&worktree, key.clone(), Load::Loading);
        cx.notify();
        let read = self.read_versions(&worktree, &key, cx);
        cx.spawn(async move |this, cx| {
            let contents = match read.await {
                Ok(versions) => Ok(cx
                    .background_executor()
                    .spawn(async move { Contents::new(versions) })
                    .await),
                Err(error) => Err(error),
            };
            this.update(cx, |this, cx| {
                cx.notify();
                let contents = match contents {
                    Ok(contents) => contents,
                    Err(error) => {
                        this.insert_opened(&worktree, key, Load::failed(&error));
                        return Err(error);
                    }
                };
                let Some(contents) = contents else {
                    this.insert_opened(&worktree, key, Load::Ready(Opened::Binary));
                    return Ok(());
                };
                let git = this.git.clone();
                let document = cx.new(|cx| {
                    let mut document = Document::new(worktree.clone(), key.clone(), contents, git);
                    document.set_languages(this.languages.clone(), cx);
                    document
                });
                let changes_in = worktree.clone();
                cx.subscribe(&document, move |this, _, event, cx| match event {
                    DocumentEvent::Saved => this.read_changes(changes_in.clone(), cx).detach(),
                    DocumentEvent::Changed(_) => {}
                })
                .detach();
                let opened = Load::Ready(Opened::Document(document.clone()));
                this.insert_opened(&worktree, key, opened);
                this.attach_language_server(&worktree, &document, cx);
                Ok(())
            })?
        })
    }

    /// Replaces the programmatic catalog for existing and future documents,
    /// including commits. In-flight opens use the latest catalog when published.
    pub fn set_languages(&mut self, languages: Arc<language::Registry>, cx: &mut Context<Self>) {
        self.languages = self.with_language_servers(&languages);
        self.configured_languages = languages;
        for (_, _, document) in self.open_documents() {
            document.update(cx, |document, cx| {
                document.set_languages(self.languages.clone(), cx)
            });
        }
        self.attach_language_servers(cx);
        cx.notify();
    }

    /// Both versions of the file `key` names, following a rename in the changes list.
    fn read_versions(
        &self,
        worktree: &Path,
        key: &FileKey,
        cx: &mut Context<Self>,
    ) -> Task<Result<FileVersions>> {
        let renamed_from = self
            .changes(worktree)
            .and_then(|changes| changes.find(key))
            .and_then(|file| file.renamed_from.clone());
        let trust = self.trust(worktree);
        let (worktree, key) = (worktree.to_path_buf(), key.clone());
        let title = format!("Couldn't open {}", key.path.display());
        self.git.call(
            title,
            move |git| git.versions(&worktree, trust, &key, renamed_from.as_deref()),
            cx,
        )
    }

    /// Reads each open file in `worktree` from a source `which` picks again, for its document to
    /// follow the disk and Git.
    pub(super) fn refresh_documents(
        &mut self,
        worktree: &Path,
        which: impl Fn(&Source) -> bool,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.worktree_state(worktree) else {
            return;
        };
        let open: Vec<_> = state
            .open_documents()
            .filter(|(key, _)| which(&key.source))
            .map(|(key, document)| {
                let stamp = document.update(cx, |document, _| document.start_refresh());
                (key.clone(), document.downgrade(), stamp)
            })
            .collect();
        for (key, document, stamp) in open {
            let read = self.read_versions(worktree, &key, cx);
            let worktree = worktree.to_path_buf();
            cx.spawn(async move |this, cx| {
                let Ok(versions) = read.await else {
                    return;
                };
                let Some(document) = document.upgrade() else {
                    return;
                };
                document.update(cx, |document, cx| document.refresh(stamp, versions, cx));
                // A file that's back on disk is analyzed again.
                this.update(cx, |this, cx| {
                    this.attach_language_server(&worktree, &document, cx)
                })
                .ok();
            })
            .detach();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use gpui::TestAppContext;

    use super::*;
    use crate::fixtures::{self, FailingRead, FakeGit};

    #[gpui::test]
    async fn a_file_that_failed_to_open_opens_when_asked_again(cx: &mut TestAppContext) {
        let git = Arc::new(FakeGit::failing(FailingRead::Versions));
        let projects = cx.new(|_| Projects::new(git.clone()));
        let root = PathBuf::from(fixtures::PENSIVE_ROOT);
        let key = FileKey {
            source: Source::Uncommitted,
            path: "crates/theme/src/colors.rs".into(),
        };
        let open = |cx: &mut TestAppContext| {
            projects.update(cx, |projects, cx| {
                projects.open_document(root.clone(), key.clone(), cx)
            })
        };
        let opened = |cx: &mut TestAppContext| {
            projects.read_with(cx, |projects, _| match projects.opened(&root, &key) {
                Some(Load::Loading) => "loading",
                Some(Load::Ready(Opened::Document(_))) => "document",
                Some(Load::Ready(Opened::Binary)) => "binary",
                Some(Load::Failed(_)) => "failed",
                None => "never asked",
            })
        };

        assert!(open(cx).await.is_err());
        assert_eq!(opened(cx), "failed");
        git.fail(None);
        let again = open(cx);
        assert_eq!(opened(cx), "loading");
        again.await.unwrap();
        assert_eq!(opened(cx), "document");
    }

    #[gpui::test]
    async fn opening_a_committed_rename_uses_the_changes_original_path(cx: &mut TestAppContext) {
        let root = PathBuf::from(fixtures::PENSIVE_ROOT);
        let projects = cx.new(|_| Projects::new(Arc::new(FakeGit::default())));
        projects
            .update(cx, |projects, cx| projects.read_changes(root.clone(), cx))
            .await
            .unwrap();
        let key = FileKey {
            source: Source::Commit("6284693".into()),
            path: "crates/model/src/projects.rs".into(),
        };
        projects
            .update(cx, |projects, cx| {
                projects.open_document(root.clone(), key.clone(), cx)
            })
            .await
            .unwrap();
        let document = projects.read_with(cx, |projects, _| {
            projects.document(&root, &key).unwrap().clone()
        });
        document.read_with(cx, |document, _| {
            let old = document.source_snapshot(crate::DocumentSide::Base);
            let new = document.source_snapshot(crate::DocumentSide::New);
            assert_eq!(old.source.path, Path::new("crates/model/src/workspace.rs"));
            assert_eq!(new.source.path, Path::new("crates/model/src/projects.rs"));
            assert!(old.present && new.present);
            assert!(!document.is_editable());
            assert_eq!(
                old.source.origin,
                crate::FileOrigin::Commit(Some("ef032a6".into()))
            );
            assert_eq!(
                new.source.origin,
                crate::FileOrigin::Commit(Some("6284693".into()))
            );
        });
    }

    #[gpui::test]
    async fn catalog_changes_reach_open_pending_and_future_documents(cx: &mut TestAppContext) {
        use crate::DocumentSide;
        let root = PathBuf::from(fixtures::PENSIVE_ROOT);
        let projects = cx.new(|_| Projects::new(Arc::new(FakeGit::default())));
        let key = FileKey {
            source: Source::Uncommitted,
            path: "crates/theme/src/colors.rs".into(),
        };
        let pending = projects.update(cx, |projects, cx| {
            projects.open_document(root.clone(), key.clone(), cx)
        });
        let mut registry = language::Registry::default();
        registry
            .associate(language::Association::Extension("rs".into()), "text")
            .unwrap();
        projects.update(cx, |projects, cx| {
            projects.set_languages(Arc::new(registry), cx)
        });
        pending.await.unwrap();
        let document = projects.read_with(cx, |projects, _| {
            projects.document(&root, &key).unwrap().clone()
        });
        let before = document.read_with(cx, |document, _| {
            document.source_snapshot(DocumentSide::New)
        });
        assert_eq!(before.language.language.as_str(), "text");
        projects.update(cx, |projects, cx| {
            projects.set_languages(Arc::new(language::Registry::default()), cx)
        });
        let after = document.read_with(cx, |document, _| {
            document.source_snapshot(DocumentSide::New)
        });
        assert_eq!(after.language.language.as_str(), "rust");
        assert_eq!(after.text.stamp(), before.text.stamp());
        assert!(!after.same_input(&before));
        let committed = FileKey {
            source: Source::Commit("5e35ea9".into()),
            path: "crates/ui/src/root.rs".into(),
        };
        projects
            .update(cx, |projects, cx| {
                projects.open_document(root.clone(), committed.clone(), cx)
            })
            .await
            .unwrap();
        let committed = projects.read_with(cx, |projects, _| {
            projects.document(&root, &committed).unwrap().clone()
        });
        committed.read_with(cx, |document, _| {
            assert!(!document.is_editable());
            assert_eq!(
                document
                    .source_snapshot(DocumentSide::New)
                    .language
                    .language
                    .as_str(),
                "rust"
            );
        });
    }
}

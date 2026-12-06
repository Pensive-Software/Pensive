//! The language servers started for each worktree, and the documents each one analyzes.
//!
//! A server starts the first time a document in its language opens in a trusted repository, so
//! a review of files no server covers never starts one. One that fails to start, or stops, isn't tried again until
//! Pensive restarts, so a broken server can't flood the notices.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::Result;
use gpui::{Context, Entity, WeakEntity};
use language::{Capability, ProviderRegistration, Registry};

use super::{Projects, Trust};
use crate::{
    Backend, Document, LanguageServerBackend, LanguageSession, Notice, Notices, Origin,
    ServerProvider, Severity, Started,
};

pub(super) struct LanguageServers {
    backend: Backend<dyn LanguageServerBackend>,
    providers: Vec<ServerProvider>,
    /// By worktree and provider ID.
    sessions: HashMap<(PathBuf, String), Slot>,
}

enum Slot {
    /// With the documents waiting for it.
    Starting(Vec<WeakEntity<Document>>),
    Running(Arc<dyn LanguageSession>),
    /// It failed to start or stopped.
    Failed,
}

impl Projects {
    /// Analyzes documents with the servers `backend` starts, from now on. Each server becomes a
    /// semantic provider for its languages, under the languages given to [`Self::set_languages`].
    pub fn set_language_servers(
        &mut self,
        backend: Arc<dyn LanguageServerBackend>,
        cx: &mut Context<Self>,
    ) {
        self.language_servers = Some(LanguageServers {
            providers: backend.providers(),
            backend: Backend::new(backend, Origin::Language),
            sessions: HashMap::new(),
        });
        self.set_languages(self.configured_languages.clone(), cx);
    }

    /// `registry` with every server installed as the semantic provider for its languages.
    pub(super) fn with_language_servers(&self, registry: &Arc<Registry>) -> Arc<Registry> {
        let Some(servers) = &self.language_servers else {
            return registry.clone();
        };
        let mut registry = Registry::clone(registry);
        for provider in &servers.providers {
            for language in &provider.languages {
                // A language this build doesn't recognize, or one a configuration already gave
                // this provider, keeps the registration it has.
                registry
                    .add_provider(
                        language,
                        ProviderRegistration {
                            id: provider.id.clone(),
                            capabilities: vec![Capability::Semantic],
                            priority: 0,
                        },
                    )
                    .ok();
            }
        }
        Arc::new(registry)
    }

    /// Opens every open document that wants a server in it.
    pub(super) fn attach_language_servers(&mut self, cx: &mut Context<Self>) {
        let documents: Vec<_> = self
            .open_documents()
            .map(|(worktree, _, document)| (worktree.to_path_buf(), document.clone()))
            .collect();
        for (worktree, document) in documents {
            self.attach_language_server(&worktree, &document, cx);
        }
    }

    /// Opens `document` in its worktree's server for its language, starting the server first
    /// when none is running. Nothing starts in a repository that isn't trusted.
    pub(super) fn attach_language_server(
        &mut self,
        worktree: &Path,
        document: &Entity<Document>,
        cx: &mut Context<Self>,
    ) {
        if self.trust(worktree) == Trust::Restricted {
            return;
        }
        let Some(servers) = &mut self.language_servers else {
            return;
        };
        let Some(provider) = document.read(cx).wanted_language_server() else {
            return;
        };
        if document.read(cx).language_server() == Some(provider.as_str()) {
            return;
        }
        let key = (worktree.to_path_buf(), provider.clone());
        match servers.sessions.get_mut(&key) {
            Some(Slot::Running(session)) if session.is_running() => {
                let session = session.clone();
                document.update(cx, |document, cx| {
                    document.attach_language_server(&provider, &session, cx)
                });
            }
            Some(Slot::Starting(waiting)) => waiting.push(document.downgrade()),
            Some(Slot::Failed) => {}
            // Never started, or stopped without telling yet.
            Some(Slot::Running(_)) | None => self.start_language_server(key, document, cx),
        }
    }

    /// Stops the servers of worktrees that are no longer trusted, closing the documents open in
    /// them first. A server stopped on purpose posts no notice.
    pub(super) fn stop_untrusted_language_servers(&mut self, cx: &mut Context<Self>) {
        let Some(servers) = &self.language_servers else {
            return;
        };
        let stopping: Vec<_> = servers
            .sessions
            .keys()
            .filter(|(worktree, _)| self.trust(worktree) == Trust::Restricted)
            .cloned()
            .collect();
        let documents: Vec<_> = self
            .open_documents()
            .filter(|(worktree, _, _)| self.trust(worktree) == Trust::Restricted)
            .map(|(_, _, document)| document.clone())
            .collect();
        for document in documents {
            document.update(cx, |document, cx| document.detach_language_server(cx));
        }
        if let Some(servers) = &mut self.language_servers {
            for key in stopping {
                servers.sessions.remove(&key);
            }
        }
    }

    fn start_language_server(
        &mut self,
        key: (PathBuf, String),
        document: &Entity<Document>,
        cx: &mut Context<Self>,
    ) {
        let Some(servers) = &mut self.language_servers else {
            return;
        };
        let label = servers
            .providers
            .iter()
            .find(|provider| provider.id == key.1)
            .map_or_else(|| key.1.clone(), |provider| provider.label.clone());
        servers
            .sessions
            .insert(key.clone(), Slot::Starting(vec![document.downgrade()]));
        let (worktree, provider) = key.clone();
        let start = servers.backend.wait(
            format!("Couldn't start {label}"),
            |backend| backend.start(&worktree, &provider),
            cx,
        );
        cx.spawn(async move |this, cx| {
            let started = start.await;
            this.update(cx, |this, cx| {
                this.language_server_started(key, label, started, cx)
            })
            .ok();
        })
        .detach();
    }

    fn language_server_started(
        &mut self,
        key: (PathBuf, String),
        label: String,
        started: Result<Started>,
        cx: &mut Context<Self>,
    ) {
        let Some(servers) = &mut self.language_servers else {
            return;
        };
        let waiting = match servers.sessions.remove(&key) {
            Some(Slot::Starting(waiting)) => waiting,
            // Replaced meanwhile, as by a new backend.
            Some(slot) => {
                servers.sessions.insert(key, slot);
                return;
            }
            None => return,
        };
        // A failure to start is reported by the backend call.
        let Ok(Started { session, stopped }) = started else {
            servers.sessions.insert(key, Slot::Failed);
            return;
        };
        servers
            .sessions
            .insert(key.clone(), Slot::Running(session.clone()));
        let provider = key.1.clone();
        let running = Arc::downgrade(&session);
        cx.spawn(async move |this, cx| {
            // A session dropped without stopping says nothing.
            let Ok(reason) = stopped.await else {
                return;
            };
            let notice = Notice {
                severity: Severity::Error,
                origin: Origin::Language,
                title: format!("{label} stopped").into(),
                detail: Some(reason.into()),
            };
            this.update(cx, |this, cx| {
                // A server started since, as for a file opened before this was heard, keeps
                // its slot.
                if let Some(servers) = &mut this.language_servers
                    && let Some(slot) = servers.sessions.get_mut(&key)
                    && matches!(slot, Slot::Running(session) if running.ptr_eq(&Arc::downgrade(session)))
                {
                    *slot = Slot::Failed;
                }
                Notices::post(notice, cx);
            })
            .ok();
        })
        .detach();
        for document in waiting.iter().filter_map(WeakEntity::upgrade) {
            document.update(cx, |document, cx| {
                document.attach_language_server(&provider, &session, cx)
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    };

    use futures::{
        FutureExt,
        channel::{mpsc, oneshot},
    };
    use gpui::{AppContext as _, TestAppContext};
    use text::TextSnapshot;

    use super::*;
    use crate::{
        FileEvent, FileKey, SessionFile, Source, Starting,
        fixtures::{
            self, FAKE_SERVER, FakeGit, FakeLanguageServers, LANGUAGE_SAMPLE, PENSIVE_ROOT,
        },
    };

    /// The fake's server, which starts when a test lets it and stops when told.
    #[derive(Debug, Default)]
    struct Controlled {
        /// What lets each start finish.
        gates: Mutex<Vec<oneshot::Sender<()>>>,
        /// Each session's running flag, and what says it stopped.
        stops: Mutex<Vec<(Arc<AtomicBool>, oneshot::Sender<String>)>>,
    }

    impl LanguageServerBackend for Controlled {
        fn providers(&self) -> Vec<ServerProvider> {
            FakeLanguageServers.providers()
        }

        fn start(&self, worktree: &Path, provider: &str) -> Starting {
            let starting = FakeLanguageServers.start(worktree, provider);
            let (gate, opened) = oneshot::channel();
            self.gates.lock().unwrap().push(gate);
            let running = Arc::new(AtomicBool::new(true));
            let (stop, stopped) = oneshot::channel();
            self.stops.lock().unwrap().push((running.clone(), stop));
            async move {
                opened.await.ok();
                let session = starting.await?.session;
                Ok(Started {
                    session: Arc::new(Stoppable { session, running }),
                    stopped,
                })
            }
            .boxed()
        }
    }

    struct Stoppable {
        session: Arc<dyn LanguageSession>,
        running: Arc<AtomicBool>,
    }

    impl LanguageSession for Stoppable {
        fn open(
            &self,
            path: &Path,
            language: &str,
            text: TextSnapshot,
        ) -> Result<(Box<dyn SessionFile>, mpsc::UnboundedReceiver<FileEvent>)> {
            self.session.open(path, language, text)
        }

        fn is_running(&self) -> bool {
            self.running.load(Ordering::Acquire)
        }
    }

    #[gpui::test]
    async fn a_restarted_server_survives_hearing_the_last_one_stopped(cx: &mut TestAppContext) {
        let servers = Arc::new(Controlled::default());
        let projects = cx.new(|_| Projects::new(Arc::new(FakeGit::default())));
        projects.update(cx, |projects, cx| {
            projects.insert_trusted(fixtures::trusted());
            projects.set_language_servers(servers.clone(), cx)
        });
        let open = async |path: &str, cx: &mut TestAppContext| {
            let key = FileKey {
                source: Source::Uncommitted,
                path: path.into(),
            };
            projects
                .update(cx, |projects, cx| {
                    projects.open_document(PENSIVE_ROOT.into(), key.clone(), cx)
                })
                .await
                .unwrap();
            cx.run_until_parked();
            projects.read_with(cx, |projects, _| {
                projects
                    .document(Path::new(PENSIVE_ROOT), &key)
                    .unwrap()
                    .clone()
            })
        };
        // Lets the oldest start still waiting finish.
        let release = || servers.gates.lock().unwrap().remove(0).send(()).unwrap();

        let first = open(LANGUAGE_SAMPLE, cx).await;
        release();
        cx.run_until_parked();
        first.read_with(cx, |document, _| {
            assert_eq!(document.language_server(), Some(FAKE_SERVER));
        });

        // It stops, and a file opens before Pensive hears, which starts another.
        let (running, stop) = servers.stops.lock().unwrap().remove(0);
        running.store(false, Ordering::Release);
        let second = open("crates/components/src/palette/row.rs", cx).await;
        stop.send("It crashed.".into()).unwrap();
        cx.run_until_parked();
        release();
        cx.run_until_parked();
        second.read_with(cx, |document, _| {
            assert_eq!(document.language_server(), Some(FAKE_SERVER));
        });
    }
}

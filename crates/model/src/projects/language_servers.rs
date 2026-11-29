//! The language servers started for each worktree, and the documents each one analyzes.
//!
//! A server starts the first time a document in its language opens, so a review of files no
//! server covers never starts one. One that fails to start, or stops, isn't tried again until
//! Pensive restarts, so a broken server can't flood the notices.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::Result;
use gpui::{Context, Entity, WeakEntity};
use language::{Capability, ProviderRegistration, Registry};

use super::Projects;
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
            .documents
            .iter()
            .map(|((worktree, _), document)| (worktree.clone(), document.clone()))
            .collect();
        for (worktree, document) in documents {
            self.attach_language_server(&worktree, &document, cx);
        }
    }

    /// Opens `document` in its worktree's server for its language, starting the server first
    /// when none is running.
    pub(super) fn attach_language_server(
        &mut self,
        worktree: &Path,
        document: &Entity<Document>,
        cx: &mut Context<Self>,
    ) {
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
        let start = servers.backend.call(
            format!("Couldn't start {label}"),
            move |backend| backend.start(&worktree, &provider),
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
                if let Some(servers) = &mut this.language_servers {
                    servers.sessions.insert(key, Slot::Failed);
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

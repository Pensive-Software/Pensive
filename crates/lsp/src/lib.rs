//! The language server backend: it starts rust-analyzer and tsgo over the Language Server
//! Protocol, from the pinned releases it installs in a folder of its own. A server in a project,
//! such as one in `node_modules`, never runs, as a repository under review could plant one.

mod install;
mod protocol;
mod servers;
mod session;
mod uri;
mod wire;

use std::{
    io::BufReader,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{PoisonError, RwLock},
    thread,
};

use anyhow::{Context as _, Result, anyhow, bail};
use futures::{FutureExt, channel::oneshot, future};
use model::{
    LanguageGroup, LanguageServerBackend, ServerOptions, ServerProvider, Started, Starting,
};

use install::Installs;
use servers::{ServerCommand, ServerKind};
use session::Session;

#[derive(Debug, Default)]
pub struct LanguageServers {
    /// Where servers are installed, if anywhere.
    folder: RwLock<Option<PathBuf>>,
}

impl LanguageServers {
    pub fn new(folder: Option<PathBuf>) -> Self {
        Self {
            folder: RwLock::new(folder),
        }
    }

    /// Where servers are installed.
    pub fn folder(&self) -> Option<PathBuf> {
        self.folder
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Installs servers into `folder` from now on. A server already running keeps going from
    /// where it was.
    pub fn set_folder(&self, folder: Option<PathBuf>) {
        *self.folder.write().unwrap_or_else(PoisonError::into_inner) = folder;
    }
}

impl LanguageServerBackend for LanguageServers {
    fn providers(&self) -> Vec<ServerProvider> {
        ServerKind::ALL
            .into_iter()
            .map(|kind| ServerProvider {
                id: kind.program().into(),
                label: kind.program().into(),
                languages: kind.languages().iter().map(|&id| id.into()).collect(),
                group: LanguageGroup {
                    id: kind.group().into(),
                    name: kind.group_name().into(),
                },
                options: Vec::new(),
            })
            .collect()
    }

    /// Installing can wait minutes for a download or another Tarkka's install, so it runs on a
    /// thread of its own rather than holding one other work needs.
    /// None of its servers has options yet.
    fn start(&self, worktree: &Path, provider: &str, _options: &ServerOptions) -> Starting {
        let Some(kind) = ServerKind::named(provider) else {
            return future::ready(Err(anyhow!(
                "Tarkka doesn't know a language server called {provider}"
            )))
            .boxed();
        };
        let (worktree, folder) = (worktree.to_path_buf(), self.folder());
        let (answer, answered) = oneshot::channel();
        let spawned = thread::Builder::new()
            .name(format!("{} start", kind.program()))
            .spawn(move || {
                let installed = install(kind, folder);
                // Tarkka stopped waiting, as when the language was turned off while this
                // installed, so the server isn't run only to be stopped.
                if answer.is_canceled() {
                    return;
                }
                answer
                    .send(installed.and_then(|command| run(kind, &worktree, command)))
                    .ok();
            });
        if let Err(error) = spawned {
            return future::ready(Err(error.into())).boxed();
        }
        async move {
            answered
                .await
                .unwrap_or_else(|_| Err(anyhow!("{} stopped starting", kind.program())))
        }
        .boxed()
    }
}

/// Installs `kind` into `folder` when it isn't there, and says how to run it.
fn install(kind: ServerKind, folder: Option<PathBuf>) -> Result<ServerCommand> {
    let Some(folder) = folder else {
        bail!(
            "There's no folder to install {} in. Set cache.folder in settings.toml to choose one",
            kind.program()
        );
    };
    Installs::new(folder)
        .install_for(kind)
        .with_context(|| format!("Couldn't set up {} support", kind.label()))
}

/// Starts `kind` for `worktree` with `command`.
fn run(kind: ServerKind, worktree: &Path, command: ServerCommand) -> Result<Started> {
    let root_uri = uri::folder_uri(worktree)?;
    let mut process = Command::new(&command.program);
    process
        .args(&command.args)
        .current_dir(worktree)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    hide_window(&mut process);
    let mut child = process
        .spawn()
        .with_context(|| format!("Couldn't run {}", command.program.display()))?;
    let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        bail!("{} has no standard input or output", kind.program());
    };
    Session::start(
        kind.program(),
        root_uri,
        BufReader::new(stdout),
        stdin,
        Some(child),
    )
}

/// Keeps a console program from opening a window on Windows.
fn hide_window(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = command;
}

#[cfg(test)]
mod tests;

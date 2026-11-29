//! The language server backend: it starts rust-analyzer and tsgo over the Language Server
//! Protocol, using a project's own or one on the `PATH`, and installing a pinned release into
//! the user's cache when there's neither.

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
};

use anyhow::{Context as _, Result, anyhow, bail};
use model::{LanguageServerBackend, ServerProvider, Started};

use install::Installs;
use servers::ServerKind;
use session::Session;

#[derive(Debug)]
pub struct LanguageServers {
    /// Where installed servers go, when there's a cache folder.
    cache: Option<PathBuf>,
    /// The `PATH`'s folders, where installed servers are looked for first.
    paths: Vec<PathBuf>,
}

impl LanguageServers {
    pub fn new(cache: Option<PathBuf>, paths: Vec<PathBuf>) -> Self {
        Self { cache, paths }
    }

    /// The `PATH` and the user's cache folder, as the environment names them.
    pub fn from_env() -> Self {
        let var = std::env::var_os;
        #[cfg(windows)]
        let cache = var("LOCALAPPDATA").map(PathBuf::from);
        #[cfg(target_os = "macos")]
        let cache = var("HOME").map(|home| PathBuf::from(home).join("Library/Caches"));
        #[cfg(not(any(windows, target_os = "macos")))]
        let cache = var("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .or_else(|| var("HOME").map(|home| PathBuf::from(home).join(".cache")));
        let paths = var("PATH")
            .map(|paths| std::env::split_paths(&paths).collect())
            .unwrap_or_default();
        Self::new(
            cache.map(|cache| cache.join("Pensive").join("language-servers")),
            paths,
        )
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
            })
            .collect()
    }

    fn start(&self, worktree: &Path, provider: &str) -> Result<Started> {
        let kind = ServerKind::named(provider)
            .ok_or_else(|| anyhow!("Pensive doesn't know a language server called {provider}"))?;
        let root_uri = uri::folder_uri(worktree)?;
        let command = match kind.discover(worktree, &self.paths) {
            Some(command) if install::runs(&command.program, worktree) => command,
            _ => {
                let Some(cache) = &self.cache else {
                    bail!(
                        "{} isn't installed, and there's no cache folder to install it in",
                        kind.program()
                    );
                };
                Installs::new(cache.clone())
                    .install_for(kind)
                    .with_context(|| format!("Couldn't set up {} support", kind.label()))?
            }
        };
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

//! The trait that language server backends implement, and what a server reports about a file.
//!
//! A server analyzes the files in one worktree. Tarkka opens its copy of each uncommitted file
//! there, so the server reads unsaved edits, and asks it about that text. Offsets are UTF-8
//! bytes in the snapshot a result is stamped with, never the server's own coordinates.

use std::{
    collections::BTreeMap,
    fmt::Debug,
    future::Future,
    ops::Range,
    path::{Path, PathBuf},
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

use anyhow::{Result, anyhow};
use futures::{
    FutureExt,
    channel::{mpsc, oneshot},
    future::BoxFuture,
};
use language::TokenSpan;
use text::{SourceStamp, TextSnapshot};

/// A server a backend can start, and the languages it analyzes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerProvider {
    /// Its provider ID in the language registry, such as `rust-analyzer`.
    pub id: String,
    /// What it's called in messages, such as "rust-analyzer".
    pub label: String,
    /// The canonical IDs or aliases of the languages it analyzes.
    pub languages: Vec<String>,
    /// The languages it analyzes as the user knows them. Servers for the same group are
    /// alternatives, and one at a time analyzes it.
    pub group: LanguageGroup,
    /// What the user can choose about how it runs, such as how much it indexes.
    pub options: Vec<ServerOption>,
}

/// Languages that share their servers, such as JavaScript and TypeScript, which Settings lists
/// on one page.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct LanguageGroup {
    /// Its key in settings, such as `typescript`.
    pub id: String,
    /// Its name, such as "JavaScript and TypeScript".
    pub name: String,
}

/// One choice about how a server runs, given to it as it starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerOption {
    /// Its key, such as `indexing`.
    pub key: String,
    pub name: String,
    pub description: String,
    /// Its values with their labels, the default first.
    pub choices: Vec<(String, String)>,
}

impl ServerOption {
    pub fn default_value(&self) -> &str {
        self.choices.first().map_or("", |(value, _)| value)
    }
}

/// The value of each of a server's options, by key.
pub type ServerOptions = BTreeMap<String, String>;

/// Nothing it does blocks: starting a server answers once it's running, and a running session's
/// replies and events arrive on channels.
pub trait LanguageServerBackend: Send + Sync + Debug {
    /// Every server it can start.
    fn providers(&self) -> Vec<ServerProvider>;

    /// Starts the server `provider` names for the worktree at `worktree`, with `options` holding
    /// a value for each of its options, answering once it's installed, which can take minutes
    /// the first time, and its process runs. It then initializes in the background, and files
    /// opened meanwhile wait for it.
    fn start(&self, worktree: &Path, provider: &str, options: &ServerOptions) -> Starting;
}

/// A server starting.
pub type Starting = BoxFuture<'static, Result<Started>>;

/// A session that just started.
pub struct Started {
    pub session: Arc<dyn LanguageSession>,
    /// Answers once, with why, when the server stops.
    pub stopped: oneshot::Receiver<String>,
}

/// One running server for one worktree.
pub trait LanguageSession: Send + Sync {
    /// Opens the file at `path`, relative to the worktree, with `text` as the server's copy until
    /// the returned file is dropped. What the server reports about it arrives on the receiver.
    fn open(
        &self,
        path: &Path,
        language: &str,
        text: TextSnapshot,
    ) -> Result<(Box<dyn SessionFile>, mpsc::UnboundedReceiver<FileEvent>)>;

    /// Whether its process is still running. A stopped session never starts again.
    fn is_running(&self) -> bool;
}

/// A file open in a session. Requests ask about the text of the last [`Self::change`].
pub trait SessionFile: Send {
    /// Replaces the server's copy with `text`, a later snapshot of the same source.
    fn change(&mut self, text: TextSnapshot) -> Result<()>;

    /// Tells the server the file on disk now matches its copy.
    fn saved(&mut self) -> Result<()>;

    /// What the server says about the symbol at `offset`, if anything.
    fn hover(&self, offset: usize) -> Reply<Option<Hover>>;

    /// Where the symbol at `offset` is defined, when that's in the worktree.
    fn definition(&self, offset: usize) -> Reply<Option<Definition>>;

    /// The hints the server shows in the bytes in `range`, in order.
    fn inlay_hints(&self, range: Range<usize>) -> Reply<Vec<InlayHint>>;

    /// The server's colors for the names and words in the lines `range` touches, in order and
    /// without overlaps. Tokens it can't give a role leave nothing, so the syntax colors stay.
    fn semantic_tokens(&self, range: Range<usize>) -> Reply<Vec<TokenSpan>>;
}

/// What a session reports about one open file.
#[derive(Clone, Debug)]
pub enum FileEvent {
    /// Every problem the server knows of in the file, replacing the ones before.
    Diagnostics(Stamped<Vec<Diagnostic>>),
    /// The server's analysis changed without an edit, such as once a project finishes loading,
    /// so hints and tokens asked for before are out of date.
    Refresh,
    /// The server stopped, with why.
    Stopped(String),
}

/// A result, with the snapshot its offsets are in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stamped<T> {
    pub stamp: SourceStamp,
    pub value: T,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DiagnosticSeverity {
    Error,
    Warning,
    Information,
    Hint,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub range: Range<usize>,
    pub severity: DiagnosticSeverity,
    pub message: String,
    /// What reported it, such as `rustc` or `clippy`.
    pub source: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InlayHintKind {
    /// An inferred type, such as `: Vec<u8>` after a binding.
    Type,
    /// A parameter's name, before the argument it names.
    Parameter,
    Other,
}

/// Text the editor shows at one offset without it being in the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlayHint {
    pub offset: usize,
    /// What shows, with any padding the server asked for included.
    pub label: String,
    pub kind: InlayHintKind,
    /// The whole label, when `label` shortens it.
    pub tooltip: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hover {
    /// The symbol it's about, when the server says.
    pub range: Option<Range<usize>>,
    /// Markdown, with code in fenced blocks.
    pub markdown: String,
}

/// Where a symbol is defined.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Definition {
    /// Relative to the worktree.
    pub path: PathBuf,
    /// The byte its name starts at, in the text the server has for that file.
    pub offset: usize,
}

/// The answer to one request, which cancels the request when it's dropped unanswered.
pub struct Reply<T> {
    receiver: oneshot::Receiver<Result<Stamped<T>>>,
    cancel: Option<Box<dyn FnOnce() + Send>>,
}

impl<T> Reply<T> {
    /// Waits for `receiver`, and runs `cancel` if the reply is dropped before it answers.
    pub fn new(
        receiver: oneshot::Receiver<Result<Stamped<T>>>,
        cancel: impl FnOnce() + Send + 'static,
    ) -> Self {
        Self {
            receiver,
            cancel: Some(Box::new(cancel)),
        }
    }

    /// An answer that's already known.
    pub fn ready(result: Result<Stamped<T>>) -> Self {
        let (sender, receiver) = oneshot::channel();
        sender.send(result).ok();
        Self {
            receiver,
            cancel: None,
        }
    }
}

impl<T> Future for Reply<T> {
    type Output = Result<Stamped<T>>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let answer = futures::ready!(self.receiver.poll_unpin(cx));
        self.cancel = None;
        Poll::Ready(answer.unwrap_or_else(|_| Err(anyhow!("the language server stopped"))))
    }
}

impl<T> Drop for Reply<T> {
    fn drop(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel();
        }
    }
}

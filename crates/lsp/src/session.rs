//! One server's connection: what's open in it, its requests in flight, and the threads that
//! read and write its messages.
//!
//! The reader thread handles each message as it arrives, so nothing polls. Until the server
//! answers `initialize`, what Pensive sends waits in a backlog, in order.

use std::{
    collections::{HashMap, VecDeque},
    io::{BufRead, Write},
    path::Path,
    process::Child,
    sync::{
        Arc, Mutex, MutexGuard, Weak,
        atomic::{AtomicBool, Ordering},
        mpsc as std_mpsc,
    },
    thread,
};

use anyhow::{Result, anyhow, bail};
use futures::channel::{mpsc, oneshot};
use model::{
    Definition, Diagnostic, FileEvent, Hover, InlayHint, LanguageSession, Reply, SessionFile,
    Stamped, Started, TokenSpan,
};
use serde_json::{Value, json};
use text::{Rope, TextSnapshot};

use crate::{protocol, uri, wire};

/// Versions of each file kept for diagnostics that arrive for one before the latest.
const VERSIONS_KEPT: usize = 8;
const INITIALIZE: u64 = 1;
/// The server's answer to a request that edits overtook, or that it gave up on.
const CONTENT_MODIFIED: i64 = -32801;
const SERVER_CANCELLED: i64 = -32802;
const TOKENS_IN_RANGE: &str = "textDocument/semanticTokens/range";
const TOKENS_IN_FILE: &str = "textDocument/semanticTokens/full";

pub(crate) struct Session {
    inner: Arc<Inner>,
    process: Mutex<Option<Child>>,
}

struct Inner {
    root_uri: String,
    state: Mutex<State>,
    /// To the writer thread.
    writer: std_mpsc::Sender<Value>,
    running: AtomicBool,
}

struct State {
    ready: bool,
    capabilities: Value,
    /// Whether the server says its project is still loading, while its diagnostics can be
    /// wrong, so they're held until it's done.
    loading: bool,
    next_id: u64,
    backlog: Vec<Value>,
    /// By [`uri::key`].
    files: HashMap<String, OpenFile>,
    requests: HashMap<u64, Request>,
    /// Taken when the session stops, or when it's closed on purpose so nothing reports it.
    stopped: Option<oneshot::Sender<String>>,
}

struct OpenFile {
    uri: String,
    version: i32,
    /// The latest versions and their text, newest last.
    versions: VecDeque<(i32, TextSnapshot)>,
    events: mpsc::UnboundedSender<FileEvent>,
    /// The diagnostics request in flight, for servers that are asked rather than telling.
    pull: Option<u64>,
    held: Option<Stamped<Vec<Diagnostic>>>,
}

impl OpenFile {
    fn latest(&self) -> &TextSnapshot {
        &self.versions.back().expect("an open file has a version").1
    }
}

type Answer<T> = oneshot::Sender<Result<Stamped<T>>>;

enum Request {
    Hover(TextSnapshot, Answer<Option<Hover>>),
    Definition(TextSnapshot, Answer<Option<Definition>>),
    InlayHints(TextSnapshot, Answer<Vec<InlayHint>>),
    SemanticTokens(TextSnapshot, std::ops::Range<usize>, Answer<Vec<TokenSpan>>),
    Diagnostics { file: String, text: TextSnapshot },
}

impl Session {
    /// Starts a session with the server that reads what's written to `writer` and answers on
    /// `reader`, analyzing the folder at `root_uri`. `process` is killed when it's dropped.
    pub(crate) fn start(
        label: &str,
        root_uri: String,
        reader: impl BufRead + Send + 'static,
        mut writer: impl Write + Send + 'static,
        process: Option<Child>,
    ) -> Result<Started> {
        let (to_writer, outgoing) = std_mpsc::channel::<Value>();
        let (stopped, stopped_receiver) = oneshot::channel();
        let name = root_uri
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or("worktree")
            .to_owned();
        let inner = Arc::new(Inner {
            root_uri: root_uri.clone(),
            state: Mutex::new(State {
                ready: false,
                capabilities: Value::Null,
                loading: false,
                next_id: INITIALIZE + 1,
                backlog: Vec::new(),
                files: HashMap::new(),
                requests: HashMap::new(),
                stopped: Some(stopped),
            }),
            writer: to_writer,
            running: AtomicBool::new(true),
        });
        inner
            .writer
            .send(protocol::initialize(
                INITIALIZE,
                &root_uri,
                &uri::decode(&name),
            ))
            .ok();
        thread::Builder::new()
            .name(format!("{label} writer"))
            .spawn(move || {
                for message in outgoing {
                    if wire::write_message(&mut writer, &message).is_err() {
                        break;
                    }
                }
            })?;
        let reading = inner.clone();
        let mut reader = reader;
        thread::Builder::new()
            .name(format!("{label} reader"))
            .spawn(move || {
                let error = loop {
                    match wire::read_message(&mut reader) {
                        Ok(message) => reading.handle(message),
                        Err(error) => break error,
                    }
                };
                let reason = if error.kind() == std::io::ErrorKind::UnexpectedEof {
                    "It closed its connection.".to_owned()
                } else {
                    format!("Its messages couldn't be read: {error}")
                };
                reading.stop(reason);
            })?;
        Ok(Started {
            session: Arc::new(Self {
                inner,
                process: Mutex::new(process),
            }),
            stopped: stopped_receiver,
        })
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // Closing on purpose isn't news.
        self.inner.state().stopped = None;
        if let Some(mut process) = self
            .process
            .lock()
            .ok()
            .and_then(|mut process| process.take())
        {
            process.kill().ok();
            process.wait().ok();
        }
    }
}

impl LanguageSession for Session {
    fn open(
        &self,
        path: &Path,
        language: &str,
        text: TextSnapshot,
    ) -> Result<(Box<dyn SessionFile>, mpsc::UnboundedReceiver<FileEvent>)> {
        if !self.is_running() {
            bail!("the server stopped");
        }
        let uri = uri::file_uri(&self.inner.root_uri, path)?;
        let key = uri::key(&uri);
        let mut state = self.inner.state();
        if state.files.contains_key(&key) {
            bail!("{} is already open", path.display());
        }
        let (events, receiver) = mpsc::unbounded();
        let language = protocol::language_id(language, &uri);
        self.inner.send(
            &mut state,
            notification(
                "textDocument/didOpen",
                json!({"textDocument": {
                    "uri": uri, "languageId": language, "version": 0, "text": text.rope().to_string()
                }}),
            ),
        );
        state.files.insert(
            key.clone(),
            OpenFile {
                uri,
                version: 0,
                versions: VecDeque::from([(0, text)]),
                events,
                pull: None,
                held: None,
            },
        );
        self.inner.pull_diagnostics(&mut state, &key);
        let file = File {
            inner: self.inner.clone(),
            key,
        };
        Ok((Box::new(file), receiver))
    }

    fn is_running(&self) -> bool {
        self.inner.running.load(Ordering::Acquire)
    }
}

struct File {
    inner: Arc<Inner>,
    key: String,
}

impl File {
    /// Sends `method` about the file's latest text, with the params `params` makes from it. What
    /// `answer` makes of the result is what the reply resolves to.
    fn request<T: Send + 'static>(
        &self,
        method: &str,
        params: impl FnOnce(&TextSnapshot, &str) -> Option<Value>,
        request: impl FnOnce(TextSnapshot, Answer<T>) -> Request,
    ) -> Reply<T> {
        let mut state = self.inner.state();
        let Some(file) = state.files.get(&self.key) else {
            return Reply::ready(Err(anyhow!("the file isn't open")));
        };
        let text = file.latest().clone();
        let Some(params) = params(&text, &file.uri) else {
            return Reply::ready(Err(anyhow!("the offset isn't in the text")));
        };
        let id = state.next_id;
        state.next_id += 1;
        let (answer, receiver) = oneshot::channel();
        state.requests.insert(id, request(text, answer));
        self.inner
            .send(&mut state, request_message(id, method, params));
        let inner = Arc::downgrade(&self.inner);
        Reply::new(receiver, move || cancel(&inner, id))
    }

    fn supports(&self, capability: &str) -> bool {
        let state = self.inner.state();
        // Before it says, ask anyway: the request waits in the backlog.
        !state.ready || provides(&state.capabilities[capability])
    }
}

impl SessionFile for File {
    fn change(&mut self, text: TextSnapshot) -> Result<()> {
        let mut state = self.inner.state();
        let Some(file) = state.files.get_mut(&self.key) else {
            bail!("the server stopped");
        };
        file.version = file
            .version
            .checked_add(1)
            .ok_or_else(|| anyhow!("ran out of versions"))?;
        let version = file.version;
        let uri = file.uri.clone();
        let contents = text.rope().to_string();
        file.versions.push_back((version, text));
        if file.versions.len() > VERSIONS_KEPT {
            file.versions.pop_front();
        }
        self.inner.send(
            &mut state,
            notification(
                "textDocument/didChange",
                json!({
                    "textDocument": {"uri": uri, "version": version},
                    "contentChanges": [{"text": contents}],
                }),
            ),
        );
        self.inner.pull_diagnostics(&mut state, &self.key);
        Ok(())
    }

    fn saved(&mut self) -> Result<()> {
        let mut state = self.inner.state();
        let Some(file) = state.files.get(&self.key) else {
            bail!("the server stopped");
        };
        let params = json!({"textDocument": {"uri": file.uri}});
        self.inner
            .send(&mut state, notification("textDocument/didSave", params));
        Ok(())
    }

    fn hover(&self, offset: usize) -> Reply<Option<Hover>> {
        if !self.supports("hoverProvider") {
            return Reply::ready(Err(anyhow!("the server has no hovers")));
        }
        self.request(
            "textDocument/hover",
            |text, uri| {
                let position = protocol::position(text.rope(), offset)?;
                Some(json!({"textDocument": {"uri": uri}, "position": position}))
            },
            Request::Hover,
        )
    }

    fn definition(&self, offset: usize) -> Reply<Option<Definition>> {
        if !self.supports("definitionProvider") {
            return Reply::ready(Err(anyhow!("the server finds no definitions")));
        }
        self.request(
            "textDocument/definition",
            |text, uri| {
                let position = protocol::position(text.rope(), offset)?;
                Some(json!({"textDocument": {"uri": uri}, "position": position}))
            },
            Request::Definition,
        )
    }

    fn inlay_hints(&self, range: std::ops::Range<usize>) -> Reply<Vec<InlayHint>> {
        if !self.supports("inlayHintProvider") {
            return Reply::ready(Err(anyhow!("the server has no inlay hints")));
        }
        self.request(
            "textDocument/inlayHint",
            |text, uri| {
                let range = protocol::range_value(text.rope(), &range)?;
                Some(json!({"textDocument": {"uri": uri}, "range": range}))
            },
            Request::InlayHints,
        )
    }

    fn semantic_tokens(&self, range: std::ops::Range<usize>) -> Reply<Vec<TokenSpan>> {
        if !self.supports("semanticTokensProvider") {
            return Reply::ready(Err(anyhow!("the server has no semantic tokens")));
        }
        let asked = range.clone();
        self.request(
            TOKENS_IN_RANGE,
            |text, uri| {
                let lines = protocol::lines_value(text.rope(), &asked)?;
                Some(json!({"textDocument": {"uri": uri}, "range": lines}))
            },
            |text, answer| Request::SemanticTokens(text, range, answer),
        )
    }
}

/// Answers a request about `text` with `value`, or with why the server failed it.
fn answer_with<T>(
    answer: Answer<T>,
    text: &TextSnapshot,
    failure: Option<anyhow::Error>,
    value: impl FnOnce() -> T,
) {
    let answered = match failure {
        Some(failure) => Err(failure),
        None => Ok(Stamped {
            value: value(),
            stamp: text.stamp().clone(),
        }),
    };
    answer.send(answered).ok();
}

impl Drop for File {
    fn drop(&mut self) {
        let mut state = self.inner.state();
        let Some(file) = state.files.remove(&self.key) else {
            return;
        };
        if let Some(pull) = file.pull {
            self.inner.cancel(&mut state, pull);
        }
        let params = json!({"textDocument": {"uri": file.uri}});
        self.inner
            .send(&mut state, notification("textDocument/didClose", params));
    }
}

fn cancel(inner: &Weak<Inner>, id: u64) {
    if let Some(inner) = inner.upgrade() {
        let mut state = inner.state();
        inner.cancel(&mut state, id);
    }
}

impl Inner {
    fn state(&self) -> MutexGuard<'_, State> {
        // A panic while holding it leaves nothing half-done that matters more than stopping.
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Sends `message` once the server is ready for it, as [`prepared`] for the server. A request
    /// for a feature the server lacks is dropped, which answers its reply with an error.
    fn send(&self, state: &mut State, message: Value) {
        if !state.ready {
            state.backlog.push(message);
            return;
        }
        let id = message["id"].as_u64();
        match prepared(&state.capabilities, message) {
            Some(message) => {
                self.writer.send(message).ok();
            }
            None => {
                if let Some(Request::Diagnostics { file, .. }) =
                    id.and_then(|id| state.requests.remove(&id))
                    && let Some(open) = state.files.get_mut(&file)
                {
                    open.pull = None;
                }
            }
        }
    }

    fn cancel(&self, state: &mut State, id: u64) {
        if state.requests.remove(&id).is_none() {
            return;
        }
        // One the server hasn't been sent yet needn't be.
        let waiting = state
            .backlog
            .iter()
            .position(|message| message["id"] == id && message.get("method").is_some());
        match waiting {
            Some(index) => {
                state.backlog.remove(index);
            }
            None => self.send(state, notification("$/cancelRequest", json!({"id": id}))),
        }
    }

    /// Asks again for the diagnostics of the file at `key`, when the server is one that's asked.
    fn pull_diagnostics(&self, state: &mut State, key: &str) {
        if state.ready && !state.capabilities["diagnosticProvider"].is_object() {
            return;
        }
        let Some(file) = state.files.get(key) else {
            return;
        };
        let (uri, text, previous) = (file.uri.clone(), file.latest().clone(), file.pull);
        if let Some(previous) = previous {
            self.cancel(state, previous);
        }
        let id = state.next_id;
        state.next_id += 1;
        let params = json!({"textDocument": {"uri": uri}});
        state.requests.insert(
            id,
            Request::Diagnostics {
                file: key.to_owned(),
                text,
            },
        );
        if let Some(file) = state.files.get_mut(key) {
            file.pull = Some(id);
        }
        self.send(
            state,
            request_message(id, "textDocument/diagnostic", params),
        );
    }

    fn handle(&self, message: Value) {
        let mut state = self.state();
        let method = message["method"].as_str();
        match (method, message.get("id")) {
            (Some(method), Some(id)) => self.answer(&mut state, method, id.clone(), &message),
            (Some(method), None) => self.notified(&mut state, method, &message["params"]),
            (None, Some(_)) => self.responded(&mut state, message),
            (None, None) => {}
        }
    }

    /// Answers a request from the server. Answers skip the backlog: the server is waiting.
    fn answer(&self, state: &mut State, method: &str, id: Value, message: &Value) {
        let result = match method {
            "workspace/configuration" => message["params"]["items"]
                .as_array()
                .map(|items| items.iter().map(protocol::configuration).collect())
                .unwrap_or_default(),
            "workspace/workspaceFolders" => {
                let name = uri::decode(self.root_uri.rsplit('/').next().unwrap_or_default());
                json!([{"uri": self.root_uri, "name": name}])
            }
            "workspace/inlayHint/refresh" | "workspace/semanticTokens/refresh" => {
                self.broadcast(state, FileEvent::Refresh);
                Value::Null
            }
            "workspace/diagnostic/refresh" => {
                let keys: Vec<_> = state.files.keys().cloned().collect();
                for key in keys {
                    self.pull_diagnostics(state, &key);
                }
                Value::Null
            }
            "window/workDoneProgress/create"
            | "window/showMessageRequest"
            | "client/registerCapability"
            | "client/unregisterCapability"
            | "workspace/codeLens/refresh" => Value::Null,
            _ => {
                let error = json!({"code": -32601, "message": "method not supported"});
                self.writer
                    .send(json!({"jsonrpc": "2.0", "id": id, "error": error}))
                    .ok();
                return;
            }
        };
        self.writer
            .send(json!({"jsonrpc": "2.0", "id": id, "result": result}))
            .ok();
    }

    fn notified(&self, state: &mut State, method: &str, params: &Value) {
        match method {
            "textDocument/publishDiagnostics" => {
                let Some(uri) = params["uri"].as_str() else {
                    return;
                };
                let key = uri::key(uri);
                let Some(file) = state.files.get(&key) else {
                    return;
                };
                // Without a version, they're for the latest text.
                let text = match params["version"].as_i64() {
                    Some(version) => file
                        .versions
                        .iter()
                        .find(|(known, _)| i64::from(*known) == version)
                        .map(|(_, text)| text),
                    None => Some(file.latest()),
                };
                let Some(text) = text.cloned() else {
                    return;
                };
                let diagnostics = protocol::diagnostics(text.rope(), &params["diagnostics"]);
                deliver(state, &key, text, diagnostics);
            }
            "experimental/serverStatus" => {
                let Some(quiescent) = params["quiescent"].as_bool() else {
                    return;
                };
                let was_loading = std::mem::replace(&mut state.loading, !quiescent);
                if was_loading && quiescent {
                    for file in state.files.values_mut() {
                        if let Some(held) = file.held.take() {
                            file.events
                                .unbounded_send(FileEvent::Diagnostics(held))
                                .ok();
                        }
                    }
                    // Answers from while it loaded can be empty.
                    self.broadcast(state, FileEvent::Refresh);
                }
            }
            _ => {}
        }
    }

    fn responded(&self, state: &mut State, message: Value) {
        let Some(id) = message["id"].as_u64() else {
            return;
        };
        if id == INITIALIZE && !state.ready {
            self.initialized(state, message);
            return;
        }
        let Some(request) = state.requests.remove(&id) else {
            return;
        };
        let failure = message.get("error").map(|error| {
            let code = error["code"].as_i64();
            let text = error["message"].as_str().unwrap_or("the request failed");
            match code {
                Some(CONTENT_MODIFIED | SERVER_CANCELLED) => anyhow!("{text} (asked too early)"),
                _ => anyhow!("{text}"),
            }
        });
        let result = &message["result"];
        match request {
            Request::Hover(text, answer) => {
                answer_with(answer, &text, failure, || {
                    protocol::hover(text.rope(), result)
                });
            }
            Request::Definition(text, answer) => {
                answer_with(answer, &text, failure, || self.definition(state, result));
            }
            Request::InlayHints(text, answer) => {
                answer_with(answer, &text, failure, || {
                    protocol::inlay_hints(text.rope(), result)
                });
            }
            Request::SemanticTokens(text, range, answer) => {
                let legend = &state.capabilities["semanticTokensProvider"]["legend"];
                answer_with(answer, &text, failure, || {
                    protocol::semantic_tokens(&text, legend, result, &range)
                });
            }
            Request::Diagnostics { file, text } => {
                if let Some(open) = state.files.get_mut(&file)
                    && open.pull == Some(id)
                {
                    open.pull = None;
                }
                // An unchanged report repeats nothing, and a failure leaves the last one.
                if failure.is_none() && result["kind"] == "full" {
                    let diagnostics = protocol::diagnostics(text.rope(), &result["items"]);
                    deliver(state, &file, text, diagnostics);
                }
            }
        }
    }

    /// Where `result` says the symbol is defined, when that's in the worktree. Its offset is in
    /// the text the server has for that file: Pensive's copy when it's open there, or the file on
    /// disk.
    fn definition(&self, state: &State, result: &Value) -> Option<Definition> {
        let (target, position) = protocol::definition(result)?;
        let path = uri::relative(&self.root_uri, target)?;
        let rope = match state.files.get(&uri::key(target)) {
            Some(open) => open.latest().rope().clone(),
            None => Rope::from_str(&std::fs::read_to_string(uri::path(target)?).ok()?),
        };
        Some(Definition {
            path,
            offset: protocol::offset(&rope, position)?,
        })
    }

    fn initialized(&self, state: &mut State, message: Value) {
        if let Some(error) = message.get("error") {
            let text = error["message"].as_str().unwrap_or("no reason given");
            self.stop_locked(state, format!("It wouldn't initialize: {text}"));
            return;
        }
        let capabilities = &message["result"]["capabilities"];
        let encoding = capabilities["positionEncoding"]
            .as_str()
            .unwrap_or("utf-16");
        if encoding != "utf-16" {
            self.stop_locked(state, format!("It chose the {encoding} encoding."));
            return;
        }
        state.capabilities = capabilities.clone();
        state.ready = true;
        self.writer
            .send(notification("initialized", json!({})))
            .ok();
        // Asked for before the server said which features it has.
        for message in std::mem::take(&mut state.backlog) {
            self.send(state, message);
        }
    }

    fn broadcast(&self, state: &State, event: FileEvent) {
        for file in state.files.values() {
            file.events.unbounded_send(event.clone()).ok();
        }
    }

    fn stop(&self, reason: String) {
        let mut state = self.state();
        self.stop_locked(&mut state, reason);
    }

    fn stop_locked(&self, state: &mut State, reason: String) {
        if !self.running.swap(false, Ordering::AcqRel) {
            return;
        }
        self.broadcast(state, FileEvent::Stopped(reason.clone()));
        // Dropping them answers each reply with an error.
        state.requests.clear();
        state.backlog.clear();
        if let Some(stopped) = state.stopped.take() {
            stopped.send(reason).ok();
        }
    }
}

fn deliver(state: &mut State, key: &str, text: TextSnapshot, diagnostics: Vec<Diagnostic>) {
    let loading = state.loading;
    let Some(file) = state.files.get_mut(key) else {
        return;
    };
    let stamped = Stamped {
        stamp: text.stamp().clone(),
        value: diagnostics,
    };
    if loading {
        file.held = Some(stamped);
    } else {
        file.events
            .unbounded_send(FileEvent::Diagnostics(stamped))
            .ok();
    }
}

/// Whether a server capability is there, as `true` or as its options.
fn provides(capability: &Value) -> bool {
    capability == &Value::Bool(true) || capability.is_object()
}

/// `message` in the form a server with `capabilities` takes, or nothing when it's a request for
/// a feature the server lacks.
fn prepared(capabilities: &Value, mut message: Value) -> Option<Value> {
    let feature = match message["method"].as_str() {
        Some("textDocument/diagnostic") => {
            if let Some(identifier) = capabilities["diagnosticProvider"].get("identifier") {
                message["params"]["identifier"] = identifier.clone();
            }
            "diagnosticProvider"
        }
        Some("textDocument/hover") => "hoverProvider",
        Some("textDocument/definition") => "definitionProvider",
        Some("textDocument/inlayHint") => "inlayHintProvider",
        // A range is less to send and decode than the whole file. A server that only offers the
        // file is asked for that, and the answer is read for the range.
        Some(TOKENS_IN_RANGE) => {
            let provider = &capabilities["semanticTokensProvider"];
            if provides(&provider["range"]) {
                return Some(message);
            }
            if !provides(&provider["full"]) {
                return None;
            }
            message["method"] = TOKENS_IN_FILE.into();
            if let Some(params) = message["params"].as_object_mut() {
                params.remove("range");
            }
            return Some(message);
        }
        _ => return Some(message),
    };
    provides(&capabilities[feature]).then_some(message)
}

fn notification(method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "method": method, "params": params})
}

fn request_message(id: u64, method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
}

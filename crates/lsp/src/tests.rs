//! Sessions against servers in this process, which speak the protocol over pipes.

use std::{
    collections::HashMap,
    io::{BufReader, PipeReader, PipeWriter},
    path::Path,
};

use anyhow::bail;
use futures::{StreamExt, channel::mpsc::TryRecvError, executor::block_on};
use model::{
    Definition, FileEvent, LanguageGroup, LanguageServerBackend, LanguageSession, ServerOptions,
    ServerProvider, SessionFile, Started, TokenRole, fixtures::contract,
};
use serde_json::{Value, json};
use text::{Rope, SourceId, SourceStamp, TextSnapshot};

use super::*;

/// The protocol's other end, driven by a test.
struct Peer {
    reader: BufReader<PipeReader>,
    writer: PipeWriter,
}

impl Peer {
    fn receive(&mut self) -> Value {
        wire::read_message(&mut self.reader).unwrap()
    }

    /// The next message with `method`, skipping the others.
    fn expect(&mut self, method: &str) -> Value {
        loop {
            let message = self.receive();
            if message["method"] == method {
                return message;
            }
        }
    }

    /// The answer to the server's request `id`, skipping the rest.
    fn answer(&mut self, id: Value) -> Value {
        loop {
            let message = self.receive();
            if message["id"] == id && message.get("method").is_none() {
                return message;
            }
        }
    }

    fn send(&mut self, message: Value) {
        wire::write_message(&mut self.writer, &message).unwrap();
    }

    /// Answers `initialize` with `capabilities`.
    fn initialize(&mut self, capabilities: Value) -> Value {
        let initialize = self.expect("initialize");
        self.send(json!({"jsonrpc": "2.0", "id": initialize["id"], "result": {"capabilities": capabilities}}));
        self.expect("initialized");
        initialize
    }
}

const ROOT: &str = "file:///C:/Projects/my%20app";

fn connect() -> (Started, Peer) {
    connect_at(ROOT)
}

/// [`connect`] for the worktree at `root`.
fn connect_at(root: &str) -> (Started, Peer) {
    let (client_reader, server_writer) = std::io::pipe().unwrap();
    let (server_reader, client_writer) = std::io::pipe().unwrap();
    let started = Session::start(
        "test",
        root.into(),
        BufReader::new(client_reader),
        client_writer,
        None,
    )
    .unwrap();
    let peer = Peer {
        reader: BufReader::new(server_reader),
        writer: server_writer,
    };
    (started, peer)
}

fn snapshot(source: &SourceId, revision: usize, text: &str) -> TextSnapshot {
    TextSnapshot::new(
        SourceStamp {
            source: source.clone(),
            revision,
        },
        &Rope::from_str(text),
    )
}

fn open(
    session: &dyn LanguageSession,
    text: &TextSnapshot,
) -> (
    Box<dyn SessionFile>,
    futures::channel::mpsc::UnboundedReceiver<FileEvent>,
) {
    session
        .open(Path::new("src/main.rs"), "rust", text.clone())
        .unwrap()
}

#[test]
fn what_is_sent_before_the_server_initializes_waits_in_order() {
    let (Started { session, .. }, mut peer) = connect();
    let source = SourceId::default();
    let (mut file, _events) = open(session.as_ref(), &snapshot(&source, 0, "fn main() {}"));
    file.change(snapshot(&source, 1, "fn main() { todo!() }"))
        .unwrap();
    let hover = file.hover(3);
    let initialize = peer.initialize(json!({"hoverProvider": true}));
    let params = &initialize["params"];
    assert_eq!(params["rootUri"], ROOT);
    assert_eq!(params["workspaceFolders"][0]["name"], "my app");
    assert_eq!(params["processId"], std::process::id());
    assert_eq!(
        params["capabilities"]["general"]["positionEncodings"],
        json!(["utf-16"])
    );

    let opened = peer.receive();
    assert_eq!(opened["method"], "textDocument/didOpen");
    assert_eq!(
        opened["params"]["textDocument"]["uri"],
        format!("{ROOT}/src/main.rs")
    );
    assert_eq!(opened["params"]["textDocument"]["version"], 0);
    let changed = peer.receive();
    assert_eq!(changed["method"], "textDocument/didChange");
    assert_eq!(changed["params"]["textDocument"]["version"], 1);
    assert_eq!(
        changed["params"]["contentChanges"][0]["text"],
        "fn main() { todo!() }"
    );
    // The server doesn't pull diagnostics, so those requests never went.
    let request = peer.receive();
    assert_eq!(request["method"], "textDocument/hover");
    assert_eq!(
        request["params"]["position"],
        json!({"line": 0, "character": 3})
    );
    peer.send(json!({"jsonrpc": "2.0", "id": request["id"], "result": {"contents": "main"}}));
    let hover = block_on(hover).unwrap();
    assert_eq!(hover.stamp.revision, 1);
    assert_eq!(hover.value.unwrap().markdown, "main");
    // No inlay hints or tokens, so those are answered without asking.
    assert!(block_on(file.inlay_hints(0..4)).is_err());
    assert!(block_on(file.semantic_tokens(0..4)).is_err());
}

const TOKENS_TEXT: &str = "let a = 1;\n🦀 let b = a;\n";

/// `b` and its value `a`, on the second line of [`TOKENS_TEXT`], counted from the line before.
const SECOND_LINE_TOKENS: [u64; 10] = [1, 7, 1, 0, 1, 0, 4, 1, 0, 0];

/// A legend with one token type, `variable`, and one modifier, `declaration`.
fn legend() -> Value {
    json!({"tokenTypes": ["variable"], "tokenModifiers": ["declaration"]})
}

/// Each token's text and role.
fn token_words(text: &str, spans: &[model::TokenSpan]) -> Vec<(String, TokenRole)> {
    spans
        .iter()
        .map(|span| (text[span.bytes()].to_owned(), span.role()))
        .collect()
}

#[test]
fn a_server_that_only_colors_whole_files_is_asked_for_one_and_read_for_the_lines_asked_for() {
    let (Started { session, .. }, mut peer) = connect();
    let source = SourceId::default();
    let (file, _events) = open(session.as_ref(), &snapshot(&source, 0, TOKENS_TEXT));
    let second_line = TOKENS_TEXT.find('🦀').unwrap();
    // Asked before the server says what it offers.
    let reply = file.semantic_tokens(second_line..second_line);
    peer.initialize(json!({"semanticTokensProvider": {"legend": legend(), "full": true}}));
    let request = peer.expect("textDocument/semanticTokens/full");
    assert_eq!(request["params"].get("range"), None);
    let mut data = vec![0, 4, 1, 0, 1];
    data.extend(SECOND_LINE_TOKENS);
    peer.send(json!({"jsonrpc": "2.0", "id": request["id"], "result": {"data": data}}));
    let tokens = block_on(reply).unwrap().value;
    assert_eq!(
        token_words(TOKENS_TEXT, &tokens),
        [
            ("b".into(), TokenRole::Variable),
            ("a".into(), TokenRole::Variable)
        ]
    );
}

#[test]
fn a_server_that_colors_ranges_is_asked_for_the_range() {
    let (Started { session, .. }, mut peer) = connect();
    peer.initialize(
        json!({"semanticTokensProvider": {"legend": legend(), "range": true, "full": true}}),
    );
    let source = SourceId::default();
    let (file, _events) = open(session.as_ref(), &snapshot(&source, 0, TOKENS_TEXT));
    let second_line = TOKENS_TEXT.find('🦀').unwrap();
    let reply = file.semantic_tokens(second_line..TOKENS_TEXT.len());
    let request = peer.expect("textDocument/semanticTokens/range");
    assert_eq!(
        request["params"]["range"],
        json!({"start": {"line": 1, "character": 0}, "end": {"line": 2, "character": 0}})
    );
    peer.send(
        json!({"jsonrpc": "2.0", "id": request["id"], "result": {"data": SECOND_LINE_TOKENS}}),
    );
    assert_eq!(block_on(reply).unwrap().value.len(), 2);
}

#[test]
fn diagnostics_are_for_the_version_they_name() {
    let (Started { session, .. }, mut peer) = connect();
    peer.initialize(json!({}));
    let source = SourceId::default();
    let (mut file, mut events) = open(session.as_ref(), &snapshot(&source, 0, "é bad"));
    file.change(snapshot(&source, 1, "é good bad")).unwrap();
    peer.expect("textDocument/didChange");
    let publish = |peer: &mut Peer, uri: &str, version: Value, character| {
        peer.send(json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {
            "uri": uri, "version": version, "diagnostics": [{
                "range": {"start": {"line": 0, "character": character}, "end": {"line": 0, "character": character + 3}},
                "severity": 1, "message": "bad",
            }]
        }}));
    };
    let uri = format!("{ROOT}/src/main.rs");
    // A server may spell the drive differently from how it was told.
    let respelled = uri.replace("file:///C:", "file:///c%3A");
    publish(&mut peer, &respelled, json!(0), 2);
    publish(&mut peer, &uri, json!(1), 7);
    publish(&mut peer, &uri, json!(7), 0);
    publish(&mut peer, &uri, Value::Null, 7);
    let mut received = Vec::new();
    for _ in 0..3 {
        let Some(FileEvent::Diagnostics(diagnostics)) = block_on(events.next()) else {
            panic!("expected diagnostics");
        };
        received.push((
            diagnostics.stamp.revision,
            diagnostics.value[0].range.clone(),
        ));
    }
    // Byte ranges, in the text of the version each was for. Version 7 was never sent.
    assert_eq!(received, [(0, 3..6), (1, 8..11), (1, 8..11)]);
}

#[test]
fn a_loading_project_holds_diagnostics_until_it_settles() {
    let (Started { session, .. }, mut peer) = connect();
    peer.initialize(json!({"inlayHintProvider": true}));
    let source = SourceId::default();
    let (_file, mut events) = open(session.as_ref(), &snapshot(&source, 0, "bad"));
    let status = |quiescent| json!({"jsonrpc": "2.0", "method": "experimental/serverStatus", "params": {"health": "ok", "quiescent": quiescent}});
    peer.send(status(false));
    for message in ["loading", "loaded"] {
        peer.send(json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {
            "uri": format!("{ROOT}/src/main.rs"),
            "diagnostics": [{"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 3}}, "message": message}],
        }}));
    }
    peer.send(status(true));
    let Some(FileEvent::Diagnostics(diagnostics)) = block_on(events.next()) else {
        panic!("expected diagnostics");
    };
    assert_eq!(diagnostics.value[0].message, "loaded");
    assert!(matches!(block_on(events.next()), Some(FileEvent::Refresh)));
}

#[test]
fn server_requests_are_answered_and_refreshes_reach_each_file() {
    let (Started { session, .. }, mut peer) = connect();
    peer.initialize(json!({}));
    let source = SourceId::default();
    let (_file, mut events) = open(session.as_ref(), &snapshot(&source, 0, ""));
    peer.send(
        json!({"jsonrpc": "2.0", "id": "config", "method": "workspace/configuration", "params": {
            "items": [{"section": "typescript"}, {"section": "rust-analyzer"}]
        }}),
    );
    let answer = peer.answer(json!("config"));
    assert_eq!(
        answer["result"][0]["inlayHints"]["variableTypes"]["enabled"],
        true
    );
    assert!(answer["result"][1].is_null());
    peer.send(json!({"jsonrpc": "2.0", "id": 9, "method": "workspace/unknown"}));
    assert_eq!(peer.answer(json!(9))["error"]["code"], -32601);
    for (id, method) in [
        (10, "workspace/inlayHint/refresh"),
        (11, "workspace/semanticTokens/refresh"),
    ] {
        peer.send(json!({"jsonrpc": "2.0", "id": id, "method": method}));
        assert_eq!(peer.answer(json!(id))["result"], Value::Null);
        assert!(matches!(block_on(events.next()), Some(FileEvent::Refresh)));
    }
}

#[test]
fn a_pull_asked_for_before_the_server_initializes_names_its_identifier() {
    let (Started { session, .. }, mut peer) = connect();
    let source = SourceId::default();
    let (_file, _events) = open(session.as_ref(), &snapshot(&source, 0, "bad"));
    peer.initialize(json!({"diagnosticProvider": {"identifier": "rust"}}));
    let pull = peer.expect("textDocument/diagnostic");
    assert_eq!(pull["params"]["identifier"], "rust");
}

#[test]
fn dropping_a_reply_cancels_its_request_and_a_pull_is_asked_after_each_edit() {
    let (Started { session, .. }, mut peer) = connect();
    peer.initialize(
        json!({"inlayHintProvider": true, "diagnosticProvider": {"identifier": "rust"}}),
    );
    let source = SourceId::default();
    let (mut file, mut events) = open(session.as_ref(), &snapshot(&source, 0, "bad"));
    let pull = peer.expect("textDocument/diagnostic");
    assert_eq!(pull["params"]["identifier"], "rust");
    drop(file.inlay_hints(0..3));
    let request = peer.expect("textDocument/inlayHint");
    let cancel = peer.expect("$/cancelRequest");
    assert_eq!(cancel["params"]["id"], request["id"]);

    file.change(snapshot(&source, 1, "still bad")).unwrap();
    // The newer edit's pull replaces the first.
    let cancel = peer.expect("$/cancelRequest");
    assert_eq!(cancel["params"]["id"], pull["id"]);
    let pull = peer.expect("textDocument/diagnostic");
    let item = json!({"range": {"start": {"line": 0, "character": 6}, "end": {"line": 0, "character": 9}}, "message": "bad"});
    peer.send(
        json!({"jsonrpc": "2.0", "id": pull["id"], "result": {"kind": "full", "items": [item]}}),
    );
    let Some(FileEvent::Diagnostics(diagnostics)) = block_on(events.next()) else {
        panic!("expected diagnostics");
    };
    assert_eq!(diagnostics.stamp.revision, 1);
    assert_eq!(diagnostics.value[0].range, 6..9);
}

#[test]
fn a_definition_is_in_the_open_copy_or_on_disk_and_only_in_the_worktree() {
    let worktree = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(worktree.path().join("src")).unwrap();
    std::fs::write(
        worktree.path().join("src/lib.rs"),
        "// 🦀\npub fn answer() {}\n",
    )
    .unwrap();
    let root = uri::folder_uri(worktree.path()).unwrap();
    let (Started { session, .. }, mut peer) = connect_at(&root);
    peer.initialize(json!({"definitionProvider": true}));
    let main = "use crate::answer;\nfn main() { answer() }\n";
    let (file, _events) = open(session.as_ref(), &snapshot(&SourceId::default(), 0, main));
    let mut ask = |result: Value| {
        let reply = file.definition(0);
        let request = peer.expect("textDocument/definition");
        peer.send(json!({"jsonrpc": "2.0", "id": request["id"], "result": result}));
        block_on(reply).unwrap().value
    };
    let at = |line: u32, character: u32| json!({"start": {"line": line, "character": character}, "end": {"line": line, "character": character}});
    let found = |path: &str, offset| {
        Some(Definition {
            path: path.into(),
            offset,
        })
    };

    // The crab is two UTF-16 units and four bytes.
    let linked = json!([{"targetUri": format!("{root}/src/lib.rs"), "targetRange": at(1, 0), "targetSelectionRange": at(1, 7)}]);
    assert_eq!(ask(linked), found("src/lib.rs", "// 🦀\npub fn ".len()));
    // Only Tarkka's copy of the open file exists.
    let open = json!({"uri": format!("{root}/src/main.rs"), "range": at(1, 3)});
    assert_eq!(ask(open), found("src/main.rs", main.find("main").unwrap()));
    assert_eq!(
        ask(json!({"uri": "file:///elsewhere/lib.rs", "range": at(0, 0)})),
        None
    );
    assert_eq!(ask(Value::Null), None);
}

#[test]
fn a_server_that_exits_stops_its_files_and_says_why_once() {
    let (Started { session, stopped }, mut peer) = connect();
    peer.initialize(json!({"hoverProvider": true}));
    let source = SourceId::default();
    let (file, mut events) = open(session.as_ref(), &snapshot(&source, 0, "text"));
    let hover = file.hover(0);
    peer.expect("textDocument/hover");
    drop(peer);
    assert!(block_on(hover).is_err());
    assert!(matches!(
        block_on(events.next()),
        Some(FileEvent::Stopped(_))
    ));
    assert!(block_on(stopped).unwrap().contains("closed"));
    assert!(!session.is_running());
    assert!(
        session
            .open(Path::new("other.rs"), "rust", snapshot(&source, 0, ""))
            .is_err()
    );
}

#[test]
fn closing_a_session_on_purpose_reports_nothing() {
    let (Started { session, stopped }, peer) = connect();
    drop(session);
    drop(peer);
    assert!(block_on(stopped).is_err());
}

/// A server with a little to say about any text: `todo!` is a warning, there's a hint after each
/// `let `, the letter after it is a variable, and there's a hover wherever there's text.
fn serve(mut peer: Peer) {
    let mut texts: HashMap<String, Rope> = HashMap::new();
    while let Ok(message) = wire::read_message(&mut peer.reader) {
        let params = &message["params"];
        let uri = params["textDocument"]["uri"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let answer =
            |result: Value| json!({"jsonrpc": "2.0", "id": message["id"], "result": result});
        match message["method"].as_str().unwrap_or_default() {
            "initialize" => peer.send(answer(json!({"capabilities": {
                "hoverProvider": true, "inlayHintProvider": true, "definitionProvider": true,
                "textDocumentSync": 1, "semanticTokensProvider": {
                    "legend": legend(),
                    "range": true,
                },
            }}))),
            "textDocument/didOpen" | "textDocument/didChange" => {
                let text = params["textDocument"]["text"]
                    .as_str()
                    .or_else(|| params["contentChanges"][0]["text"].as_str())
                    .unwrap();
                let rope = Rope::from_str(text);
                let diagnostics: Vec<_> = text
                    .match_indices("todo!")
                    .map(|(at, _)| {
                        json!({"range": protocol::range_value(&rope, &(at..at + 5)).unwrap(), "severity": 2, "message": "not yet implemented"})
                    })
                    .collect();
                peer.send(json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {
                    "uri": uri, "version": params["textDocument"]["version"], "diagnostics": diagnostics
                }}));
                texts.insert(uri, rope);
            }
            "textDocument/hover" => {
                let rope = &texts[&uri];
                let result = (rope.len_bytes() > 0)
                    .then(|| json!({"contents": {"kind": "markdown", "value": "text"}}));
                peer.send(answer(result.unwrap_or_default()));
            }
            "textDocument/definition" => {
                let rope = &texts[&uri];
                let result = rope.to_string().find("fn ").map(|at| {
                    let name = at + 3..at + 4;
                    json!({"uri": uri, "range": protocol::range_value(rope, &name).unwrap()})
                });
                peer.send(answer(result.unwrap_or_default()));
            }
            "textDocument/inlayHint" => {
                let rope = &texts[&uri];
                let text = rope.to_string();
                let hints: Vec<_> = text
                    .match_indices("let ")
                    .map(|(at, _)| json!({"position": protocol::position(rope, at + 4).unwrap(), "label": ": hint", "kind": 1}))
                    .collect();
                peer.send(answer(json!(hints)));
            }
            "textDocument/semanticTokens/range" => {
                let rope = &texts[&uri];
                let lines = &params["range"];
                let first = lines["start"]["line"].as_u64().unwrap();
                let (end, end_character) = (
                    lines["end"]["line"].as_u64().unwrap(),
                    lines["end"]["character"].as_u64().unwrap(),
                );
                let (mut data, mut previous) = (Vec::new(), (0, 0));
                for (at, _) in rope.to_string().match_indices("let ") {
                    let position = protocol::position(rope, at + 4).unwrap();
                    let line = position["line"].as_u64().unwrap();
                    let character = position["character"].as_u64().unwrap();
                    if line < first || line > end || (line == end && end_character == 0) {
                        continue;
                    }
                    let start = if line == previous.0 {
                        character - previous.1
                    } else {
                        character
                    };
                    data.extend([line - previous.0, start, 1, 0, 1]);
                    previous = (line, character);
                }
                peer.send(answer(json!({"data": data})));
            }
            "shutdown" => peer.send(answer(Value::Null)),
            "exit" => return,
            _ => {}
        }
    }
}

#[derive(Debug)]
struct PipedServers;

impl LanguageServerBackend for PipedServers {
    fn providers(&self) -> Vec<ServerProvider> {
        vec![ServerProvider {
            id: "piped".into(),
            label: "piped".into(),
            languages: vec!["rust".into()],
            group: LanguageGroup {
                id: "rust".into(),
                name: "Rust".into(),
            },
            options: Vec::new(),
        }]
    }

    fn start(&self, worktree: &Path, provider: &str, _options: &ServerOptions) -> Starting {
        futures::future::ready(self.start_now(worktree, provider)).boxed()
    }
}

impl PipedServers {
    fn start_now(&self, worktree: &Path, provider: &str) -> anyhow::Result<Started> {
        if provider != "piped" {
            bail!("no server called {provider}");
        }
        let (client_reader, server_writer) = std::io::pipe()?;
        let (server_reader, client_writer) = std::io::pipe()?;
        let peer = Peer {
            reader: BufReader::new(server_reader),
            writer: server_writer,
        };
        std::thread::spawn(move || serve(peer));
        Session::start(
            "piped",
            uri::folder_uri(worktree)?,
            BufReader::new(client_reader),
            client_writer,
            None,
        )
    }
}

#[test]
fn a_session_keeps_the_contract() {
    let worktree = tempfile::tempdir().unwrap();
    contract::language_server(
        &PipedServers,
        worktree.path(),
        "piped",
        Path::new("src/naïve main.rs"),
        (
            "fn main() {\n    let a = 1;\n    todo!()\n}\n",
            "// 🦀\nfn main() {\n    let a = 1;\n    let b = 2; todo!()\n}\n",
        ),
    );
}

#[test]
fn the_backend_offers_each_server_for_its_languages_and_no_other() {
    let backend = LanguageServers::new(None);
    let providers = backend.providers();
    let ids: Vec<_> = providers
        .iter()
        .map(|provider| provider.id.as_str())
        .collect();
    assert_eq!(ids, ["rust-analyzer", "tsgo"]);
    assert_eq!(providers[1].languages, ["typescript", "tsx", "javascript"]);
    let worktree = tempfile::tempdir().unwrap();
    let options = ServerOptions::new();
    assert!(block_on(backend.start(worktree.path(), "no-such-server", &options)).is_err());
    assert_eq!(providers[1].group.name, "JavaScript and TypeScript");
    let error = block_on(backend.start(worktree.path(), "rust-analyzer", &options))
        .err()
        .unwrap();
    assert!(
        error.to_string().contains("no folder to install"),
        "{error}"
    );
}

/// Waits up to `seconds` for `check` to see what it wants, polling `events` meanwhile.
fn wait_for<T>(
    seconds: u64,
    what: &str,
    events: &mut futures::channel::mpsc::UnboundedReceiver<FileEvent>,
    mut check: impl FnMut(Option<FileEvent>) -> Option<T>,
) -> T {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
    loop {
        let event = match events.try_recv() {
            Ok(event) => Some(event),
            Err(TryRecvError::Closed) => panic!("the server stopped while waiting for {what}"),
            Err(TryRecvError::Empty) => None,
        };
        if let Some(found) = check(event) {
            return found;
        }
        assert!(std::time::Instant::now() < deadline, "no {what}");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

#[test]
#[ignore = "runs the real servers; set TARKKA_LSP_SMOKE_CACHE to a cache folder, which may download them"]
fn real_servers_report_problems_hints_hovers_and_definitions() {
    let cache = std::env::var_os("TARKKA_LSP_SMOKE_CACHE").expect("a cache folder");
    let backend = LanguageServers::new(Some(cache.into()));
    let folder = tempfile::tempdir().unwrap();
    let cases = [
        (
            "rust-analyzer",
            "rust",
            "src/lib.rs",
            "pub fn answer() -> i32 { 42 }\npub fn use_it() { let value = answer(); let wrong: u8 = \"no\"; }\n",
            "answer();",
        ),
        (
            "tsgo",
            "typescript",
            "main.ts",
            "function answer() { return 42; }\nconst value = answer();\nconst wrong: number = 'no';\n",
            "answer();",
        ),
    ];
    for (provider, language, path, source, call) in cases {
        let root = folder.path().join(provider);
        std::fs::create_dir_all(root.join("src")).unwrap();
        if provider == "rust-analyzer" {
            std::fs::write(
                root.join("Cargo.toml"),
                "[package]\nname = \"smoke\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
            )
            .unwrap();
        } else {
            std::fs::write(
                root.join("tsconfig.json"),
                "{\"compilerOptions\":{\"strict\":true}}",
            )
            .unwrap();
        }
        std::fs::write(root.join(path), source).unwrap();
        let Started { session, .. } =
            block_on(backend.start(&root, provider, &ServerOptions::new())).unwrap();
        let text = snapshot(&SourceId::default(), 0, source);
        let (file, mut events) = session.open(Path::new(path), language, text).unwrap();
        let wrong = source.find("wrong").unwrap();
        let diagnostics = wait_for(180, "type error", &mut events, |event| match event {
            Some(FileEvent::Diagnostics(found)) => {
                let errors: Vec<_> = found
                    .value
                    .into_iter()
                    .filter(|diagnostic| diagnostic.range.start >= wrong)
                    .collect();
                (!errors.is_empty()).then_some(errors)
            }
            _ => None,
        });
        eprintln!("{provider}: {diagnostics:?}");
        let call = source.find(call).unwrap() + 1;
        let hover = wait_for(60, "hover", &mut events, |_| {
            block_on(file.hover(call))
                .ok()
                .and_then(|hover| hover.value)
        });
        eprintln!("{provider}: {hover:?}");
        assert!(hover.markdown.contains("answer"));
        let definition = wait_for(60, "definition", &mut events, |_| {
            block_on(file.definition(call))
                .ok()
                .and_then(|definition| definition.value)
        });
        assert_eq!(definition.path, Path::new(path));
        assert!(source[definition.offset..].starts_with("answer"));
        let hints = wait_for(60, "inlay hints", &mut events, |_| {
            let hints = block_on(file.inlay_hints(0..source.len())).ok()?.value;
            (!hints.is_empty()).then_some(hints)
        });
        eprintln!("{provider}: {hints:?}");
        let value = source.find("value").unwrap();
        let end = value + "value".len();
        assert!(hints.iter().any(|hint| hint.offset == end), "{hints:?}");
        let tokens = wait_for(60, "semantic tokens", &mut events, |_| {
            let tokens = block_on(file.semantic_tokens(0..source.len())).ok()?.value;
            (!tokens.is_empty()).then_some(tokens)
        });
        eprintln!("{provider}: {tokens:?}");
        let role = |at| {
            let token = tokens.iter().find(|token| token.bytes().start == at);
            token.map(|token| token.role())
        };
        assert_eq!(role(value), Some(TokenRole::Variable));
        assert_eq!(role(call - 1), Some(TokenRole::FunctionCall));
    }
}

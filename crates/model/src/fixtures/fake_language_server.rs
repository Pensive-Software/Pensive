//! A language server backend that answers by reading the text it's given, so mocks, tests and
//! the demo show diagnostics, hints and hovers with no server installed.
//!
//! It knows a little Rust: `todo!` is a warning, names in [`UNRESOLVED`] are errors, a `let`
//! bound to a literal or a few common calls gets a type, an argument to a function declared in
//! the file gets its parameter's name, and a function or constant declared in the file has a
//! hover with its signature and doc comment, and is where a name of it is defined. Outside
//! comments, every word that names a function or constant declared in the file, a function's
//! first parameter or a `let` binding is colored as one.
//!
//! It also offers two Java servers, so Settings shows a language with a choice of servers and a
//! server with options. They answer the same way.

use std::{
    collections::HashSet,
    ops::Range,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use anyhow::{Result, anyhow, bail};
use futures::{
    FutureExt,
    channel::{mpsc, oneshot},
    future,
};
use text::TextSnapshot;

use crate::{
    Definition, Diagnostic, DiagnosticSeverity, FileEvent, FixtureGap, Hover, InlayHint,
    InlayHintKind, LanguageGroup, LanguageServerBackend, LanguageSession, Reply, ServerOption,
    ServerOptions, ServerProvider, SessionFile, Stamped, Started, Starting, TokenRole, TokenSpan,
};

/// Its Rust server's provider ID.
pub const FAKE_SERVER: &str = "sample-rust-analyzer";

/// Its Java servers' provider IDs, the default first. Only the second has options.
pub const FAKE_JAVA_SERVERS: [&str; 2] = ["sample-jdtls", "sample-java-next"];

/// Names it reports as unresolved, as a misspelling would be.
const UNRESOLVED: &[&str] = &["nme"];

#[derive(Debug, Default)]
pub struct FakeLanguageServers;

impl LanguageServerBackend for FakeLanguageServers {
    fn providers(&self) -> Vec<ServerProvider> {
        let group = |id: &str, name: &str| LanguageGroup {
            id: id.into(),
            name: name.into(),
        };
        let java = group("java", "Java");
        let [jdtls, java_next] = FAKE_JAVA_SERVERS;
        vec![
            ServerProvider {
                id: FAKE_SERVER.into(),
                label: "rust-analyzer".into(),
                languages: vec!["rust".into()],
                group: group("rust", "Rust"),
                options: Vec::new(),
            },
            ServerProvider {
                id: jdtls.into(),
                label: "jdtls".into(),
                languages: vec!["java".into()],
                group: java.clone(),
                options: Vec::new(),
            },
            ServerProvider {
                id: java_next.into(),
                label: "java-next".into(),
                languages: vec!["java".into()],
                group: java,
                options: vec![ServerOption {
                    key: "indexing".into(),
                    name: "Indexing".into(),
                    description: "Light reads the files you open and what they import. Full \
                                  reads the whole worktree, which takes longer the first time"
                        .into(),
                    choices: vec![
                        ("light".into(), "Light".into()),
                        ("full".into(), "Full".into()),
                    ],
                }],
            },
        ]
    }

    fn start(&self, _worktree: &Path, provider: &str, _options: &ServerOptions) -> Starting {
        if provider != FAKE_SERVER && !FAKE_JAVA_SERVERS.contains(&provider) {
            return future::ready(Err(FixtureGap(format!(
                "FakeLanguageServers has no server called {provider}"
            ))
            .into()))
            .boxed();
        }
        // It never stops, so the sender goes with the session.
        let (stop, stopped) = oneshot::channel();
        future::ready(Ok(Started {
            session: Arc::new(FakeSession {
                open: Arc::default(),
                _stop: Mutex::new(Some(stop)),
            }),
            stopped,
        }))
        .boxed()
    }
}

struct FakeSession {
    open: Arc<Mutex<HashSet<PathBuf>>>,
    _stop: Mutex<Option<oneshot::Sender<String>>>,
}

impl LanguageSession for FakeSession {
    fn open(
        &self,
        path: &Path,
        _language: &str,
        text: TextSnapshot,
    ) -> Result<(Box<dyn SessionFile>, mpsc::UnboundedReceiver<FileEvent>)> {
        if !self.open.lock().unwrap().insert(path.to_path_buf()) {
            bail!("{} is already open", path.display());
        }
        let (events, receiver) = mpsc::unbounded();
        let file = FakeFile {
            path: path.to_path_buf(),
            open: self.open.clone(),
            text,
            events,
        };
        file.publish();
        Ok((Box::new(file), receiver))
    }

    fn is_running(&self) -> bool {
        true
    }
}

struct FakeFile {
    path: PathBuf,
    open: Arc<Mutex<HashSet<PathBuf>>>,
    text: TextSnapshot,
    events: mpsc::UnboundedSender<FileEvent>,
}

impl Drop for FakeFile {
    fn drop(&mut self) {
        self.open.lock().unwrap().remove(&self.path);
    }
}

impl FakeFile {
    fn publish(&self) {
        let diagnostics = diagnostics(&self.text.rope().to_string());
        self.events
            .unbounded_send(FileEvent::Diagnostics(self.stamped(diagnostics)))
            .ok();
    }

    fn stamped<T>(&self, value: T) -> Stamped<T> {
        Stamped {
            stamp: self.text.stamp().clone(),
            value,
        }
    }
}

impl SessionFile for FakeFile {
    fn change(&mut self, text: TextSnapshot) -> Result<()> {
        self.text = text;
        self.publish();
        Ok(())
    }

    fn saved(&mut self) -> Result<()> {
        Ok(())
    }

    fn hover(&self, offset: usize) -> Reply<Option<Hover>> {
        let text = self.text.rope().to_string();
        Reply::ready(Ok(self.stamped(hover(&text, offset))))
    }

    fn definition(&self, offset: usize) -> Reply<Option<Definition>> {
        let text = self.text.rope().to_string();
        Reply::ready(Ok(self.stamped(definition(&self.path, &text, offset))))
    }

    fn inlay_hints(&self, range: Range<usize>) -> Reply<Vec<InlayHint>> {
        let text = self.text.rope().to_string();
        let hints = inlay_hints(&text)
            .into_iter()
            .filter(|hint| range.contains(&hint.offset) || range.end == hint.offset)
            .collect();
        Reply::ready(Ok(self.stamped(hints)))
    }

    fn semantic_tokens(&self, range: Range<usize>) -> Reply<Vec<TokenSpan>> {
        let rope = self.text.rope();
        let (Ok(first), Ok(last)) = (
            rope.try_byte_to_line(range.start),
            rope.try_byte_to_line(range.end),
        ) else {
            return Reply::ready(Err(anyhow!("the range isn't in the text")));
        };
        let spans = semantic_tokens(&rope.to_string())
            .into_iter()
            .filter(|(bytes, _)| (first..=last).contains(&rope.byte_to_line(bytes.start)))
            .filter_map(|(bytes, role)| TokenSpan::new(&self.text, bytes, role).ok())
            .collect();
        Reply::ready(Ok(self.stamped(spans)))
    }
}

fn is_ident(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// Each whole-word occurrence of `word`.
fn occurrences<'a>(text: &'a str, word: &'a str) -> impl Iterator<Item = usize> + 'a {
    text.match_indices(word)
        .map(|(at, _)| at)
        .filter(move |&at| {
            let before = text.as_bytes()[..at]
                .last()
                .is_none_or(|&byte| !is_ident(byte));
            let after = text.as_bytes()[at + word.len()..]
                .first()
                .is_none_or(|&byte| !is_ident(byte));
            before && after
        })
}

fn diagnostics(text: &str) -> Vec<Diagnostic> {
    let mut found: Vec<_> = text
        .match_indices("todo!")
        .map(|(at, matched)| Diagnostic {
            range: at..at + matched.len(),
            severity: DiagnosticSeverity::Warning,
            message: "not yet implemented".into(),
            source: Some("clippy".into()),
        })
        .collect();
    for name in UNRESOLVED {
        found.extend(occurrences(text, name).map(|at| Diagnostic {
            range: at..at + name.len(),
            severity: DiagnosticSeverity::Error,
            message: format!("cannot find value `{name}` in this scope"),
            source: Some("rustc".into()),
        }));
    }
    found.sort_by_key(|diagnostic| diagnostic.range.start);
    found
}

/// Each function's name and its first parameter's, from `fn name(param: ...`.
fn functions(text: &str) -> Vec<(&str, &str)> {
    text.match_indices("fn ")
        .filter_map(|(at, _)| {
            let rest = &text[at + 3..];
            let (name, rest) = rest.split_once('(')?;
            let (param, _) = rest.split_once(':')?;
            let valid = |word: &str| !word.is_empty() && word.bytes().all(is_ident);
            (valid(name) && valid(param.trim())).then(|| (name, param.trim()))
        })
        .collect()
}

fn inlay_hints(text: &str) -> Vec<InlayHint> {
    let mut hints = Vec::new();
    for (at, _) in text.match_indices("let ") {
        let rest = &text[at + 4..];
        let name_len = rest.bytes().take_while(|&byte| is_ident(byte)).count();
        let Some(value) = rest[name_len..].strip_prefix(" = ") else {
            continue;
        };
        let value = value.lines().next().unwrap_or_default();
        let inferred = if value.starts_with('"') {
            Some("&str".to_owned())
        } else if value.starts_with(|first: char| first.is_ascii_digit()) {
            Some("i32".into())
        } else if value.starts_with("format!(") {
            Some("String".into())
        } else if value.starts_with("vec![\"") {
            Some("Vec<&str>".into())
        } else if value.ends_with(".count();") || value.ends_with(".len();") {
            Some("usize".into())
        } else {
            value
                .split_once(".collect::<")
                .and_then(|(_, rest)| rest.split_once(">()"))
                .map(|(collected, _)| collected.into())
        };
        if let Some(inferred) = inferred {
            hints.push(InlayHint {
                offset: at + 4 + name_len,
                label: format!(": {inferred}"),
                kind: InlayHintKind::Type,
                tooltip: None,
            });
        }
    }
    for (function, param) in functions(text) {
        let call = format!("{function}(");
        for at in occurrences(text, function) {
            let declared = text[..at].ends_with("fn ");
            let argument = at + call.len();
            if declared || !text[at..].starts_with(&call) || text[argument..].starts_with(param) {
                continue;
            }
            hints.push(InlayHint {
                offset: argument,
                label: format!("{param}: "),
                kind: InlayHintKind::Parameter,
                tooltip: None,
            });
        }
    }
    hints.sort_by_key(|hint| hint.offset);
    hints
}

/// Each word outside comments naming a function or constant declared in the file, a function's
/// first parameter or a `let` binding, in order. A function is declared where `fn` comes before
/// it, and called everywhere else.
fn semantic_tokens(text: &str) -> Vec<(Range<usize>, TokenRole)> {
    let mut found = Vec::new();
    let mut name = |word: &str, role: TokenRole| {
        found.extend(occurrences(text, word).filter_map(|at| {
            let line_start = text[..at].rfind('\n').map_or(0, |end| end + 1);
            if text[line_start..at].contains("//") {
                return None;
            }
            let role = match role {
                TokenRole::Function if !text[..at].ends_with("fn ") => TokenRole::FunctionCall,
                role => role,
            };
            Some((at..at + word.len(), role))
        }));
    };
    for (function, param) in functions(text) {
        name(function, TokenRole::Function);
        name(param, TokenRole::Parameter);
    }
    for (keyword, role) in [
        ("let ", TokenRole::Variable),
        ("const ", TokenRole::Constant),
    ] {
        for (at, _) in text.match_indices(keyword) {
            let rest = &text[at + keyword.len()..];
            let rest = rest.strip_prefix("mut ").unwrap_or(rest);
            let length = rest.bytes().take_while(|&byte| is_ident(byte)).count();
            if length > 0 {
                name(&rest[..length], role);
            }
        }
    }
    found.sort_by_key(|(bytes, _)| bytes.start);
    found.dedup_by_key(|(bytes, _)| bytes.start);
    found
}

/// The word at `offset`, and where the function or constant it names is declared in `text`.
fn declaration(text: &str, offset: usize) -> Option<(Range<usize>, usize)> {
    let bytes = text.as_bytes();
    let start = bytes[..offset]
        .iter()
        .rposition(|&byte| !is_ident(byte))
        .map_or(0, |at| at + 1);
    let end = offset
        + bytes[offset..]
            .iter()
            .take_while(|&&byte| is_ident(byte))
            .count();
    let word = &text[start..end];
    if word.is_empty() {
        return None;
    }
    let mut line_start = 0;
    for line in text.split_inclusive('\n') {
        let declared = line.trim_start().trim_start_matches("pub ");
        for (keyword, after) in [("fn ", "("), ("const ", ":")] {
            if let Some(rest) = declared.strip_prefix(keyword)
                && rest
                    .strip_prefix(word)
                    .is_some_and(|rest| rest.starts_with(after))
            {
                return Some((start..end, line_start + line.len() - rest.len()));
            }
        }
        line_start += line.len();
    }
    None
}

fn definition(path: &Path, text: &str, offset: usize) -> Option<Definition> {
    let (_, declared) = declaration(text, offset)?;
    Some(Definition {
        path: path.to_path_buf(),
        offset: declared,
    })
}

fn hover(text: &str, offset: usize) -> Option<Hover> {
    let (word, declared) = declaration(text, offset)?;
    let line_start = text[..declared].rfind('\n').map_or(0, |at| at + 1);
    let line = text[line_start..].lines().next().unwrap_or_default();
    let signature = line
        .trim()
        .trim_end_matches('{')
        .trim_end_matches(';')
        .trim_end();
    let docs: Vec<&str> = text[..line_start]
        .lines()
        .rev()
        .map_while(|line| line.trim().strip_prefix("///"))
        .map(str::trim)
        .collect();
    let mut markdown = format!("```rust\n{signature}\n```");
    if !docs.is_empty() {
        let docs: Vec<&str> = docs.into_iter().rev().collect();
        markdown.push_str("\n\n");
        markdown.push_str(&docs.join("\n"));
    }
    Some(Hover {
        range: Some(word),
        markdown,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{TARKKA_ROOT, contract};

    #[test]
    fn keeps_the_contract() {
        contract::language_server(
            &FakeLanguageServers,
            Path::new(TARKKA_ROOT),
            FAKE_SERVER,
            Path::new("src/main.rs"),
            (SAMPLE, &SAMPLE.replace("Hi", "Hello")),
        );
    }

    const SAMPLE: &str = "/// Greets someone.\nfn greet(name: &str) -> String {\n    let line = format!(\"Hi {name}\");\n    todo!()\n}\n\nfn main() {\n    greet(nme);\n}\n";

    #[test]
    fn it_reads_problems_hints_hovers_and_tokens_from_the_text() {
        let found = diagnostics(SAMPLE);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].severity, DiagnosticSeverity::Warning);
        assert_eq!(&SAMPLE[found[1].range.clone()], "nme");

        let hints = inlay_hints(SAMPLE);
        let labels: Vec<_> = hints.iter().map(|hint| hint.label.as_str()).collect();
        assert_eq!(labels, [": String", "name: "]);
        assert_eq!(&SAMPLE[hints[0].offset - 4..hints[0].offset], "line");
        assert!(SAMPLE[hints[1].offset..].starts_with("nme"));

        let call = SAMPLE.rfind("greet").unwrap() + 2;
        let hover = hover(SAMPLE, call).unwrap();
        assert_eq!(
            hover.markdown,
            "```rust\nfn greet(name: &str) -> String\n```\n\nGreets someone."
        );
        assert_eq!(&SAMPLE[hover.range.unwrap()], "greet");
        assert_eq!(super::hover(SAMPLE, SAMPLE.find("line").unwrap()), None);

        let tokens: Vec<_> = semantic_tokens(SAMPLE)
            .into_iter()
            .map(|(bytes, role)| (&SAMPLE[bytes], role))
            .collect();
        assert_eq!(
            tokens,
            [
                ("greet", TokenRole::Function),
                ("name", TokenRole::Parameter),
                ("line", TokenRole::Variable),
                ("name", TokenRole::Parameter),
                ("greet", TokenRole::FunctionCall),
            ]
        );

        let path = Path::new("src/main.rs");
        let found = super::definition(path, SAMPLE, call).unwrap();
        assert_eq!(found.path, path);
        assert!(SAMPLE[found.offset..].starts_with("greet(name"));
    }
}

//! Converts between Pensive's values and the protocol's JSON. Positions are UTF-16, the one
//! encoding every server supports, and convert exactly against the snapshot they were for.

use std::ops::Range;

use model::{Diagnostic, DiagnosticSeverity, Hover, InlayHint, InlayHintKind};
use serde_json::{Value, json};
use text::Rope;

pub(crate) fn initialize(id: u64, root_uri: &str, name: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": "initialize", "params": {
        // Servers exit on their own once this process is gone.
        "processId": std::process::id(),
        "clientInfo": {"name": "Pensive"},
        "rootUri": root_uri,
        "workspaceFolders": [{"uri": root_uri, "name": name}],
        "capabilities": {
            // rust-analyzer reports when its project has loaded, before which its answers
            // can be empty.
            "experimental": {"serverStatusNotification": true},
            "general": {"positionEncodings": ["utf-16"]},
            "window": {"workDoneProgress": true},
            "workspace": {
                "configuration": true,
                "workspaceFolders": true,
                "diagnostics": {"refreshSupport": true},
                "inlayHint": {"refreshSupport": true},
            },
            "textDocument": {
                "synchronization": {"didSave": true},
                "publishDiagnostics": {"versionSupport": true},
                "diagnostic": {"dynamicRegistration": false},
                "hover": {"contentFormat": ["markdown", "plaintext"]},
                "definition": {"linkSupport": true},
                "inlayHint": {"dynamicRegistration": false},
            },
        },
    }})
}

/// The answer to one item of `workspace/configuration`. tsgo reads VS Code's sections, and shows
/// no inferred types unless they're turned on.
pub(crate) fn configuration(item: &Value) -> Value {
    match item["section"].as_str() {
        Some("js/ts" | "typescript" | "javascript") => json!({
            "inlayHints": {
                "variableTypes": {"enabled": true, "suppressWhenTypeMatchesName": false},
                "functionLikeReturnTypes": {"enabled": true},
            }
        }),
        _ => Value::Null,
    }
}

/// The protocol's name for a language from the registry.
pub(crate) fn language_id<'a>(language: &'a str, path: &str) -> &'a str {
    match language {
        "tsx" => "typescriptreact",
        "javascript" if path.to_ascii_lowercase().ends_with(".jsx") => "javascriptreact",
        language => language,
    }
}

/// The position of the byte `offset`, which must be a scalar boundary.
pub(crate) fn position(rope: &Rope, offset: usize) -> Option<Value> {
    let line = rope.try_byte_to_line(offset).ok()?;
    let start = rope.line_to_byte(line);
    let character =
        text::byte_to_utf16(rope, offset).ok()? - text::byte_to_utf16(rope, start).ok()?;
    Some(json!({"line": line, "character": character}))
}

pub(crate) fn range_value(rope: &Rope, range: &Range<usize>) -> Option<Value> {
    Some(json!({"start": position(rope, range.start)?, "end": position(rope, range.end)?}))
}

/// The byte at `position`. A character past the end of its line means the line's end, as the
/// protocol says, and a line past the end of the text means its end.
pub(crate) fn offset(rope: &Rope, position: &Value) -> Option<usize> {
    let line = usize::try_from(position["line"].as_u64()?).ok()?;
    let character = usize::try_from(position["character"].as_u64()?).ok()?;
    if line >= rope.len_lines() {
        return Some(rope.len_bytes());
    }
    let start = rope.line_to_byte(line);
    let mut end = if line + 1 < rope.len_lines() {
        rope.line_to_byte(line + 1)
    } else {
        rope.len_bytes()
    };
    for ending in *b"\n\r" {
        if end > start && rope.byte(end - 1) == ending {
            end -= 1;
        }
    }
    let first = text::byte_to_utf16(rope, start).ok()?;
    let last = text::byte_to_utf16(rope, end).ok()?;
    text::utf16_to_byte(rope, first.saturating_add(character).min(last)).ok()
}

pub(crate) fn range(rope: &Rope, value: &Value) -> Option<Range<usize>> {
    let (start, end) = (offset(rope, &value["start"])?, offset(rope, &value["end"])?);
    (start <= end).then_some(start..end)
}

/// The diagnostics in `items`, leaving out any whose range doesn't fit the text.
pub(crate) fn diagnostics(rope: &Rope, items: &Value) -> Vec<Diagnostic> {
    items
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            Some(Diagnostic {
                range: range(rope, &item["range"])?,
                severity: match item["severity"].as_u64() {
                    Some(2) => DiagnosticSeverity::Warning,
                    Some(3) => DiagnosticSeverity::Information,
                    Some(4) => DiagnosticSeverity::Hint,
                    // A server that leaves it out decides; this one treats it as an error.
                    _ => DiagnosticSeverity::Error,
                },
                message: item["message"].as_str().unwrap_or_default().to_owned(),
                source: item["source"].as_str().map(str::to_owned),
            })
        })
        .collect()
}

pub(crate) fn hover(rope: &Rope, result: &Value) -> Option<Hover> {
    let markdown = markup(&result["contents"]).filter(|text| !text.trim().is_empty())?;
    Some(Hover {
        range: result.get("range").and_then(|value| range(rope, value)),
        markdown,
    })
}

/// The URI and start of the first place a definition answer names. It can be one location, a
/// list of them or a list of links.
pub(crate) fn definition(result: &Value) -> Option<(&str, &Value)> {
    let first = match result {
        Value::Array(items) => items.first()?,
        one => one,
    };
    match first.get("targetUri") {
        Some(uri) => Some((uri.as_str()?, &first["targetSelectionRange"]["start"])),
        None => Some((first["uri"].as_str()?, &first["range"]["start"])),
    }
}

/// Markdown for any of the shapes the protocol has had for hover text.
fn markup(value: &Value) -> Option<String> {
    if let Some(text) = value.as_str() {
        return Some(text.to_owned());
    }
    if let Some(values) = value.as_array() {
        let parts: Vec<_> = values.iter().filter_map(markup).collect();
        return (!parts.is_empty()).then(|| parts.join("\n\n"));
    }
    let text = value["value"].as_str()?;
    Some(match value["language"].as_str() {
        Some(language) => format!("```{language}\n{text}\n```"),
        None => text.to_owned(),
    })
}

/// Hints in order of offset, leaving out any without a place in the text or a label.
pub(crate) fn inlay_hints(rope: &Rope, result: &Value) -> Vec<InlayHint> {
    let mut hints: Vec<_> = result
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|hint| {
            let offset = offset(rope, &hint["position"])?;
            let full = match &hint["label"] {
                Value::String(label) => label.clone(),
                parts => parts
                    .as_array()?
                    .iter()
                    .filter_map(|part| part["value"].as_str())
                    .collect(),
            };
            let full = full.trim();
            if full.is_empty() {
                return None;
            }
            let kind = match hint["kind"].as_u64() {
                Some(1) => InlayHintKind::Type,
                Some(2) => InlayHintKind::Parameter,
                _ => InlayHintKind::Other,
            };
            let shown = if kind == InlayHintKind::Type {
                compact_label(full)
            } else {
                full.to_owned()
            };
            // A type's colon follows the name before it, as it would in the source, however
            // a server pads it.
            let pad = |side: &str| {
                hint[side] == true && !(side == "paddingLeft" && shown.starts_with(':'))
            };
            Some(InlayHint {
                offset,
                label: format!(
                    "{}{shown}{}",
                    if pad("paddingLeft") { " " } else { "" },
                    if pad("paddingRight") { " " } else { "" }
                ),
                kind,
                tooltip: (shown != full).then(|| full.to_owned()),
            })
        })
        .collect();
    hints.sort_by_key(|hint| hint.offset);
    hints
}

const MAX_LABEL_CHARS: usize = 48;

/// A type short enough to read in passing: nested brackets fold to `…` beyond the outermost, so
/// `Promise<Map<string, User[]>>` shows as `Promise<…>`, and anything still too long is cut.
pub(crate) fn compact_label(full_type: &str) -> String {
    let text = full_type.trim();
    let chars: Vec<_> = text.chars().collect();
    // A quote that never closes wasn't one, so the brackets are read again without it.
    let mut not_quotes = Vec::new();
    let (groups, depth) = loop {
        match bracket_groups(&chars, &not_quotes) {
            Ok(found) => break found,
            Err(quote) => not_quotes.push(quote),
        }
    };
    if chars.len() <= MAX_LABEL_CHARS && depth <= 2 && !text.contains(['\n', '\r']) {
        return text.into();
    }
    let mut compact = String::new();
    let mut i = 0;
    for group in groups {
        compact.extend(chars[i..=group.start].iter());
        compact.push('…');
        i = group.end;
    }
    compact.extend(chars[i..].iter());
    let compact = compact.split_whitespace().collect::<Vec<_>>().join(" ");
    if compact.chars().count() > MAX_LABEL_CHARS {
        compact
            .chars()
            .take(MAX_LABEL_CHARS - 1)
            .chain(['…'])
            .collect()
    } else {
        compact
    }
}

/// The outermost bracket groups in `chars`, each from its opening bracket to its closing one,
/// and how deep brackets nest. Brackets in quotes don't count, though the characters at
/// `not_quotes` don't start one. A quote that never closes is the error, with where it starts.
fn bracket_groups(
    chars: &[char],
    not_quotes: &[usize],
) -> Result<(Vec<Range<usize>>, usize), usize> {
    let mut stack = Vec::new();
    let mut groups = Vec::new();
    let mut quote = None;
    let mut escaped = false;
    let mut depth = 0;
    for (i, &ch) in chars.iter().enumerate() {
        if let Some((_, delimiter)) = quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == delimiter {
                quote = None;
            }
            continue;
        }
        if matches!(ch, '\'' | '"' | '`') && !not_quotes.contains(&i) && !lifetime(chars, i) {
            quote = Some((i, ch));
            continue;
        }
        if let Some(close) = match ch {
            '<' => Some('>'),
            '{' => Some('}'),
            '[' => Some(']'),
            '(' => Some(')'),
            _ => None,
        } {
            stack.push((i, close));
            depth = depth.max(stack.len());
        } else if !(ch == '>' && i > 0 && matches!(chars[i - 1], '=' | '-'))
            && stack.last().is_some_and(|(_, close)| *close == ch)
            && let Some((start, _)) = stack.pop()
            && stack.is_empty()
            && i > start + 1
        {
            groups.push(start..i);
        }
    }
    match quote {
        Some((start, _)) => Err(start),
        None => Ok((groups, depth)),
    }
}

/// Whether the `'` at `i` starts a Rust lifetime, such as `'static`, rather than a quote: a name
/// follows it, and no `'` right after the name closes it.
fn lifetime(chars: &[char], i: usize) -> bool {
    let name = |ch: &char| ch.is_alphanumeric() || *ch == '_';
    chars[i] == '\''
        && chars
            .get(i + 1)
            .is_some_and(|ch| ch.is_alphabetic() || *ch == '_')
        && chars[i + 1..].iter().find(|ch| !name(ch)) != Some(&'\'')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_count_utf16_and_clamp_to_the_line_as_the_protocol_says() {
        let rope = Rope::from_str("🦀 a\r\né\nlast");
        let at = |line: u64, character: u64| {
            offset(&rope, &json!({"line": line, "character": character}))
        };
        assert_eq!(at(0, 0), Some(0));
        // The crab is two UTF-16 units and four bytes.
        assert_eq!(at(0, 2), Some(4));
        assert_eq!(at(0, 1), None, "inside a surrogate pair");
        // Past the end of a CRLF line is its end, before the CR.
        assert_eq!(at(0, 99), Some(6));
        assert_eq!(at(1, 1), Some(10));
        assert_eq!(at(2, 4), Some(15));
        assert_eq!(at(9, 0), Some(rope.len_bytes()));
        for offset in [0, 4, 6, 8, 10, 11, 15] {
            let position = position(&rope, offset).unwrap();
            assert_eq!(self::offset(&rope, &position), Some(offset), "{position}");
        }
        assert_eq!(position(&rope, 1), None);
    }

    #[test]
    fn diagnostics_hover_and_hints_convert_from_each_shape() {
        let rope = Rope::from_str("let value = load();\n");
        let range =
            json!({"start": {"line": 0, "character": 4}, "end": {"line": 0, "character": 9}});
        let found = diagnostics(
            &rope,
            &json!([
                {"range": range, "severity": 2, "message": "unused", "source": "rustc"},
                {"range": range, "message": "no severity"},
                {"range": {"start": {"line": 0, "character": 9}, "end": {"line": 0, "character": 4}}, "message": "reversed"},
            ]),
        );
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].range, 4..9);
        assert_eq!(found[0].severity, DiagnosticSeverity::Warning);
        assert_eq!(found[0].source.as_deref(), Some("rustc"));
        assert_eq!(found[1].severity, DiagnosticSeverity::Error);

        let hover = hover(
            &rope,
            &json!({"contents": [{"language": "rust", "value": "let value: u8"}, "Loaded."], "range": range}),
        )
        .unwrap();
        assert_eq!(hover.markdown, "```rust\nlet value: u8\n```\n\nLoaded.");
        assert_eq!(hover.range, Some(4..9));
        assert_eq!(super::hover(&rope, &json!({"contents": ""})), None);
        assert_eq!(super::hover(&rope, &Value::Null), None);

        let long = ": Promise<Map<string, Array<User>>>";
        let hints = inlay_hints(
            &rope,
            &json!([
                {"position": {"line": 0, "character": 17}, "label": "id:", "kind": 2, "paddingRight": true},
                {"position": {"line": 0, "character": 9}, "label": [{"value": ": "}, {"value": &long[2..]}], "kind": 1, "paddingLeft": true},
                {"position": {"line": 0, "character": 9}, "label": ""},
            ]),
        );
        assert_eq!(hints.len(), 2);
        assert_eq!(hints[0].offset, 9);
        assert_eq!(hints[0].label, ": Promise<…>");
        assert_eq!(hints[0].tooltip.as_deref(), Some(long));
        assert_eq!(hints[1].label, "id: ");
        assert_eq!(hints[1].kind, InlayHintKind::Parameter);
        assert_eq!(hints[1].tooltip, None);
    }

    #[test]
    fn simple_types_stay_readable_and_complex_ones_keep_their_outer_shape() {
        for text in [": number", ": Promise<User | null>", ": { id: string }"] {
            assert_eq!(compact_label(text), text);
        }
        assert_eq!(
            compact_label(": Promise<{ text: '>'; callback: () => { id: string } }>"),
            ": Promise<…>"
        );
        assert_eq!(compact_label(": {\n id: string;\n}"), ": {…}");
        // An arrow closes nothing, and a lifetime opens no quote.
        assert_eq!(
            compact_label(": Arc<dyn Fn(Request) -> Result<Response, Error> + Send + Sync>"),
            ": Arc<…>"
        );
        assert_eq!(
            compact_label(": HashMap<&'static str, Vec<Box<dyn Fn() + Send + 'static>>>"),
            ": HashMap<…>"
        );
        // Quotes still hide their brackets, and one left open is read as text.
        assert_eq!(
            compact_label(": Record<\"a>\", Map<string, Set<number>>>"),
            ": Record<…>"
        );
        assert_eq!(
            compact_label(": Wrapper<\"open, Map<K, Set<V>>>"),
            ": Wrapper<…>"
        );
        let long = format!(": {}", "変数".repeat(50));
        assert_eq!(compact_label(&long).chars().count(), MAX_LABEL_CHARS);
        assert!(compact_label(&long).ends_with('…'));
    }

    #[test]
    fn javascript_and_typescript_turn_on_inferred_types_and_others_keep_their_defaults() {
        for section in ["js/ts", "javascript", "typescript"] {
            let config = configuration(&json!({"section": section}));
            assert_eq!(config["inlayHints"]["variableTypes"]["enabled"], true);
        }
        assert!(configuration(&json!({"section": "rust-analyzer"})).is_null());
        assert_eq!(language_id("tsx", "a.tsx"), "typescriptreact");
        assert_eq!(language_id("javascript", "a.JSX"), "javascriptreact");
        assert_eq!(language_id("rust", "a.rs"), "rust");
    }
}

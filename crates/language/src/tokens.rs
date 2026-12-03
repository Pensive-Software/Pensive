use std::ops::Range;

use text::{InvalidOffset, TextSnapshot};

/// Theme-independent roles shared by syntax and semantic providers.
/// Source coordinates follow Pensive's UTF-8 byte contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenRole {
    Keyword,
    String,
    Number,
    Comment,
    Type,
    AbstractClass,
    Interface,
    Enum,
    Function,
    FunctionCall,
    Method,
    StaticMethod,
    AbstractMethod,
    MethodCall,
    Variable,
    Parameter,
    Property,
    Constant,
    Annotation,
    TypeParameter,
    Operator,
    Plain,
    Tag,
    TagAttribute,
    TagValue,
    CapturedVariable,
}

/// A validated half-open UTF-8 byte range in a particular input snapshot.
/// The producer must retain that snapshot's stamp with its result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenSpan {
    bytes: Range<usize>,
    role: TokenRole,
}

impl TokenSpan {
    pub fn new(
        snapshot: &TextSnapshot,
        bytes: Range<usize>,
        role: TokenRole,
    ) -> Result<Self, InvalidOffset> {
        text::validate_range(snapshot.rope(), &bytes)?;
        Ok(Self { bytes, role })
    }

    pub fn bytes(&self) -> Range<usize> {
        self.bytes.clone()
    }

    pub fn role(&self) -> TokenRole {
        self.role
    }
}

/// `under` with `over` laid on top, in order. Where they overlap, `over` wins and a span of
/// `under` is cut around it. Both must be ordered without overlaps, in the same snapshot.
pub fn overlay(under: &[TokenSpan], over: &[TokenSpan]) -> Vec<TokenSpan> {
    let mut shown = Vec::with_capacity(under.len() + over.len());
    let mut over = over.iter().peekable();
    // Where the last span laid over ends.
    let mut covered = 0;
    for span in under {
        let mut start = span.bytes.start.max(covered);
        while let Some(top) = over.next_if(|top| top.bytes.start < span.bytes.end) {
            if start < top.bytes.start {
                shown.push(TokenSpan {
                    bytes: start..top.bytes.start,
                    role: span.role,
                });
            }
            shown.push(top.clone());
            covered = top.bytes.end;
            start = start.max(covered);
        }
        if start < span.bytes.end {
            shown.push(TokenSpan {
                bytes: start..span.bytes.end,
                role: span.role,
            });
        }
    }
    shown.extend(over.cloned());
    shown
}

#[cfg(test)]
mod tests {
    use super::*;
    use text::{Rope, SourceId, SourceStamp};

    #[test]
    fn laid_over_spans_win_and_cut_the_ones_under_them() {
        let text = "let line = format!(\"Hi {name}\"); call(line)";
        let snapshot = TextSnapshot::new(
            SourceStamp {
                source: SourceId::default(),
                revision: 0,
            },
            &Rope::from_str(text),
        );
        let spans = |words: &[(&str, TokenRole)]| -> Vec<TokenSpan> {
            words
                .iter()
                .map(|(word, role)| {
                    let at = text.find(word).unwrap();
                    TokenSpan::new(&snapshot, at..at + word.len(), *role).unwrap()
                })
                .collect()
        };
        let under = spans(&[
            ("let", TokenRole::Keyword),
            ("format!", TokenRole::Function),
            ("\"Hi {name}\"", TokenRole::String),
        ]);
        // One inside a span, one over the end of another, and ones past every span.
        let over = spans(&[
            ("line", TokenRole::Variable),
            ("t!(", TokenRole::Operator),
            ("name", TokenRole::Parameter),
            ("call", TokenRole::FunctionCall),
        ]);
        let shown: Vec<_> = overlay(&under, &over)
            .into_iter()
            .map(|span| (&text[span.bytes()], span.role()))
            .collect();
        assert_eq!(
            shown,
            [
                ("let", TokenRole::Keyword),
                ("line", TokenRole::Variable),
                ("forma", TokenRole::Function),
                ("t!(", TokenRole::Operator),
                ("\"Hi {", TokenRole::String),
                ("name", TokenRole::Parameter),
                ("}\"", TokenRole::String),
                ("call", TokenRole::FunctionCall),
            ]
        );
    }

    #[test]
    fn spans_use_bytes_and_reject_invalid_unicode_boundaries() {
        let snapshot = TextSnapshot::new(
            SourceStamp {
                source: SourceId::default(),
                revision: 0,
            },
            &Rope::from_str("aé😀\r\n"),
        );
        let span = TokenSpan::new(&snapshot, 1..7, TokenRole::String).unwrap();
        assert_eq!(span.bytes(), 1..7);
        assert_eq!(span.role(), TokenRole::String);
        for bytes in [1..2, 3..5, 0..10, Range { start: 7, end: 1 }] {
            assert!(TokenSpan::new(&snapshot, bytes, TokenRole::Plain).is_err());
        }
        assert!(TokenSpan::new(&snapshot, 9..9, TokenRole::Plain).is_ok());
    }
}

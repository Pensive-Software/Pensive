//! The card that shows once the pointer rests on text: the problems there, and what the
//! language server says about the symbol.

use std::{ops::Range, time::Duration};

use components::{HoverBlock, HoverCard, Tone};
use gpui::{App, Context, Pixels, Task};
use model::{DiagnosticSeverity, Hover, Rope};

use super::Editor;
use crate::text_editing::movement;

/// How long the pointer rests before the card shows.
pub(super) const HOVER_DELAY: Duration = Duration::from_millis(450);
/// How long the card stays after the pointer leaves the text, for it to reach the card.
const LEAVE_DELAY: Duration = Duration::from_millis(250);

pub(super) struct HoverState {
    /// The byte under the pointer.
    pub offset: usize,
    /// The revision of the text `offset` is in.
    revision: usize,
    pub line: usize,
    /// Where the card's left edge goes, from the editor's.
    pub x: Pixels,
    /// What the pointer can move over without starting again: the word, or the server's symbol.
    pub range: Range<usize>,
    /// Whether the pointer has rested long enough.
    pub shown: bool,
    pub info: Option<Hover>,
    _task: Task<()>,
    /// Closes the card unless the pointer reaches it first.
    leaving: Option<Task<()>>,
}

impl Editor {
    /// Shows the card for the text at `offset` after `delay`, its left edge `x` from the editor's.
    pub(super) fn hover_offset(
        &mut self,
        offset: usize,
        x: Pixels,
        delay: Duration,
        cx: &mut Context<Self>,
    ) {
        let Some(document) = self.document.clone() else {
            return;
        };
        let document_now = document.read(cx);
        let text = document_now.text();
        // Where lines were painted can be from before the text changed.
        if offset > text.len_bytes() || text.char_to_byte(text.byte_to_char(offset)) != offset {
            return;
        }
        let revision = document_now.snapshot().stamp().revision;
        let line = text.byte_to_line(offset);
        let range = word_at(text, offset);
        let task = cx.spawn(async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            let Ok(request) = this.update(cx, |this, cx| {
                if let Some(hover) = &mut this.hover {
                    hover.shown = true;
                }
                cx.notify();
                document.update(cx, |document, cx| document.hover(offset, cx))
            }) else {
                return;
            };
            let info = request.await;
            this.update(cx, |this, cx| {
                if let Some(hover) = &mut this.hover {
                    if let Some(range) = info.as_ref().and_then(|info| info.range.clone()) {
                        hover.range = range;
                    }
                    hover.info = info;
                    cx.notify();
                }
            })
            .ok();
        });
        // Replacing the hover drops its task, so an older answer can't land on it.
        self.hover = Some(HoverState {
            offset,
            revision,
            line,
            x,
            range,
            shown: false,
            info: None,
            _task: task,
            leaving: None,
        });
    }

    /// Whether the pointer at `offset` is still on the hovered word or symbol, which keeps the
    /// card.
    pub(super) fn keep_hover(&mut self, offset: usize) -> bool {
        let Some(hover) = self
            .hover
            .as_mut()
            .filter(|hover| hover.range.contains(&offset))
        else {
            return false;
        };
        hover.leaving = None;
        true
    }

    /// The pointer left the editor's text, maybe for the card.
    pub(super) fn leave_text(&mut self, cx: &mut Context<Self>) {
        let Some(hover) = self.hover.as_mut().filter(|hover| hover.shown) else {
            self.clear_hover(cx);
            return;
        };
        hover.leaving = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LEAVE_DELAY).await;
            this.update(cx, |this, cx| this.clear_hover(cx)).ok();
        }));
    }

    /// The pointer came onto the card, which then stays until it leaves.
    pub(super) fn hover_card_hovered(&mut self, hovered: bool, cx: &mut Context<Self>) {
        if hovered {
            if let Some(hover) = &mut self.hover {
                hover.leaving = None;
            }
        } else {
            self.clear_hover(cx);
        }
    }

    /// Closes the card once the text it's about changes, as when the file reloads.
    pub(super) fn follow_text_under_hover(&mut self, cx: &mut Context<Self>) {
        let revision = self
            .document
            .as_ref()
            .map(|document| document.read(cx).snapshot().stamp().revision);
        if self
            .hover
            .as_ref()
            .is_some_and(|hover| Some(hover.revision) != revision)
        {
            self.clear_hover(cx);
        }
    }

    pub(super) fn clear_hover(&mut self, cx: &mut Context<Self>) {
        if self.hover.take().is_some_and(|hover| hover.shown) {
            cx.notify();
        }
    }

    /// The card for the line `line`, when the hover is on it and has anything to say.
    pub(super) fn hover_card(&self, line: usize, cx: &App) -> Option<(Pixels, HoverCard)> {
        let hover = self
            .hover
            .as_ref()
            .filter(|hover| hover.shown && hover.line == line)?;
        let document = self.document.as_ref()?.read(cx);
        let mut card = HoverCard::new("hover");
        for diagnostic in document
            .diagnostics()
            .iter()
            .filter(|diagnostic| covers(&diagnostic.range, hover.offset))
        {
            let tone = match diagnostic.severity {
                DiagnosticSeverity::Error => Tone::Error,
                DiagnosticSeverity::Warning => Tone::Warning,
                DiagnosticSeverity::Information | DiagnosticSeverity::Hint => Tone::Neutral,
            };
            card = card.problem(
                tone,
                diagnostic.message.clone(),
                diagnostic.source.clone().map(Into::into),
            );
        }
        if let Some(info) = &hover.info {
            card = card.blocks(blocks(&info.markdown));
        }
        (!card.is_empty()).then_some((hover.x, card))
    }
}

/// Whether a problem at `range` is under `offset`. One with no width covers the character
/// after it, where it's drawn.
pub(super) fn covers(range: &Range<usize>, offset: usize) -> bool {
    range.start <= offset && offset < range.end.max(range.start + 1)
}

/// The word around `offset`, or the character there when it isn't in one.
pub(super) fn word_at(text: &Rope, offset: usize) -> Range<usize> {
    let index = text.byte_to_line(offset);
    let (start, line) = movement::line(text, index);
    let at = offset - start;
    let word = |c: char| c.is_alphanumeric() || c == '_';
    match line[at..].chars().next() {
        Some(c) if word(c) => {}
        under => return offset..offset + under.map_or(0, char::len_utf8),
    }
    let before = line[..at]
        .char_indices()
        .rev()
        .take_while(|&(_, c)| word(c))
        .last()
        .map_or(at, |(i, _)| i);
    let after = line[at..]
        .char_indices()
        .find(|&(_, c)| !word(c))
        .map_or(line.len(), |(i, _)| at + i);
    start + before..start + after
}

/// Markdown as the card's blocks: fenced code, paragraphs of plain text and rules. Inline
/// markup is dropped, since the card shows text in one style.
fn blocks(markdown: &str) -> Vec<HoverBlock> {
    let mut blocks = Vec::new();
    let mut paragraph = String::new();
    let mut code: Option<Vec<&str>> = None;
    let finish = |paragraph: &mut String, blocks: &mut Vec<HoverBlock>| {
        if !paragraph.is_empty() {
            blocks.push(HoverBlock::Text(std::mem::take(paragraph).into()));
        }
    };
    for line in markdown.lines() {
        let trimmed = line.trim();
        if let Some(lines) = &mut code {
            if trimmed.starts_with("```") {
                let text = lines.join("\n");
                if !text.trim().is_empty() {
                    blocks.push(HoverBlock::Code(text.trim_end().to_owned().into()));
                }
                code = None;
            } else {
                lines.push(line);
            }
        } else if trimmed.starts_with("```") {
            finish(&mut paragraph, &mut blocks);
            code = Some(Vec::new());
        } else if trimmed.is_empty() {
            finish(&mut paragraph, &mut blocks);
        } else if ["---", "***", "___"].contains(&trimmed) {
            finish(&mut paragraph, &mut blocks);
            if !blocks.is_empty() && blocks.last() != Some(&HoverBlock::Rule) {
                blocks.push(HoverBlock::Rule);
            }
        } else {
            // A list item or heading starts a line of its own. Other lines run on.
            let own_line = trimmed.starts_with(['-', '*', '+', '#'])
                || trimmed.split_once(". ").is_some_and(|(number, _)| {
                    !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
                });
            if !paragraph.is_empty() {
                paragraph.push(if own_line { '\n' } else { ' ' });
            }
            paragraph.push_str(&plain(trimmed));
        }
    }
    if let Some(lines) = code {
        blocks.push(HoverBlock::Code(lines.join("\n").into()));
    }
    finish(&mut paragraph, &mut blocks);
    if blocks.last() == Some(&HoverBlock::Rule) {
        blocks.pop();
    }
    blocks
}

/// A line of markdown without its inline markup. Code shows as written, and a link as its text.
fn plain(line: &str) -> String {
    let line = line.trim_start_matches('#').trim_start();
    let chars: Vec<_> = line.chars().collect();
    let mut plain = String::with_capacity(line.len());
    let mut i = 0;
    while let Some(&c) = chars.get(i) {
        i += 1;
        match c {
            '\\' => {
                plain.extend(chars.get(i));
                i += 1;
            }
            '`' => {
                let run = |at: usize| chars[at..].iter().take_while(|&&c| c == '`').count();
                let ticks = 1 + run(i);
                let start = i + ticks - 1;
                // A span closes at the next run of as many backticks.
                let mut end = start;
                while end < chars.len() && !(chars[end] == '`' && run(end) == ticks) {
                    end += if chars[end] == '`' { run(end) } else { 1 };
                }
                if end < chars.len() {
                    let code: String = chars[start..end].iter().collect();
                    let padded = code.len() > 2 && code.starts_with(' ') && code.ends_with(' ');
                    plain.push_str(if padded {
                        &code[1..code.len() - 1]
                    } else {
                        &code
                    });
                    i = end + ticks;
                } else {
                    plain.extend(&chars[i - 1..start]);
                    i = start;
                }
            }
            '*' | '_' if chars.get(i) == Some(&c) => i += 1,
            // A link shows its text: `[text](target)`.
            '[' => match link(&chars[i..]) {
                Some((text, length)) => {
                    plain.push_str(&self::plain(&text));
                    i += length;
                }
                None => plain.push('['),
            },
            c => plain.push(c),
        }
    }
    plain
}

/// The text of the link `chars` starts with, just after its `[`, and how many characters the
/// rest of the link takes.
fn link(chars: &[char]) -> Option<(String, usize)> {
    let close = chars.iter().position(|&c| c == ']')?;
    if chars.get(close + 1) != Some(&'(') {
        return None;
    }
    let end = close + 1 + chars[close + 1..].iter().position(|&c| c == ')')?;
    Some((chars[..close].iter().collect(), end + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_becomes_code_text_and_rules() {
        let markdown = "\n```rust\nsmoke\n```\n\n---\n\n```rust\npub fn answer() -> i32\n```\n\nReturns **the** answer, see [`Answer`](https://example.com).\nIt never `panics`.\n\n- first\n- second\n---\n";
        assert_eq!(
            blocks(markdown),
            [
                HoverBlock::Code("smoke".into()),
                HoverBlock::Rule,
                HoverBlock::Code("pub fn answer() -> i32".into()),
                HoverBlock::Text("Returns the answer, see Answer. It never panics.".into()),
                HoverBlock::Text("- first\n- second".into()),
            ]
        );
        assert_eq!(
            blocks("Calls `__init__` on a `[u8; 4]`, or ``a `b` c``, in [a] list."),
            [HoverBlock::Text(
                "Calls __init__ on a [u8; 4], or a `b` c, in [a] list.".into()
            )]
        );
        assert_eq!(
            blocks("plain\\_text with 2 * 3"),
            [HoverBlock::Text("plain_text with 2 * 3".into())]
        );
        assert!(blocks("```\n\n```").is_empty());
    }

    #[test]
    fn the_word_under_the_pointer_bounds_where_it_can_move() {
        let text = Rope::from_str("let naïve = 1;\n  x");
        assert_eq!(word_at(&text, 5), 4..10);
        assert_eq!(word_at(&text, 4), 4..10);
        assert_eq!(word_at(&text, 3), 3..4);
        // `ï` is two bytes, so the line ends at 15.
        assert_eq!(word_at(&text, 15), 15..15);
        assert_eq!(word_at(&text, 16), 16..17);
        assert_eq!(word_at(&text, 18), 18..19);
    }

    #[test]
    fn a_problem_with_no_width_covers_the_character_after_it() {
        assert!(covers(&(4..4), 4));
        assert!(!covers(&(4..4), 5));
        assert!(covers(&(4..6), 5));
        assert!(!covers(&(4..6), 6));
    }
}

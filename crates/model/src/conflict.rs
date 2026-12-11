//! The conflicts Git left in a text, found by their marker lines.

use std::ops::Range;

use text::Rope;

/// How long Git makes a marker, unless a repository's `conflict-marker-size` says otherwise.
const MARKER_LEN: usize = 7;

/// One of the texts a conflict holds, by where Git writes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ConflictSide {
    /// Under `<<<<<<<`: the branch that was checked out.
    Ours,
    /// Under `|||||||`: what both sides started from, which only the diff3 style writes. It's
    /// there to read, never to take.
    Base,
    /// Under `=======`: the branch coming in.
    Theirs,
}

impl ConflictSide {
    /// In the order Git writes them.
    const ALL: [ConflictSide; 3] = [ConflictSide::Ours, ConflictSide::Base, ConflictSide::Theirs];
}

/// A conflict, by the lines its markers are on. Each side's lines run from under its marker to
/// the next marker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    start: usize,
    base: Option<usize>,
    middle: usize,
    end: usize,
    ours_label: String,
    base_label: String,
    theirs_label: String,
}

impl Conflict {
    /// Every line of it, markers included.
    pub fn lines(&self) -> Range<usize> {
        self.start..self.end + 1
    }

    /// The line `side`'s marker is on. Only a diff3 conflict has one for the base.
    pub fn marker(&self, side: ConflictSide) -> Option<usize> {
        match side {
            ConflictSide::Ours => Some(self.start),
            ConflictSide::Base => self.base,
            ConflictSide::Theirs => Some(self.middle),
        }
    }

    /// The `>>>>>>>` line that closes it.
    pub fn end(&self) -> usize {
        self.end
    }

    /// The lines of `side`, which may be none.
    pub fn side(&self, side: ConflictSide) -> Range<usize> {
        match side {
            ConflictSide::Ours => self.start + 1..self.base.unwrap_or(self.middle),
            ConflictSide::Base => self.base.map_or(0..0, |base| base + 1..self.middle),
            ConflictSide::Theirs => self.middle + 1..self.end,
        }
    }

    /// What Git calls `side` on its marker, such as `HEAD` or a branch's name. Empty when the
    /// marker names nothing.
    pub fn label(&self, side: ConflictSide) -> &str {
        match side {
            ConflictSide::Ours => &self.ours_label,
            ConflictSide::Base => &self.base_label,
            ConflictSide::Theirs => &self.theirs_label,
        }
    }

    /// Which side `line` belongs to, if it's one of a side's lines and not a marker.
    pub fn side_of(&self, line: usize) -> Option<ConflictSide> {
        ConflictSide::ALL
            .into_iter()
            .find(|side| self.side(*side).contains(&line))
    }

    /// Which side's marker is on `line`, if one is.
    pub fn marker_of(&self, line: usize) -> Option<ConflictSide> {
        ConflictSide::ALL
            .into_iter()
            .find(|side| self.marker(*side) == Some(line))
    }
}

/// The conflicts in `text`, from the top. Markers that don't make a whole conflict are left as
/// the text they are.
pub fn conflicts(text: &Rope) -> Vec<Conflict> {
    /// A conflict whose closing marker hasn't come yet.
    struct Open {
        start: usize,
        ours_label: String,
        base: Option<(usize, String)>,
        middle: Option<usize>,
    }

    let mut found = Vec::new();
    let mut open: Option<Open> = None;
    for (index, line) in text.lines().enumerate() {
        let Some(kind) = marker(line.bytes()) else {
            continue;
        };
        let label = line.byte_slice(MARKER_LEN..).to_string().trim().to_owned();
        match (kind, &mut open) {
            (b'<', _) => {
                open = Some(Open {
                    start: index,
                    ours_label: label,
                    base: None,
                    middle: None,
                });
            }
            (b'|', Some(open)) if open.base.is_none() && open.middle.is_none() => {
                open.base = Some((index, label));
            }
            (b'=', Some(open)) if open.middle.is_none() => open.middle = Some(index),
            (
                b'>',
                Some(Open {
                    middle: Some(middle),
                    ..
                }),
            ) => {
                let middle = *middle;
                let Open {
                    start,
                    ours_label,
                    base,
                    ..
                } = open.take().expect("matched as open");
                let (base, base_label) = base.unzip();
                found.push(Conflict {
                    start,
                    base,
                    middle,
                    end: index,
                    ours_label,
                    base_label: base_label.unwrap_or_default(),
                    theirs_label: label,
                });
            }
            _ => {}
        }
    }
    found
}

/// `text` with each conflict replaced by its `side`'s lines, as taking that side everywhere
/// leaves it.
pub fn taking(text: &Rope, side: ConflictSide) -> String {
    let lines = |lines: Range<usize>| {
        text.byte_slice(text.line_to_byte(lines.start)..text.line_to_byte(lines.end))
    };
    let mut taken = String::with_capacity(text.len_bytes());
    let mut next = 0;
    for conflict in conflicts(text) {
        taken.extend(lines(next..conflict.lines().start).chunks());
        taken.extend(lines(conflict.side(side)).chunks());
        next = conflict.lines().end;
    }
    taken.extend(lines(next..text.len_lines()).chunks());
    taken
}

/// The character a marker line repeats, if `line` is one's bytes: the character seven times, then
/// the line's end or a space before a name.
fn marker(mut line: impl Iterator<Item = u8>) -> Option<u8> {
    let kind = line.next().filter(|byte| b"<|=>".contains(byte))?;
    let repeats = line.by_ref().take(MARKER_LEN - 1);
    let whole = repeats.filter(|byte| *byte == kind).count() == MARKER_LEN - 1;
    let ends = line.next().is_none_or(|byte| byte.is_ascii_whitespace());
    (whole && ends).then_some(kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str) -> Vec<Conflict> {
        conflicts(&Rope::from_str(text))
    }

    #[test]
    fn a_conflict_has_a_side_under_each_marker() {
        let found = found("a\n<<<<<<< HEAD\nours\n=======\ntheirs\nmore\n>>>>>>> master\nb\n");
        let [conflict] = found.as_slice() else {
            panic!("expected one conflict, found {found:?}");
        };
        assert_eq!(conflict.lines(), 1..7);
        assert_eq!(conflict.side(ConflictSide::Ours), 2..3);
        assert_eq!(conflict.side(ConflictSide::Theirs), 4..6);
        assert!(conflict.side(ConflictSide::Base).is_empty());
        assert_eq!(conflict.label(ConflictSide::Ours), "HEAD");
        assert_eq!(conflict.label(ConflictSide::Theirs), "master");
        assert_eq!(conflict.side_of(5), Some(ConflictSide::Theirs));
        assert_eq!(conflict.side_of(3), None);
        assert_eq!(conflict.marker_of(3), Some(ConflictSide::Theirs));
        assert_eq!(conflict.marker_of(6), None);
    }

    #[test]
    fn the_diff3_style_adds_what_both_started_from() {
        let found = found("<<<<<<< HEAD\no\n||||||| 1d0c7be\nb\n=======\nt\n>>>>>>> side");
        assert_eq!(found[0].marker(ConflictSide::Base), Some(2));
        assert_eq!(found[0].side(ConflictSide::Ours), 1..2);
        assert_eq!(found[0].side(ConflictSide::Base), 3..4);
        assert_eq!(found[0].label(ConflictSide::Base), "1d0c7be");
        assert_eq!(found[0].end(), 6);
    }

    #[test]
    fn a_side_can_be_empty_and_line_endings_can_be_crlf() {
        let found = found("<<<<<<< HEAD\r\n=======\r\ntheirs\r\n>>>>>>> side\r\n");
        assert!(found[0].side(ConflictSide::Ours).is_empty());
        assert_eq!(found[0].side(ConflictSide::Theirs), 2..3);
        assert_eq!(found[0].label(ConflictSide::Theirs), "side");
    }

    #[test]
    fn markers_that_dont_make_a_conflict_are_text() {
        // A Markdown heading's underline, a marker with no end, and longer or indented runs.
        assert!(found("Title\n=======\ntext\n").is_empty());
        assert!(found("<<<<<<< HEAD\nours\n=======\ntheirs\n").is_empty());
        assert!(found("<<<<<<<< HEAD\n=======\n>>>>>>> side\n").is_empty());
        assert!(found(" <<<<<<< HEAD\n=======\n>>>>>>> side\n").is_empty());
        assert!(found(">>>>>>> side\n=======\n<<<<<<< HEAD\n").is_empty());
    }

    #[test]
    fn an_underline_inside_theirs_stays_in_it() {
        let found = found("<<<<<<< HEAD\nours\n=======\nTitle\n=======\n>>>>>>> side\n");
        assert_eq!(found[0].side(ConflictSide::Theirs), 3..5);
    }

    #[test]
    fn taking_a_side_leaves_its_lines_where_each_conflict_was() {
        let text = Rope::from_str("a\n<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> side\nb");
        assert_eq!(taking(&text, ConflictSide::Ours), "a\nours\nb");
        assert_eq!(taking(&text, ConflictSide::Theirs), "a\ntheirs\nb");
        assert_eq!(
            taking(&Rope::from_str("plain\n"), ConflictSide::Ours),
            "plain\n"
        );
    }

    #[test]
    fn each_conflict_is_found() {
        let one = "<<<<<<< HEAD\na\n=======\nb\n>>>>>>> side\n";
        let found = found(&format!("{one}between\n{one}"));
        assert_eq!(
            found.iter().map(Conflict::lines).collect::<Vec<_>>(),
            [0..5, 6..11]
        );
    }
}

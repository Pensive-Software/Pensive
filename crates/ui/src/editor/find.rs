//! Find in the editor's file: the query, where it matches, and the field that floats over the code
//! and steps through the matches.

use std::ops::Range;

use components::{Icon, IconButton, IconName};
use gpui::{
    App, Context, Entity, Focusable, IntoElement, SharedString, Subscription, Window, div,
    prelude::*,
};
use model::Rope;
use theme::{ActiveTheme, HAIRLINE, IconSize, Shadow, Typeset, dp};

use super::{
    Editor,
    keys::{CloseFind, FIND_CONTEXT, FindNext, FindPrevious, OpenFind},
};
use crate::{
    text_editing::TextEditing,
    text_input::{Changed, TextInput},
    view_callback,
};

/// The open find field and what its query matches.
pub(super) struct Find {
    input: Entity<TextInput>,
    /// Where the query is in the text, in order.
    matches: Vec<Range<usize>>,
    /// Where typing a query looks on from: the cursor when the field opened, or the match last
    /// stepped to.
    origin: usize,
    _typed: Subscription,
}

/// Where `query` is in `text`, in order and apart. Capitals in the text match a query that has
/// none, and a query with one matches only as it's written.
fn matches(text: &Rope, query: &str) -> Vec<Range<usize>> {
    if query.is_empty() {
        return Vec::new();
    }
    let mut text = text.to_string();
    if !query.chars().any(char::is_uppercase) {
        // Only ASCII, which keeps every byte where it was.
        text.make_ascii_lowercase();
    }
    let found = text.match_indices(query);
    found.map(|(start, _)| start..start + query.len()).collect()
}

/// The match to step to from a selection of `selected`: the next one after it, or the one before
/// it, going around at either end.
fn step(matches: &[Range<usize>], selected: &Range<usize>, forward: bool) -> Option<Range<usize>> {
    let found = if forward {
        let after = matches.iter().find(|found| found.start >= selected.end);
        // A cursor that sits at a match's start hasn't been on it yet.
        let here = matches
            .iter()
            .find(|found| selected.is_empty() && found.start == selected.start);
        here.or(after).or(matches.first())
    } else {
        let before = matches
            .iter()
            .rev()
            .find(|found| found.end <= selected.start);
        before.or(matches.last())
    };
    found.cloned()
}

impl Editor {
    /// Opens the find field on the selected text, or on the query it had, and focuses it with
    /// the query selected to type over.
    pub(super) fn open_find(&mut self, _: &OpenFind, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.text(cx) else {
            return;
        };
        let selected = text.byte_slice(self.selection.range.clone()).to_string();
        let origin = self.selection.range.start;
        let find = self.find.get_or_insert_with(|| {
            let input = cx.new(|cx| {
                let mut input = TextInput::new(cx);
                input.set_placeholder("Find", cx);
                input
            });
            Find {
                _typed: cx.subscribe(&input, |editor, _, _: &Changed, cx| editor.find_typed(cx)),
                input,
                matches: Vec::new(),
                origin,
            }
        });
        find.origin = origin;
        let input = find.input.clone();
        input.update(cx, |input, cx| {
            if !selected.is_empty() && !selected.contains('\n') {
                input.set_text(selected, cx);
            }
            input.select_all(window, cx);
        });
        window.focus(&input.focus_handle(cx), cx);
        cx.notify();
    }

    /// Closes the find field and goes back to the text, with the match still selected. Without
    /// an open field, Escape is someone else's.
    pub(super) fn close_find(
        &mut self,
        _: &CloseFind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.find.take().is_none() {
            return cx.propagate();
        }
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(super) fn find_next(&mut self, _: &FindNext, _: &mut Window, cx: &mut Context<Self>) {
        self.find_step(true, cx);
    }

    pub(super) fn find_previous(
        &mut self,
        _: &FindPrevious,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.find_step(false, cx);
    }

    fn find_step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(find) = &mut self.find else {
            return;
        };
        if let Some(found) = step(&find.matches, &self.selection.range, forward) {
            find.origin = found.start;
            self.select_match(found, cx);
        }
    }

    /// Searches for the query as it's typed, and selects its first match from where the search
    /// started.
    fn find_typed(&mut self, cx: &mut Context<Self>) {
        self.search(cx);
        let Some(find) = &self.find else {
            return;
        };
        let from = find.origin..find.origin;
        if let Some(found) = step(&find.matches, &from, true) {
            self.select_match(found, cx);
        }
    }

    /// Finds the query's matches again, as the text changing under an open field needs.
    pub(super) fn search(&mut self, cx: &mut Context<Self>) {
        let Some(find) = &self.find else {
            return;
        };
        let query = find.input.read(cx).text().clone();
        let text = self.text(cx);
        let found = text.map(|text| {
            let mut found = matches(text, &query);
            // A match in a conflict's line that doesn't show has nothing to select.
            found.retain(|found| !self.reaches_marker(found, cx));
            found
        });
        let end = text.map_or(0, Rope::len_bytes);
        if let Some(find) = &mut self.find {
            find.matches = found.unwrap_or_default();
            find.origin = find.origin.min(end);
        }
        cx.notify();
    }

    /// Selects `found` and scrolls to it, opening a fold over it.
    fn select_match(&mut self, found: Range<usize>, cx: &mut Context<Self>) {
        self.selection.select(found);
        self.goal_column = None;
        self.cursor_moved(cx);
    }

    /// Opens the find field on `query`, as typing it there does.
    #[cfg(feature = "mocks")]
    pub(super) fn find_text(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open_find(&OpenFind, window, cx);
        if let Some(find) = &self.find {
            let input = find.input.clone();
            input.update(cx, |input, cx| input.set_text(query.to_string(), cx));
        }
    }

    /// Which match is selected and how many there are, as the field says it.
    pub(super) fn find_count(&self, find: &Find, cx: &App) -> Option<SharedString> {
        if find.input.read(cx).text().is_empty() {
            return None;
        }
        let count = find.matches.len();
        let selected = &self.selection.range;
        let current = find.matches.iter().position(|found| found == selected);
        Some(match (current, count) {
            (_, 0) => "No matches".into(),
            (Some(current), _) => format!("{} of {count}", current + 1).into(),
            (None, 1) => "1 match".into(),
            (None, _) => format!("{count} matches").into(),
        })
    }

    /// The find field, floating over the code's top right corner, when it's open.
    pub(super) fn find_field(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let find = self.find.as_ref()?;
        let theme = cx.theme();
        let colors = &theme.colors;
        let density = cx.density();
        let button = |id: &'static str, icon| IconButton::new(id, icon).size(dp(22.));
        Some(
            div()
                .id("find")
                .key_context(FIND_CONTEXT)
                .on_action(cx.listener(Self::open_find))
                .on_action(cx.listener(Self::find_next))
                .on_action(cx.listener(Self::find_previous))
                .on_action(cx.listener(Self::close_find))
                .occlude()
                .absolute()
                .top(dp(8.))
                .right(dp(16.))
                .w(dp(320.))
                .h(density.row_height + dp(4.))
                .flex()
                .items_center()
                .gap(dp(7.))
                .pl(dp(10.))
                .pr(dp(6.))
                .rounded(density.radius_lg)
                .border_1()
                .border_color(colors.border)
                .bg(colors.surface_raised)
                .shadow(Shadow::Medium.layers(cx))
                .font_family(theme.fonts.ui.clone())
                .typeset(density.body)
                .text_color(colors.text_strong)
                .child(
                    Icon::new(IconName::Search)
                        .size(IconSize::Medium)
                        .color(colors.text_faint),
                )
                .child(div().flex_1().min_w_0().child(find.input.clone()))
                .children(self.find_count(find, cx).map(|count| {
                    div()
                        .flex_none()
                        .typeset(density.small)
                        .text_color(colors.text_faint)
                        .child(count)
                }))
                .child(div().flex_none().w(HAIRLINE).h(dp(14.)).bg(colors.border))
                .child(
                    button("find-previous", IconName::ChevronUp)
                        .tooltip("Previous match")
                        .on_click(view_callback(cx, |editor: &mut Self, _, cx| {
                            editor.find_step(false, cx)
                        })),
                )
                .child(
                    button("find-next", IconName::ChevronDown)
                        .tooltip("Next match")
                        .on_click(view_callback(cx, |editor: &mut Self, _, cx| {
                            editor.find_step(true, cx)
                        })),
                )
                .child(
                    button("find-close", IconName::X)
                        .tooltip("Close")
                        .on_click(view_callback(cx, |editor: &mut Self, window, cx| {
                            editor.close_find(&CloseFind, window, cx)
                        })),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_query_without_capitals_matches_any_case_and_one_with_them_only_its_own() {
        let text = Rope::from_str("Row row ROW é Row");
        assert_eq!(matches(&text, "row"), [0..3, 4..7, 8..11, 15..18]);
        assert_eq!(matches(&text, "Row"), [0..3, 15..18]);
        assert!(matches(&text, "").is_empty());
        // Matches don't overlap.
        assert_eq!(matches(&Rope::from_str("aaaa"), "aa"), [0..2, 2..4]);
    }

    #[test]
    fn stepping_goes_around_at_both_ends() {
        let matches = [2..4, 8..10, 20..22];
        assert_eq!(step(&matches, &(2..4), true), Some(8..10));
        assert_eq!(step(&matches, &(20..22), true), Some(2..4));
        assert_eq!(step(&matches, &(2..4), false), Some(20..22));
        assert_eq!(step(&matches, &(8..10), false), Some(2..4));
        // A bare cursor at a match's start takes that match, and one inside it the next.
        assert_eq!(step(&matches, &(8..8), true), Some(8..10));
        assert_eq!(step(&matches, &(9..9), true), Some(20..22));
        assert_eq!(step(&[], &(0..0), true), None);
    }
}

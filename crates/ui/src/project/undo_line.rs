//! The line on the timeline that says what a change took away and offers Undo for a while.

use components::{Button, ButtonStyle, FadeText, Icon, IconName, ListRow};
use gpui::{AnyElement, Context, ElementId, SharedString, div, prelude::*};
use theme::{ActiveTheme, IconSize, Typeset};

use super::ProjectView;
use crate::view_callback;

/// What a line says, and what its Undo does.
pub(super) struct UndoLine<Hold, Undo> {
    /// Tells its lines apart, and names its Undo for tests, as `undo-<kind>`.
    pub kind: &'static str,
    pub id: SharedString,
    pub icon: IconName,
    /// What happened, such as Discarded.
    pub done: &'static str,
    /// What it happened to, such as a file's name.
    pub what: SharedString,
    /// Called as the pointer comes onto the line and leaves it, to keep the offer from ending
    /// meanwhile.
    pub hold: Hold,
    pub undo: Undo,
}

impl ProjectView {
    pub(super) fn undo_line<Hold, Undo>(
        &self,
        line: UndoLine<Hold, Undo>,
        cx: &mut Context<Self>,
    ) -> AnyElement
    where
        Hold: Fn(&mut Self, bool, &mut Context<Self>) + 'static,
        Undo: Fn(&mut Self, &mut Context<Self>) + 'static,
    {
        let colors = &cx.theme().colors;
        let density = cx.density();
        let UndoLine {
            kind,
            id,
            hold,
            undo,
            ..
        } = line;
        div()
            .id(ElementId::Name(format!("{kind}-{id}").into()))
            .flex()
            .flex_none()
            .items_center()
            .h(density.row_height)
            .px_2()
            .typeset(density.body)
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| hold(this, *hovered, cx)))
            .child(
                // As wide as a row's status ring, so the words line up with the files' names.
                div().flex().flex_none().w(ListRow::step(density)).child(
                    div()
                        .flex()
                        .justify_center()
                        .w(density.row_height / 2.)
                        .child(
                            Icon::new(line.icon)
                                .size(IconSize::Small)
                                .color(colors.text_faint),
                        ),
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(
                        div()
                            .flex_none()
                            .text_color(colors.text_faint)
                            .child(line.done),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(colors.text_muted)
                            .child(FadeText::new(line.what)),
                    ),
            )
            .child(
                div().debug_selector(move || format!("undo-{kind}")).child(
                    Button::new(ElementId::Name(format!("undo-{kind}-{id}").into()), "Undo")
                        .style(ButtonStyle::Outline)
                        .small()
                        .on_click(view_callback(cx, move |this: &mut Self, _, cx| {
                            undo(this, cx)
                        })),
                ),
            )
            .into_any_element()
    }
}

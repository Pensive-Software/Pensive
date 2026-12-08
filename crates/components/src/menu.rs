//! A raised list of options that asks to close on a click outside it. A dropdown's opens under the
//! control that owns it, with a check on the current option, and a context menu's opens at the
//! pointer.

use gpui::{
    AnyElement, App, ClickEvent, Div, ElementId, FocusHandle, SharedString, Stateful, Window,
    anchored, deferred, div, prelude::*,
};
use theme::{ActiveTheme, Dp, IconSize, Shadow, Typeset, dp};

use crate::{Callback, Icon, IconName};

/// The key context of a menu, which has it while it's focused. Its owner binds the keys.
pub const MENU_CONTEXT: &str = "Menu";

/// Wide enough for a dropdown's options and the controls that open it to line up.
pub(crate) const MIN_WIDTH: Dp = dp(160.);
/// Past this, an option's trailing text fades out.
const MAX_WIDTH: Dp = dp(320.);
const CHECK: IconSize = IconSize::Medium;

/// How a menu shows while it's open. The view that opens it decides both, and a mock sets them
/// without input.
#[derive(Clone, Default)]
pub struct Opened {
    /// Focused while it's open, so its owner's key bindings reach it first. A mock has none.
    pub focus: Option<FocusHandle>,
    /// The row filled as if the pointer were on it.
    pub highlighted: Option<usize>,
}

impl Opened {
    /// Open with the row at `highlighted` filled and no focus, as a mock shows it.
    pub fn highlighting(highlighted: Option<usize>) -> Self {
        Self {
            focus: None,
            highlighted,
        }
    }
}

/// The menu under its control, which must be `relative`. `on_close` runs on a click outside.
pub(crate) fn menu(
    rows: impl IntoIterator<Item = AnyElement>,
    focus: Option<FocusHandle>,
    on_close: Option<Callback<()>>,
    cx: &App,
) -> impl IntoElement {
    div().absolute().top_full().left_0().mt_1().child(
        deferred(
            anchored()
                .snap_to_window()
                .child(menu_surface(rows, focus, on_close, cx)),
        )
        .priority(1),
    )
}

/// The raised box a menu's rows sit in, wherever it's placed, holding `focus` while it's open.
/// `on_close` runs on a click outside.
pub(crate) fn menu_surface(
    rows: impl IntoIterator<Item = AnyElement>,
    focus: Option<FocusHandle>,
    on_close: Option<Callback<()>>,
    cx: &App,
) -> Stateful<Div> {
    let colors = &cx.theme().colors;
    let density = cx.density();
    div()
        .id("menu")
        .occlude()
        .min_w(MIN_WIDTH)
        .max_w(MAX_WIDTH)
        .p_1()
        .rounded(density.radius_lg)
        .border_1()
        .border_color(colors.border)
        .bg(colors.surface_raised)
        .shadow(Shadow::Medium.layers(cx))
        .typeset(density.body)
        .children(rows)
        .key_context(MENU_CONTEXT)
        .when_some(focus, |surface, focus| surface.track_focus(&focus))
        .on_mouse_down_out(move |_, window, cx| {
            if let Some(on_close) = &on_close {
                on_close((), window, cx)
            }
        })
}

/// A click on a row: `on_pick` with `value`, then `on_close`.
pub(crate) fn pick<T: Clone + 'static>(
    value: T,
    on_pick: &Option<Callback<T>>,
    on_close: &Option<Callback<()>>,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let on_pick = on_pick.clone();
    let on_close = on_close.clone();
    move |_, window, cx| {
        cx.stop_propagation();
        if let Some(on_pick) = &on_pick {
            on_pick(value.clone(), window, cx)
        }
        if let Some(on_close) = &on_close {
            on_close((), window, cx)
        }
    }
}

/// What leads an option, in a column of its own so the labels line up.
pub(crate) enum Leading {
    /// The current option, drawn in `text_strong`.
    Check,
    Blank,
    /// An action rather than a value, such as editing the options.
    Icon(IconName),
}

/// One option: its leading mark, then whatever the caller adds after it.
pub(crate) fn menu_row(
    id: impl Into<ElementId>,
    leading: Leading,
    hovered: bool,
    cx: &App,
) -> Stateful<Div> {
    let colors = &cx.theme().colors;
    let density = cx.density();
    div()
        .id(id)
        .flex()
        .items_center()
        .gap_2()
        .h(density.row_height)
        .px_2()
        .rounded(density.radius_sm)
        .whitespace_nowrap()
        .text_color(match leading {
            Leading::Check => colors.text_strong,
            _ => colors.text,
        })
        .when(hovered, |row| row.bg(colors.surface_selected))
        .hover(|row| row.bg(colors.surface_selected))
        .child(match leading {
            Leading::Check => Icon::new(IconName::Check)
                .size(CHECK)
                .color(colors.text_strong)
                .into_any_element(),
            Leading::Blank => div()
                .flex_none()
                .size(density.icon(CHECK))
                .into_any_element(),
            Leading::Icon(icon) => Icon::new(icon)
                .size(CHECK)
                .color(colors.text_faint)
                .into_any_element(),
        })
}

/// Names the options under it, such as Saved.
pub(crate) fn menu_section(name: impl Into<SharedString>, cx: &App) -> AnyElement {
    let colors = &cx.theme().colors;
    let density = cx.density();
    div()
        .pt_1p5()
        .pb_0p5()
        .px_2()
        .typeset(density.label)
        .text_color(colors.text_faint)
        .child(name.into())
        .into_any_element()
}

/// A line between groups of options, edge to edge.
pub(crate) fn menu_divider(cx: &App) -> AnyElement {
    div()
        .h(theme::HAIRLINE)
        .my_1()
        .mx_neg_1()
        .bg(cx.theme().colors.border_subtle)
        .into_any_element()
}

//! The box a dialog's content sits in, with what it asks at the top: an icon, the question, and
//! what it's about.

use gpui::{App, Div, ElementId, SharedString, Stateful, div, prelude::*};
use theme::{ActiveTheme, ColorRole, Dp, IconSize, Shadow, Typeset, dp};

use crate::{FadeText, Icon, IconName};

const WIDTH: Dp = dp(460.);

/// A dialog that asks `title` about `subject`, which shows in the code font, such as a path.
/// What it says and its buttons go in as children.
pub(crate) fn dialog(
    id: ElementId,
    icon: IconName,
    icon_color: ColorRole,
    title: &'static str,
    subject: SharedString,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let colors = &theme.colors;
    let density = cx.density();
    let tile = density.row_height + dp(6.);
    div()
        .id(id)
        .occlude()
        .flex()
        .flex_col()
        .gap_4()
        .w(WIDTH)
        .p_5()
        .rounded(density.radius_lg)
        .border_1()
        .border_color(colors.border)
        .bg(colors.surface_panel)
        .shadow(Shadow::Large.layers(cx))
        .font_family(theme.fonts.ui.clone())
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(tile)
                        .rounded(density.radius_md)
                        .bg(colors.surface_raised)
                        .child(
                            Icon::new(icon)
                                .size(IconSize::XLarge)
                                .color(icon_color(colors)),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .typeset(density.title)
                                .text_color(colors.text_strong)
                                .child(title),
                        )
                        .child(
                            div()
                                .font_family(theme.fonts.code.clone())
                                .typeset(density.small)
                                .text_color(colors.text_faint)
                                .child(FadeText::new(subject)),
                        ),
                ),
        )
}

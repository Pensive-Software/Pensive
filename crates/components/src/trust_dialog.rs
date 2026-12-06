//! The dialog that asks whether to trust a repository: what waits for trust, what works
//! without it, and the two answers.

use gpui::{App, ElementId, SharedString, Window, div, prelude::*, relative};
use theme::{ActiveTheme, Dp, IconSize, Shadow, Typeset, dp};

use crate::{Button, ButtonStyle, Callback, FadeText, Icon, IconName, callback, child_id};

const WIDTH: Dp = dp(460.);

#[derive(IntoElement)]
pub struct TrustDialog {
    id: ElementId,
    path: SharedString,
    not_now_keys: Option<SharedString>,
    on_trust: Option<Callback<()>>,
    on_not_now: Option<Callback<()>>,
}

impl TrustDialog {
    /// Asks about the repository at `path`, as the user would write it, such as
    /// `~/Projects/pensive`.
    pub fn new(id: impl Into<ElementId>, path: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            path: path.into(),
            not_now_keys: None,
            on_trust: None,
            on_not_now: None,
        }
    }

    /// The keys that answer Not now, shown on its button.
    pub fn not_now_keys(mut self, keys: Option<SharedString>) -> Self {
        self.not_now_keys = keys;
        self
    }

    pub fn on_trust(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_trust = Some(callback(handler));
        self
    }

    pub fn on_not_now(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_not_now = Some(callback(handler));
        self
    }
}

impl RenderOnce for TrustDialog {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let colors = &theme.colors;
        let density = cx.density();
        let tile = density.row_height + dp(6.);
        let item = |icon: IconName, label: &'static str| {
            div()
                .flex()
                .items_start()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .h(density.small.line_height)
                        .child(
                            Icon::new(icon)
                                .size(IconSize::Small)
                                .color(colors.text_faint),
                        ),
                )
                .child(div().flex_1().min_w_0().child(label))
        };
        let list = |heading: &'static str, items: &[(IconName, &'static str)]| {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .flex_basis(relative(0.))
                .min_w_0()
                .gap_1p5()
                .px_3()
                .py_2p5()
                .child(
                    div()
                        .typeset(density.label)
                        .text_color(colors.text_faint)
                        .child(heading),
                )
                .children(items.iter().map(|&(icon, label)| item(icon, label)))
        };
        let not_now = Button::new(child_id(&self.id, "not-now"), "Not now");
        let not_now = match self.not_now_keys {
            Some(keys) => not_now.shortcut(keys),
            None => not_now,
        };
        let not_now = match self.on_not_now {
            Some(handler) => not_now.on_click(move |window, cx| handler((), window, cx)),
            None => not_now,
        };
        let trust = Button::new(child_id(&self.id, "trust"), "Trust repository")
            .style(ButtonStyle::Primary);
        let trust = match self.on_trust {
            Some(handler) => trust.on_click(move |window, cx| handler((), window, cx)),
            None => trust,
        };

        div()
            .id(self.id)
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
                                Icon::new(IconName::FolderGit2)
                                    .size(IconSize::XLarge)
                                    .color(colors.text_strong),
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
                                    .child("Trust this repository?"),
                            )
                            .child(
                                div()
                                    .font_family(theme.fonts.code.clone())
                                    .typeset(density.small)
                                    .text_color(colors.text_faint)
                                    .child(FadeText::new(self.path)),
                            ),
                    ),
            )
            .child(
                div()
                    .typeset(density.small)
                    .text_color(colors.text_muted)
                    .child(
                        "Language servers, Run commands and Git hooks can run code from the \
                         repository, such as build scripts and macros. Trust it if you know \
                         where it came from.",
                    ),
            )
            .child(
                div()
                    .flex()
                    .rounded(density.radius_md)
                    .border_1()
                    .border_color(colors.border_subtle)
                    .typeset(density.small)
                    .text_color(colors.text_muted)
                    .child(list(
                        "Waits for trust",
                        &[
                            (IconName::Minus, "Types, problems and go to definition"),
                            (IconName::Minus, "Run configurations"),
                            (IconName::Minus, "Committing, staging and syncing"),
                        ],
                    ))
                    .child(div().w(theme::HAIRLINE).bg(colors.border_subtle))
                    .child(list(
                        "Works now",
                        &[
                            (IconName::Check, "Reading changes"),
                            (IconName::Check, "Syntax colors"),
                        ],
                    )),
            )
            .child(
                div().flex().justify_end().gap_2().child(not_now).child(
                    div()
                        .debug_selector(|| "trust-repository".into())
                        .child(trust),
                ),
            )
    }
}

#[cfg(feature = "mocks")]
pub(crate) fn mocks() -> Vec<mock::Mock> {
    vec![
        mock::Mock::component("trust_dialog", "gallery", || {
            crate::Gallery::new("TrustDialog")
                .section(
                    "Asking",
                    [
                        (
                            "With the key for Not now",
                            TrustDialog::new("trust", "~/Projects/pensive")
                                .not_now_keys(Some("Esc".into()))
                                .into_any_element(),
                        ),
                        (
                            "A long path",
                            TrustDialog::new(
                                "long",
                                "~/code/clients/northwind/infrastructure/terraform-modules",
                            )
                            .into_any_element(),
                        ),
                    ],
                )
                .into_any_element()
        })
        .size(1120., 450.),
    ]
}

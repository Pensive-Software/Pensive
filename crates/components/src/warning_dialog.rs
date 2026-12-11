//! The dialog that warns before something that's hard to take back: what's about to happen, why
//! to think twice, and the two answers.

use gpui::{App, ElementId, SharedString, Window, div, prelude::*};
use theme::{ActiveTheme, Typeset};

use crate::{Button, ButtonStyle, Callback, IconName, callback, child_id, dialog::dialog};

#[derive(IntoElement)]
pub struct WarningDialog {
    id: ElementId,
    title: &'static str,
    subject: SharedString,
    text: SharedString,
    confirm: &'static str,
    cancel_keys: Option<SharedString>,
    on_confirm: Option<Callback<()>>,
    on_cancel: Option<Callback<()>>,
}

impl WarningDialog {
    /// Asks `title` about `subject`, which shows in the code font, and says why in `text`. The
    /// button that goes ahead says `confirm`.
    pub fn new(
        id: impl Into<ElementId>,
        title: &'static str,
        subject: impl Into<SharedString>,
        text: impl Into<SharedString>,
        confirm: &'static str,
    ) -> Self {
        Self {
            id: id.into(),
            title,
            subject: subject.into(),
            text: text.into(),
            confirm,
            cancel_keys: None,
            on_confirm: None,
            on_cancel: None,
        }
    }

    /// The keys that cancel, shown on Cancel.
    pub fn cancel_keys(mut self, keys: Option<SharedString>) -> Self {
        self.cancel_keys = keys;
        self
    }

    pub fn on_confirm(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_confirm = Some(callback(handler));
        self
    }

    pub fn on_cancel(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_cancel = Some(callback(handler));
        self
    }
}

impl RenderOnce for WarningDialog {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = &cx.theme().colors;
        let density = cx.density();
        let cancel = Button::new(child_id(&self.id, "cancel"), "Cancel");
        let cancel = match self.cancel_keys {
            Some(keys) => cancel.shortcut(keys),
            None => cancel,
        };
        let cancel = match self.on_cancel {
            Some(handler) => cancel.on_click(move |window, cx| handler((), window, cx)),
            None => cancel,
        };
        // Outlined, so going ahead is no louder than cancelling.
        let confirm =
            Button::new(child_id(&self.id, "confirm"), self.confirm).style(ButtonStyle::Outline);
        let confirm = match self.on_confirm {
            Some(handler) => confirm.on_click(move |window, cx| handler((), window, cx)),
            None => confirm,
        };
        let warning = |colors: &theme::ThemeColors| colors.diff_modified;
        let icon = IconName::TriangleAlert;
        dialog(self.id, icon, warning, self.title, self.subject, cx)
            .child(
                div()
                    .typeset(density.small)
                    .text_color(colors.text_muted)
                    .child(self.text),
            )
            .child(
                div().flex().justify_end().gap_2().child(cancel).child(
                    div()
                        .debug_selector(|| "confirm-warning".into())
                        .child(confirm),
                ),
            )
    }
}

#[cfg(feature = "mocks")]
pub(crate) fn mocks() -> Vec<mock::Mock> {
    vec![
        mock::Mock::component("warning_dialog", "gallery", || {
            let dialog = |id: &'static str, subject: &'static str| {
                WarningDialog::new(
                    id,
                    "Amend a pushed commit?",
                    subject,
                    "Amending replaces it with a new commit, so origin and this branch will \
                     disagree. The next push has to be a force push, which Tarkka can't do yet, \
                     so it happens in a terminal.",
                    "Amend anyway",
                )
            };
            crate::Gallery::new("WarningDialog")
                .section(
                    "Asking",
                    [
                        (
                            "With the key for Cancel",
                            dialog("keys", "5e35ea9 is on origin/feat/command-palette")
                                .cancel_keys(Some("Esc".into()))
                                .into_any_element(),
                        ),
                        (
                            "A long subject",
                            dialog(
                                "long",
                                "5e35ea9 is on upstream/release/2026-12/hotfix-palette-crash-on-open",
                            )
                            .into_any_element(),
                        ),
                    ],
                )
                .into_any_element()
        })
        .size(1120., 330.),
    ]
}

//! A loader icon that turns while work runs, in place of the icon of the control that started it.

use std::time::Duration;

use gpui::{
    Animation, AnimationExt, App, ElementId, Hsla, Transformation, Window, percentage, prelude::*,
    svg,
};
use theme::{ActiveTheme, Dp, IconSize};

use crate::{IconName, icon::Size};

/// How long one turn takes.
const TURN: Duration = Duration::from_millis(900);

#[derive(IntoElement)]
pub struct Spinner {
    id: ElementId,
    size: Size,
    color: Option<Hsla>,
}

impl Spinner {
    /// A small spinner in `text_muted`.
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            size: Size::Density(IconSize::Small),
            color: None,
        }
    }

    /// A size that follows the density.
    pub fn size(mut self, size: IconSize) -> Self {
        self.size = Size::Density(size);
        self
    }

    /// An exact size, for a spinner larger than any icon, such as one that fills a screen.
    pub fn exact_size(mut self, size: Dp) -> Self {
        self.size = Size::Exact(size);
        self
    }

    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }
}

impl RenderOnce for Spinner {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        svg()
            .path(IconName::LoaderCircle.path())
            .size(self.size.resolve(cx))
            .flex_none()
            .text_color(self.color.unwrap_or(cx.theme().colors.text_muted))
            .with_animation(self.id, Animation::new(TURN).repeat(), |icon, delta| {
                icon.with_transformation(Transformation::rotate(percentage(delta)))
            })
    }
}

#[cfg(feature = "mocks")]
pub(crate) fn mocks() -> Vec<mock::Mock> {
    vec![
        mock::Mock::component("spinner", "gallery", || {
            crate::Gallery::new("Spinner")
                .section(
                    "Sizes",
                    [
                        ("Small", Spinner::new("Small").size(IconSize::Small)),
                        ("Medium", Spinner::new("Medium").size(IconSize::Medium)),
                        ("Large", Spinner::new("Large").size(IconSize::Large)),
                        ("Exact 32", Spinner::new("Exact").exact_size(theme::dp(32.))),
                    ]
                    .map(|(label, spinner)| (label, spinner.into_any_element())),
                )
                .into_any_element()
        })
        .size(480., 200.),
    ]
}

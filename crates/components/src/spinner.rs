//! A loader icon that turns while work runs, in place of the icon of the control that started it.

use std::time::Duration;

use gpui::{
    Animation, AnimationExt, App, ElementId, Hsla, Transformation, Window, percentage, prelude::*,
    svg,
};
use theme::{ActiveTheme, IconSize};

use crate::IconName;

/// How long one turn takes.
const TURN: Duration = Duration::from_millis(900);

#[derive(IntoElement)]
pub struct Spinner {
    id: ElementId,
    size: IconSize,
    color: Option<Hsla>,
}

impl Spinner {
    /// A small spinner in `text_muted`.
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            size: IconSize::Small,
            color: None,
        }
    }

    pub fn size(mut self, size: IconSize) -> Self {
        self.size = size;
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
            .size(cx.density().icon(self.size))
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
                        ("Small", IconSize::Small),
                        ("Medium", IconSize::Medium),
                        ("Large", IconSize::Large),
                    ]
                    .map(|(label, size)| {
                        (label, Spinner::new(label).size(size).into_any_element())
                    }),
                )
                .into_any_element()
        })
        .size(480., 200.),
    ]
}

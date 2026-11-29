//! How a tooltip, toast or badge reports how something went: an icon, and an outline tinted with
//! the tone's hue.

use gpui::Hsla;
use theme::{IconSize, ThemeColors};

use crate::{Icon, IconName};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tone {
    #[default]
    Neutral,
    Success,
    Warning,
    Error,
}

impl Tone {
    /// The icon it leads with, and the hue of it and the outline. Neutral has neither.
    pub(crate) fn mark(self, colors: &ThemeColors) -> Option<(IconName, Hsla)> {
        match self {
            Tone::Neutral => None,
            Tone::Success => Some((IconName::Check, colors.diff_added)),
            Tone::Warning => Some((IconName::TriangleAlert, colors.diff_modified)),
            Tone::Error => Some((IconName::CircleX, colors.diff_removed)),
        }
    }

    pub(crate) fn icon(self, size: IconSize, colors: &ThemeColors) -> Option<Icon> {
        self.mark(colors)
            .map(|(name, hue)| Icon::new(name).size(size).color(hue))
    }

    pub(crate) fn outline(self, colors: &ThemeColors) -> Hsla {
        match self {
            Tone::Neutral => colors.border,
            Tone::Success => colors.success_outline,
            Tone::Warning => colors.warning_outline,
            Tone::Error => colors.error_outline,
        }
    }
}

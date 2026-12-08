//! The colors, fonts and sizes that components read, with user themes and the appearance
//! settings.

mod appearance;
mod colors;
mod density;
mod dp;
mod fonts;
mod shadow;
mod theme;
mod theme_file;

use gpui::App;

pub use appearance::{
    APPEARANCE, THEME, ThemeCopy, WindowTheme, apply, copy_of_theme, install, rem_size, reset_zoom,
    set_size, step_zoom, theme_name, use_theme,
};
pub use colors::{ColorRole, Role, SyntaxColors, ThemeColors, faded};
pub use density::{Density, DensityPreset, IconSize, TextRole, TextSize, Typeset};
pub use dp::{CARET, Dp, HAIRLINE, dp};
pub use fonts::{ThemeFonts, ThemeFontsRefinement};
pub use shadow::Shadow;
/// Lists every value of `DensityPreset` and `TextRole`, for galleries.
pub use strum::VariantArray;
use theme::BUILT_IN;
pub use theme::{Theme, UserThemes};
pub use theme_file::{ColorValue, ThemeFile};

/// Loads the bundled fonts, declares the appearance settings, and installs the default theme and
/// density.
pub fn init(cx: &mut App) {
    fonts::load_bundled(cx);
    appearance::declare(cx);
    cx.set_global(Theme::pensive_dark());
    cx.set_global(DensityPreset::Calm.density());
}

/// Reads the theme and density of the window drawing. Implemented for `App`, so every `cx` has
/// it. Between draws they're the last window's to draw, so code that runs then, such as an event
/// handler, asks its own window through [`WindowTheme`].
pub trait ActiveTheme {
    fn theme(&self) -> &Theme;
    fn density(&self) -> &Density;
}

impl ActiveTheme for App {
    fn theme(&self) -> &Theme {
        self.global::<Theme>()
    }

    fn density(&self) -> &Density {
        self.global::<Density>()
    }
}

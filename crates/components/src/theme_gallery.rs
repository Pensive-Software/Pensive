//! The theme's gallery: its palette, every color role, both fonts, and the type scale in each
//! density.

use gpui::{
    AnyElement, App, Hsla, IntoElement, ParentElement, RenderOnce, Rgba, SharedString, Styled,
    Window, div,
};
use mock::Mock;
use theme::{ActiveTheme, DensityPreset, TextRole, Theme, Typeset, UserThemes, VariantArray, dp};

use crate::Gallery;

/// The user theme example from the design canvas, using the other bundled font pair.
const SAMPLE_THEME: &str = r##"
[colors]
text_muted = "#9a9a9a"
diff_removed = "#f0954a"
diff_added = "#3fb8c4"

[syntax]
keyword = "#ffd2a8"

[fonts]
ui = "Geist"
code = "Geist Mono"
"##;

/// The palette's hues in the order the gallery lists them. Other names follow, alphabetically.
const HUES: [&str; 7] = ["red", "orange", "yellow", "green", "cyan", "blue", "purple"];

pub(crate) fn mocks() -> Vec<Mock> {
    let size = |mock: Mock| mock.size(1280., 1900.);
    vec![
        size(Mock::component("theme", "gallery", || {
            ThemeGallery.into_any_element()
        })),
        size(Mock::new("theme", "light", |_, cx| {
            cx.set_global(Theme::pensive_light());
            mock::element_view(cx, || ThemeGallery.into_any_element())
        })),
        size(Mock::new("theme", "paper", |_, cx| {
            cx.set_global(Theme::pensive_paper());
            mock::element_view(cx, || ThemeGallery.into_any_element())
        })),
        size(Mock::new("theme", "override", |_, cx| {
            let mut themes = UserThemes::default();
            themes.load([("sample".into(), SAMPLE_THEME.into())], None);
            cx.set_global(Theme::named("sample", &themes).0);
            mock::element_view(cx, || ThemeGallery.into_any_element())
        })),
    ]
}

#[derive(IntoElement)]
struct ThemeGallery;

impl RenderOnce for ThemeGallery {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let fonts = theme.fonts.clone();
        let border = theme.colors.border_subtle;
        let text = theme.colors.text;
        let roles = theme.colors.roles();

        let (mut grays, mut hues): (Vec<_>, Vec<_>) = theme
            .palette
            .iter()
            .partition(|(name, _)| name.starts_with("gray_"));
        let step = |name: &str| name.trim_start_matches("gray_").parse::<u32>().ok();
        grays.sort_by_key(|(name, _)| step(name));
        hues.sort_by_key(|(name, _)| {
            HUES.iter()
                .position(|hue| *hue == name.as_ref())
                .unwrap_or(HUES.len())
        });
        let palette = |entries: Vec<(&SharedString, &Hsla)>| {
            entries
                .into_iter()
                .map(|(name, color)| (name.clone(), swatch(*color, border, 64.)))
                .collect::<Vec<_>>()
        };
        let mut gallery = Gallery::new(format!("{} · {} + {}", theme.name, fonts.ui, fonts.code))
            .section("Grays", palette(grays))
            .section("Hues", palette(hues));
        for group in roles.chunk_by(|a, b| a.group == b.group) {
            gallery = gallery.section(
                group[0].group,
                group.iter().map(|role| {
                    (
                        format!("{} {}", role.name, hex(role.color)),
                        swatch(role.color, border, 160.),
                    )
                }),
            );
        }
        gallery.matrix(
            "Type",
            TextRole::VARIANTS,
            DensityPreset::VARIANTS,
            |role, preset| {
                let size = preset.density().text(role);
                let font = match role {
                    TextRole::Code => fonts.code.clone(),
                    _ => fonts.ui.clone(),
                };
                div()
                    .font_family(font)
                    .typeset(size)
                    .text_color(text)
                    .child(format!(
                        "{} · {}/{}",
                        sample(role),
                        size.size,
                        size.line_height
                    ))
                    .into_any_element()
            },
        )
    }
}

fn swatch(color: Hsla, border: Hsla, width: f32) -> AnyElement {
    div()
        .w(dp(width))
        .h(dp(40.))
        .rounded(dp(6.))
        .border_1()
        .border_color(border)
        .bg(color)
        .into_any_element()
}

fn sample(role: TextRole) -> &'static str {
    match role {
        TextRole::Heading => "theme-roles",
        TextRole::Title => "crates/theme/src/theme.rs",
        TextRole::Body => "Split Colors into semantic roles",
        TextRole::Small => "3 files changed · 2 hours ago",
        TextRole::Label => "CHANGES",
        TextRole::Code => "surface_raised = \"gray_3\"",
    }
}

fn hex(color: Hsla) -> String {
    let Rgba { r, g, b, a } = color.into();
    let channel = |value: f32| (value * 255.).round() as u8;
    let rgb = format!("#{:02x}{:02x}{:02x}", channel(r), channel(g), channel(b));
    if a < 1. {
        format!("{rgb}{:02x}", channel(a))
    } else {
        rgb
    }
}

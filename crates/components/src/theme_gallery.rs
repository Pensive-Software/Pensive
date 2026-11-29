//! The theme's gallery: every color role, both fonts, and the type scale in each density.

use gpui::{
    AnyElement, App, Hsla, IntoElement, ParentElement, RenderOnce, Rgba, Styled, Window, div,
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

pub(crate) fn mocks() -> Vec<Mock> {
    let size = |mock: Mock| mock.size(1280., 1460.);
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
            themes.load([("sample".into(), SAMPLE_THEME.into())]);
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

        let grays = Theme::pensive_dark().palette;
        let mut gallery = Gallery::new(format!("{} · {} + {}", theme.name, fonts.ui, fonts.code))
            .section(
                "Pensive Dark grays",
                (1..=12).map(|step| {
                    let gray = grays[format!("gray_{step}").as_str()];
                    (format!("gray {step}"), swatch(gray, border, 64.))
                }),
            );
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
        TextRole::Code => "surface_raised: gray(3),",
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

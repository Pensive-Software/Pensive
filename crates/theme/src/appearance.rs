//! The appearance settings, and installing the theme, density and zoom they choose.

use std::collections::HashMap;

use gpui::{App, Global, Pixels, SharedString};
use settings::{AnySetting, Category, Choice, Control, Page, Scope, Setting, Settings};
use strum::VariantArray;

use crate::{BUILT_IN, Density, DensityPreset, Theme, UserThemes, dp, theme::BuiltIn};

pub static APPEARANCE: Category = Category::new("Appearance", "Theme, size and fonts");

pub static THEME: Setting<SharedString> = Setting {
    key: "theme",
    name: "Theme",
    description: "The colors, and the fonts unless they're set below",
    default: SharedString::new_static(BUILT_IN[0].key),
    control: Control::Select(|cx| {
        let path = |key: &str| cx.try_global::<UserThemes>()?.path(key);
        themes(cx)
            .into_iter()
            .map(|theme| {
                let path = path(&theme.key);
                let choice = Choice::new(theme.key.clone(), theme.name);
                match (theme.from, path) {
                    (Origin::PensiveItself, _) => choice,
                    (Origin::User, Some(path)) => {
                        choice.section("Your themes").file_note("Saved in", path)
                    }
                    (Origin::User, None) => choice
                        .section("Your themes")
                        .note(format!("Saved in themes/{}.toml", theme.key)),
                    (Origin::Project(scope, label), path) => {
                        let choice = choice.section(format!("From {label}")).only_in(scope);
                        match path {
                            Some(path) => choice.file_note(format!("From {label}, in"), path),
                            None => choice,
                        }
                    }
                }
            })
            .collect()
    }),
};

pub(crate) static CODE_COLORS: Setting<Option<SharedString>> = Setting {
    key: "code_colors",
    name: "Code colors",
    description: "Syntax colors from another theme. Follows Theme until it's set",
    default: None,
    control: Control::Select(code_colors),
};

/// The file name, without `.toml`, and text of a new theme that extends the one in use, under a
/// name no theme has yet.
pub fn copy_of_theme(cx: &App) -> (String, String) {
    let key = THEME.get(cx);
    let listed = themes(cx);
    let taken =
        |name: &str| listed.iter().any(|theme| theme.key == name) || BuiltIn::find(name).is_some();
    // A project's theme is keyed `<project>/<name>`, and the copy is one of the user's own.
    let base = key.rsplit('/').next().unwrap_or(&key);
    let name = (1..)
        .map(|count| match count {
            1 => format!("{base}-copy"),
            count => format!("{base}-copy-{count}"),
        })
        .find(|name| !taken(name))
        .expect("some count is free");
    let text = format!(
        "# A copy of {}. Set palette entries, roles and fonts here to change it.\nextends = \"{key}\"\n",
        theme_name(cx)
    );
    (name, text)
}

/// The name of the theme the scope reads go through uses.
pub fn theme_name(cx: &App) -> SharedString {
    let key = THEME.get(cx);
    themes(cx)
        .into_iter()
        .find(|theme| theme.key == key)
        .map_or(key, |theme| theme.name)
}

/// Uses the theme called `key`.
pub fn use_theme(key: &str, cx: &mut App) {
    THEME.set(key.to_string().into(), cx);
}

/// A theme the settings can pick: the name `settings.toml` uses, the name the app shows, and where
/// it comes from.
struct Listed {
    key: SharedString,
    name: SharedString,
    from: Origin,
}

enum Origin {
    PensiveItself,
    User,
    /// A project's repository, which only that project can use, and the project's name.
    Project(Scope, SharedString),
}

/// Every theme the scope reads go through can use: the built-in ones, the user's, then the ones its
/// project shares.
fn themes(cx: &App) -> Vec<Listed> {
    let user_themes = cx.try_global::<UserThemes>();
    let built_in = BUILT_IN.iter().map(|built_in| Listed {
        key: built_in.key.into(),
        name: built_in.name.into(),
        from: Origin::PensiveItself,
    });
    let users = user_themes
        .into_iter()
        .flat_map(UserThemes::names)
        .map(|name| Listed {
            key: name.clone(),
            name: name.clone(),
            from: Origin::User,
        });
    let scope = Scope::reading(cx);
    let shared = match scope {
        Scope::Project(project) => user_themes.and_then(|themes| themes.project(project)),
        Scope::Everywhere => None,
    };
    let shared = shared.into_iter().flat_map(|(label, names)| {
        names.into_iter().map(move |key| Listed {
            name: key
                .split_once('/')
                .map_or(key.clone(), |(_, name)| name.to_string().into()),
            key,
            from: Origin::Project(scope, label.clone()),
        })
    });
    built_in.chain(users).chain(shared).collect()
}

/// The themes whose code colors read well on the current theme, then the others, each under
/// what it was made for and with a warning.
fn code_colors(cx: &App) -> Vec<Choice<Option<SharedString>>> {
    let no_user_themes = UserThemes::default();
    let user_themes = cx.try_global::<UserThemes>().unwrap_or(&no_user_themes);
    let colors = &Theme::named(&THEME.get(cx), user_themes).0.colors;
    let mut choices: Vec<_> = themes(cx)
        .into_iter()
        .map(|theme| {
            let code = Theme::named(&theme.key, user_themes).0.colors;
            let choice = Choice::new(Some(theme.key), theme.name);
            let choice = match theme.from {
                Origin::Project(scope, _) => choice.only_in(scope),
                _ => choice,
            };
            if code.syntax.reads_on(colors) {
                return (None, choice);
            }
            let (section, warning) = if code.is_light() == colors.is_light() {
                (
                    "Low contrast on this theme".to_string(),
                    "Contrast might be harmed on this theme".to_string(),
                )
            } else {
                let made_for = if code.is_light() { "light" } else { "dark" };
                (
                    format!("Made for {made_for} themes"),
                    format!("Made for {made_for} themes, so contrast might be harmed"),
                )
            };
            let choice = choice.section(section.clone()).warning(warning);
            (Some(section), choice)
        })
        .collect();
    choices.sort_by(|(a, _), (b, _)| a.cmp(b));
    [Choice::new(None, "From the theme")]
        .into_iter()
        .chain(choices.into_iter().map(|(_, choice)| choice))
        .collect()
}

pub(crate) static DENSITY: Setting<DensityPreset> = Setting {
    key: "density",
    name: "Density",
    description: "Calm has larger text and 30 px rows",
    default: DensityPreset::Calm,
    control: Control::Segmented(|_| {
        DensityPreset::VARIANTS
            .iter()
            .map(|preset| Choice::new(*preset, <&str>::from(preset)))
            .collect()
    }),
};

/// The zoom levels, in percent.
const ZOOM_LEVELS: [u32; 8] = [80, 90, 100, 110, 125, 150, 175, 200];

pub(crate) static ZOOM: Setting<u32> = Setting {
    key: "zoom",
    name: "Zoom",
    description: "Everything in the window. Ctrl = and Ctrl - change it",
    default: 100,
    control: Control::Stepper(|_| {
        ZOOM_LEVELS
            .iter()
            .map(|zoom| Choice::new(*zoom, format!("{zoom}%")))
            .collect()
    }),
};

/// Code sizes in pixels at 100% zoom. Unset follows Density, so it's the choice at Density's size,
/// and a file can still name that size.
pub(crate) static CODE_SIZE: Setting<Option<u32>> = Setting {
    key: "code_size",
    name: "Code size",
    description: "Code and diffs at 100% zoom. Follows Density until it's set",
    default: None,
    control: Control::Stepper(|cx| {
        let from_density = DENSITY.get(cx).density().code.size.0 as u32;
        (10..=24)
            .map(|size| {
                let label = format!("{size} px");
                if size == from_density {
                    Choice::new(None, label).also(Some(size))
                } else {
                    Choice::new(Some(size), label)
                }
            })
            .collect()
    }),
};

pub(crate) static UI_FONT: Setting<Option<SharedString>> = Setting {
    key: "fonts.ui",
    name: "Interface font",
    description: "Menus, labels and body text",
    default: None,
    control: Control::Select(|_| fonts(["Inter", "Geist"])),
};

pub(crate) static CODE_FONT: Setting<Option<SharedString>> = Setting {
    key: "fonts.code",
    name: "Code font",
    description: "Code and diffs",
    default: None,
    control: Control::Select(|_| fonts(["JetBrains Mono", "Geist Mono"])),
};

/// The theme's font, then the bundled ones. Any installed font works when written in the file.
fn fonts(bundled: [&'static str; 2]) -> Vec<Choice<Option<SharedString>>> {
    [Choice::new(None, "From the theme")]
        .into_iter()
        .chain(bundled.map(|font| Choice::new(Some(font.into()), font)))
        .collect()
}

pub(crate) fn declare(cx: &mut App) {
    let page = |name| Page::new(&APPEARANCE, name);
    let theme: [&'static dyn AnySetting; 2] = [&THEME, &CODE_COLORS];
    Settings::declare(page("Theme"), theme, cx);
    let size: [&'static dyn AnySetting; 3] = [&DENSITY, &ZOOM, &CODE_SIZE];
    Settings::declare(page("Size"), size, cx);
    let fonts: [&'static dyn AnySetting; 2] = [&UI_FONT, &CODE_FONT];
    Settings::declare(page("Fonts"), fonts, cx);
}

/// The theme and density each scope's settings ask for, built once until the settings or themes
/// change.
#[derive(Default)]
struct Appearances {
    built: HashMap<Scope, (Theme, Density)>,
    /// The scope whose theme and density are the globals now.
    installed: Option<Scope>,
}

impl Global for Appearances {}

/// Builds the theme and density the settings ask for again, after they or the themes change, and
/// installs them for the scope reads go through. Returns what went wrong building the theme.
pub fn apply(cx: &mut App) -> Vec<String> {
    let (theme, density, problems) = build(cx);
    let scope = Scope::reading(cx);
    let built = HashMap::from_iter([(scope, (theme.clone(), density.clone()))]);
    cx.set_global(Appearances {
        built,
        installed: Some(scope),
    });
    cx.set_global(theme);
    cx.set_global(density);
    problems
}

/// Installs the theme and density for the scope reads go through, which a window sets to its
/// project as it draws, so each window looks the way its project's settings ask. It does nothing
/// until `apply` has run, so a mock that installs a theme itself keeps it.
pub fn install(cx: &mut App) {
    let scope = Scope::reading(cx);
    let Some(appearances) = cx.try_global::<Appearances>() else {
        return;
    };
    if appearances.installed == Some(scope) {
        return;
    }
    let (theme, density) = match appearances.built.get(&scope) {
        Some(built) => built.clone(),
        None => {
            let (theme, density, _) = build(cx);
            (theme, density)
        }
    };
    let appearances = cx.global_mut::<Appearances>();
    appearances
        .built
        .insert(scope, (theme.clone(), density.clone()));
    appearances.installed = Some(scope);
    cx.set_global(theme);
    cx.set_global(density);
}

/// The theme and density the settings ask for in the scope reads go through, and what went wrong
/// building the theme.
fn build(cx: &App) -> (Theme, Density, Vec<String>) {
    let no_user_themes = UserThemes::default();
    let user_themes = cx.try_global::<UserThemes>().unwrap_or(&no_user_themes);
    let (mut theme, mut problems) = Theme::named(&THEME.get(cx), user_themes);
    if let Some(code_colors) = CODE_COLORS.get(cx) {
        let (code, code_problems) = Theme::named(&code_colors, user_themes);
        theme.colors.syntax = code.colors.syntax;
        problems.extend(code_problems);
    }
    if let Some(font) = UI_FONT.get(cx) {
        theme.fonts.ui = font;
    }
    if let Some(font) = CODE_FONT.get(cx) {
        theme.fonts.code = font;
    }
    let mut density = DENSITY.get(cx).density();
    if let Some(size) = CODE_SIZE.get(cx) {
        let size = size as f32;
        density.code.size = dp(size);
        density.code.line_height = dp((size * 1.5).round());
    }
    (theme, density, problems)
}

/// The window's rem size at the zoom the settings ask for. Everything sized in `Dp` follows it.
pub fn rem_size(cx: &App) -> Pixels {
    crate::dp::zoomed_rem(ZOOM.get(cx) as f32 / 100.)
}

/// Sets the density and zoom, as Settings would.
pub fn set_size(density: DensityPreset, zoom: u32, cx: &mut App) {
    DENSITY.set(density, cx);
    ZOOM.set(zoom, cx);
    apply(cx);
}

/// Moves the zoom `step` levels, stopping at the smallest and largest.
pub fn step_zoom(step: isize, cx: &mut App) {
    ZOOM.step(step, cx);
    cx.refresh_windows();
}

pub fn reset_zoom(cx: &mut App) {
    ZOOM.reset(cx);
    cx.refresh_windows();
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use std::path::PathBuf;

    use settings::{AnySetting, ControlState, Note};

    use super::*;
    use crate::{ActiveTheme, Dp};

    #[gpui::test]
    fn code_size_follows_density_until_it_is_set(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::init(cx);
            let label = |cx: &App| match CODE_SIZE.state(cx) {
                ControlState::Stepper { label, .. } => label.to_string(),
                state => panic!("code size shows {state:?}"),
            };
            let size_of = |preset: DensityPreset| preset.density().code.size.0 as u32;
            let calm = size_of(DensityPreset::Calm);
            let dense = size_of(DensityPreset::Dense);
            assert_ne!(
                calm, dense,
                "the presets need different code sizes to tell apart"
            );
            assert_eq!(label(cx), format!("{calm} px"));

            CODE_SIZE.step(1, cx);
            apply(cx);
            assert_eq!(CODE_SIZE.get(cx), Some(calm + 1));
            assert_eq!(cx.density().code.size, Dp((calm + 1) as f32));

            CODE_SIZE.step(-1, cx);
            assert_eq!(CODE_SIZE.get(cx), None);
            DENSITY.set(DensityPreset::Dense, cx);
            assert_eq!(label(cx), format!("{dense} px"));
        });
    }

    #[gpui::test]
    fn the_file_can_name_any_code_size_in_range(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::init(cx);
            for density in ["calm", "dense"] {
                for size in [10, 12, 14, 24] {
                    let source = format!("density = \"{density}\"\ncode_size = {size}\n");
                    assert!(Settings::load(&source, cx).is_empty(), "{source}");
                    assert_eq!(CODE_SIZE.get(cx), Some(size));
                }
            }
            assert!(Settings::load("code_size = 14\n", cx).is_empty());
            assert_eq!(
                CODE_SIZE.state(cx),
                ControlState::Stepper {
                    label: "14 px".into(),
                    can_decrease: true,
                    can_increase: true,
                }
            );
            for size in [9, 25] {
                let problems = Settings::load(&format!("code_size = {size}\n"), cx);
                assert_eq!(problems.len(), 1, "{problems:?}");
                assert!(
                    problems[0].contains("expected one of 10, 11"),
                    "{problems:?}"
                );
                assert_eq!(CODE_SIZE.get(cx), None);
            }
        });
    }

    #[gpui::test]
    fn code_colors_replace_only_the_syntax_roles(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::init(cx);
            CODE_COLORS.set(Some("pensive-light".into()), cx);
            assert!(apply(cx).is_empty());
            let light = Theme::pensive_light().colors;
            let dark = Theme::pensive_dark().colors;
            assert_eq!(cx.theme().colors.syntax.keyword, light.syntax.keyword);
            assert_eq!(cx.theme().colors.surface_app, dark.surface_app);
        });
    }

    #[gpui::test]
    fn code_colors_for_the_other_kind_of_theme_come_last_with_a_warning(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::init(cx);
            let ControlState::Select {
                options, sections, ..
            } = CODE_COLORS.state(cx)
            else {
                panic!("code colors is a select");
            };
            assert_eq!(
                options,
                [
                    "From the theme",
                    "Pensive Dark",
                    "Pensive Light",
                    "Pensive Paper"
                ]
            );
            assert_eq!(sections, [(2, "Made for light themes".into())]);
            assert_eq!(CODE_COLORS.note(cx), None);
            CODE_COLORS.set(Some("pensive-paper".into()), cx);
            assert_eq!(
                CODE_COLORS.note(cx),
                Some(Note::Warning(
                    "Made for light themes, so contrast might be harmed".into()
                ))
            );
        });
    }

    #[gpui::test]
    fn a_copy_of_the_theme_extends_it_under_a_free_name(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::init(cx);
            cx.default_global::<UserThemes>()
                .load([("pensive-dark-copy".to_string(), String::new())], None);
            let (name, text) = copy_of_theme(cx);
            assert_eq!(name, "pensive-dark-copy-2");
            let (file, problems) = crate::ThemeFile::from_toml(&text).unwrap();
            assert!(problems.is_empty());
            assert_eq!(file.extends, Some("pensive-dark".into()));
        });
    }

    #[gpui::test]
    fn a_user_theme_says_where_its_file_is(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::init(cx);
            let folder = PathBuf::from("/home/you/.config/pensive/themes");
            cx.default_global::<UserThemes>()
                .load([("nord".to_string(), String::new())], Some(folder.clone()));
            assert_eq!(THEME.note(cx), None);
            use_theme("nord", cx);
            assert_eq!(
                THEME.note(cx),
                Some(Note::File {
                    label: "Saved in".into(),
                    path: folder.join("nord.toml"),
                })
            );
        });
    }

    #[gpui::test]
    fn a_projects_themes_are_listed_and_set_only_in_that_project(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::init(cx);
            cx.default_global::<UserThemes>().load_project(
                3,
                "team".into(),
                [("dusk".to_string(), String::new())],
                PathBuf::from("/code/team/.pensive/themes"),
            );
            let options = |cx: &App| match THEME.state(cx) {
                ControlState::Select { options, .. } => options,
                state => panic!("theme shows {state:?}"),
            };
            assert!(!options(cx).contains(&"dusk".into()));
            Scope::Project(3).read(cx);
            let listed = options(cx);
            let dusk = listed.iter().position(|option| *option == "dusk").unwrap();
            THEME.choose(dusk, cx);
            assert_eq!(THEME.get(cx), "team/dusk");
            let (name, text) = copy_of_theme(cx);
            assert_eq!(name, "dusk-copy");
            assert!(text.contains("extends = \"team/dusk\""), "{text}");
            Scope::Everywhere.read(cx);
            assert_eq!(THEME.get(cx), "pensive-dark");
        });
    }

    #[gpui::test]
    fn themes_and_fonts_can_be_ones_the_lists_dont_have_yet(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::init(cx);
            let source = "theme = \"nord\"\n[fonts]\ncode = \"Fira Code\"\n";
            assert!(Settings::load(source, cx).is_empty());
            assert_eq!(THEME.get(cx), SharedString::from("nord"));
            assert_eq!(CODE_FONT.get(cx), Some("Fira Code".into()));
        });
    }
}

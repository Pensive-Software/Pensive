//! The settings view's mocks: a window on the sample project with Settings open.

use std::path::Path;

use gpui::{AnyView, App, Context, Window};
use mock::Mock;
use model::fixtures::{FAKE_JAVA_SERVERS, SAMPLE_PROJECT_THEME, TARKKA, TARKKA_ROOT};
use settings::{Scope, Settings};
use theme::DensityPreset;

use super::{SettingsView, Spot};
use crate::mock_window;

/// The Command palette category, second on the rail, with three pages.
const PALETTE: usize = 1;
/// The Editor category, with one page.
const EDITOR: usize = 2;
/// The Languages category's Java page, the sample servers' second, with a choice of two.
const JAVA: Spot = Spot {
    category: 3,
    page: 1,
};
/// The Files category, whose first page has the most settings.
const FILES: usize = 4;
/// The Git category, which only a project's settings list.
const GIT: Spot = Spot {
    category: 5,
    page: 0,
};
/// Appearance's Size page.
const SIZE: Spot = Spot {
    category: 0,
    page: 1,
};

/// A window on tarkka with Settings open, set up by `setup`.
fn window(
    setup: fn(&mut SettingsView, &mut Context<SettingsView>),
    window: &mut Window,
    cx: &mut App,
) -> AnyView {
    let view = mock_window::tarkka(Some(TARKKA), window, cx);
    view.update(cx, |tarkka, cx| {
        tarkka.open_settings(window, cx);
        if let Some(settings) = tarkka.settings_view() {
            settings.update(cx, setup);
        }
    });
    view.into()
}

/// Shows the project's settings.
fn in_project(view: &mut SettingsView, cx: &mut Context<SettingsView>) {
    view.show_scope(Scope::Project(TARKKA.0), cx);
}

fn untouched(_: &mut SettingsView, _: &mut Context<SettingsView>) {}

impl SettingsView {
    /// Types `query` while reading `category`.
    fn search_in(&mut self, category: usize, query: &str, cx: &mut Context<Self>) {
        self.current = Spot { category, page: 0 };
        self.search
            .update(cx, |input, cx| input.set_text(query.to_string(), cx));
    }
}

/// Settings that pick the sample's second Java server, which has options, for Java.
fn java_next() -> String {
    format!("[languages.java]\nserver = \"{}\"\n", FAKE_JAVA_SERVERS[1])
}

pub(crate) fn mocks() -> Vec<Mock> {
    vec![
        mock_window::mock("settings", "appearance", |w, cx| window(untouched, w, cx)),
        mock_window::mock("settings", "rail_hover", |w, cx| {
            window(
                |view, cx| {
                    view.hovered = Some(2);
                    cx.notify();
                },
                w,
                cx,
            )
        }),
        mock_window::mock("settings", "names_hidden", |w, cx| {
            window(
                |view, cx| {
                    view.names = false;
                    cx.notify();
                },
                w,
                cx,
            )
        }),
        mock_window::mock("settings", "command_palette", |w, cx| {
            window(
                |view, cx| {
                    view.jump_to(
                        Spot {
                            category: PALETTE,
                            page: 0,
                        },
                        None,
                        cx,
                    )
                },
                w,
                cx,
            )
        }),
        mock_window::mock("settings", "reading_a_setting", |w, cx| {
            window(
                |view, cx| {
                    view.jump_to(
                        Spot {
                            category: FILES,
                            page: 0,
                        },
                        Some(3),
                        cx,
                    )
                },
                w,
                cx,
            )
        }),
        mock_window::mock("settings", "last_page", |w, cx| {
            window(
                |view, cx| {
                    view.jump_to(
                        Spot {
                            category: PALETTE,
                            page: 2,
                        },
                        None,
                        cx,
                    )
                },
                w,
                cx,
            )
        }),
        mock_window::mock("settings", "one_page", |w, cx| {
            window(
                |view, cx| {
                    view.jump_to(
                        Spot {
                            category: EDITOR,
                            page: 0,
                        },
                        None,
                        cx,
                    )
                },
                w,
                cx,
            )
        }),
        mock_window::mock("settings", "search", |w, cx| {
            window(|view, cx| view.search_in(PALETTE, "show", cx), w, cx)
        }),
        mock_window::mock("settings", "no_results", |w, cx| {
            window(|view, cx| view.search_in(PALETTE, "qwerty", cx), w, cx)
        }),
        mock_window::fixed("settings", "size_changed", |w, cx| {
            let view = window(|view, cx| view.jump_to(SIZE, None, cx), w, cx);
            Settings::load("zoom = 110\ncode_size = 15\n", cx);
            view
        }),
        mock_window::mock("settings", "code_colors_warning", |w, cx| {
            Settings::load("code_colors = \"tarkka-light\"\n", cx);
            theme::apply(cx);
            window(untouched, w, cx)
        }),
        mock_window::mock("settings", "theme_duplicated", |w, cx| {
            let copy = "extends = \"tarkka-dark\"\n".to_string();
            cx.set_global(model::Desktop {
                home: Some("/home/you".into()),
                file_manager: "Files".into(),
            });
            cx.default_global::<theme::UserThemes>().load(
                [("tarkka-dark-copy".to_string(), copy)],
                Some("/home/you/.config/tarkka/themes".into()),
            );
            Settings::load("theme = \"tarkka-dark-copy\"\n", cx);
            theme::apply(cx);
            window(untouched, w, cx)
        }),
        mock_window::mock("settings", "project_changes_density", |w, cx| {
            Settings::load_project(TARKKA.0, "density = \"dense\"\n", cx);
            theme::apply(cx);
            window(
                |view, cx| {
                    in_project(view, cx);
                    view.jump_to(SIZE, None, cx);
                },
                w,
                cx,
            )
        }),
        mock_window::mock("settings", "project_theme", |w, cx| {
            cx.set_global(model::Desktop {
                home: Some("~".into()),
                file_manager: "Files".into(),
            });
            let theme = ("team-dusk".to_string(), SAMPLE_PROJECT_THEME.to_string());
            let folder = Path::new(TARKKA_ROOT).join(model::PROJECT_THEMES);
            cx.default_global::<theme::UserThemes>().load_project(
                TARKKA.0,
                "tarkka".into(),
                [theme],
                folder,
            );
            Settings::load_project(TARKKA.0, "theme = \"project/team-dusk\"\n", cx);
            theme::apply(cx);
            window(in_project, w, cx)
        }),
        mock_window::mock("settings", "project_base_branch", |w, cx| {
            window(
                |view, cx| {
                    in_project(view, cx);
                    view.jump_to(GIT, None, cx);
                },
                w,
                cx,
            )
        }),
        mock_window::mock("settings", "project_base_branch_picked", |w, cx| {
            window(
                |view, cx| {
                    // After the window declares it, so the file's value is kept.
                    Settings::load_project(TARKKA.0, "base_branch = \"master\"\n", cx);
                    in_project(view, cx);
                    view.jump_to(GIT, None, cx);
                },
                w,
                cx,
            )
        }),
        mock_window::mock("settings", "languages", |w, cx| {
            window(|view, cx| view.jump_to(JAVA, None, cx), w, cx)
        }),
        mock_window::mock("settings", "languages_server_options", |w, cx| {
            window(
                |view, cx| {
                    // After the window declares them, so the file's values are kept.
                    Settings::load(&java_next(), cx);
                    view.jump_to(JAVA, None, cx);
                },
                w,
                cx,
            )
        }),
        mock_window::mock("settings", "languages_off", |w, cx| {
            window(
                |view, cx| {
                    let off = format!("{}language_server = false\n", java_next());
                    Settings::load(&off, cx);
                    view.jump_to(JAVA, None, cx);
                },
                w,
                cx,
            )
        }),
        mock_window::mock("settings", "languages_off_in_project", |w, cx| {
            window(
                |view, cx| {
                    Settings::load(&java_next(), cx);
                    let off = "[languages.java]\nlanguage_server = false\n";
                    Settings::load_project(TARKKA.0, off, cx);
                    in_project(view, cx);
                    view.jump_to(JAVA, None, cx);
                },
                w,
                cx,
            )
        }),
        mock_window::fixed("settings", "languages_dense", |w, cx| {
            cx.set_global(DensityPreset::Dense.density());
            window(
                |view, cx| {
                    Settings::load(&java_next(), cx);
                    view.jump_to(JAVA, None, cx);
                },
                w,
                cx,
            )
        }),
        mock_window::fixed("settings", "dense", |w, cx| {
            cx.set_global(DensityPreset::Dense.density());
            window(untouched, w, cx)
        }),
    ]
}

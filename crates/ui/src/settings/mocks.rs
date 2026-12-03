//! The settings view's mocks: a window on the sample project with Settings open.

use std::path::Path;

use gpui::{AnyView, App, Context, Window};
use mock::Mock;
use model::fixtures::{PENSIVE, PENSIVE_ROOT, SAMPLE_PROJECT_THEME};
use settings::{Scope, Settings};
use theme::DensityPreset;

use super::{SettingsView, Spot};
use crate::mock_window;

/// The Command palette category, second on the rail, with three pages.
const PALETTE: usize = 1;
/// The Editor category, with one page.
const EDITOR: usize = 2;
/// The Files category, whose first page has the most settings.
const FILES: usize = 3;
/// The Git category, which only a project's settings list.
const GIT: Spot = Spot {
    category: 4,
    page: 0,
};
/// Appearance's Size page.
const SIZE: Spot = Spot {
    category: 0,
    page: 1,
};

/// A window on pensive with Settings open, set up by `setup`.
fn window(
    setup: fn(&mut SettingsView, &mut Context<SettingsView>),
    window: &mut Window,
    cx: &mut App,
) -> AnyView {
    let view = mock_window::pensive(Some(PENSIVE), window, cx);
    view.update(cx, |pensive, cx| {
        pensive.open_settings(window, cx);
        if let Some(settings) = pensive.settings_view() {
            settings.update(cx, setup);
        }
    });
    view.into()
}

/// Shows the project's settings.
fn in_project(view: &mut SettingsView, cx: &mut Context<SettingsView>) {
    view.show_scope(Scope::Project(PENSIVE.0), cx);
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
            Settings::load("code_colors = \"pensive-light\"\n", cx);
            theme::apply(cx);
            window(untouched, w, cx)
        }),
        mock_window::mock("settings", "theme_duplicated", |w, cx| {
            let copy = "extends = \"pensive-dark\"\n".to_string();
            cx.set_global(model::Desktop {
                home: Some("/home/you".into()),
                file_manager: "Files".into(),
            });
            cx.default_global::<theme::UserThemes>().load(
                [("pensive-dark-copy".to_string(), copy)],
                Some("/home/you/.config/pensive/themes".into()),
            );
            Settings::load("theme = \"pensive-dark-copy\"\n", cx);
            theme::apply(cx);
            window(untouched, w, cx)
        }),
        mock_window::mock("settings", "project_changes_density", |w, cx| {
            Settings::load_project(PENSIVE.0, "density = \"dense\"\n", cx);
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
            let folder = Path::new(PENSIVE_ROOT).join(model::PROJECT_THEMES);
            cx.default_global::<theme::UserThemes>().load_project(
                PENSIVE.0,
                "pensive".into(),
                [theme],
                folder,
            );
            Settings::load_project(PENSIVE.0, "theme = \"project/team-dusk\"\n", cx);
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
                    Settings::load_project(PENSIVE.0, "base_branch = \"master\"\n", cx);
                    in_project(view, cx);
                    view.jump_to(GIT, None, cx);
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

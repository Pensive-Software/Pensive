//! The root view's mocks: the first window waiting at launch, the landing screen, a project, and
//! the command palette, the title bar's menus and the trust dialog over them.

use std::sync::Arc;

use gpui::{AnyView, App, AppContext as _, Context, Window};
use mock::Mock;
use model::{
    ProjectId, Projects, TrustedRepositories,
    fixtures::{self, FakeGit, HARBOR, TARKKA},
};
use theme::{DensityPreset, Theme};

use super::{Launch, RunControl, Screen, Tarkka};
use crate::{
    mock_window,
    palette::{Keyword, PaletteView, Tab, TitleMenu},
};

/// Makes ~ the home folder, where the samples live, so the Projects folder is beside them.
fn home_with_the_samples(cx: &mut App) {
    cx.set_global(model::Desktop {
        home: Some("~".into()),
        ..model::Desktop::default()
    });
}

/// A window on the sample projects, with the palette open on `tab` and set up by `setup`.
fn window(
    project: Option<ProjectId>,
    tab: Option<Tab>,
    setup: fn(&mut PaletteView, &mut Context<PaletteView>),
    window: &mut Window,
    cx: &mut App,
) -> AnyView {
    let view = mock_window::tarkka(project, window, cx);
    view.update(cx, |tarkka, cx| {
        if let Some(tab) = tab {
            tarkka.open_palette(Some(tab), window, cx);
        }
        tarkka.palette.update(cx, setup);
    });
    view.into()
}

fn untouched(_: &mut PaletteView, _: &mut Context<PaletteView>) {}

/// The tarkka project's window on `projects`, with the palette open on `stash:`.
fn stashes(projects: Projects, window: &mut Window, cx: &mut App) -> AnyView {
    let view = mock_window::tarkka_on(projects, Some(TARKKA), window, cx);
    view.update(cx, |tarkka, cx| {
        tarkka.open_palette_scoped(Keyword::Stash, window, cx)
    });
    view.into()
}

/// Harbor's window on the worktrees agents left behind, with the palette open on `worktree:`
/// and set up by `setup`.
fn worktrees(
    setup: fn(&mut PaletteView, &mut Context<PaletteView>),
    window: &mut Window,
    cx: &mut App,
) -> AnyView {
    let view = mock_window::tarkka_on(fixtures::leftover_projects(), Some(HARBOR), window, cx);
    let palette = view.update(cx, |tarkka, cx| {
        tarkka.open_palette_scoped(Keyword::Worktree, window, cx);
        tarkka.palette.clone()
    });
    // After the palette hears its query was cleared, which puts the selection back on top.
    cx.defer(move |cx| palette.update(cx, setup));
    view.into()
}

/// Harbor's window on the worktrees agents left behind, with `menu` open under the title bar and
/// set up by `setup`.
fn title_menu(
    menu: TitleMenu,
    setup: fn(&mut PaletteView, &mut Context<PaletteView>),
    window: &mut Window,
    cx: &mut App,
) -> AnyView {
    let view = mock_window::tarkka_on(fixtures::leftover_projects(), Some(HARBOR), window, cx);
    let palette = view.update(cx, |tarkka, cx| {
        tarkka.open_menu(menu, window, cx);
        tarkka.palette.clone()
    });
    // After the palette hears its query was cleared, which puts the selection back on top.
    cx.defer(move |cx| palette.update(cx, setup));
    view.into()
}

/// The first window waiting at `launch`, without the timer that moves it on.
fn launching(launch: Launch, window: &mut Window, cx: &mut App) -> AnyView {
    crate::declare_settings(cx);
    let projects = cx.new(|_| model::fixtures::projects());
    cx.new(|cx| {
        let mut tarkka = Tarkka::blank(projects, window, cx);
        tarkka.screen = Screen::Launching(launch);
        tarkka
    })
    .into()
}

/// A window on the tarkka sample with no repository trusted, after Not now if `not_now`.
fn untrusted(not_now: bool, window: &mut Window, cx: &mut App) -> AnyView {
    let view = mock_window::tarkka(Some(TARKKA), window, cx);
    view.update(cx, |tarkka, cx| {
        tarkka.projects.update(cx, |projects, cx| {
            projects.set_trusted_repositories(TrustedRepositories::default(), cx)
        });
        if let Some(shown) = tarkka.screen.project_mut() {
            shown.not_now = not_now;
        }
    });
    view.into()
}

pub(crate) fn mocks() -> Vec<Mock> {
    vec![
        mock_window::mock("root", "empty", |window, cx| {
            crate::declare_settings(cx);
            let projects = cx.new(|_| Projects::new(Arc::new(FakeGit::default())));
            cx.new(|cx| Tarkka::new(projects, None, window, cx)).into()
        }),
        mock_window::mock("root", "launching", |w, cx| {
            launching(Launch::Waiting, w, cx)
        }),
        mock_window::mock("root", "launching_slow", |w, cx| {
            launching(Launch::Slow, w, cx)
        }),
        mock_window::mock("root", "landing", |w, cx| {
            window(None, None, untouched, w, cx)
        }),
        mock_window::mock("root", "landing_typing", |w, cx| {
            window(
                None,
                None,
                |palette, cx| palette.set_query("gui", cx),
                w,
                cx,
            )
        }),
        mock_window::mock("root", "project", |w, cx| {
            window(Some(TARKKA), None, untouched, w, cx)
        }),
        mock_window::fixed("root", "project_light", |w, cx| {
            cx.set_global(Theme::tarkka_light());
            window(Some(TARKKA), None, untouched, w, cx)
        }),
        mock_window::fixed("root", "project_paper", |w, cx| {
            cx.set_global(Theme::tarkka_paper());
            window(Some(TARKKA), None, untouched, w, cx)
        }),
        mock_window::mock("root", "trust_asking", |w, cx| untrusted(false, w, cx)),
        mock_window::fixed("root", "trust_asking_dense", |w, cx| {
            cx.set_global(DensityPreset::Dense.density());
            untrusted(false, w, cx)
        }),
        mock_window::mock("root", "trust_not_now", |w, cx| untrusted(true, w, cx)),
        mock_window::mock("root", "run_not_wired", |w, cx| {
            let view = mock_window::tarkka(Some(TARKKA), w, cx);
            view.update(cx, |tarkka, _| {
                let notice = model::Notice::not_wired("Run");
                tarkka.run_notice.show_lasting(RunControl, notice);
            });
            view.into()
        }),
        mock_window::mock("root", "palette", |w, cx| {
            window(Some(TARKKA), Some(Tab::All), untouched, w, cx)
        }),
        mock_window::fixed("root", "palette_light", |w, cx| {
            cx.set_global(Theme::tarkka_light());
            window(Some(TARKKA), Some(Tab::All), untouched, w, cx)
        }),
        mock_window::fixed("root", "palette_paper", |w, cx| {
            cx.set_global(Theme::tarkka_paper());
            window(Some(TARKKA), Some(Tab::All), untouched, w, cx)
        }),
        mock_window::mock("root", "active", |w, cx| {
            window(Some(TARKKA), Some(Tab::Active), untouched, w, cx)
        }),
        mock_window::mock("root", "commands", |w, cx| {
            window(Some(TARKKA), Some(Tab::Commands), untouched, w, cx)
        }),
        mock_window::mock("root", "stashes", |w, cx| {
            stashes(fixtures::stashed_projects(|_| {}), w, cx)
        }),
        mock_window::fixed("root", "stashes_dense", |w, cx| {
            cx.set_global(DensityPreset::Dense.density());
            stashes(fixtures::stashed_projects(|_| {}), w, cx)
        }),
        mock_window::mock("root", "no_stashes", |w, cx| {
            stashes(fixtures::projects(), w, cx)
        }),
        mock_window::mock("root", "scoped", |w, cx| {
            window(
                Some(TARKKA),
                Some(Tab::All),
                |palette, cx| {
                    palette.set_keyword(Some(Keyword::Project(Some(HARBOR))), cx);
                    palette.set_query("fix", cx);
                },
                w,
                cx,
            )
        }),
        mock_window::mock("root", "new_worktree", |w, cx| {
            window(
                Some(HARBOR),
                Some(Tab::All),
                |palette, cx| palette.set_keyword(Some(Keyword::Worktree), cx),
                w,
                cx,
            )
        }),
        mock_window::mock("root", "new_worktree_typing", |w, cx| {
            window(
                Some(HARBOR),
                Some(Tab::All),
                |palette, cx| {
                    palette.set_keyword(Some(Keyword::Worktree), cx);
                    palette.set_query("fix/res", cx);
                },
                w,
                cx,
            )
        }),
        mock_window::mock("root", "worktrees", |w, cx| {
            // On fix/tooltip-clip, which is merged.
            worktrees(|palette, _| palette.select(2), w, cx)
        }),
        mock_window::fixed("root", "worktrees_dense", |w, cx| {
            cx.set_global(DensityPreset::Dense.density());
            worktrees(|palette, _| palette.select(2), w, cx)
        }),
        mock_window::mock("root", "worktree_asking", |w, cx| {
            // agent/settings-search has uncommitted files.
            worktrees(|palette, cx| palette.delete_row(1, cx), w, cx)
        }),
        mock_window::mock("root", "branch_asking", |w, cx| {
            // hotfix/1.8.2, after the six worktrees, has commits master lacks.
            worktrees(|palette, cx| palette.delete_row(9, cx), w, cx)
        }),
        mock_window::mock("root", "menu_project", |w, cx| {
            title_menu(TitleMenu::Project, |palette, _| palette.select(1), w, cx)
        }),
        mock_window::mock("root", "menu_branch", |w, cx| {
            title_menu(TitleMenu::Branch, untouched, w, cx)
        }),
        mock_window::mock("root", "menu_branch_typing", |w, cx| {
            title_menu(
                TitleMenu::Branch,
                |palette, cx| palette.set_query("fix", cx),
                w,
                cx,
            )
        }),
        mock_window::mock("root", "menu_branch_no_match", |w, cx| {
            let typed = |palette: &mut PaletteView, cx: &mut Context<PaletteView>| {
                palette.set_query("release/2", cx)
            };
            title_menu(TitleMenu::Branch, typed, w, cx)
        }),
        mock_window::mock("root", "menu_worktrees", |w, cx| {
            // On fix/tooltip-clip, which is merged.
            title_menu(TitleMenu::Worktrees, |palette, _| palette.select(2), w, cx)
        }),
        mock_window::mock("root", "menu_worktree_asking", |w, cx| {
            // agent/settings-search has uncommitted files.
            let ask = |palette: &mut PaletteView, cx: &mut Context<PaletteView>| {
                palette.delete_row(1, cx)
            };
            title_menu(TitleMenu::Worktrees, ask, w, cx)
        }),
        mock_window::mock("root", "worktree_deleted", |w, cx| {
            for notice in fixtures::leftover_notices() {
                model::Notices::post(notice, cx);
            }
            window(Some(HARBOR), None, untouched, w, cx)
        }),
        mock_window::mock("root", "worktree_gone", |w, cx| {
            let view = mock_window::tarkka(Some(HARBOR), w, cx);
            view.update(cx, |tarkka, cx| {
                // As another window deleting it leaves this one.
                let gone = std::path::Path::new("~/code/harbor-wt/tooltip-clip");
                tarkka.show_worktree(HARBOR, gone.into(), w, cx);
                (tarkka.projects).update(cx, |projects, _| projects.forget_worktree(HARBOR, gone));
                tarkka.leave_deleted_worktree(w, cx);
            });
            view.into()
        }),
        mock_window::mock("root", "merge", |w, cx| {
            window(
                Some(TARKKA),
                Some(Tab::All),
                |palette, cx| {
                    palette.set_keyword(Some(Keyword::Merge), cx);
                    palette.set_query("mas", cx);
                },
                w,
                cx,
            )
        }),
        mock_window::mock("root", "merge_stopped", |w, cx| {
            let view = mock_window::tarkka(Some(HARBOR), w, cx);
            view.update(cx, |tarkka, cx| {
                if let Some(project) = tarkka.project_view() {
                    project.update(cx, |project, cx| project.merge_stopped(cx));
                }
            });
            view.into()
        }),
        mock_window::mock("root", "merging_commands", |w, cx| {
            window(Some(HARBOR), Some(Tab::Commands), untouched, w, cx)
        }),
        mock_window::mock("root", "no_results", |w, cx| {
            window(
                Some(TARKKA),
                Some(Tab::All),
                |palette, cx| {
                    palette.set_keyword(Some(Keyword::Project(Some(HARBOR))), cx);
                    palette.set_query("qwerty", cx);
                },
                w,
                cx,
            )
        }),
        mock_window::mock("root", "clone", |w, cx| {
            home_with_the_samples(cx);
            window(
                Some(TARKKA),
                Some(Tab::All),
                |palette, cx| palette.set_query("https://github.com/zed-industries/zed.git", cx),
                w,
                cx,
            )
        }),
        mock_window::mock("root", "clone_keyword", |w, cx| {
            window(
                Some(TARKKA),
                Some(Tab::All),
                |palette, cx| palette.set_keyword(Some(Keyword::Clone), cx),
                w,
                cx,
            )
        }),
        mock_window::mock("root", "cloning", |w, cx| {
            let view = mock_window::tarkka(Some(TARKKA), w, cx);
            view.update(cx, |tarkka, cx| tarkka.show_cloning("zed", cx));
            view.into()
        }),
        mock_window::mock("root", "clone_asked_again", |w, cx| {
            let view = mock_window::tarkka(Some(TARKKA), w, cx);
            view.update(cx, |tarkka, cx| tarkka.show_cloning_asked_again("zed", cx));
            view.into()
        }),
        mock_window::mock("root", "cloned", |w, cx| {
            let view = mock_window::tarkka(Some(TARKKA), w, cx);
            view.update(cx, |tarkka, _| tarkka.show_cloned("zed"));
            view.into()
        }),
        mock_window::mock("root", "clone_failed", |w, cx| {
            let view = mock_window::tarkka(Some(TARKKA), w, cx);
            let error = "`git clone --quiet -- https://github.com/zed-industries/zed.git \
                ~/Projects/zed` failed in ~/Projects: fatal: could not read Username for \
                'https://github.com': terminal prompts disabled";
            let url = "https://github.com/zed-industries/zed.git";
            view.update(cx, |tarkka, _| tarkka.show_clone_failed(url, error));
            view.into()
        }),
        mock_window::mock("root", "new_keyword", |w, cx| {
            home_with_the_samples(cx);
            window(
                Some(TARKKA),
                Some(Tab::All),
                |palette, cx| palette.set_keyword(Some(Keyword::New), cx),
                w,
                cx,
            )
        }),
        mock_window::mock("root", "new_named", |w, cx| {
            home_with_the_samples(cx);
            window(
                Some(TARKKA),
                Some(Tab::All),
                |palette, cx| {
                    palette.set_keyword(Some(Keyword::New), cx);
                    palette.set_query("lantern-docs", cx);
                },
                w,
                cx,
            )
        }),
        mock_window::mock("root", "line_keyword", |w, cx| {
            window(
                Some(TARKKA),
                Some(Tab::All),
                |palette, cx| palette.set_keyword(Some(Keyword::Line), cx),
                w,
                cx,
            )
        }),
        mock_window::mock("root", "line_typed", |w, cx| {
            window(
                Some(TARKKA),
                Some(Tab::All),
                |palette, cx| {
                    palette.set_keyword(Some(Keyword::Line), cx);
                    palette.set_query("16", cx);
                },
                w,
                cx,
            )
        }),
        mock_window::mock("root", "create_failed", |w, cx| {
            let view = mock_window::tarkka(Some(TARKKA), w, cx);
            let path = std::path::Path::new("~/Projects/lantern-docs");
            let error = "~/Projects/lantern-docs already has files in it";
            view.update(cx, |tarkka, _| tarkka.show_create_failed(path, error));
            view.into()
        }),
        mock_window::mock("root", "settings", |w, cx| {
            window(
                Some(TARKKA),
                Some(Tab::All),
                |palette, cx| palette.set_keyword(Some(Keyword::Setting), cx),
                w,
                cx,
            )
        }),
        mock_window::mock("root", "find_settings", |w, cx| {
            window(
                Some(TARKKA),
                Some(Tab::All),
                |palette, cx| palette.set_query("sett", cx),
                w,
                cx,
            )
        }),
    ]
}

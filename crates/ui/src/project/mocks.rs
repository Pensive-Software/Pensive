//! One mock per board on the app shell canvas: the tarkka project's window in each state,
//! built from the sample changes, then harbor's window partway through a merge.

use gpui::{AnyView, App, Context, Window};
use mock::Mock;
use model::{
    FileChange, FileStatus, Notice, Notices, Projects, Restore,
    fixtures::{self, FailingRead, HARBOR, TARKKA},
    stash_conflicted,
};
use theme::DensityPreset;

use super::{
    Control, FileLayout, Panel, ProjectView, Rewrite, StashVerb,
    files_options::{FileIcons, ICONS},
};
use crate::{
    editor::{Mode, SAVE, SaveMode},
    mock_window,
};

/// Git's refusal of a push the remote is ahead of.
const PUSH_REJECTED: &str = "`git push --quiet` failed in ~/Projects/tarkka: \
    ! [rejected] feat/command-palette -> feat/command-palette (fetch first)";

pub(crate) fn mocks() -> Vec<Mock> {
    vec![
        mock_window::mock("project", "some_staged", |window, cx| {
            framed(untouched, window, cx)
        }),
        mock_window::mock("project", "all_staged", |window, cx| {
            framed(|view, _, cx| view.set_all_staged(true, cx), window, cx)
        }),
        mock_window::mock("project", "nothing_staged", |window, cx| {
            framed(|view, _, cx| view.set_all_staged(false, cx), window, cx)
        }),
        mock_window::mock("project", "uncommitted_folded", |window, cx| {
            framed(
                |view, _, cx| view.set_uncommitted_open(false, cx),
                window,
                cx,
            )
        }),
        mock_window::mock("project", "commit_open", |window, cx| {
            framed(
                |view, _, cx| view.toggle_commit("5e35ea9".into(), cx),
                window,
                cx,
            )
        }),
        mock_window::mock("project", "earlier_expanded", |window, cx| {
            framed(
                |view, _, cx| view.set_earlier_expanded(true, cx),
                window,
                cx,
            )
        }),
        mock_window::mock("project", "hovering_a_file", |window, cx| {
            framed(|view, _, cx| view.show_path(1, cx), window, cx)
        }),
        mock_window::mock("project", "path_copied", |window, cx| {
            framed(|view, _, cx| view.show_copied(1, cx), window, cx)
        }),
        mock_window::mock("project", "syncing", |window, cx| {
            framed(
                |view, _, cx| {
                    view.show_running(Control::Fetch, cx);
                    view.show_running(Control::Push, cx);
                },
                window,
                cx,
            )
        }),
        mock_window::mock("project", "push_failed", |window, cx| {
            framed(
                |view, _, cx| view.show_failure(Control::Push, PUSH_REJECTED, cx),
                window,
                cx,
            )
        }),
        mock_window::mock("project", "push_failed_fetched", |window, cx| {
            framed(
                |view, _, cx| {
                    view.show_failure(Control::Push, PUSH_REJECTED, cx);
                    view.show_done(Control::Fetch, cx);
                },
                window,
                cx,
            )
        }),
        mock_window::mock("project", "pull_and_push_failed", |window, cx| {
            framed(
                |view, _, cx| {
                    let error = "`git pull --ff-only --quiet` failed in ~/Projects/tarkka: \
                        fatal: Not possible to fast-forward, aborting.";
                    view.show_failure(Control::Pull, error, cx);
                    view.show_failure(Control::Push, PUSH_REJECTED, cx);
                },
                window,
                cx,
            )
        }),
        mock_window::mock("project", "pushed", |window, cx| {
            framed(|view, _, cx| view.show_done(Control::Push, cx), window, cx)
        }),
        mock_window::mock("project", "pull_requests_not_wired", |window, cx| {
            framed(
                |view, _, cx| view.show_not_wired(Control::Panel(Panel::PullRequests), cx),
                window,
                cx,
            )
        }),
        mock_window::mock("project", "committing", |window, cx| {
            framed(
                |view, _, cx| view.show_running(Control::Commit, cx),
                window,
                cx,
            )
        }),
        mock_window::mock("project", "committed", |window, cx| {
            framed(
                |view, _, cx| view.show_done(Control::Commit, cx),
                window,
                cx,
            )
        }),
        mock_window::mock("project", "commit_failed", |window, cx| {
            framed(
                |view, _, cx| {
                    let error = "`git commit -q --file=-` failed in ~/Projects/tarkka: \
                        Author identity unknown";
                    view.show_failure(Control::Commit, error, cx)
                },
                window,
                cx,
            )
        }),
        mock_window::mock("project", "stashed", |window, cx| {
            stashed(|files| files.clear(), untouched, window, cx)
        }),
        mock_window::fixed("project", "stashed_dense", |window, cx| {
            cx.set_global(DensityPreset::Dense.density());
            stashed(|files| files.clear(), untouched, window, cx)
        }),
        mock_window::mock("project", "nothing_to_stash", |window, cx| {
            framed_on(
                fixtures::clean_projects(),
                |view, _, cx| {
                    view.show_lasting(Control::Stash, Notice::hint("Nothing to stash"), cx)
                },
                window,
                cx,
            )
        }),
        mock_window::mock("project", "stash_popped_with_conflicts", |window, cx| {
            stashed(
                // The first file conflicts with the stash.
                |files| {
                    files[0].index = None;
                    files[0].worktree = Some(FileStatus::Conflicted);
                },
                |view, _, cx| {
                    let control = Control::Stashed(StashVerb::Pop);
                    view.show_lasting(control, stash_conflicted(Restore::Pop), cx)
                },
                window,
                cx,
            )
        }),
        mock_window::mock("project", "stash_pop_refused", |window, cx| {
            stashed(
                |_| {},
                |view, _, cx| {
                    let error = "`git stash apply --quiet 57a5c0de1` failed in ~/Projects/tarkka: \
                        error: Your local changes to the following files would be overwritten by \
                        merge: crates/components/src/palette.rs";
                    view.show_failure(Control::Stashed(StashVerb::Pop), error, cx)
                },
                window,
                cx,
            )
        }),
        mock_window::mock("project", "file_menu", |window, cx| {
            framed(
                |view, window, cx| {
                    let at = at(window, 150., 142.);
                    let path = "crates/components/src/palette.rs";
                    view.show_changes_menu(Some(path), at, Some(0), window, cx)
                },
                window,
                cx,
            )
        }),
        mock_window::mock("project", "file_menu_on_new_file", |window, cx| {
            framed(
                |view, window, cx| {
                    let at = at(window, 150., 172.);
                    let path = "crates/components/src/palette/row.rs";
                    view.show_changes_menu(Some(path), at, None, window, cx)
                },
                window,
                cx,
            )
        }),
        mock_window::mock("project", "more_menu", |window, cx| {
            framed(
                |view, window, cx| {
                    let at = at(window, 232., 110.);
                    view.show_changes_menu(None, at, Some(1), window, cx)
                },
                window,
                cx,
            )
        }),
        mock_window::mock("project", "discarded", |window, cx| {
            discarded(|file| file.name() == "palette.rs", window, cx)
        }),
        mock_window::mock("project", "deleted", |window, cx| {
            discarded(|file| file.name() == "row.rs", window, cx)
        }),
        mock_window::mock("project", "all_discarded", |window, cx| {
            discarded(|_| true, window, cx)
        }),
        mock_window::fixed("project", "discarded_dense", |window, cx| {
            cx.set_global(DensityPreset::Dense.density());
            discarded(|file| file.name() == "palette.rs", window, cx)
        }),
        mock_window::mock("project", "commit_menu", |window, cx| {
            framed(
                |view, window, cx| {
                    let at = at(window, 190., 388.);
                    view.show_commit_menu(at, Some(0), window, cx)
                },
                window,
                cx,
            )
        }),
        mock_window::mock("project", "amending", |window, cx| {
            framed(ProjectView::start_amend, window, cx)
        }),
        mock_window::fixed("project", "amending_dense", |window, cx| {
            cx.set_global(DensityPreset::Dense.density());
            framed(ProjectView::start_amend, window, cx)
        }),
        mock_window::mock("project", "amended", |window, cx| {
            framed_on(fixtures::amended_projects(), untouched, window, cx)
        }),
        mock_window::mock("project", "amending_a_pushed_commit", |window, cx| {
            let pushed = fixtures::changed_projects(|changes| {
                changes.commits.iter_mut().for_each(|it| it.pushed = true)
            });
            framed_on(
                pushed,
                |view, window, cx| {
                    view.start_amend(window, cx);
                    view.show_rewrite_warning(Rewrite::Amend, window, cx)
                },
                window,
                cx,
            )
        }),
        mock_window::mock("project", "tree_layout", |window, cx| {
            framed(
                |view, _, cx| view.set_layout(FileLayout::Tree, cx),
                window,
                cx,
            )
        }),
        mock_window::mock("project", "symbol_layout", |window, cx| {
            framed(
                |view, _, cx| {
                    view.set_layout(FileLayout::Symbols, cx);
                    view.select_symbol(1, cx);
                },
                window,
                cx,
            )
        }),
        mock_window::mock("project", "no_changes", |window, cx| {
            reading(fixtures::clean_projects, window, cx)
        }),
        mock_window::mock("project", "loading", |window, cx| {
            reading(fixtures::loading_projects, window, cx)
        }),
        mock_window::mock("project", "read_failed", |window, cx| {
            reading(
                || fixtures::failing_projects(FailingRead::Changes),
                window,
                cx,
            )
        }),
        mock_window::fixed("project", "read_failed_dense", |window, cx| {
            cx.set_global(DensityPreset::Dense.density());
            reading(
                || fixtures::failing_projects(FailingRead::Changes),
                window,
                cx,
            )
        }),
        mock_window::mock("project", "file_failed", |window, cx| {
            reading(
                || fixtures::failing_projects(FailingRead::Versions),
                window,
                cx,
            )
        }),
        mock_window::mock("project", "changes_folded", |window, cx| {
            framed(|view, _, cx| view.select_uncommitted(5, cx), window, cx)
        }),
        mock_window::mock("project", "file_mode", |window, cx| {
            framed(
                |view, _, cx| {
                    view.select_uncommitted(5, cx);
                    view.set_editor_mode(Mode::File, cx);
                },
                window,
                cx,
            )
        }),
        mock_window::mock("project", "plain_mode", |window, cx| {
            framed(
                |view, _, cx| view.set_editor_mode(Mode::Plain, cx),
                window,
                cx,
            )
        }),
        mock_window::mock("project", "unsaved", |window, cx| {
            SAVE.set(SaveMode::Manual, cx);
            framed(
                |view, window, cx| view.type_when_open("// TODO: ", window, cx),
                window,
                cx,
            )
        }),
        mock_window::mock("project", "renamed_and_conflicted", |window, cx| {
            mock_window::tarkka(Some(HARBOR), window, cx).into()
        }),
        mock_window::fixed("project", "some_staged_dense", |window, cx| {
            cx.set_global(DensityPreset::Dense.density());
            framed(untouched, window, cx)
        }),
        mock_window::mock("files_panel", "calm", |window, cx| {
            framed(|view, _, cx| view.show_panel(Panel::Files, cx), window, cx)
        }),
        mock_window::mock("files_panel", "filtered", |window, cx| {
            framed(
                |view, _, cx| {
                    view.show_panel(Panel::Files, cx);
                    view.set_file_filter("palette", cx);
                },
                window,
                cx,
            )
        }),
        mock_window::mock("files_panel", "collapsed", |window, cx| {
            framed(
                |view, _, cx| {
                    view.show_panel(Panel::Files, cx);
                    view.fold_all(cx);
                },
                window,
                cx,
            )
        }),
        mock_window::mock("files_panel", "mono", |window, cx| {
            ICONS.set(FileIcons::Mono, cx);
            framed(|view, _, cx| view.show_panel(Panel::Files, cx), window, cx)
        }),
        mock_window::fixed("files_panel", "dense", |window, cx| {
            cx.set_global(DensityPreset::Dense.density());
            framed(|view, _, cx| view.show_panel(Panel::Files, cx), window, cx)
        }),
        mock_window::mock("files_panel", "new_file", |window, cx| {
            framed(
                |view, window, cx| view.name_new_file("palette_rows.rs", window, cx),
                window,
                cx,
            )
        }),
        mock_window::mock("files_panel", "new_file_taken", |window, cx| {
            framed(
                |view, window, cx| {
                    let open = view
                        .selected_uncommitted()
                        .and_then(|path| path.file_name());
                    let name = open.map(|name| name.to_string_lossy().into_owned());
                    view.create_new_file(&name.unwrap_or_default(), window, cx)
                },
                window,
                cx,
            )
        }),
        mock_window::mock("files_panel", "new_file_refused", |window, cx| {
            framed(
                |view, window, cx| view.create_new_file("../outside.rs", window, cx),
                window,
                cx,
            )
        }),
        mock_window::mock("files_panel", "new_file_created", |window, cx| {
            framed(
                |view, window, cx| view.create_new_file("palette_rows.rs", window, cx),
                window,
                cx,
            )
        }),
        mock_window::mock("files_panel", "menu_on_folder", |window, cx| {
            framed(
                |view, window, cx| {
                    view.show_panel(Panel::Files, cx);
                    let at = at(window, 190., 182.);
                    view.show_tree_menu("crates", true, at, Some(0), window, cx)
                },
                window,
                cx,
            )
        }),
        mock_window::mock("files_panel", "menu_on_file", |window, cx| {
            framed(
                |view, window, cx| {
                    view.show_panel(Panel::Files, cx);
                    let at = at(window, 240., 362.);
                    let path = "crates/components/src/palette.rs";
                    view.show_tree_menu(path, false, at, None, window, cx)
                },
                window,
                cx,
            )
        }),
        mock_window::mock("files_panel", "new_file_from_menu", |window, cx| {
            framed(
                |view, window, cx| view.new_file_in("crates/theme/src".into(), window, cx),
                window,
                cx,
            )
        }),
        mock_window::fixed("files_panel", "new_file_dense", |window, cx| {
            cx.set_global(DensityPreset::Dense.density());
            framed(
                |view, window, cx| view.name_new_file("palette_rows.rs", window, cx),
                window,
                cx,
            )
        }),
    ]
}

/// The tarkka project's window on `projects`, which it reads its changes from as the app does.
fn reading(projects: fn() -> Projects, window: &mut Window, cx: &mut App) -> AnyView {
    // A failed read posts a toast, whose timer drains on the notices' clock.
    Notices::global(cx).update(cx, |notices, _| notices.as_of = Some(fixtures::as_of()));
    mock_window::tarkka_on(projects(), Some(TARKKA), window, cx).into()
}

/// The point `x`, `y` in the window, in dp.
fn at(window: &Window, x: f32, y: f32) -> gpui::Point<gpui::Pixels> {
    let rem = window.rem_size();
    gpui::point(theme::dp(x).to_pixels(rem), theme::dp(y).to_pixels(rem))
}

fn untouched(_: &mut ProjectView, _: &mut Window, _: &mut Context<ProjectView>) {}

/// The tarkka project's window on the sample changes, with its view set up by `setup`.
fn framed(
    setup: fn(&mut ProjectView, &mut Window, &mut Context<ProjectView>),
    window: &mut Window,
    cx: &mut App,
) -> AnyView {
    framed_on(fixtures::projects(), setup, window, cx)
}

/// [`framed`] with tarkka's sample stashes, and its uncommitted files as `uncommitted` leaves
/// them.
fn stashed(
    uncommitted: fn(&mut Vec<FileChange>),
    setup: fn(&mut ProjectView, &mut Window, &mut Context<ProjectView>),
    window: &mut Window,
    cx: &mut App,
) -> AnyView {
    framed_on(fixtures::stashed_projects(uncommitted), setup, window, cx)
}

/// [`framed`] with what `files` picks of tarkka's uncommitted files just discarded.
fn discarded(files: fn(&FileChange) -> bool, window: &mut Window, cx: &mut App) -> AnyView {
    framed_on(fixtures::discarded_projects(files), untouched, window, cx)
}

/// [`framed`] on `projects`, a variation on the samples.
fn framed_on(
    projects: Projects,
    setup: fn(&mut ProjectView, &mut Window, &mut Context<ProjectView>),
    window: &mut Window,
    cx: &mut App,
) -> AnyView {
    let tarkka = mock_window::tarkka_on(projects, Some(TARKKA), window, cx);
    let view = tarkka
        .read(cx)
        .project_view()
        .expect("the window opens on a project");
    view.update(cx, |view, cx| setup(view, window, cx));
    tarkka.into()
}

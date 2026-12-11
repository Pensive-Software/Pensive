#![expect(
    clippy::disallowed_methods,
    reason = "tests click and scroll at window pixels"
)]

use std::sync::Arc;

use gpui::{TestAppContext, VisualTestContext, point, px};
use model::fixtures::{self, FakeGit, HARBOR, RefusedWrite, TARKKA, TARKKA_ROOT};

use super::*;
use crate::{
    popover::PopoverHost,
    test_support::{click, secondary, tarkka_window},
};

fn palette_open(view: &Entity<Tarkka>, cx: &mut VisualTestContext) -> bool {
    view.read_with(cx, |tarkka, _| tarkka.palette_open())
}

fn input_focused(view: &Entity<Tarkka>, cx: &mut VisualTestContext) -> bool {
    cx.update(|window, cx| view.read(cx).palette.focus_handle(cx).is_focused(window))
}

/// The first window, on a launch that opens harbor's root once `takes` has passed.
fn launching_window(
    takes: Duration,
    cx: &mut TestAppContext,
) -> (Entity<Tarkka>, &mut VisualTestContext) {
    crate::test_support::init(cx);
    let projects = cx.new(|_| model::fixtures::projects());
    let executor = cx.executor();
    let opening = cx.executor().spawn(async move {
        executor.timer(takes).await;
        Some((HARBOR, PathBuf::from("~/code/harbor")))
    });
    let (view, cx) =
        cx.add_window_view(|window, cx| Tarkka::launching(projects, opening, window, cx));
    cx.run_until_parked();
    (view, cx)
}

#[gpui::test]
fn launch_shows_a_spinner_once_slow_then_the_worktree_it_opened(cx: &mut TestAppContext) {
    let (view, cx) = launching_window(Duration::from_secs(1), cx);
    let state = |cx: &mut VisualTestContext| {
        view.read_with(cx, |tarkka, _| {
            let launch = match tarkka.screen {
                Screen::Launching(launch) => Some(launch),
                Screen::Landing | Screen::Project(_) => None,
            };
            (launch, tarkka.fades_in, tarkka.project_id())
        })
    };
    assert_eq!(state(cx), (Some(Launch::Waiting), false, None));
    cx.executor().advance_clock(SLOW_LAUNCH);
    cx.run_until_parked();
    assert_eq!(state(cx), (Some(Launch::Slow), false, None));
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert_eq!(state(cx), (None, true, Some(HARBOR)));
}

#[gpui::test]
fn what_is_picked_while_launching_stays_shown(cx: &mut TestAppContext) {
    let (view, cx) = launching_window(Duration::from_secs(1), cx);
    cx.dispatch_action(OpenSettings);
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    view.read_with(cx, |tarkka, _| {
        assert!(tarkka.settings.is_some());
        assert_eq!(tarkka.project_id(), None);
    });
}

#[gpui::test]
fn each_window_draws_with_its_own_projects_theme(cx: &mut TestAppContext) {
    crate::test_support::init(cx);
    cx.update(|cx| {
        settings::Settings::load_project(HARBOR.0, "theme = \"tarkka-paper\"\n", cx);
        theme::apply(cx);
    });
    let projects = cx.new(|_| model::fixtures::projects());
    let mut window_on = |project| {
        let projects = projects.clone();
        let window =
            cx.add_window(move |window, cx| Tarkka::new(projects, Some(project), window, cx));
        VisualTestContext::from_window(window.into(), cx)
    };
    let (mut harbor, mut tarkka) = (window_on(HARBOR), window_on(TARKKA));
    cx.run_until_parked();
    let drawn_name = |window: &mut VisualTestContext| {
        window.update(|window, _| window.refresh());
        window.run_until_parked();
        window.update(|_, cx| cx.theme().name.clone())
    };
    assert_eq!(drawn_name(&mut harbor), "Tarkka Paper");
    assert_eq!(drawn_name(&mut tarkka), "Tarkka Dark");
    assert_eq!(drawn_name(&mut harbor), "Tarkka Paper");
}

#[gpui::test]
fn leaving_a_window_saves_as_its_own_project_says(cx: &mut TestAppContext) {
    crate::test_support::init(cx);
    cx.update(|cx| {
        settings::Settings::load_project(TARKKA.0, "editor.save = \"manual\"\n", cx);
    });
    let projects = cx.new(|_| model::fixtures::projects());
    let mut window_on = |project| {
        let projects = projects.clone();
        let window =
            cx.add_window(move |window, cx| Tarkka::new(projects, Some(project), window, cx));
        VisualTestContext::from_window(window.into(), cx)
    };
    let (mut tarkka, mut harbor) = (window_on(TARKKA), window_on(HARBOR));
    // Edits `window`'s document, lets `other` draw after it, then leaves `window`. Whether the
    // edit is still unsaved after.
    let unsaved_after_leaving = |window: &mut VisualTestContext, other: &mut VisualTestContext| {
        // A window has to be active to lose activation.
        window.update(|window, _| window.activate_window());
        window.run_until_parked();
        let document = window.update(|window, cx| {
            let root = window.root::<Tarkka>().flatten().unwrap();
            let project = root.read(cx).project_view().unwrap();
            let editor = project.read(cx).editor().clone();
            editor.read(cx).document().unwrap().clone()
        });
        window.update(|_, cx| document.update(cx, |document, cx| document.edit(0..0, "x", cx)));
        window.run_until_parked();
        other.update(|window, _| window.refresh());
        other.run_until_parked();
        window.deactivate_window();
        window.run_until_parked();
        window.update(|_, cx| document.read(cx).is_dirty())
    };
    assert!(unsaved_after_leaving(&mut tarkka, &mut harbor));
    assert!(!unsaved_after_leaving(&mut harbor, &mut tarkka));
}

#[gpui::test]
fn a_window_reads_the_project_it_switches_to_before_drawing_it(cx: &mut TestAppContext) {
    let (view, cx) = tarkka_window(cx);
    cx.update(|_, cx| {
        settings::Settings::load_project(HARBOR.0, "palette.open_on = \"commands\"\n", cx);
    });
    let tab = view.update_in(cx, |tarkka, window, cx| {
        tarkka.show_project(HARBOR, window, cx);
        tarkka.open_palette(None, window, cx);
        tarkka.palette.read(cx).tab()
    });
    assert_eq!(tab, Tab::Commands);
}

fn asking_trust(view: &Entity<Tarkka>, cx: &mut VisualTestContext) -> bool {
    view.read_with(cx, |tarkka, cx| tarkka.asking_trust(cx).is_some())
}

/// The sample project shown, with the list of trusted repositories emptied after it opened,
/// as when the list arrives late.
fn untrusted_window(cx: &mut TestAppContext) -> (Entity<Tarkka>, &mut VisualTestContext) {
    let (view, cx) = tarkka_window(cx);
    assert!(!asking_trust(&view, cx), "the samples are trusted");
    view.update(cx, |tarkka, cx| {
        tarkka.projects.update(cx, |projects, cx| {
            projects.set_trusted_repositories(model::TrustedRepositories::default(), cx)
        })
    });
    cx.run_until_parked();
    (view, cx)
}

#[gpui::test]
fn an_untrusted_project_asks_with_the_keyboard_and_the_crumb_asks_again(cx: &mut TestAppContext) {
    let (view, cx) = untrusted_window(cx);
    assert!(asking_trust(&view, cx));
    let focused = cx.update(|window, cx| view.read(cx).trust_focus.contains_focused(window, cx));
    assert!(focused, "typing would reach the project behind the dialog");

    cx.simulate_keystrokes("escape");
    assert!(!asking_trust(&view, cx));
    let restricted = cx.debug_bounds("restricted").unwrap();
    click(cx, restricted.center());
    assert!(asking_trust(&view, cx));
}

#[gpui::test]
fn the_palette_waits_while_the_trust_dialog_asks(cx: &mut TestAppContext) {
    let (view, cx) = untrusted_window(cx);
    cx.dispatch_action(OpenPalette);
    assert!(!palette_open(&view, cx));
    let focused = cx.update(|window, cx| view.read(cx).trust_focus.contains_focused(window, cx));
    assert!(focused);
}

#[gpui::test]
fn trust_repository_trusts_it_and_the_dialog_closes(cx: &mut TestAppContext) {
    let (view, cx) = untrusted_window(cx);
    let trust = cx.debug_bounds("trust-repository").unwrap();
    click(cx, trust.center());
    assert!(!asking_trust(&view, cx));
    let trusted = view.read_with(cx, |tarkka, cx| tarkka.projects.read(cx).trusts(TARKKA));
    assert_eq!(trusted, Some(true));
    assert!(cx.debug_bounds("restricted").is_none());
}

#[gpui::test]
fn trust_that_cant_be_kept_keeps_asking(cx: &mut TestAppContext) {
    crate::test_support::init(cx);
    // Another repository where the sample was, on a mount Git can't write to.
    let git = Arc::new(FakeGit::default());
    git.replace(Path::new(TARKKA_ROOT));
    git.refuse_writes(Some(RefusedWrite::TrustKey));
    let projects = cx.new(|_| fixtures::trusting(git));
    let (view, cx) =
        cx.add_window_view(|window, cx| Tarkka::new(projects.clone(), Some(TARKKA), window, cx));
    // Reading it again finds no key.
    projects
        .update(cx, |projects, cx| projects.open(TARKKA_ROOT.into(), cx))
        .detach();
    cx.run_until_parked();
    assert!(asking_trust(&view, cx));

    let trust = cx.debug_bounds("trust-repository").unwrap();
    click(cx, trust.center());
    assert!(asking_trust(&view, cx));
    let focused = cx.update(|window, cx| view.read(cx).trust_focus.contains_focused(window, cx));
    assert!(focused, "typing would reach the project behind the dialog");
}

#[gpui::test]
fn run_asks_for_trust_after_not_now(cx: &mut TestAppContext) {
    let (view, cx) = untrusted_window(cx);
    cx.simulate_keystrokes("escape");
    let run = cx.debug_bounds("run").unwrap();
    click(cx, run.center());
    assert!(asking_trust(&view, cx));
    view.read_with(cx, |tarkka, _| {
        assert!(tarkka.run_notice.on(RunControl).is_none())
    });
}

#[gpui::test]
fn changing_the_repository_asks_for_trust_after_not_now(cx: &mut TestAppContext) {
    let (view, cx) = untrusted_window(cx);
    let changes: [fn(&mut ProjectView, &mut Context<ProjectView>); 3] = [
        |project, cx| project.set_all_staged(true, cx),
        |project, cx| project.sync(crate::project::Control::Push, cx),
        |project, cx| project.check_out(Checkout::New("restricted".into()), cx),
    ];
    for change in changes {
        cx.simulate_keystrokes("escape");
        assert!(!asking_trust(&view, cx));
        let project = view.read_with(cx, |tarkka, _| tarkka.project_view().unwrap());
        project.update(cx, change);
        assert!(asking_trust(&view, cx));
    }
}

#[gpui::test]
async fn changing_the_repository_before_its_trust_is_known_does_nothing(cx: &mut TestAppContext) {
    crate::test_support::init(cx);
    let git = Arc::new(model::fixtures::FakeGit::default());
    let projects = cx.new(|_| Projects::new(git));
    let root = PathBuf::from(model::fixtures::TARKKA_ROOT);
    let open = projects.update(cx, |projects, cx| projects.open(root, cx));
    let project = open.await.unwrap();
    let (view, cx) =
        cx.add_window_view(|window, cx| Tarkka::new(projects, Some(project), window, cx));
    cx.run_until_parked();
    let project = view.read_with(cx, |tarkka, _| tarkka.project_view().unwrap());
    project.update(cx, |project, cx| project.set_all_staged(true, cx));
    cx.run_until_parked();
    let (errors, _, _) = view.read_with(cx, |tarkka, cx| tarkka.notices.read(cx).badge(cx));
    assert_eq!(errors, 0);
}

#[gpui::test]
fn not_now_lasts_across_worktrees_until_another_project_shows(cx: &mut TestAppContext) {
    let (view, cx) = untrusted_window(cx);
    cx.simulate_keystrokes("escape");
    search_tarkka(&view, "palette-scopes", cx);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(!asking_trust(&view, cx));

    cx.dispatch_action(OpenPalette);
    cx.simulate_input("harbor");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let project = view.read_with(cx, |tarkka, _| tarkka.project_id());
    assert_eq!(project, Some(HARBOR));
    assert!(asking_trust(&view, cx));
}

#[gpui::test]
fn a_crumb_opens_the_palette_scoped_with_its_input_focused(cx: &mut TestAppContext) {
    let (view, cx) = tarkka_window(cx);
    for (crumb, scope) in [
        ("project", Keyword::Project(None)),
        ("branch", Keyword::Branch),
    ] {
        let bounds = cx.debug_bounds(crumb).unwrap();
        click(cx, bounds.center());
        assert!(palette_open(&view, cx));
        let keyword = view.read_with(cx, |tarkka, cx| tarkka.palette.read(cx).keyword().cloned());
        assert_eq!(keyword, Some(scope));
        assert!(input_focused(&view, cx));
        cx.simulate_keystrokes("escape");
        assert!(!palette_open(&view, cx));
    }
}

#[gpui::test]
fn typing_a_project_and_pressing_enter_opens_it(cx: &mut TestAppContext) {
    let (view, cx) = tarkka_window(cx);
    cx.dispatch_action(OpenPalette);
    cx.simulate_input("harbor");
    cx.simulate_keystrokes("enter");
    assert!(!palette_open(&view, cx));
    let project = view.read_with(cx, |tarkka, _| tarkka.project_id());
    assert_eq!(project, Some(HARBOR));
}

#[gpui::test]
fn the_palettes_gear_opens_settings(cx: &mut TestAppContext) {
    let (view, cx) = tarkka_window(cx);
    cx.dispatch_action(OpenPalette);
    cx.run_until_parked();
    let gear = cx.debug_bounds("palette-settings").unwrap();
    click(cx, gear.center());
    view.read_with(cx, |tarkka, _| {
        assert!(tarkka.settings.is_some());
        assert!(!tarkka.palette_open());
    });
}

#[gpui::test]
fn open_folder_shows_the_repository_picked(cx: &mut TestAppContext) {
    let (view, cx) = tarkka_window(cx);
    let harbor = view.read_with(cx, |tarkka, cx| {
        let projects = tarkka.projects.read(cx);
        projects.project(HARBOR).unwrap().repository.root.clone()
    });
    cx.simulate_keystrokes(&secondary("o"));
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![harbor]));
    cx.run_until_parked();
    let project = view.read_with(cx, |tarkka, _| tarkka.project_id());
    assert_eq!(project, Some(HARBOR));
}

#[gpui::test]
fn open_folder_on_a_linked_worktree_shows_that_worktree(cx: &mut TestAppContext) {
    let (view, cx) = tarkka_window(cx);
    let linked = PathBuf::from("~/code/harbor-wt/tooltip-clip");
    cx.simulate_keystrokes(&secondary("o"));
    cx.simulate_path_prompt_response({
        let linked = linked.clone();
        |_| Some(vec![linked])
    });
    cx.run_until_parked();
    let shown = view.read_with(cx, |tarkka, cx| {
        let (project, worktree) = tarkka.shown_worktree(cx).unwrap();
        (project, worktree.to_path_buf())
    });
    assert_eq!(shown, (HARBOR, linked));
}

#[gpui::test]
fn the_palettes_open_folder_asks_for_a_folder(cx: &mut TestAppContext) {
    let (view, cx) = tarkka_window(cx);
    cx.dispatch_action(OpenPalette);
    cx.simulate_input("open folder");
    cx.simulate_keystrokes("enter");
    assert!(cx.did_prompt_for_paths());
    assert!(!palette_open(&view, cx));
}

#[gpui::test]
fn switch_branch_opens_the_palette_on_branches(cx: &mut TestAppContext) {
    let (view, cx) = tarkka_window(cx);
    cx.simulate_keystrokes(&secondary("b"));
    assert!(palette_open(&view, cx));
    let keyword = view.read_with(cx, |tarkka, cx| tarkka.palette.read(cx).keyword().cloned());
    assert_eq!(keyword, Some(Keyword::Branch));
}

/// The line the editor's cursor is on, counted from zero, and whether the editor has focus.
fn cursor_line(view: &Entity<Tarkka>, cx: &mut VisualTestContext) -> (usize, bool) {
    use crate::text_editing::TextEditing as _;
    cx.update(|window, cx| {
        let project = view.read(cx).project_view().unwrap();
        let editor = project.read(cx).editor().read(cx);
        let text = editor.document().unwrap().read(cx).text();
        let line = text.byte_to_line(editor.selection().cursor());
        (line, editor.focus_handle(cx).is_focused(window))
    })
}

#[gpui::test]
fn ctrl_g_goes_to_the_line_typed_in_the_palette(cx: &mut TestAppContext) {
    let (view, cx) = tarkka_window(cx);
    cx.simulate_keystrokes("ctrl-g");
    let keyword = view.read_with(cx, |tarkka, cx| tarkka.palette.read(cx).keyword().cloned());
    assert_eq!(keyword, Some(Keyword::Line));
    cx.simulate_input("12");
    cx.simulate_keystrokes("enter");
    assert!(!palette_open(&view, cx));
    assert_eq!(cursor_line(&view, cx), (11, true));

    // A number past the end goes to the last line, and `:` in the palette sets the keyword too.
    let last = cx.update(|_, cx| {
        let project = view.read(cx).project_view().unwrap();
        let editor = project.read(cx).editor().read(cx);
        editor.document().unwrap().read(cx).line_count() - 1
    });
    cx.simulate_keystrokes(&secondary("k"));
    cx.simulate_input(":99999");
    cx.simulate_keystrokes("enter");
    assert_eq!(cursor_line(&view, cx), (last, true));
}

#[gpui::test]
fn a_line_that_isnt_a_number_goes_nowhere(cx: &mut TestAppContext) {
    let (view, cx) = tarkka_window(cx);
    let (before, _) = cursor_line(&view, cx);
    cx.simulate_keystrokes("ctrl-g");
    cx.simulate_input("twelve");
    cx.simulate_keystrokes("enter");
    assert!(palette_open(&view, cx));
    assert_eq!(cursor_line(&view, cx).0, before);
}

fn current_branch(view: &Entity<Tarkka>, cx: &mut VisualTestContext) -> Option<String> {
    view.read_with(cx, |tarkka, cx| {
        let projects = tarkka.projects.read(cx);
        let branch = projects.current_branch(tarkka.project_id()?)?;
        Some(branch.to_string())
    })
}

/// The palette on the tarkka sample's branches and worktrees, with `query` typed.
fn search_tarkka(view: &Entity<Tarkka>, query: &str, cx: &mut VisualTestContext) {
    let tarkka = Keyword::Project(Some(model::fixtures::TARKKA));
    view.update_in(cx, |view, window, cx| {
        view.open_palette_scoped(tarkka, window, cx)
    });
    cx.simulate_input(query);
}

#[gpui::test]
fn picking_a_branch_checks_it_out(cx: &mut TestAppContext) {
    let (view, cx) = tarkka_window(cx);
    assert_eq!(
        current_branch(&view, cx).as_deref(),
        Some("feat/command-palette")
    );
    search_tarkka(&view, "master", cx);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(!palette_open(&view, cx));
    assert_eq!(current_branch(&view, cx).as_deref(), Some("master"));
}

#[gpui::test]
fn picking_a_linked_worktree_shows_it_with_its_branch(cx: &mut TestAppContext) {
    let (view, cx) = tarkka_window(cx);
    search_tarkka(&view, "palette-scopes", cx);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let worktree = view.read_with(cx, |tarkka, cx| {
        let (_, worktree) = tarkka.shown_worktree(cx).unwrap();
        worktree.to_path_buf()
    });
    assert_eq!(
        worktree,
        PathBuf::from("~/Projects/tarkka-wt/palette-scopes")
    );
    let branch = view.read_with(cx, |tarkka, cx| tarkka.shown_branch(cx));
    assert_eq!(branch.as_deref(), Some("feat/palette-scopes"));
}

#[gpui::test]
fn a_branch_is_created_in_the_linked_worktree_shown(cx: &mut TestAppContext) {
    let (view, cx) = tarkka_window(cx);
    let main = current_branch(&view, cx);
    search_tarkka(&view, "palette-scopes", cx);
    cx.simulate_keystrokes("enter");
    search_tarkka(&view, "feat/brand-new", cx);
    cx.simulate_keystrokes(&secondary("n"));
    cx.run_until_parked();
    let branch = view.read_with(cx, |tarkka, cx| tarkka.shown_branch(cx));
    assert_eq!(branch.as_deref(), Some("feat/brand-new"));
    assert_eq!(
        current_branch(&view, cx),
        main,
        "the main worktree changed branch"
    );
}

#[gpui::test]
fn ctrl_n_creates_a_branch_named_after_the_query(cx: &mut TestAppContext) {
    let (view, cx) = tarkka_window(cx);
    search_tarkka(&view, "feat/brand-new", cx);
    cx.simulate_keystrokes(&secondary("n"));
    cx.run_until_parked();
    assert!(!palette_open(&view, cx));
    assert_eq!(current_branch(&view, cx).as_deref(), Some("feat/brand-new"));
}

/// The palette on new worktrees of the project shown, with `query` typed.
fn search_new_worktrees(view: &Entity<Tarkka>, query: &str, cx: &mut VisualTestContext) {
    view.update_in(cx, |view, window, cx| {
        view.open_palette_scoped(Keyword::Worktree, window, cx)
    });
    cx.simulate_input(query);
}

/// The worktree shown, and its branch.
fn shown(view: &Entity<Tarkka>, cx: &mut VisualTestContext) -> (PathBuf, Option<String>) {
    view.read_with(cx, |tarkka, cx| {
        let (_, worktree) = tarkka.shown_worktree(cx).unwrap();
        let branch = tarkka.shown_branch(cx).map(|branch| branch.to_string());
        (worktree.to_path_buf(), branch)
    })
}

#[gpui::test]
fn ctrl_n_adds_a_worktree_for_a_new_branch_and_shows_it(cx: &mut TestAppContext) {
    let (view, cx) = tarkka_window(cx);
    search_new_worktrees(&view, "fix/new-thing", cx);
    cx.simulate_keystrokes(&secondary("n"));
    cx.run_until_parked();
    assert!(!palette_open(&view, cx));
    assert_eq!(
        shown(&view, cx),
        (
            PathBuf::from("~/Projects/tarkka-worktrees/fix-new-thing"),
            Some("fix/new-thing".into())
        )
    );
    assert_eq!(
        current_branch(&view, cx).as_deref(),
        Some("feat/command-palette"),
        "the main worktree changed branch"
    );
}

#[gpui::test]
fn picking_a_remote_branch_adds_a_worktree_with_a_local_branch_of_its_name(
    cx: &mut TestAppContext,
) {
    let (view, cx) = tarkka_window(cx);
    search_new_worktrees(&view, "devtools", cx);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(
        shown(&view, cx),
        (
            PathBuf::from("~/Projects/tarkka-worktrees/morgan-devtools-panel"),
            Some("morgan/devtools-panel".into())
        )
    );
}

#[gpui::test]
fn adding_a_worktree_asks_for_trust_after_not_now(cx: &mut TestAppContext) {
    let (view, cx) = untrusted_window(cx);
    cx.simulate_keystrokes("escape");
    let worktrees = |cx: &mut VisualTestContext| {
        view.read_with(cx, |tarkka, cx| {
            let projects = tarkka.projects.read(cx);
            let project = projects.project(model::fixtures::TARKKA).unwrap();
            project.repository.worktrees.len()
        })
    };
    let before = worktrees(cx);
    search_new_worktrees(&view, "fix/new-thing", cx);
    cx.simulate_keystrokes(&secondary("n"));
    cx.run_until_parked();
    assert!(asking_trust(&view, cx));
    assert_eq!(worktrees(cx), before);
}

#[gpui::test]
fn abort_merge_in_the_palette_ends_the_merge(cx: &mut TestAppContext) {
    crate::test_support::init(cx);
    let projects = cx.new(|_| model::fixtures::projects());
    let (view, cx) =
        cx.add_window_view(|window, cx| Tarkka::new(projects, Some(HARBOR), window, cx));
    cx.run_until_parked();
    let merging = |cx: &mut VisualTestContext| {
        view.read_with(cx, |tarkka, cx| {
            let (_, worktree) = tarkka.shown_worktree(cx).unwrap();
            let changes = tarkka.projects.read(cx).changes(worktree).cloned().unwrap();
            (changes.merging().is_some(), changes.conflicted_count())
        })
    };
    assert_eq!(merging(cx), (true, 1));
    view.update_in(cx, |view, window, cx| {
        view.open_palette(Some(Tab::Commands), window, cx)
    });
    cx.simulate_input("abort merge");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(!palette_open(&view, cx));
    assert_eq!(merging(cx), (false, 0));
}

#[gpui::test]
fn a_click_outside_the_palette_closes_it(cx: &mut TestAppContext) {
    let (view, cx) = tarkka_window(cx);
    cx.dispatch_action(OpenPalette);
    cx.run_until_parked();
    let palette = cx.debug_bounds("palette").unwrap();

    click(cx, palette.origin + point(palette.size.width / 2., px(24.)));
    assert!(palette_open(&view, cx));
    assert!(input_focused(&view, cx));

    click(cx, point(px(20.), px(300.)));
    assert!(!palette_open(&view, cx));
}

#[gpui::test]
fn escape_closes_the_palette_wherever_focus_is(cx: &mut TestAppContext) {
    let (view, cx) = tarkka_window(cx);
    cx.dispatch_action(OpenPalette);
    view.update_in(cx, |tarkka, window, cx| {
        window.focus(&tarkka.focus_handle, cx)
    });
    assert!(!input_focused(&view, cx));

    cx.simulate_keystrokes("escape");
    assert!(!palette_open(&view, cx));
}

#[gpui::test]
fn equals_zooms_in_and_zero_resets(cx: &mut TestAppContext) {
    let (_, cx) = tarkka_window(cx);
    let rem = |cx: &mut VisualTestContext| cx.update(|window, _| window.rem_size());
    let at_100 = rem(cx);
    cx.simulate_keystrokes(&format!("{} {}", secondary("="), secondary("=")));
    cx.run_until_parked();
    let zoomed_in = rem(cx);
    assert!(zoomed_in > at_100);
    cx.simulate_keystrokes(&secondary("-"));
    cx.run_until_parked();
    assert!(rem(cx) < zoomed_in);
    cx.simulate_keystrokes(&secondary("0"));
    cx.run_until_parked();
    assert_eq!(rem(cx), at_100);
}

#[gpui::test]
fn the_gear_opens_settings_and_escape_goes_back(cx: &mut TestAppContext) {
    let (view, cx) = tarkka_window(cx);
    let settings_open =
        |cx: &mut VisualTestContext| view.read_with(cx, |tarkka, _| tarkka.settings.is_some());
    let gear = cx.debug_bounds("settings").unwrap();
    click(cx, gear.center());
    assert!(settings_open(cx));

    cx.simulate_keystrokes("escape");
    assert!(!settings_open(cx));
    let project_focused = cx.update(|window, cx| {
        let project = view.read(cx).project_view().unwrap();
        project.focus_handle(cx).is_focused(window)
    });
    assert!(project_focused);

    cx.dispatch_action(OpenSettings);
    assert!(settings_open(cx));

    // The palette over Settings gives focus back to Settings, not the hidden project.
    cx.dispatch_action(OpenPalette);
    cx.simulate_keystrokes("escape");
    assert!(settings_open(cx));
    let settings_focused = cx.update(|window, cx| {
        let settings = &view.read(cx).settings.as_ref().unwrap().view;
        settings.focus_handle(cx).contains_focused(window, cx)
    });
    assert!(settings_focused);
}

#[gpui::test]
fn the_gear_in_settings_goes_back_to_the_project(cx: &mut TestAppContext) {
    let (view, cx) = tarkka_window(cx);
    cx.dispatch_action(OpenSettings);
    let gear = cx.debug_bounds("settings").unwrap();
    click(cx, gear.center());
    view.read_with(cx, |tarkka, _| assert!(tarkka.settings.is_none()));
}

#[cfg(feature = "mocks")]
#[gpui::test]
fn leaving_a_mock_puts_back_the_settings_it_changed(cx: &mut TestAppContext) {
    use settings::Settings;

    use crate::mock_browser::ViewMocks;

    let (view, cx) = tarkka_window(cx);
    let source =
        |cx: &mut VisualTestContext| cx.update(|_, cx| cx.global::<Settings>().source().into());
    let before: String = source(cx);
    cx.dispatch_action(ViewMocks);
    for mock in crate::mocks() {
        let id = mock.id();
        view.update_in(cx, |tarkka, window, cx| {
            tarkka.open_mock(mock, false, window, cx)
        });
        cx.run_until_parked();
        cx.dispatch_action(ViewMocks);
        assert_eq!(source(cx), before, "{id} left its settings behind");
    }
}

#[cfg(feature = "mocks")]
#[gpui::test]
fn opening_settings_over_a_component_mock_leaves_the_mocks(cx: &mut TestAppContext) {
    use crate::mock_browser::ViewMocks;

    let (view, cx) = tarkka_window(cx);
    cx.dispatch_action(ViewMocks);
    let tooltips = components::mocks()
        .into_iter()
        .find(|mock| mock.id() == "tooltip/gallery")
        .unwrap();
    view.update_in(cx, |tarkka, window, cx| {
        tarkka.open_mock(tooltips, true, window, cx)
    });
    cx.run_until_parked();

    cx.dispatch_action(OpenSettings);
    view.read_with(cx, |tarkka, _| {
        assert!(tarkka.mocks.is_none());
        assert!(tarkka.settings.is_some());
    });
}

#[cfg(feature = "mocks")]
#[gpui::test]
fn the_mock_browser_closes_the_palette(cx: &mut TestAppContext) {
    use crate::mock_browser::ViewMocks;

    let (view, cx) = tarkka_window(cx);
    cx.dispatch_action(OpenPalette);
    cx.dispatch_action(ViewMocks);
    assert!(!palette_open(&view, cx));
}

#[cfg(feature = "mocks")]
#[gpui::test]
fn a_demo_starts_on_the_mock_it_names(cx: &mut TestAppContext) {
    use gpui::size;

    cx.update(|cx| {
        theme::init(cx);
        crate::init(cx);
    });
    let projects = cx.new(|_| model::fixtures::projects());
    // GPUI's test windows can't maximize, so the demo opens windowed.
    let size = Some(size(px(960.), px(640.)));
    let opened = cx
        .update(|cx| crate::open_demo_window(projects.clone(), Some("project/unsaved"), size, cx));
    assert_eq!(opened, Ok(()));
    cx.run_until_parked();
    let window = cx.update(|cx| cx.windows()[0]);
    let shown = window
        .update(cx, |root, _, cx| {
            let tarkka = root.downcast::<Tarkka>().unwrap();
            tarkka.read(cx).mocks.as_ref().and_then(MockMode::shown_id)
        })
        .unwrap();
    assert_eq!(shown.as_deref(), Some("project/unsaved"));

    let missing = cx.update(|cx| crate::open_demo_window(projects, Some("project/nope"), size, cx));
    assert!(missing.unwrap_err().contains("`project/nope`"));
}

#[cfg(feature = "mocks")]
#[gpui::test]
fn the_mock_browser_opens_a_mock_and_puts_the_app_back(cx: &mut TestAppContext) {
    use crate::mock_browser::ViewMocks;

    let (view, cx) = tarkka_window(cx);
    let mocks = |cx: &mut VisualTestContext| {
        view.read_with(cx, |tarkka, _| {
            tarkka.mocks.as_ref().map(|mode| mode.shown.is_some())
        })
    };
    let row_height = |cx: &mut VisualTestContext| cx.update(|_, cx| cx.density().row_height);
    let calm = row_height(cx);

    cx.dispatch_action(ViewMocks);
    assert_eq!(mocks(cx), Some(false));

    let browser = view.read_with(cx, |tarkka, _| tarkka.mock_browser().unwrap());
    browser.update(cx, |browser, cx| browser.select_subject("project", cx));
    // The last project mock is the Dense one, which changes the density for the whole app.
    // Right stops at the last mock, however many there are.
    cx.simulate_keystrokes(&["right"; 80].join(" "));
    cx.simulate_keystrokes("enter");
    assert_eq!(mocks(cx), Some(true));
    assert_ne!(row_height(cx), calm);

    cx.dispatch_action(ViewMocks);
    assert_eq!(mocks(cx), Some(false));
    assert_eq!(row_height(cx), calm);

    cx.simulate_keystrokes("escape");
    assert_eq!(mocks(cx), None);
    let project_focused = cx.update(|window, cx| {
        let project = view.read(cx).project_view().unwrap();
        project.focus_handle(cx).is_focused(window)
    });
    assert!(project_focused);
}

/// A window whose projects know the trusted list, which making a repository needs.
fn making_window(cx: &mut TestAppContext) -> (Entity<Tarkka>, &mut VisualTestContext) {
    let (view, cx) = tarkka_window(cx);
    view.update(cx, |tarkka, cx| {
        tarkka.projects.update(cx, |projects, cx| {
            projects.set_trusted_repositories(model::TrustedRepositories::default(), cx)
        })
    });
    (view, cx)
}

/// A request to clone the tarkka sample into ~/Projects as `name`.
fn clone_request(name: &str) -> crate::palette::NewRepository {
    crate::palette::NewRepository {
        url: Some(model::fixtures::TARKKA_ROOT.into()),
        name: name.into(),
        into: Some("~/Projects".into()),
    }
}

#[gpui::test]
fn a_clone_opens_in_the_window_that_started_it_and_says_so(cx: &mut TestAppContext) {
    let (view, cx) = making_window(cx);
    view.update_in(cx, |tarkka, window, cx| {
        tarkka.make_repository(clone_request("tarkka-copy"), window, cx);
        assert!(tarkka.projects.read(cx).cloning().is_some());
    });
    cx.run_until_parked();
    view.read_with(cx, |tarkka, cx| {
        assert!(tarkka.projects.read(cx).cloning().is_none());
        let shown = tarkka.project_id().unwrap();
        let root = &tarkka
            .projects
            .read(cx)
            .project(shown)
            .unwrap()
            .repository
            .root;
        assert_eq!(root, Path::new("~/Projects/tarkka-copy"));
        let notice = tarkka.made_notice.on(Made::Clone).unwrap();
        assert_eq!(notice.title, "Cloned tarkka-copy");
    });
}

#[gpui::test]
fn a_clone_leaves_a_window_that_moved_on_where_it_is(cx: &mut TestAppContext) {
    let (view, cx) = making_window(cx);
    view.update_in(cx, |tarkka, window, cx| {
        tarkka.make_repository(clone_request("tarkka-copy"), window, cx);
        tarkka.show_project(HARBOR, window, cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |tarkka, cx| {
        assert_eq!(tarkka.project_id(), Some(HARBOR));
        let projects = &tarkka.projects.read(cx).projects;
        let copy = Path::new("~/Projects/tarkka-copy");
        assert!(projects.iter().any(|it| it.repository.root == copy));
        assert!(tarkka.made_notice.on(Made::Clone).is_some());
    });
}

/// A second window on `view`'s projects, showing the landing screen.
fn second_window(view: &Entity<Tarkka>, cx: &mut VisualTestContext) -> Entity<Tarkka> {
    let projects = view.read_with(cx, |tarkka, _| tarkka.projects.clone());
    cx.update(|window, cx| cx.new(|cx| Tarkka::new(projects, None, window, cx)))
}

#[gpui::test]
fn every_window_shows_a_clone_running_and_how_it_went(cx: &mut TestAppContext) {
    let (view, cx) = making_window(cx);
    let other = second_window(&view, cx);
    view.update_in(cx, |tarkka, window, cx| {
        tarkka.make_repository(clone_request("tarkka-copy"), window, cx)
    });
    other.read_with(cx, |other, cx| {
        // With no notice shown, the activity is the clone running.
        assert!(other.made_notice.shown().is_none());
        assert!(other.made_activity(cx).is_some());
    });
    cx.run_until_parked();
    other.read_with(cx, |other, _| {
        let notice = other.made_notice.on(Made::Clone).unwrap();
        assert_eq!(notice.title, "Cloned tarkka-copy");
        // Only the window that asked opens it.
        assert_eq!(other.project_id(), None);
    });
}

#[gpui::test]
fn a_second_clone_while_one_runs_says_so(cx: &mut TestAppContext) {
    let (view, cx) = making_window(cx);
    view.update_in(cx, |tarkka, window, cx| {
        tarkka.make_repository(clone_request("tarkka-copy"), window, cx);
        tarkka.make_repository(clone_request("tarkka-copy"), window, cx);
        let notice = tarkka.made_notice.on(Made::Clone).unwrap();
        assert_eq!(notice.title, "Already cloning tarkka-copy");
    });
}

#[gpui::test]
fn a_new_repository_opens_trusted_or_says_why_git_refused(cx: &mut TestAppContext) {
    let (view, cx) = making_window(cx);
    let other = second_window(&view, cx);
    let request = || crate::palette::NewRepository {
        url: None,
        name: "lantern-docs".into(),
        into: Some("~/Projects".into()),
    };
    view.update_in(cx, |tarkka, window, cx| {
        tarkka.make_repository(request(), window, cx)
    });
    cx.run_until_parked();
    view.read_with(cx, |tarkka, cx| {
        let shown = tarkka.project_id().unwrap();
        let projects = tarkka.projects.read(cx);
        let root = &projects.project(shown).unwrap().repository.root;
        assert_eq!(root, Path::new("~/Projects/lantern-docs"));
        assert_eq!(projects.trusts(shown), Some(true));
        assert!(tarkka.made_notice.on(Made::New).is_none());
    });

    // The same folder again has a repository in it.
    view.update_in(cx, |tarkka, window, cx| {
        tarkka.make_repository(request(), window, cx)
    });
    cx.run_until_parked();
    view.read_with(cx, |tarkka, _| {
        let notice = tarkka.made_notice.on(Made::New).unwrap();
        let folder = Path::new("~/Projects").join("lantern-docs");
        assert_eq!(
            notice.title,
            format!("Couldn't create {}", folder.display())
        );
    });
    // Only the window that asked says so.
    other.read_with(cx, |other, _| assert!(other.made_notice.shown().is_none()));
}

/// An active window, as one the user is looking at, on the tarkka sample, where Git refuses
/// to push. Harbor is open too.
async fn refusing_window(cx: &mut TestAppContext) -> (Entity<Tarkka>, &mut VisualTestContext) {
    crate::test_support::init(cx);
    let git = model::fixtures::FakeGit::default();
    git.refuse_writes(Some(model::fixtures::RefusedWrite::Push));
    let projects = cx.new(|_| model::fixtures::trusting(Arc::new(git)));
    let open = |root: &str, cx: &mut TestAppContext| {
        projects.update(cx, |projects, cx| projects.open(root.into(), cx))
    };
    let tarkka = open(model::fixtures::TARKKA_ROOT, cx).await.unwrap();
    open("~/code/harbor", cx).await.unwrap();
    let (view, cx) =
        cx.add_window_view(|window, cx| Tarkka::new(projects, Some(tarkka), window, cx));
    cx.update(|window, _| window.activate_window());
    view.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    (view, cx)
}

/// Starts a push Git refuses.
fn start_refused_push(view: &Entity<Tarkka>, cx: &mut VisualTestContext) {
    let project = view.read_with(cx, |tarkka, _| tarkka.project_view().unwrap());
    project.update(cx, |project, cx| {
        project.sync(crate::project::Control::Push, cx)
    });
}

fn toasts(cx: &mut VisualTestContext) -> usize {
    let notices = cx.update(|_, cx| Notices::global(cx));
    notices.read_with(cx, |notices, _| notices.toasts().len())
}

#[gpui::test]
async fn a_push_refused_after_the_window_moved_on_toasts(cx: &mut TestAppContext) {
    let (view, cx) = refusing_window(cx).await;
    start_refused_push(&view, cx);
    view.update_in(cx, |tarkka, window, cx| {
        tarkka.show_project(HARBOR, window, cx)
    });
    cx.run_until_parked();
    assert_eq!(toasts(cx), 1);
}

#[gpui::test]
async fn a_push_refused_behind_settings_toasts(cx: &mut TestAppContext) {
    let (view, cx) = refusing_window(cx).await;
    start_refused_push(&view, cx);
    view.update_in(cx, |tarkka, window, cx| tarkka.open_settings(window, cx));
    cx.run_until_parked();
    assert_eq!(toasts(cx), 1);
}

#[gpui::test]
async fn a_push_refused_while_its_button_shows_doesnt_toast(cx: &mut TestAppContext) {
    let (view, cx) = refusing_window(cx).await;
    start_refused_push(&view, cx);
    cx.run_until_parked();
    assert_eq!(toasts(cx), 0);
}

#[gpui::test]
fn a_refused_create_toasts_while_another_window_is_the_active_one(cx: &mut TestAppContext) {
    let (view, cx) = making_window(cx);
    let request = || crate::palette::NewRepository {
        url: None,
        name: "lantern-docs".into(),
        into: Some("~/Projects".into()),
    };
    view.update_in(cx, |tarkka, window, cx| {
        tarkka.make_repository(request(), window, cx)
    });
    cx.run_until_parked();
    // Another window takes the focus, and its title bar claims.
    let projects = view.read_with(cx, |tarkka, _| tarkka.projects.clone());
    let other = cx.update(|_, cx| {
        cx.open_window(gpui::WindowOptions::default(), |window, cx| {
            cx.new(|cx| Tarkka::new(projects, None, window, cx))
        })
        .unwrap()
    });
    other
        .update(cx, |_, window, cx| {
            window.activate_window();
            cx.notify();
        })
        .unwrap();
    cx.deactivate_window();
    cx.run_until_parked();

    // The same folder again has a repository in it.
    view.update_in(cx, |tarkka, window, cx| {
        assert!(!window.is_window_active());
        tarkka.make_repository(request(), window, cx)
    });
    cx.run_until_parked();
    assert_eq!(toasts(cx), 1);
}

/// Stash, Pull and Pop show while nothing is conflicted, and leave once a conflict is, as after a
/// stash that popped with conflicts, since Git refuses each of them then.
#[gpui::test]
fn a_conflict_hides_what_git_would_refuse(cx: &mut TestAppContext) {
    crate::test_support::init(cx);
    let shown = |uncommitted: fn(&mut Vec<model::FileChange>), cx: &mut TestAppContext| {
        let projects = cx.new(|_| model::fixtures::stashed_projects(uncommitted));
        let (_, cx) =
            cx.add_window_view(|window, cx| Tarkka::new(projects, Some(TARKKA), window, cx));
        cx.run_until_parked();
        ["Stash", "Pull", "Stashed(Pop)"].map(|control| cx.debug_bounds(control).is_some())
    };
    assert_eq!(shown(|_| {}, cx), [true; 3]);
    let conflicted = |files: &mut Vec<model::FileChange>| {
        files[0].worktree = Some(model::FileStatus::Conflicted);
    };
    assert_eq!(shown(conflicted, cx), [false; 3]);
}

fn menu_open<K: 'static, V: PopoverHost<K>>(view: &Entity<V>, cx: &mut VisualTestContext) -> bool {
    view.update(cx, |view, _| view.popover().key().is_some())
}

/// A window on the tarkka sample that reports focus changes, as one the user is looking at.
fn active_window(cx: &mut TestAppContext) -> (Entity<Tarkka>, &mut VisualTestContext) {
    let (view, cx) = tarkka_window(cx);
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    (view, cx)
}

#[gpui::test]
fn escape_closes_a_settings_menu_in_the_palette_before_the_palette(cx: &mut TestAppContext) {
    let (view, cx) = active_window(cx);
    cx.dispatch_action(OpenPalette);
    cx.simulate_input("theme");
    let palette = view.read_with(cx, |tarkka, _| tarkka.palette.clone());
    palette.update_in(cx, |palette, window, cx| {
        palette.open_popover("theme", window, cx)
    });
    cx.run_until_parked();
    assert!(menu_open(&palette, cx));

    cx.simulate_keystrokes("escape");
    assert!(!menu_open(&palette, cx));
    assert!(
        palette_open(&view, cx),
        "Escape closed the palette with the menu"
    );
    assert!(input_focused(&view, cx));
    cx.simulate_keystrokes("escape");
    assert!(!palette_open(&view, cx));
}

#[gpui::test]
fn escape_closes_a_settings_menu_before_settings(cx: &mut TestAppContext) {
    let (view, cx) = active_window(cx);
    cx.dispatch_action(OpenSettings);
    let settings = view.read_with(cx, |tarkka, _| {
        tarkka.settings.as_ref().unwrap().view.clone()
    });
    settings.update_in(cx, |settings, window, cx| {
        settings.open_popover("theme", window, cx)
    });
    cx.run_until_parked();
    assert!(menu_open(&settings, cx));

    cx.simulate_keystrokes("escape");
    assert!(!menu_open(&settings, cx));
    let settings_open =
        |cx: &mut VisualTestContext| view.read_with(cx, |tarkka, _| tarkka.settings.is_some());
    assert!(settings_open(cx), "Escape closed Settings with the menu");
    cx.simulate_keystrokes("escape");
    assert!(!settings_open(cx));
}

#[gpui::test]
fn escape_closes_the_run_picker_and_gives_the_focus_back(cx: &mut TestAppContext) {
    let (view, cx) = active_window(cx);
    let before = cx.update(|window, cx| window.focused(cx)).unwrap();
    view.update_in(cx, |tarkka, window, cx| tarkka.open_popover((), window, cx));
    cx.run_until_parked();
    assert!(menu_open(&view, cx));

    cx.simulate_keystrokes("escape");
    assert!(!menu_open(&view, cx));
    cx.update(|window, _| assert!(before.is_focused(window)));
}

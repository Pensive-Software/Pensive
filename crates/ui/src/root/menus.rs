//! The title bar's menus: opens the palette as one, and says which part of the bar it's under.

use components::TitleBarCrumb;
use gpui::{App, Context, Window};

use super::Tarkka;
use crate::palette::TitleMenu;

impl Tarkka {
    /// Opens the palette as `menu`, under the part of the title bar that was clicked.
    pub(super) fn open_menu(
        &mut self,
        menu: TitleMenu,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_palette(None, window, cx);
        if !self.palette_open() {
            return;
        }
        let shown = self.shown_worktree(cx);
        let shown = shown.map(|(project, worktree)| (project, worktree.to_path_buf()));
        self.palette
            .update(cx, |palette, cx| palette.open_menu(shown, menu, cx));
    }

    /// The part of the title bar the palette is open under, while it's open as a menu.
    pub(super) fn open_title_menu(&self, cx: &App) -> Option<TitleBarCrumb> {
        let menu = self.palette.read(cx).menu();
        Some(match menu.filter(|_| self.palette_open())? {
            TitleMenu::Project => TitleBarCrumb::Project,
            TitleMenu::Branch => TitleBarCrumb::Branch,
            TitleMenu::Worktrees => TitleBarCrumb::Worktrees,
        })
    }
}

#[cfg(test)]
#[expect(clippy::disallowed_methods, reason = "tests click at window pixels")]
mod tests {
    use gpui::{
        AppContext as _, Entity, Focusable as _, TestAppContext, VisualTestContext, point, px,
    };
    use model::fixtures::{self, HARBOR};

    use super::*;
    use crate::{
        palette::Keyword,
        test_support::{click, tarkka_window},
    };

    /// Harbor's window on the worktrees agents left behind.
    fn harbor(cx: &mut TestAppContext) -> (Entity<Tarkka>, &mut VisualTestContext) {
        crate::test_support::init(cx);
        let projects = cx.new(|_| fixtures::leftover_projects());
        let (view, cx) =
            cx.add_window_view(|window, cx| Tarkka::new(projects, Some(HARBOR), window, cx));
        cx.run_until_parked();
        (view, cx)
    }

    /// The menu open under the title bar, and the keyword of the palette's list.
    fn open(
        view: &Entity<Tarkka>,
        cx: &mut VisualTestContext,
    ) -> (Option<TitleMenu>, Option<Keyword>) {
        view.read_with(cx, |tarkka, cx| {
            let palette = tarkka.palette.read(cx);
            let menu = palette.menu().filter(|_| tarkka.palette_open());
            (menu, palette.keyword().cloned())
        })
    }

    fn click_crumb(crumb: &'static str, cx: &mut VisualTestContext) {
        let bounds = cx.debug_bounds(crumb).unwrap();
        click(cx, bounds.center());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn each_part_of_the_title_bar_opens_its_menu_with_the_search_focused(cx: &mut TestAppContext) {
        let (view, cx) = harbor(cx);
        for (crumb, menu) in [
            ("project", TitleMenu::Project),
            ("branch", TitleMenu::Branch),
            ("worktrees", TitleMenu::Worktrees),
        ] {
            click_crumb(crumb, cx);
            assert_eq!(open(&view, cx), (Some(menu), None));
            let focused =
                cx.update(|window, cx| view.read(cx).palette.focus_handle(cx).is_focused(window));
            assert!(focused, "{crumb}'s menu doesn't take what's typed");
            assert_eq!(
                cx.debug_bounds("palette"),
                None,
                "the palette covers the window"
            );
            cx.simulate_keystrokes("escape");
            assert_eq!(open(&view, cx).0, None);
        }
    }

    #[gpui::test]
    fn a_click_outside_a_menu_closes_it_and_so_does_one_on_its_crumb(cx: &mut TestAppContext) {
        let (view, cx) = harbor(cx);
        click_crumb("branch", cx);
        click(cx, point(px(900.), px(600.)));
        cx.run_until_parked();
        assert_eq!(open(&view, cx).0, None, "a click outside left it open");
        click_crumb("branch", cx);
        click_crumb("branch", cx);
        assert_eq!(open(&view, cx).0, None, "a click on its crumb left it open");
        click_crumb("branch", cx);
        click_crumb("worktrees", cx);
        assert_eq!(open(&view, cx).0, Some(TitleMenu::Worktrees));
    }

    #[gpui::test]
    fn typing_in_the_branch_menu_finds_a_remote_branch_to_check_out(cx: &mut TestAppContext) {
        // Harbor is left merging, which Git won't switch branch in.
        let (view, cx) = tarkka_window(cx);
        click_crumb("branch", cx);
        cx.simulate_input("devtools");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(open(&view, cx).0, None);
        let branch = view.read_with(cx, |tarkka, cx| tarkka.shown_branch(cx));
        assert_eq!(branch.as_deref(), Some("morgan/devtools-panel"));
    }

    #[gpui::test]
    fn a_menus_command_goes_on_to_the_palettes_list_over_the_window(cx: &mut TestAppContext) {
        let (view, cx) = harbor(cx);
        click_crumb("worktrees", cx);
        // Up from the first row wraps to the last, the command under the rule.
        cx.simulate_keystrokes("up enter");
        cx.run_until_parked();
        assert_eq!(open(&view, cx), (None, Some(Keyword::Worktree)));
        assert!(view.read_with(cx, |tarkka, _| tarkka.palette_open()));
        assert!(
            cx.debug_bounds("palette").is_some(),
            "the palette isn't drawn"
        );
    }

    #[gpui::test]
    fn the_worktree_menus_trash_deletes_a_merged_worktree(cx: &mut TestAppContext) {
        let (view, cx) = harbor(cx);
        click_crumb("worktrees", cx);
        // fix/tooltip-clip, the third row, is merged and has nothing uncommitted.
        let palette = view.read_with(cx, |tarkka, _| tarkka.palette.clone());
        palette.update(cx, |palette, cx| palette.delete_row(2, cx));
        cx.run_until_parked();
        let left = view.read_with(cx, |tarkka, cx| {
            let repository = &tarkka.projects.read(cx).project(HARBOR).unwrap().repository;
            let mut worktrees = repository.worktrees.iter();
            worktrees.any(|it| it.branch.as_deref() == Some("fix/tooltip-clip"))
        });
        assert!(!left, "the worktree is still there");
        assert_eq!(open(&view, cx).0, Some(TitleMenu::Worktrees));
    }

    #[gpui::test]
    fn a_keyword_typed_in_a_menu_is_searched_for_as_typed(cx: &mut TestAppContext) {
        let (view, cx) = harbor(cx);
        click_crumb("project", cx);
        cx.simulate_input("branch:");
        cx.simulate_keystrokes("tab");
        assert_eq!(open(&view, cx), (Some(TitleMenu::Project), None));
    }
}

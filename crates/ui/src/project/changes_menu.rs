//! The Changes panel's menus: on an uncommitted file's row, and behind the More button on the
//! Uncommitted row.

use std::path::{Path, PathBuf};

use components::{ContextMenu, IconButton, IconName};
use gpui::{AnyElement, ClipboardItem, Context, Pixels, Point, Window, div, prelude::*};

use super::{Control, DiscardVerb, ProjectView};
use crate::{
    popover::{self, Popover, PopoverHost},
    view_callback, view_callback_with,
};

/// The menu that's open in the Changes panel.
pub(crate) struct ChangesMenu {
    /// Where it was opened, in the window.
    position: Point<Pixels>,
    on: MenuOn,
}

enum MenuOn {
    File {
        path: PathBuf,
        /// What discarding the file does, unless Git won't set it aside now, as in a merge.
        discard: Option<DiscardVerb>,
    },
    /// The More button, for every uncommitted file.
    Uncommitted,
    /// The row of the branch's newest commit.
    NewestCommit {
        /// Whether it can be undone, which a merge can't.
        undo: bool,
    },
}

#[derive(Clone, Copy)]
enum Item {
    Discard,
    CopyPath,
    Stash,
    DiscardAll,
    Amend,
    UndoCommit,
}

impl ChangesMenu {
    fn items(&self) -> Vec<(IconName, &'static str, Item)> {
        match &self.on {
            MenuOn::File { discard, .. } => {
                let discard = discard.map(|verb| (verb.icon(), verb.name(), Item::Discard));
                let copy = (IconName::Copy, "Copy path", Item::CopyPath);
                discard.into_iter().chain([copy]).collect()
            }
            MenuOn::Uncommitted => {
                let discard = DiscardVerb::Discard.icon();
                vec![
                    (IconName::Archive, "Stash changes", Item::Stash),
                    (discard, "Discard all changes", Item::DiscardAll),
                ]
            }
            MenuOn::NewestCommit { undo } => {
                let amend = IconName::GitCommitHorizontal;
                let amend = (amend, "Amend commit…", Item::Amend);
                let undo = undo.then_some((IconName::RotateCcw, "Undo commit", Item::UndoCommit));
                [amend].into_iter().chain(undo).collect()
            }
        }
    }

    /// The file whose row it's open on, if it's on one.
    fn file(&self) -> Option<&Path> {
        match &self.on {
            MenuOn::File { path, .. } => Some(path),
            MenuOn::Uncommitted | MenuOn::NewestCommit { .. } => None,
        }
    }
}

impl PopoverHost<ChangesMenu> for ProjectView {
    fn popover(&mut self) -> &mut Popover<ChangesMenu> {
        &mut self.changes_panel.menu
    }
}

impl ProjectView {
    /// Opens the menu at `position` on the row of the uncommitted file at `path`, in place of
    /// the path that shows while the pointer rests there.
    pub(super) fn open_file_menu(
        &mut self,
        path: PathBuf,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let changes = self.changes(cx);
        let Some(file) = changes.file(&path) else {
            return;
        };
        let discard = changes.offers_stash().then(|| DiscardVerb::of(file));
        self.tooltip = None;
        self.tooltip_delay = None;
        let on = MenuOn::File { path, discard };
        self.open_popover(ChangesMenu { position, on }, window, cx);
    }

    /// Opens the More button's menu at `position`, while there's something to stash or discard.
    fn open_more_menu(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.changes(cx).offers_stash() {
            let on = MenuOn::Uncommitted;
            self.open_popover(ChangesMenu { position, on }, window, cx);
        }
    }

    /// Opens the menu at `position` on the row of the branch's newest commit, while Git can
    /// amend it or take it off.
    pub(super) fn open_commit_menu(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.rewritable(cx).is_some() {
            let undo = self.changes(cx).can_undo_commit();
            let on = MenuOn::NewestCommit { undo };
            self.open_popover(ChangesMenu { position, on }, window, cx);
        }
    }

    /// Whether the menu is open on the newest commit, whose row stays filled meanwhile.
    pub(super) fn commit_menu_open(&self) -> bool {
        let menu = self.changes_panel.menu.key();
        menu.is_some_and(|menu| matches!(menu.on, MenuOn::NewestCommit { .. }))
    }

    /// Whether the menu is open on the file at `path`, whose row stays filled meanwhile.
    pub(super) fn file_menu_on(&self, path: &Path) -> bool {
        let menu = self.changes_panel.menu.key();
        menu.is_some_and(|menu| menu.file() == Some(path))
    }

    fn pick_changes_menu(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((item, path)) = self.changes_panel.menu.key().and_then(|menu| {
            let item = menu.items().get(index).map(|(_, _, item)| *item)?;
            Some((item, menu.file().map(Path::to_path_buf)))
        }) else {
            return;
        };
        PopoverHost::<ChangesMenu>::close_popover(self, window, cx);
        match (item, path) {
            (Item::Discard, Some(path)) => self.discard(vec![path], cx),
            (Item::CopyPath, Some(path)) => {
                let path = path.display().to_string();
                cx.write_to_clipboard(ClipboardItem::new_string(path));
            }
            (Item::Stash, _) => self.stash(cx),
            (Item::DiscardAll, _) => self.discard_all(cx),
            (Item::Amend, _) => self.start_amend(window, cx),
            (Item::UndoCommit, _) => self.undo_last_commit(window, cx),
            (Item::Discard | Item::CopyPath, None) => {}
        }
    }

    /// The menu at the place it was opened, drawn above every pane.
    pub(super) fn changes_menu(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let (menu, opened) = self.changes_panel.menu.shown()?;
        let items = menu
            .items()
            .into_iter()
            .map(|(icon, label, _)| (icon, label));
        let menu = ContextMenu::new(items)
            .position(menu.position)
            .opened(opened)
            .on_pick(view_callback_with(cx, Self::pick_changes_menu))
            .on_close(popover::dismiss::<ChangesMenu, _>(cx));
        let menu = div()
            .on_action(popover::close_on_escape::<ChangesMenu, _>(cx))
            .child(menu);
        Some(menu.into_any_element())
    }

    /// The More button on the Uncommitted row while there's something to stash or discard, which
    /// opens the menu with both. A stash's notices show on it, the palette's too.
    pub(super) fn more_button(
        &self,
        offered: bool,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        // It stays while a stash's outcome shows, though the files are gone by then.
        let shown = offered || self.notice.on(Control::Stash).is_some();
        shown.then(|| {
            let button = IconButton::new("more", IconName::Ellipsis)
                .tooltip("More")
                .busy(self.is_running(Control::Stash, cx))
                .outcome(self.notice.tone(Control::Stash))
                .on_click(view_callback(cx, |this: &mut Self, window, cx| {
                    this.open_more_menu(window.mouse_position(), window, cx)
                }));
            self.with_notice(Control::Stash, button, cx)
        })
    }

    /// Opens the newest commit's menu with `highlighted` filled, as if its row had been
    /// right-clicked at `position` in the window.
    #[cfg(feature = "mocks")]
    pub fn show_commit_menu(
        &mut self,
        position: Point<Pixels>,
        highlighted: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_commit_menu(position, window, cx);
        self.changes_panel.menu.highlight(highlighted);
    }

    /// Opens the menu on the row of the uncommitted file at `path`, or the More button's with
    /// none, with `highlighted` filled, as if it had been opened at `position` in the window.
    #[cfg(feature = "mocks")]
    pub fn show_changes_menu(
        &mut self,
        path: Option<&str>,
        position: Point<Pixels>,
        highlighted: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match path {
            Some(path) => self.open_file_menu(path.into(), position, window, cx),
            None => self.open_more_menu(position, window, cx),
        }
        self.changes_panel.menu.highlight(highlighted);
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, point};
    use model::fixtures;

    use super::*;
    use crate::test_support::{click, project_window};

    const PALETTE: &str = "crates/components/src/palette.rs";

    /// Right-clicks down the Changes panel until a row opens the menu, and returns the path of
    /// the file it's on.
    fn right_click_a_file(view: &Entity<ProjectView>, cx: &mut VisualTestContext) -> PathBuf {
        let rem = cx.update(|window, _| window.rem_size());
        let at = |y: f32| point(theme::dp(150.).to_pixels(rem), theme::dp(y).to_pixels(rem));
        (0..100)
            .find_map(|step| {
                let position = at(step as f32 * 8.);
                cx.simulate_mouse_down(position, MouseButton::Right, Modifiers::none());
                cx.simulate_mouse_up(position, MouseButton::Right, Modifiers::none());
                cx.run_until_parked();
                view.read_with(cx, |view, _| {
                    let menu = view.changes_panel.menu.key()?;
                    menu.file().map(Path::to_path_buf)
                })
            })
            .expect("no row opened the menu")
    }

    fn labels(view: &Entity<ProjectView>, cx: &mut VisualTestContext) -> Vec<&'static str> {
        view.read_with(cx, |view, _| {
            let menu = view.changes_panel.menu.key().expect("the menu is open");
            let items = menu.items().into_iter();
            items.map(|(_, label, _)| label).collect()
        })
    }

    fn uncommitted(view: &Entity<ProjectView>, cx: &mut VisualTestContext) -> Vec<PathBuf> {
        view.read_with(cx, |view, cx| {
            let files = view.changes(cx).uncommitted.clone();
            files.into_iter().map(|file| file.path).collect()
        })
    }

    #[gpui::test]
    async fn a_right_clicked_file_offers_discard_which_discards_it(cx: &mut TestAppContext) {
        let (view, _, cx) = project_window(fixtures::TARKKA_ROOT.into(), cx).await;
        assert_eq!(right_click_a_file(&view, cx), Path::new(PALETTE));
        assert_eq!(labels(&view, cx), ["Discard changes", "Copy path"]);

        view.update_in(cx, |view, window, cx| view.pick_changes_menu(0, window, cx));
        cx.run_until_parked();
        assert!(!uncommitted(&view, cx).contains(&PathBuf::from(PALETTE)));
        view.read_with(cx, |view, _| {
            assert!(view.changes_panel.menu.key().is_none())
        });
    }

    #[gpui::test]
    async fn a_file_no_commit_has_is_offered_for_deletion(cx: &mut TestAppContext) {
        let (view, _, cx) = project_window(fixtures::TARKKA_ROOT.into(), cx).await;
        let new = "crates/components/src/palette/row.rs";
        view.update_in(cx, |view, window, cx| {
            view.open_file_menu(new.into(), Point::default(), window, cx)
        });
        assert_eq!(labels(&view, cx), ["Delete file", "Copy path"]);
    }

    /// Harbor's sample is partway through a merge, where Git's stash would end the merge.
    #[gpui::test]
    async fn a_merge_left_to_finish_offers_no_discard(cx: &mut TestAppContext) {
        let (view, _, cx) = project_window("~/code/harbor".into(), cx).await;
        right_click_a_file(&view, cx);
        assert_eq!(labels(&view, cx), ["Copy path"]);
        assert!(cx.debug_bounds("Stash").is_none(), "More is offered");
    }

    #[gpui::test]
    async fn the_newest_commit_alone_offers_amend_and_undo(cx: &mut TestAppContext) {
        let (view, _, cx) = project_window(fixtures::TARKKA_ROOT.into(), cx).await;
        let rem = cx.update(|window, _| window.rem_size());
        let at = |y: f32| point(theme::dp(150.).to_pixels(rem), theme::dp(y).to_pixels(rem));
        // Down the panel: the files' rows open their own menu, then the newest commit's opens,
        // and under it the older commits' rows open none, so the last menu stays.
        let mut opened_on_commit = Vec::new();
        for step in 0..100 {
            let position = at(step as f32 * 8.);
            cx.simulate_mouse_down(position, MouseButton::Right, Modifiers::none());
            cx.simulate_mouse_up(position, MouseButton::Right, Modifiers::none());
            cx.run_until_parked();
            if view.read_with(cx, |view, _| view.commit_menu_open()) {
                opened_on_commit.push(step);
                assert_eq!(labels(&view, cx), ["Amend commit…", "Undo commit"]);
                view.update_in(cx, |view, window, cx| {
                    PopoverHost::<ChangesMenu>::close_popover(view, window, cx)
                });
            }
        }
        let rows = opened_on_commit
            .windows(2)
            .filter(|steps| steps[1] != steps[0] + 1);
        assert!(!opened_on_commit.is_empty(), "no commit opened the menu");
        assert_eq!(rows.count(), 0, "more than one commit's row opened it");
        assert!(opened_on_commit.len() <= 5, "a row is 30 dp tall");

        view.update_in(cx, |view, window, cx| {
            view.open_commit_menu(Point::default(), window, cx);
            view.pick_changes_menu(0, window, cx)
        });
        assert!(view.read_with(cx, |view, cx| view.amending(cx).is_some()));
    }

    /// Harbor's merge, committed once its conflicted file is staged, is a merge commit. Undoing
    /// it and committing again would make an ordinary commit.
    #[gpui::test]
    async fn a_merge_commit_offers_amend_but_not_undo(cx: &mut TestAppContext) {
        let (view, projects, cx) = project_window("~/code/harbor".into(), cx).await;
        let harbor = Path::new("~/code/harbor");
        let conflicted = uncommitted(&view, cx).into_iter().find(|path| {
            view.read_with(cx, |view, cx| {
                let changes = view.changes(cx);
                changes.file(path).is_some_and(|file| file.is_conflicted())
            })
        });
        let conflicted = conflicted.expect("the sample has no conflict");
        projects.update(cx, |projects, cx| {
            projects.set_staged(harbor, &conflicted, true, cx)
        });
        let commit = projects.update(cx, |projects, cx| {
            projects.commit(harbor, "Merge the other branch".into(), cx)
        });
        commit.await.unwrap();
        cx.run_until_parked();
        let merge = view.read_with(cx, |view, cx| view.changes(cx).commits[0].clone());
        assert!(merge.merge);

        view.update_in(cx, |view, window, cx| {
            view.open_commit_menu(Point::default(), window, cx)
        });
        assert_eq!(labels(&view, cx), ["Amend commit…"]);
        view.update_in(cx, |view, window, cx| {
            PopoverHost::<ChangesMenu>::close_popover(view, window, cx);
            view.undo_last_commit(window, cx)
        });
        cx.run_until_parked();
        let newest = view.read_with(cx, |view, cx| view.changes(cx).commits[0].sha.clone());
        assert_eq!(newest, merge.sha, "it undid the merge");
    }

    #[gpui::test]
    async fn the_more_button_offers_to_stash_or_discard_everything(cx: &mut TestAppContext) {
        let (view, projects, cx) = project_window(fixtures::TARKKA_ROOT.into(), cx).await;
        let more = cx.debug_bounds("Stash").expect("More isn't drawn");
        click(cx, more.center());
        cx.run_until_parked();
        assert_eq!(labels(&view, cx), ["Stash changes", "Discard all changes"]);

        view.update_in(cx, |view, window, cx| view.pick_changes_menu(1, window, cx));
        cx.run_until_parked();
        assert_eq!(uncommitted(&view, cx), Vec::<PathBuf>::new());
        let discards = projects.read_with(cx, |projects, _| {
            projects.discarded(Path::new(fixtures::TARKKA_ROOT)).count()
        });
        assert_eq!(discards, 1, "it stashed instead, or did nothing");
    }
}

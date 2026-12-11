//! Discarding uncommitted files from the Changes panel: the menu on a file's row, the line that
//! offers Undo where the row was, and where the selection goes.

use std::path::{Path, PathBuf};

use components::{Button, ButtonStyle, ContextMenu, FadeText, Icon, IconName, ListRow};
use gpui::{
    AnyElement, App, ClipboardItem, Context, ElementId, Pixels, Point, SharedString, Window, div,
    prelude::*,
};
use model::{Discarded, FileChange, FileKey, Source};
use theme::{ActiveTheme, IconSize, Typeset};

use super::{Panel, ProjectView};
use crate::{
    popover::{self, Popover, PopoverHost},
    view_callback, view_callback_with,
};

/// What discarding a file's changes does to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DiscardVerb {
    /// Puts it back as the last commit has it.
    Discard,
    /// Deletes it, since no commit has it.
    Delete,
}

impl DiscardVerb {
    pub fn of(file: &FileChange) -> Self {
        Self::deleting(file.is_new())
    }

    fn deleting(deleted: bool) -> Self {
        if deleted { Self::Delete } else { Self::Discard }
    }

    pub fn icon(self) -> IconName {
        match self {
            Self::Discard => IconName::RotateCcw,
            Self::Delete => IconName::Trash2,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Discard => "Discard changes",
            Self::Delete => "Delete file",
        }
    }

    /// What the palette calls it for the file named `name`.
    pub fn command(self, name: &str) -> String {
        match self {
            Self::Discard => format!("Discard changes to {name}"),
            Self::Delete => format!("Delete {name}"),
        }
    }

    fn done(self) -> &'static str {
        match self {
            Self::Discard => "Discarded",
            Self::Delete => "Deleted",
        }
    }
}

/// The Changes panel's menu, open on an uncommitted file's row.
pub(crate) struct FileMenu {
    /// Where it was opened, in the window.
    position: Point<Pixels>,
    pub path: PathBuf,
    /// What discarding the file does, unless Git won't set it aside now, as in a merge.
    discard: Option<DiscardVerb>,
}

#[derive(Clone, Copy)]
enum Item {
    Discard,
    CopyPath,
}

impl FileMenu {
    fn items(&self) -> Vec<(IconName, &'static str, Item)> {
        let discard = self
            .discard
            .map(|verb| (verb.icon(), verb.name(), Item::Discard));
        let copy = (IconName::Copy, "Copy path", Item::CopyPath);
        discard.into_iter().chain([copy]).collect()
    }
}

impl PopoverHost<FileMenu> for ProjectView {
    fn popover(&mut self) -> &mut Popover<FileMenu> {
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
        let menu = FileMenu {
            position,
            path,
            discard,
        };
        self.open_popover(menu, window, cx);
    }

    /// Whether the menu is open on the file at `path`, whose row stays filled meanwhile.
    pub(super) fn file_menu_on(&self, path: &Path) -> bool {
        let menu = self.changes_panel.menu.key();
        menu.is_some_and(|menu| menu.path == path)
    }

    pub(super) fn pick_file_menu(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((item, path)) = self.changes_panel.menu.key().and_then(|menu| {
            let item = menu.items().get(index).map(|(_, _, item)| *item)?;
            Some((item, menu.path.clone()))
        }) else {
            return;
        };
        PopoverHost::<FileMenu>::close_popover(self, window, cx);
        match item {
            Item::Discard => self.discard(vec![path], cx),
            Item::CopyPath => {
                let path = path.display().to_string();
                cx.write_to_clipboard(ClipboardItem::new_string(path));
            }
        }
    }

    /// The menu at the place it was opened, drawn above every pane.
    pub(super) fn file_menu(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let (menu, opened) = self.changes_panel.menu.shown()?;
        let items = menu
            .items()
            .into_iter()
            .map(|(icon, label, _)| (icon, label));
        let menu = ContextMenu::new(items)
            .position(menu.position)
            .opened(opened)
            .on_pick(view_callback_with(cx, Self::pick_file_menu))
            .on_close(popover::dismiss::<FileMenu, _>(cx));
        let menu = div()
            .on_action(popover::close_on_escape::<FileMenu, _>(cx))
            .child(menu);
        Some(menu.into_any_element())
    }

    /// Discards the uncommitted changes to the files at `paths`, and shows the Changes panel
    /// with its files unfolded, where the line that offers Undo takes their place. The file
    /// after them is shown when one of them was.
    pub(crate) fn discard(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if paths.is_empty() || !self.trusted_or_ask(cx) {
            return;
        }
        self.show_panel(Panel::Changes, cx);
        self.set_uncommitted_open(true, cx);
        let next = self.shown_after(&paths, cx);
        let worktree = self.worktree.clone();
        let discard = self
            .projects
            .update(cx, |projects, cx| projects.discard(&worktree, &paths, cx));
        cx.spawn(async move |this, cx| {
            if discard.await.is_ok() {
                this.update(cx, |this, cx| this.show_after_discard(next, cx))
                    .ok();
            }
        })
        .detach();
    }

    /// [`Self::discard`] for every uncommitted file.
    pub(crate) fn discard_all(&mut self, cx: &mut Context<Self>) {
        let changes = self.changes(cx);
        let paths = changes.uncommitted.iter().map(|file| file.path.clone());
        self.discard(paths.collect(), cx);
    }

    /// The file to show once those at `paths` are discarded, if the selected file is one of
    /// them: the next one down the list that stays, or else the last one above. The outer none
    /// is for a selection the discard leaves alone.
    fn shown_after(&self, paths: &[PathBuf], cx: &App) -> Option<Option<FileKey>> {
        let selected = self.selected_uncommitted()?;
        let changes = self.changes(cx);
        let files = &changes.uncommitted;
        let at = files.iter().position(|file| file.path == selected)?;
        if !paths.contains(&files[at].path) {
            return None;
        }
        let stays = |file: &&FileChange| !paths.contains(&file.path);
        let (above, below) = files.split_at(at);
        let next = below.iter().find(stays).or(above.iter().rfind(stays));
        Some(next.map(|file| uncommitted(&file.path)))
    }

    fn show_after_discard(&mut self, next: Option<Option<FileKey>>, cx: &mut Context<Self>) {
        let Some(next) = next else {
            return;
        };
        self.selected = None;
        match next.filter(|key| self.changes(cx).find(key).is_some()) {
            Some(key) => self.select(key, None, cx),
            None => {
                self.select_first(cx);
                self.show_selected(cx);
                cx.notify();
            }
        }
    }

    /// Brings back the discard whose stash is at `sha`, and shows its first file again.
    fn undo_discard(&mut self, sha: SharedString, cx: &mut Context<Self>) {
        let worktree = self.worktree.clone();
        let first = {
            let mut discarded = self.projects.read(cx).discarded(&worktree);
            let discarded = discarded.find(|discarded| discarded.sha == sha);
            discarded.and_then(|discarded| discarded.paths.first().cloned())
        };
        let undo = self.projects.update(cx, |projects, cx| {
            projects.undo_discard(&worktree, &sha, cx)
        });
        cx.spawn(async move |this, cx| {
            if undo.await.is_err() {
                return;
            }
            this.update(cx, |this, cx| {
                let key = first.map(|path| uncommitted(&path));
                if let Some(key) = key.filter(|key| this.changes(cx).find(key).is_some()) {
                    this.select(key, None, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// The line a discard leaves where its files were: what was discarded, and Undo. The discard
    /// doesn't end while the pointer is on it.
    pub(super) fn discarded_line(&self, sha: &SharedString, cx: &mut Context<Self>) -> AnyElement {
        let projects = self.projects.read(cx);
        let mut discarded = projects.discarded(&self.worktree);
        let Some(discarded) = discarded.find(|discarded| discarded.sha == *sha) else {
            return div().into_any_element();
        };
        let verb = DiscardVerb::deleting(discarded.deleted);
        let what = files_named(discarded);
        let colors = &cx.theme().colors;
        let density = cx.density();
        let held = sha.clone();
        let undone = sha.clone();
        div()
            .id(ElementId::Name(format!("discarded-{sha}").into()))
            .flex()
            .flex_none()
            .items_center()
            .h(density.row_height)
            .px_2()
            .typeset(density.body)
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                let worktree = this.worktree.clone();
                this.projects.update(cx, |projects, cx| {
                    projects.hold_discarded(&worktree, &held, *hovered, cx)
                });
            }))
            .child(
                // As wide as a row's status ring, so the name lines up with the files'.
                div().flex().flex_none().w(ListRow::step(density)).child(
                    div()
                        .flex()
                        .justify_center()
                        .w(density.row_height / 2.)
                        .child(
                            Icon::new(verb.icon())
                                .size(IconSize::Small)
                                .color(colors.text_faint),
                        ),
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(
                        div()
                            .flex_none()
                            .text_color(colors.text_faint)
                            .child(verb.done()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(colors.text_muted)
                            .child(FadeText::new(what)),
                    ),
            )
            .child(
                div().debug_selector(|| "undo-discard".into()).child(
                    Button::new(ElementId::Name(format!("undo-{sha}").into()), "Undo")
                        .style(ButtonStyle::Outline)
                        .small()
                        .on_click(view_callback(cx, move |this: &mut Self, _, cx| {
                            this.undo_discard(undone.clone(), cx)
                        })),
                ),
            )
            .into_any_element()
    }

    /// Opens the menu on the row of the uncommitted file at `path` with `highlighted` filled, as
    /// if it had been right-clicked at `position` in the window.
    #[cfg(feature = "mocks")]
    pub fn show_file_menu(
        &mut self,
        path: &str,
        position: Point<Pixels>,
        highlighted: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_file_menu(path.into(), position, window, cx);
        self.changes_panel.menu.highlight(highlighted);
    }
}

fn uncommitted(path: &Path) -> FileKey {
    FileKey {
        source: Source::Uncommitted,
        path: path.to_path_buf(),
    }
}

/// The one file's name, or how many files there were.
fn files_named(discarded: &Discarded) -> SharedString {
    match &discarded.paths[..] {
        [path] => {
            let name = path.file_name().unwrap_or(path.as_os_str());
            name.to_string_lossy().into_owned().into()
        }
        paths => format!("{} files", paths.len()).into(),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui::{Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, point};
    use model::{
        Projects,
        fixtures::{self, FakeGit},
    };

    use super::*;
    use crate::test_support::click;

    const PALETTE: &str = "crates/components/src/palette.rs";
    const ROW: &str = "crates/components/src/palette/row.rs";

    /// A window on the view of the sample worktree at `root`, which may be changed.
    async fn window_on(
        root: PathBuf,
        cx: &mut TestAppContext,
    ) -> (
        Entity<ProjectView>,
        Entity<Projects>,
        &mut VisualTestContext,
    ) {
        crate::test_support::init(cx);
        let projects = cx.new(|_| fixtures::trusting(Arc::new(FakeGit::default())));
        let open = projects.update(cx, |projects, cx| projects.open(root.clone(), cx));
        let project = open.await.unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| {
            ProjectView::new(projects.clone(), project, root, window, cx)
        });
        cx.run_until_parked();
        (view, projects, cx)
    }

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
                    view.changes_panel.menu.key().map(|menu| menu.path.clone())
                })
            })
            .expect("no row opened the menu")
    }

    fn labels(view: &Entity<ProjectView>, cx: &mut VisualTestContext) -> Vec<&'static str> {
        view.read_with(cx, |view, _| {
            let menu = view.changes_panel.menu.key().expect("the menu is open");
            menu.items()
                .into_iter()
                .map(|(_, label, _)| label)
                .collect()
        })
    }

    fn selected(view: &Entity<ProjectView>, cx: &mut VisualTestContext) -> Option<PathBuf> {
        view.read_with(cx, |view, _| {
            view.selected_uncommitted().map(Path::to_path_buf)
        })
    }

    fn is_uncommitted(path: &str, view: &Entity<ProjectView>, cx: &mut VisualTestContext) -> bool {
        view.read_with(cx, |view, cx| {
            view.changes(cx).file(Path::new(path)).is_some()
        })
    }

    #[gpui::test]
    async fn a_right_clicked_file_is_discarded_and_undo_brings_it_back(cx: &mut TestAppContext) {
        let (view, projects, cx) = window_on(fixtures::TARKKA_ROOT.into(), cx).await;
        assert_eq!(right_click_a_file(&view, cx), Path::new(PALETTE));
        assert_eq!(labels(&view, cx), ["Discard changes", "Copy path"]);
        assert_eq!(selected(&view, cx).as_deref(), Some(Path::new(PALETTE)));

        view.update_in(cx, |view, window, cx| view.pick_file_menu(0, window, cx));
        cx.run_until_parked();
        assert!(!is_uncommitted(PALETTE, &view, cx));
        view.read_with(cx, |view, _| {
            assert!(view.changes_panel.menu.key().is_none())
        });
        // The file under it takes its place in the editor.
        assert_eq!(selected(&view, cx).as_deref(), Some(Path::new(ROW)));
        let discarded = projects.read_with(cx, |projects, _| {
            let discarded = projects.discarded(Path::new(fixtures::TARKKA_ROOT));
            discarded.map(|it| it.paths.clone()).collect::<Vec<_>>()
        });
        assert_eq!(discarded, [[PathBuf::from(PALETTE)]]);

        let undo = cx.debug_bounds("undo-discard").expect("Undo isn't drawn");
        click(cx, undo.center());
        cx.run_until_parked();
        assert!(is_uncommitted(PALETTE, &view, cx));
        assert_eq!(selected(&view, cx).as_deref(), Some(Path::new(PALETTE)));
        assert!(cx.debug_bounds("undo-discard").is_none());
    }

    #[gpui::test]
    async fn the_file_under_a_discarded_one_is_shown_or_else_the_one_above(
        cx: &mut TestAppContext,
    ) {
        let (view, _, cx) = window_on(fixtures::TARKKA_ROOT.into(), cx).await;
        let files: Vec<_> = view.read_with(cx, |view, cx| {
            let files = view.changes(cx).uncommitted.clone();
            files.into_iter().map(|file| file.path).collect()
        });
        let [.., above, last] = &files[..] else {
            panic!("the sample has too few files");
        };
        view.update(cx, |view, cx| {
            view.select(uncommitted(&files[1]), None, cx);
            view.discard(vec![files[1].clone()], cx)
        });
        cx.run_until_parked();
        assert_eq!(selected(&view, cx).as_ref(), Some(&files[2]));

        view.update(cx, |view, cx| {
            view.select(uncommitted(last), None, cx);
            view.discard(vec![last.clone()], cx)
        });
        cx.run_until_parked();
        assert_eq!(selected(&view, cx).as_ref(), Some(above));
    }

    #[gpui::test]
    async fn discarding_a_file_that_isnt_shown_leaves_the_selection(cx: &mut TestAppContext) {
        let (view, _, cx) = window_on(fixtures::TARKKA_ROOT.into(), cx).await;
        view.update(cx, |view, cx| view.discard(vec![ROW.into()], cx));
        cx.run_until_parked();
        assert!(!is_uncommitted(ROW, &view, cx));
        assert_eq!(selected(&view, cx).as_deref(), Some(Path::new(PALETTE)));
    }

    #[gpui::test]
    async fn a_file_no_commit_has_is_offered_for_deletion(cx: &mut TestAppContext) {
        let (view, _, cx) = window_on(fixtures::TARKKA_ROOT.into(), cx).await;
        view.update_in(cx, |view, window, cx| {
            view.open_file_menu(ROW.into(), Point::default(), window, cx)
        });
        assert_eq!(labels(&view, cx), ["Delete file", "Copy path"]);
    }

    /// Harbor's sample is partway through a merge, where Git's stash would end the merge.
    #[gpui::test]
    async fn a_merge_left_to_finish_offers_no_discard(cx: &mut TestAppContext) {
        let (view, _, cx) = window_on("~/code/harbor".into(), cx).await;
        right_click_a_file(&view, cx);
        assert_eq!(labels(&view, cx), ["Copy path"]);
    }

    #[gpui::test]
    async fn discarding_everything_leaves_one_line_and_nothing_selected(cx: &mut TestAppContext) {
        let (view, projects, cx) = window_on(fixtures::TARKKA_ROOT.into(), cx).await;
        view.update(cx, |view, cx| view.discard_all(cx));
        cx.run_until_parked();
        view.read_with(cx, |view, cx| {
            assert!(view.changes(cx).uncommitted.is_empty())
        });
        assert_eq!(selected(&view, cx), None);
        let discards = projects.read_with(cx, |projects, _| {
            projects.discarded(Path::new(fixtures::TARKKA_ROOT)).count()
        });
        assert_eq!(discards, 1);
        assert!(cx.debug_bounds("undo-discard").is_some());
    }
}

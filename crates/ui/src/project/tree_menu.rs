//! The Files panel's right-click menu: a new file in the folder clicked, or in the folder of the
//! file clicked, and copying the path of what was clicked.

use std::path::{Path, PathBuf};

use components::{ContextMenu, IconName};
use gpui::{AnyElement, ClipboardItem, Context, Pixels, Point, Window, div, prelude::*};

use super::ProjectView;
use crate::{
    popover::{self, Popover, PopoverHost},
    view_callback_with,
};

/// What the menu is open on: a row, or the space under the rows.
pub(crate) struct TreeMenu {
    /// Where it was opened, in the window.
    position: Point<Pixels>,
    /// The row clicked, or empty for the space under the rows.
    pub path: PathBuf,
    /// Where a new file goes: the folder clicked, or the folder of the file clicked.
    folder: PathBuf,
}

#[derive(Clone, Copy)]
enum Item {
    NewFile,
    CopyPath,
}

impl TreeMenu {
    fn items(&self) -> Vec<(IconName, &'static str, Item)> {
        let mut items = vec![(IconName::File, "New file", Item::NewFile)];
        if !self.path.as_os_str().is_empty() {
            items.push((IconName::Copy, "Copy path", Item::CopyPath));
        }
        items
    }
}

impl PopoverHost<TreeMenu> for ProjectView {
    fn popover(&mut self) -> &mut Popover<TreeMenu> {
        &mut self.files_panel.menu
    }
}

impl ProjectView {
    /// Opens the menu at `position` on the row at `path`, a folder when `folder`, or on the space
    /// under the rows when `path` is empty.
    pub(super) fn open_tree_menu(
        &mut self,
        path: PathBuf,
        folder: bool,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let folder = if folder {
            path.clone()
        } else {
            path.parent().map(Path::to_path_buf).unwrap_or_default()
        };
        let menu = TreeMenu {
            position,
            path,
            folder,
        };
        self.open_popover(menu, window, cx);
    }

    pub(super) fn pick(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.files_panel.menu.key().and_then(|menu| {
            let item = menu.items().get(index).map(|(_, _, item)| *item)?;
            Some((item, menu.path.clone(), menu.folder.clone()))
        }) else {
            return;
        };
        PopoverHost::<TreeMenu>::close_popover(self, window, cx);
        match item {
            (Item::NewFile, _, folder) => self.new_file_in(folder, window, cx),
            (Item::CopyPath, path, _) => {
                let path = path.display().to_string();
                cx.write_to_clipboard(ClipboardItem::new_string(path));
            }
        }
    }

    /// The menu at the place it was opened, drawn above every pane.
    pub(super) fn tree_menu(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let (menu, opened) = self.files_panel.menu.shown()?;
        let items = menu
            .items()
            .into_iter()
            .map(|(icon, label, _)| (icon, label));
        let menu = ContextMenu::new(items)
            .position(menu.position)
            .opened(opened)
            .on_pick(view_callback_with(cx, Self::pick))
            .on_close(popover::dismiss::<TreeMenu, _>(cx));
        let menu = div()
            .on_action(popover::close_on_escape::<TreeMenu, _>(cx))
            .child(menu);
        Some(menu.into_any_element())
    }

    /// Opens the menu on the row at `path` with `highlighted` filled, as if it had been
    /// right-clicked at `position` in the window.
    #[cfg(feature = "mocks")]
    pub fn show_tree_menu(
        &mut self,
        path: &str,
        folder: bool,
        position: Point<Pixels>,
        highlighted: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_tree_menu(path.into(), folder, position, window, cx);
        self.files_panel.menu.highlight(highlighted);
    }
}

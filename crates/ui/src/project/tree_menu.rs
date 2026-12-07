//! The Files panel's right-click menu: a new file in the folder clicked, or in the folder of the
//! file clicked, and copying the path of what was clicked.

use std::path::{Path, PathBuf};

use components::{ContextMenu, IconName};
use gpui::{
    AnyElement, App, ClipboardItem, Context, Pixels, Point, Window, actions, anchored, deferred,
    prelude::*,
};

use super::ProjectView;
use crate::{key_binding, view_callback, view_callback_with};

actions!(project, [CloseTreeMenu]);

/// The key context set while the menu is open.
pub(super) const CONTEXT: &str = "TreeMenu";

pub(super) fn bind_keys(cx: &mut App) {
    cx.bind_keys([key_binding("escape", CloseTreeMenu, Some(CONTEXT), cx)]);
}

/// The menu open on a row, or on the space under the rows.
pub(super) struct TreeMenu {
    /// Where it was opened, in the window.
    position: Point<Pixels>,
    /// The row clicked, or empty for the space under the rows.
    pub path: PathBuf,
    /// Where a new file goes: the folder clicked, or the folder of the file clicked.
    folder: PathBuf,
    /// The item filled as if the pointer were on it, for a mock.
    hovered: Option<usize>,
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

impl ProjectView {
    /// Opens the menu at `position` on the row at `path`, a folder when `folder`, or on the space
    /// under the rows when `path` is empty.
    pub(super) fn open_tree_menu(
        &mut self,
        path: PathBuf,
        folder: bool,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let folder = if folder {
            path.clone()
        } else {
            path.parent().map(Path::to_path_buf).unwrap_or_default()
        };
        self.files_panel.menu = Some(TreeMenu {
            position,
            path,
            folder,
            hovered: None,
        });
        cx.notify();
    }

    fn close_tree_menu(&mut self, cx: &mut Context<Self>) {
        if self.files_panel.menu.take().is_some() {
            cx.notify();
        }
    }

    pub(super) fn on_close_tree_menu(
        &mut self,
        _: &CloseTreeMenu,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_tree_menu(cx);
    }

    pub(super) fn pick(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.files_panel.menu.take() else {
            return;
        };
        match menu.items().get(index).map(|(_, _, item)| *item) {
            Some(Item::NewFile) => self.new_file_in(menu.folder, window, cx),
            Some(Item::CopyPath) => {
                let path = menu.path.display().to_string();
                cx.write_to_clipboard(ClipboardItem::new_string(path));
            }
            None => {}
        }
        cx.notify();
    }

    /// The menu at the place it was opened, drawn above every pane.
    pub(super) fn tree_menu(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let menu = self.files_panel.menu.as_ref()?;
        let items = menu
            .items()
            .into_iter()
            .map(|(icon, label, _)| (icon, label));
        let element = ContextMenu::new(items)
            .hovered(menu.hovered)
            .on_pick(view_callback_with(cx, Self::pick))
            .on_dismiss(view_callback(cx, |this: &mut Self, _, cx| {
                this.close_tree_menu(cx)
            }));
        Some(
            deferred(
                anchored()
                    .position(menu.position)
                    .snap_to_window()
                    .child(element),
            )
            .priority(2)
            .into_any_element(),
        )
    }

    /// Opens the menu on the row at `path` with `hovered` filled, as if it had been right-clicked
    /// at `position` in the window.
    #[cfg(feature = "mocks")]
    pub fn show_tree_menu(
        &mut self,
        path: &str,
        folder: bool,
        position: Point<Pixels>,
        hovered: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        self.open_tree_menu(path.into(), folder, position, cx);
        if let Some(menu) = &mut self.files_panel.menu {
            menu.hovered = hovered;
        }
    }
}

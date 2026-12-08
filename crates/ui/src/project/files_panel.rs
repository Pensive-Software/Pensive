//! The Files panel: a filter field and the project's tree, under a header with buttons that select
//! the open file and collapse or expand every folder.

use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
};

use components::{FileIcon, Icon, IconButton, IconName, Kbd, ListRow, StatusMark};
use gpui::{
    AnyElement, App, Context, Entity, Focusable, MouseButton, MouseDownEvent, ScrollStrategy,
    Subscription, UniformListScrollHandle, Window, div, prelude::*, uniform_list,
};
use model::{Changes, FileKey, FileStatus, Source, WorktreeFiles};
use settings::Scope;
use theme::{ActiveTheme, ColorRole, IconSize, Typeset, dp};

use super::{
    ProjectView,
    file_tree::{TreeOptions, ancestors, folders, rows},
    files_options::{
        DOTFILES, FOLD, FOLLOW, FileIcons, GIT_STATUS, GUIDES, GitStatus, Guides, ICONS, IGNORED,
        OPEN_WITH, OpenWith, SORT,
    },
    new_file::NewFileRow,
    tree::{Row, RowKind},
    tree_menu::TreeMenu,
};
use crate::{
    editor::Mode,
    shortcut::shortcut,
    smooth_scroll::SmoothScroll,
    text_input::{Changed, TextInput},
    view_callback, view_callback_with,
};

/// What the Files panel shows: its open folders, its filter and the rows laid out from them.
pub(super) struct FilesPanel {
    /// The open folders, by their paths.
    open: HashSet<PathBuf>,
    hovered: bool,
    filter: Entity<TextInput>,
    tree: FileTree,
    /// The row a new file is being named in, if any.
    pub new_file: Option<NewFileRow>,
    /// The right-click menu, while it's open.
    pub menu: Option<TreeMenu>,
    /// How the editor shows files while this panel is shown: whole, until another mode is picked
    /// here.
    pub editor_mode: Mode,
    /// Draws the panel again as the filter is typed in.
    _filtered: Subscription,
}

impl FilesPanel {
    pub(super) fn new(cx: &mut Context<ProjectView>) -> Self {
        let filter = cx.new(|cx| {
            let mut input = TextInput::new(cx);
            input.set_placeholder("Filter files", cx);
            input
        });
        Self {
            open: HashSet::new(),
            hovered: false,
            _filtered: cx.subscribe(&filter, |_, _, _: &Changed, cx| cx.notify()),
            filter,
            tree: FileTree::default(),
            new_file: None,
            menu: None,
            editor_mode: Mode::File,
        }
    }

    pub(super) fn focus_filter(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.filter.focus_handle(cx), cx);
    }

    /// Lays out the tree's rows again when `files`, the open folders, filter or settings
    /// changed, and the statuses again when `changes` did.
    fn update_tree(
        &mut self,
        files: Option<Arc<WorktreeFiles>>,
        changes: Arc<Changes>,
        scope: Scope,
        cx: &App,
    ) {
        let Some(files) = files else {
            self.tree.rows.clear();
            self.tree.inputs = None;
            return;
        };
        let inputs = TreeInputs {
            files,
            open: self.open.clone(),
            filter: self.filter.read(cx).text().to_string(),
            options: tree_options(scope, cx),
        };
        if self.tree.inputs.as_ref() != Some(&inputs) {
            self.tree.rows = rows(&inputs.files, &inputs.open, &inputs.filter, &inputs.options);
            self.tree.inputs = Some(inputs);
        }
        if !self
            .tree
            .statuses_of
            .as_ref()
            .is_some_and(|of| Arc::ptr_eq(of, &changes))
        {
            self.tree.statuses = file_statuses(&changes);
            self.tree.folder_statuses = folder_statuses(&self.tree.statuses);
            self.tree.statuses_of = Some(changes);
        }
    }

    fn toggle_folder(&mut self, path: PathBuf) {
        if !self.open.remove(&path) {
            self.open.insert(path);
        }
    }

    /// Closes every folder, or opens all of `files`' when none is open.
    fn fold_all(&mut self, files: Option<&WorktreeFiles>) {
        if !self.open.is_empty() {
            self.open.clear();
        } else if let Some(files) = files {
            self.open = folders(files);
        }
    }

    fn open_to(&mut self, path: &Path) {
        self.open.extend(ancestors(path));
    }

    /// Where `path`'s row is in `files`' tree, unfiltered and with the folders open now.
    fn row_index(
        &self,
        path: &Path,
        files: &WorktreeFiles,
        scope: Scope,
        cx: &App,
    ) -> Option<usize> {
        rows(files, &self.open, "", &tree_options(scope, cx))
            .iter()
            .position(|row| row.path == path)
    }

    fn scroll_to_index(&mut self, index: usize) {
        self.tree.glide.stop();
        self.tree
            .scroll
            .scroll_to_item(index, ScrollStrategy::Nearest);
    }

    /// Scrolls the tree to `path` in `files`, once the folders down to it are open.
    fn scroll_to(&mut self, path: &Path, files: &WorktreeFiles, scope: Scope, cx: &App) {
        if let Some(index) = self.row_index(path, files, scope, cx) {
            self.scroll_to_index(index);
        }
    }

    /// Clears the filter and opens `folder` and the folders above it, then scrolls to where a
    /// new file's row goes inside it. Returns `folder`, or the root when the tree doesn't show
    /// it, such as a dotfile's folder with dotfiles hidden, or before `files` are listed.
    pub(super) fn reveal_folder(
        &mut self,
        folder: PathBuf,
        files: Option<&WorktreeFiles>,
        scope: Scope,
        cx: &mut App,
    ) -> PathBuf {
        self.filter.update(cx, |filter, cx| filter.set_text("", cx));
        let Some(files) = files.filter(|_| !folder.as_os_str().is_empty()) else {
            self.scroll_to_index(0);
            return PathBuf::new();
        };
        self.open_to(&folder);
        self.open.insert(folder.clone());
        match self.row_index(&folder, files, scope, cx) {
            Some(index) => {
                self.scroll_to_index(index + 1);
                folder
            }
            None => {
                self.scroll_to_index(0);
                PathBuf::new()
            }
        }
    }

    /// Where the new file's row sits among the tree's rows, and how deep: first in its folder.
    fn new_file_at(&self) -> Option<(usize, usize)> {
        let folder = &self.new_file.as_ref()?.folder;
        let rows = &self.tree.rows;
        let inside = rows.iter().position(|row| row.path == *folder);
        Some(inside.map_or((0, 0), |index| (index + 1, rows[index].depth + 1)))
    }

    /// When following the open file, opens the folders down to the file just selected.
    pub(super) fn follow(&mut self, path: &Path, scope: Scope, cx: &App) {
        if FOLLOW.get_in(scope, cx) {
            self.open_to(path);
        }
    }
}

/// The Files panel's rows, laid out again only when what they show changes, and drawn only
/// while they're on screen, so a worktree with tens of thousands of files stays quick.
struct FileTree {
    scroll: UniformListScrollHandle,
    /// Glides `scroll` for the wheel.
    glide: SmoothScroll,
    rows: Vec<Row>,
    /// What `rows` came from.
    inputs: Option<TreeInputs>,
    /// Each uncommitted file's status, by its path.
    statuses: HashMap<PathBuf, FileStatus>,
    /// Each folder's status, from the files inside it, by its path.
    folder_statuses: HashMap<PathBuf, FileStatus>,
    /// The changes the statuses came from.
    statuses_of: Option<Arc<Changes>>,
}

impl Default for FileTree {
    fn default() -> Self {
        let scroll = UniformListScrollHandle::new();
        Self {
            glide: SmoothScroll::uniform_list(&scroll),
            scroll,
            rows: Vec::new(),
            inputs: None,
            statuses: HashMap::new(),
            folder_statuses: HashMap::new(),
            statuses_of: None,
        }
    }
}

struct TreeInputs {
    files: Arc<WorktreeFiles>,
    open: HashSet<PathBuf>,
    filter: String,
    options: TreeOptions,
}

impl PartialEq for TreeInputs {
    fn eq(&self, other: &Self) -> bool {
        // The files are replaced, never changed in place.
        Arc::ptr_eq(&self.files, &other.files)
            && self.open == other.open
            && self.filter == other.filter
            && self.options == other.options
    }
}

impl ProjectView {
    pub(super) fn render_files_panel(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let files = self.files(cx);
        let changes = self.changes(cx);
        let scope = self.scope();
        self.files_panel.update_tree(files, changes, scope, cx);
        let colors = &cx.theme().colors;
        div()
            .id("files-panel")
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .border_r_1()
            .border_color(colors.border_subtle)
            .bg(colors.surface_panel)
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.files_panel.hovered = *hovered;
                cx.notify();
            }))
            .child(self.files_header(cx))
            .child(self.file_filter(window, cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        uniform_list(
                            "file-tree",
                            self.files_panel.tree.rows.len()
                                + usize::from(self.files_panel.new_file.is_some()),
                            cx.processor(|this, range, _, cx| this.tree_rows(range, cx)),
                        )
                        .size_full()
                        .px_2()
                        .pt_1()
                        .track_scroll(&self.files_panel.tree.scroll),
                    )
                    .child({
                        // The menu stays where it opened, so it closes once its row moves.
                        let close = view_callback(cx, Self::close_tree_menu);
                        let glide = &self.files_panel.tree.glide;
                        glide.wheel_layer_then(cx, move |_, window, cx| close(window, cx))
                    })
                    // A row takes its own right click, so this is the space under the rows.
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, event: &MouseDownEvent, window, cx| {
                            this.open_tree_menu(PathBuf::new(), true, event.position, window, cx)
                        }),
                    ),
            )
            .children(self.tree_menu(cx))
    }

    /// The worktree's name, then select the open file and collapse or expand all.
    fn files_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = &cx.theme().colors;
        let density = cx.density();
        let name = self
            .worktree
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let button = |id: &'static str, icon: IconName, tooltip: &'static str| {
            IconButton::new(id, icon)
                .color(|colors| colors.text_faint)
                .tooltip(tooltip)
        };
        let (fold_icon, fold_tooltip) = if self.files_panel.open.is_empty() {
            (IconName::ChevronsUpDown, "Expand all")
        } else {
            (IconName::ChevronsDownUp, "Collapse all")
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_0p5()
            .h(density.row_height + dp(12.))
            .pl_4()
            .pr_2()
            .border_b_1()
            .border_color(colors.border_subtle)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .typeset(density.body)
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(colors.text_strong)
                    .child(name),
            )
            .child(
                button("locate", IconName::LocateFixed, "Select open file").on_click(
                    view_callback(cx, |this: &mut Self, _, cx| this.locate_open_file(cx)),
                ),
            )
            .child(
                button("fold-all", fold_icon, fold_tooltip)
                    .on_click(view_callback(cx, |this: &mut Self, _, cx| {
                        this.fold_all(cx)
                    })),
            )
    }

    /// The filter, with its icon in the same column as the tree's top-level arrows.
    fn file_filter(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = &cx.theme().colors;
        let density = cx.density();
        let focused = self.files_panel.filter.focus_handle(cx).is_focused(window);
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .h(density.row_height)
            .mx_2()
            .mt_2()
            .mb_1()
            .pl(dp(7.))
            .pr_2()
            .rounded(density.radius_md)
            .border_1()
            .border_color(if focused {
                colors.border_focus
            } else {
                colors.border_subtle
            })
            .bg(colors.surface_app)
            .typeset(density.small)
            .child(
                Icon::new(IconName::Search)
                    .size(IconSize::Medium)
                    .color(colors.text_faint),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(self.files_panel.filter.clone()),
            )
            .children(shortcut(&super::FilterFiles, cx).map(Kbd::new))
    }

    /// Draws the tree's rows in `range`, which the list asks for only while they're on screen.
    fn tree_rows(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let tree = &self.files_panel.tree;
        let (statuses, folder_statuses) = (&tree.statuses, &tree.folder_statuses);
        let scope = self.scope();
        let style = GIT_STATUS.get_in(scope, cx);
        let icons = ICONS.get_in(scope, cx);
        let guides = match GUIDES.get_in(scope, cx) {
            Guides::Always => true,
            Guides::OnHover => self.files_panel.hovered,
            Guides::Off => false,
        };
        let selected = self.selected_uncommitted();
        let new_file = self.files_panel.new_file_at();
        range
            .filter_map(|index| {
                let row = match new_file {
                    Some((at, depth)) if index == at => {
                        return Some(self.new_file_row(index, depth, guides, cx));
                    }
                    Some((at, _)) if index > at => tree.rows.get(index - 1)?,
                    _ => tree.rows.get(index)?,
                };
                let folder = matches!(row.kind, RowKind::Folder { .. });
                let status = if folder {
                    folder_statuses.get(&row.path).copied()
                } else {
                    statuses.get(&row.path).copied()
                };
                let path = row.path.clone();
                let icon = |icon: FileIcon| icon.mono(icons == FileIcons::Mono).dimmed(row.ignored);
                let menu_on = |menu: &TreeMenu| menu.path == row.path;
                let base = ListRow::new(index, row.name.clone())
                    .depth(row.depth)
                    .dimmed(row.ignored)
                    .guides(guides)
                    .hovered(self.files_panel.menu.as_ref().is_some_and(menu_on))
                    .on_secondary_click({
                        let path = path.clone();
                        view_callback_with(cx, move |this: &mut Self, position, window, cx| {
                            this.open_tree_menu(path.clone(), folder, position, window, cx)
                        })
                    });
                let base = match status.and_then(|status| status_color(status, style)) {
                    Some(TreeColor::Name(color)) if !folder => base.label_color(color),
                    Some(TreeColor::Name(color)) => base.trailing(StatusMark::Dot(color)),
                    Some(TreeColor::Letter(letter, color)) => {
                        base.trailing(StatusMark::Letter(letter, color))
                    }
                    None => base,
                };
                let row = match row.kind {
                    RowKind::Folder { open, openable } => base
                        .disclosure(open)
                        .muted()
                        .when(icons != FileIcons::Off, |folder| {
                            folder.leading(icon(FileIcon::folder(open)))
                        })
                        .when(openable, |folder| {
                            folder.on_click(view_callback_with(
                                cx,
                                move |this: &mut Self, _: usize, _, cx| {
                                    this.files_panel.toggle_folder(path.clone());
                                    cx.notify()
                                },
                            ))
                        }),
                    RowKind::File { .. } => base
                        .when(icons != FileIcons::Off, |file| {
                            file.disclosure_space()
                                .leading(icon(FileIcon::file(&row.name)))
                        })
                        .selected(selected == Some(row.path.as_path()))
                        .on_click(view_callback_with(
                            cx,
                            move |this: &mut Self, clicks: usize, _, cx| {
                                let needed = match OPEN_WITH.get_in(this.scope(), cx) {
                                    OpenWith::OneClick => 1,
                                    OpenWith::DoubleClick => 2,
                                };
                                if clicks >= needed {
                                    this.open_file(path.clone(), cx)
                                }
                            },
                        )),
                };
                // The list lays each row out on its own, so it must ask for the width.
                Some(
                    div()
                        .flex()
                        .flex_col()
                        .w_full()
                        .child(row)
                        .into_any_element(),
                )
            })
            .collect()
    }

    /// Closes every folder, or opens them all when none is open.
    pub(super) fn fold_all(&mut self, cx: &mut Context<Self>) {
        let files = self.files(cx);
        self.files_panel.fold_all(files.as_deref());
        cx.notify();
    }

    /// The selected file's path, unless it's a commit's, which the tree doesn't list.
    pub(super) fn selected_uncommitted(&self) -> Option<&Path> {
        self.selected
            .as_ref()
            .filter(|key| key.source == Source::Uncommitted)
            .map(|key| key.path.as_path())
    }

    pub(super) fn open_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let key = FileKey {
            source: Source::Uncommitted,
            path,
        };
        self.select(key, None, cx);
    }

    /// Opens the folders down to the file the editor shows, and scrolls the tree to it.
    pub(super) fn locate_open_file(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.selected_uncommitted().map(Path::to_path_buf) else {
            return;
        };
        self.files_panel.open_to(&path);
        let Some(files) = self.files(cx) else {
            return;
        };
        let scope = self.scope();
        self.files_panel.scroll_to(&path, &files, scope, cx);
        cx.notify();
    }

    #[cfg(feature = "mocks")]
    pub fn set_file_filter(&mut self, text: &str, cx: &mut Context<Self>) {
        self.files_panel
            .filter
            .update(cx, |input, cx| input.set_text(text.to_string(), cx));
    }
}

/// Each uncommitted file's status, by its path: the worktree's side, or else the index's.
fn file_statuses(changes: &Changes) -> HashMap<PathBuf, FileStatus> {
    changes
        .uncommitted
        .iter()
        .filter_map(|file| Some((file.path.clone(), file.worktree.or(file.index)?)))
        .collect()
}

/// The tree's options, from the panel's settings in `scope`.
fn tree_options(scope: Scope, cx: &App) -> TreeOptions {
    TreeOptions {
        dotfiles: DOTFILES.get_in(scope, cx),
        ignored: IGNORED.get_in(scope, cx),
        fold: FOLD.get_in(scope, cx),
        sort: SORT.get_in(scope, cx),
    }
}

/// The status each folder with changes inside it shows: modified when any file changed, or
/// added when every change is new. Worked out once per changes, since walking every change for
/// each folder on screen took most of a frame with thousands of them.
fn folder_statuses(statuses: &HashMap<PathBuf, FileStatus>) -> HashMap<PathBuf, FileStatus> {
    let mut folders: HashMap<PathBuf, FileStatus> = HashMap::new();
    for (path, status) in statuses {
        let added = matches!(status, FileStatus::Added | FileStatus::Untracked);
        let status = if added {
            FileStatus::Added
        } else {
            FileStatus::Modified
        };
        for folder in path.ancestors().skip(1) {
            if folder.as_os_str().is_empty() {
                break;
            }
            match folders.get(folder) {
                // Every folder above already shows at least as much.
                Some(FileStatus::Modified) => break,
                Some(_) if added => break,
                _ => {
                    folders.insert(folder.to_path_buf(), status);
                }
            }
        }
    }
    folders
}

/// How a status shows in the tree.
enum TreeColor {
    /// A file's name in the status color, or a dot after a folder's.
    Name(ColorRole),
    /// A letter after the name, such as M.
    Letter(char, ColorRole),
}

/// How `status` shows in the tree, or nothing with Git status off.
fn status_color(status: FileStatus, style: GitStatus) -> Option<TreeColor> {
    let (letter, color): (char, ColorRole) = match status {
        FileStatus::Added => ('A', |colors| colors.diff_added),
        FileStatus::Untracked => ('U', |colors| colors.diff_added),
        FileStatus::Modified => ('M', |colors| colors.diff_modified),
        FileStatus::Renamed => ('R', |colors| colors.diff_modified),
        FileStatus::Deleted => ('D', |colors| colors.diff_removed),
        FileStatus::Conflicted => ('C', |colors| colors.diff_removed),
    };
    match style {
        GitStatus::Color => Some(TreeColor::Name(color)),
        GitStatus::Letter => Some(TreeColor::Letter(letter, color)),
        GitStatus::Off => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_added_only_when_every_change_inside_is_new() {
        let statuses = HashMap::from([
            (PathBuf::from("src/new/a.rs"), FileStatus::Untracked),
            (PathBuf::from("src/new/b.rs"), FileStatus::Added),
            (PathBuf::from("src/lib.rs"), FileStatus::Modified),
            (PathBuf::from("docs/gone.md"), FileStatus::Deleted),
            (PathBuf::from("README.md"), FileStatus::Modified),
        ]);
        let folders = folder_statuses(&statuses);
        let status = |folder: &str| folders.get(Path::new(folder)).copied();
        assert_eq!(status("src/new"), Some(FileStatus::Added));
        assert_eq!(status("src"), Some(FileStatus::Modified));
        assert_eq!(status("docs"), Some(FileStatus::Modified));
        assert_eq!(folders.len(), 3, "only folders with changes inside");
    }
}

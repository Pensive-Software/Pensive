//! The open project: the rail of panels, the branch timeline in the Changes panel, and the
//! selected file's diff beside them.

mod changes_panel;
mod file_tree;
mod files;
pub(crate) mod files_options;
mod files_panel;
mod main_view;
#[cfg(feature = "mocks")]
mod mocks;
mod tree;

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use components::{IconName, Rail, RailItem};
use gpui::{
    App, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable, SharedString,
    Subscription, Task, Window, actions, div, prelude::*,
};
use model::{Changes, FileChange, FileKey, Notice, ProjectId, Projects, Source, Staging};
use strum::VariantArray;

use self::{changes_panel::Timeline, files_panel::FileTree};
use crate::{
    NOTICE_FOR, clear_after,
    editor::Editor,
    key_binding, notices,
    rail_gear::{GearClicked, rail_gear},
    text_input::{Changed, TextInput},
    view_callback_with,
};

#[cfg(feature = "mocks")]
pub(crate) use mocks::mocks;

actions!(project, [CopyPath, CommitStaged, FilterFiles]);

const CONTEXT: &str = "ProjectView";
/// How long the pointer rests on a file before its path shows.
const TOOLTIP_DELAY: Duration = Duration::from_millis(500);
/// How long the tooltip says the path was copied before showing the path again.
const COPIED_FOR: Duration = Duration::from_secs(1);
/// The base's commits shown under the branch's until Expand, the last of them fading.
const EARLIER_FOLDED: usize = 4;

pub(crate) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        key_binding("secondary-shift-c", CopyPath, Some(CONTEXT), cx),
        key_binding("secondary-enter", CommitStaged, Some(CONTEXT), cx),
        key_binding("secondary-p", FilterFiles, Some(CONTEXT), cx),
    ]);
}

/// How the Changes panel lays out files, for the uncommitted work and any commit that's open.
#[derive(Clone, Copy, Debug, PartialEq, Eq, VariantArray)]
pub enum FileLayout {
    List,
    Tree,
    /// Each file with the functions, types and headings its hunks touch.
    Symbols,
}

impl FileLayout {
    /// The icon on its segment of the switcher.
    fn icon(self) -> IconName {
        match self {
            FileLayout::List => IconName::List,
            FileLayout::Tree => IconName::ListTree,
            FileLayout::Symbols => IconName::Braces,
        }
    }

    /// The name its segment's tooltip shows.
    fn label(self) -> &'static str {
        match self {
            FileLayout::List => "List",
            FileLayout::Tree => "Tree",
            FileLayout::Symbols => "Symbols",
        }
    }
}

/// What the panel beside the rail shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, VariantArray)]
pub enum Panel {
    Changes,
    Files,
    PullRequests,
}

impl Panel {
    fn icon(self) -> IconName {
        match self {
            Panel::Changes => IconName::FolderGit2,
            Panel::Files => IconName::Files,
            Panel::PullRequests => IconName::GitPullRequest,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Panel::Changes => "Changes",
            Panel::Files => "Files",
            Panel::PullRequests => "Pull requests",
        }
    }

    fn index(self) -> usize {
        Panel::VARIANTS
            .iter()
            .position(|&panel| panel == self)
            .expect("every panel is listed")
    }
}

/// A control that answers with a notice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Fetch,
    Pull,
    Push,
    Commit,
    NewFile,
    /// A panel on the rail with nothing in it yet.
    Panel(Panel),
}

impl Control {
    /// None of them has anything behind it yet.
    fn notice(self) -> Notice {
        Notice::not_wired(match self {
            Control::Fetch => "Fetch",
            Control::Pull => "Pull",
            Control::Push => "Push",
            Control::Commit => "Commit",
            Control::NewFile => "New file",
            Control::Panel(_) => "This panel",
        })
    }
}

pub struct ProjectView {
    projects: Entity<Projects>,
    project: ProjectId,
    /// The worktree shown: for now, always the project's main one.
    worktree: PathBuf,
    layout: FileLayout,
    uncommitted_open: bool,
    /// Whether every earlier commit read shows, rather than the first few.
    earlier_expanded: bool,
    open_commit: Option<SharedString>,
    /// The Changes panel's rows.
    timeline: Timeline,
    selected: Option<FileKey>,
    /// A symbol of the selected file, picked in the symbol layout.
    selected_symbol: Option<usize>,
    /// Files whose symbols are hidden in the symbol layout.
    folded: Vec<FileKey>,
    hovered: Option<FileKey>,
    hovered_commit: Option<SharedString>,
    tooltip: Option<FileKey>,
    tooltip_delay: Option<Task<()>>,
    /// Set after Ctrl Shift C, until the tooltip goes back to the path.
    copied: Option<Task<()>>,
    /// What the control used last had to say, until the task clears it.
    notice: Option<(Control, Notice, Task<()>)>,
    /// What the panel beside the rail shows.
    panel: Panel,
    rail_hovered: Option<usize>,
    gear_hovered: bool,
    /// The Files panel's open folders, by their paths.
    files_open: HashSet<PathBuf>,
    files_hovered: bool,
    /// The Files panel's rows.
    tree: FileTree,
    file_filter: Entity<TextInput>,
    message: Entity<TextInput>,
    /// Shows the selected file.
    editor: Entity<Editor>,
    focus_handle: FocusHandle,
    _subscriptions: [Subscription; 4],
}

impl ProjectView {
    /// The view on `project`'s main worktree. Its changes are read the first time it's shown.
    pub fn new(
        projects: Entity<Projects>,
        project: ProjectId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let message = cx.new(|cx| {
            let mut input = TextInput::new(cx);
            input.set_placeholder("Commit message", cx);
            input
        });
        let worktree = projects
            .read(cx)
            .project(project)
            .map(|project| project.repository.root.clone())
            .unwrap_or_default();
        // One more than shows, to tell whether there are more to expand.
        projects.update(cx, |projects, cx| {
            projects.set_earlier(worktree.clone(), EARLIER_FOLDED + 1, cx)
        });
        if projects.read(cx).changes(&worktree).is_none() {
            // A failure leaves the timeline empty, and Projects reports it.
            projects
                .update(cx, |projects, cx| {
                    projects.read_changes(worktree.clone(), cx)
                })
                .detach();
        }
        let subscription = cx.observe(&projects, |this: &mut Self, _, cx| {
            // Changes read after the view opened select their first file, as if they'd been
            // there from the start.
            if this.selected.is_none() {
                this.select_first(cx);
            }
            this.show_selected(cx);
            cx.notify()
        });
        if projects.read(cx).files(&worktree).is_none() {
            projects
                .update(cx, |projects, cx| projects.read_files(worktree.clone(), cx))
                .detach();
        }
        let file_filter = cx.new(|cx| {
            let mut input = TextInput::new(cx);
            input.set_placeholder("Filter files", cx);
            input
        });
        let filtered = cx.subscribe(&file_filter, |_, _, _: &Changed, cx| cx.notify());
        let editor = cx.new(|cx| Editor::new(window, cx));
        // The header shows whether the file has unsaved edits.
        let editing = cx.observe(&editor, |_, _, cx| cx.notify());
        // Git may have changed while another app had focus.
        let refocused = cx.observe_window_activation(window, |this: &mut Self, window, cx| {
            if window.is_window_active() {
                let worktree = this.worktree.clone();
                this.projects.update(cx, |projects, cx| {
                    projects.refresh(this.project, worktree, cx)
                });
            }
        });
        let mut view = Self {
            projects,
            project,
            worktree,
            layout: FileLayout::List,
            uncommitted_open: true,
            earlier_expanded: false,
            open_commit: None,
            timeline: Timeline::new(),
            selected: None,
            selected_symbol: None,
            folded: Vec::new(),
            hovered: None,
            hovered_commit: None,
            tooltip: None,
            tooltip_delay: None,
            copied: None,
            notice: None,
            panel: Panel::Changes,
            rail_hovered: None,
            gear_hovered: false,
            files_open: HashSet::new(),
            files_hovered: false,
            tree: FileTree::default(),
            file_filter,
            message,
            editor,
            focus_handle: cx.focus_handle(),
            _subscriptions: [subscription, editing, filtered, refocused],
        };
        view.select_first(cx);
        view
    }

    fn select_first(&mut self, cx: &mut Context<Self>) {
        let first = self.changes(cx).uncommitted.first().map(|file| FileKey {
            source: Source::Uncommitted,
            path: file.path.clone(),
        });
        if let Some(key) = first {
            self.select(key, None, cx);
        }
    }

    /// The worktree's changes as cached, or none until they've been read. Shared with the cache,
    /// so this copies no files.
    fn changes(&self, cx: &App) -> Arc<Changes> {
        self.projects
            .read(cx)
            .changes(&self.worktree)
            .cloned()
            .unwrap_or_default()
    }

    pub fn set_layout(&mut self, layout: FileLayout, cx: &mut Context<Self>) {
        self.layout = layout;
        self.selected_symbol = None;
        cx.notify();
    }

    pub fn set_uncommitted_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.uncommitted_open = open;
        cx.notify();
    }

    /// Shows every earlier commit, up to as many as Git lists, or folds them back to the first
    /// few.
    pub fn set_earlier_expanded(&mut self, expanded: bool, cx: &mut Context<Self>) {
        self.earlier_expanded = expanded;
        let count = if expanded {
            usize::MAX
        } else {
            EARLIER_FOLDED + 1
        };
        let worktree = self.worktree.clone();
        self.projects
            .update(cx, |projects, cx| projects.set_earlier(worktree, count, cx));
        cx.notify();
    }

    /// Opens the commit with `sha`, or closes it when it's already open. Opening one folds the
    /// uncommitted files and selects its first file.
    pub fn toggle_commit(&mut self, sha: SharedString, cx: &mut Context<Self>) {
        if self.open_commit.as_ref() == Some(&sha) {
            self.open_commit = None;
        } else {
            let first = self
                .changes(cx)
                .commit(&sha)
                .and_then(|commit| commit.files.first().map(|file| file.path.clone()));
            self.uncommitted_open = false;
            if let Some(path) = first {
                self.select(
                    FileKey {
                        source: Source::Commit(sha.clone()),
                        path,
                    },
                    None,
                    cx,
                );
            }
            self.open_commit = Some(sha);
        }
        cx.notify();
    }

    pub fn set_all_staged(&mut self, staged: bool, cx: &mut Context<Self>) {
        let worktree = self.worktree.clone();
        self.projects.update(cx, |projects, cx| {
            projects.set_all_staged(&worktree, staged, cx)
        });
    }

    /// Shows the path of the `index`th uncommitted file at once, as if the pointer had rested
    /// on it.
    #[cfg(feature = "mocks")]
    pub fn show_path(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(file) = self.changes(cx).uncommitted.get(index).cloned() else {
            return;
        };
        let key = FileKey {
            source: Source::Uncommitted,
            path: file.path,
        };
        self.hovered = Some(key.clone());
        self.tooltip = Some(key);
        cx.notify();
    }

    /// Shows the path of the `index`th uncommitted file as just copied.
    #[cfg(feature = "mocks")]
    pub fn show_copied(&mut self, index: usize, cx: &mut Context<Self>) {
        self.show_path(index, cx);
        self.copied = Some(Task::ready(()));
    }

    /// Shows the notice `control` answers with, as if it had just been used.
    #[cfg(feature = "mocks")]
    pub fn show_notice(&mut self, control: Control, cx: &mut Context<Self>) {
        self.notice = Some((control, control.notice(), Task::ready(())));
        cx.notify();
    }

    /// Selects the `index`th uncommitted file, as clicking it does.
    #[cfg(feature = "mocks")]
    pub fn select_uncommitted(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(file) = self.changes(cx).uncommitted.get(index) {
            let key = FileKey {
                source: Source::Uncommitted,
                path: file.path.clone(),
            };
            self.select(key, None, cx);
        }
    }

    /// Shows the selected file in `mode`, as its switcher does.
    #[cfg(feature = "mocks")]
    pub fn set_editor_mode(&mut self, mode: crate::editor::Mode, cx: &mut Context<Self>) {
        self.editor
            .update(cx, |editor, cx| editor.set_mode(mode, cx));
    }

    /// Focuses the editor and types `text` at the start of the selected file once it's open.
    #[cfg(feature = "mocks")]
    pub fn type_when_open(
        &mut self,
        text: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.editor.focus_handle(cx), cx);
        let mut typed = false;
        cx.observe(&self.editor, move |_, editor, cx| {
            if !typed && editor.read(cx).document().is_some() {
                typed = true;
                editor.update(cx, |editor, cx| editor.type_at(0, text, cx));
            }
        })
        .detach();
    }

    /// Picks the `index`th symbol of the selected file, as clicking it in the symbol layout does.
    #[cfg(feature = "mocks")]
    pub fn select_symbol(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(key) = self.selected.clone() {
            self.select(key, Some(index), cx);
        }
    }

    /// Shows the file `key` names, opening it unless it's open.
    fn select(&mut self, key: FileKey, symbol: Option<usize>, cx: &mut Context<Self>) {
        let worktree = self.worktree.clone();
        // A failure leaves the main view empty, and Projects reports it.
        self.projects
            .update(cx, |projects, cx| {
                projects.open_document(worktree, key.clone(), cx)
            })
            .detach();
        if key.source == Source::Uncommitted {
            self.follow(&key.path, cx);
        }
        self.selected = Some(key);
        self.selected_symbol = symbol;
        self.show_selected(cx);
        cx.notify();
    }

    /// Puts the selected file's document in the editor, once it's open.
    fn show_selected(&mut self, cx: &mut Context<Self>) {
        let document = self.selected.as_ref().and_then(|key| {
            self.projects
                .read(cx)
                .document(&self.worktree, key)
                .cloned()
        });
        self.editor
            .update(cx, |editor, cx| editor.set_document(document, cx));
    }

    fn toggle_folded(&mut self, key: FileKey, cx: &mut Context<Self>) {
        match self.folded.iter().position(|folded| *folded == key) {
            Some(position) => {
                self.folded.remove(position);
            }
            None => self.folded.push(key),
        }
        cx.notify();
    }

    /// Stages all of the file at `path`, or unstages it once it's fully staged.
    fn toggle_staged(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(staging) = self.changes(cx).file(path).map(FileChange::staging) else {
            return;
        };
        let worktree = self.worktree.clone();
        self.projects.update(cx, |projects, cx| {
            projects.set_staged(&worktree, path, staging != Staging::Staged, cx)
        });
    }

    /// Stages everything, or unstages everything once all of it is staged.
    fn toggle_all_staged(&mut self, cx: &mut Context<Self>) {
        let all = self.changes(cx).staging() == Staging::Staged;
        self.set_all_staged(!all, cx);
    }

    /// Starts the delay before the path shows, or hides it when the pointer leaves.
    fn hover(&mut self, key: FileKey, hovered: bool, cx: &mut Context<Self>) {
        if !hovered {
            if self.hovered.as_ref() == Some(&key) {
                self.hovered = None;
                self.tooltip = None;
                self.tooltip_delay = None;
                self.copied = None;
                cx.notify();
            }
            return;
        }
        // The new row can report hover before the old one reports leaving, so the old row's
        // path must go now, or Ctrl Shift C would copy it.
        if self.tooltip.as_ref().is_some_and(|tooltip| *tooltip != key) {
            self.tooltip = None;
            self.copied = None;
            cx.notify();
        }
        self.hovered = Some(key.clone());
        self.tooltip_delay = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TOOLTIP_DELAY).await;
            this.update(cx, |this, cx| {
                if this.hovered.as_ref() == Some(&key) {
                    this.tooltip = Some(key);
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// Tracks the commit title under the pointer, whose fade must end in the hover color.
    fn hover_commit(&mut self, sha: SharedString, hovered: bool, cx: &mut Context<Self>) {
        if hovered {
            self.hovered_commit = Some(sha);
        } else if self.hovered_commit.as_ref() == Some(&sha) {
            self.hovered_commit = None;
        }
        cx.notify();
    }

    /// The change to the file `key` names. An uncommitted file with no changes, opened from the
    /// Files panel, has an empty one.
    fn file(&self, key: &FileKey, cx: &App) -> Option<FileChange> {
        if let Some(change) = self.changes(cx).find(key) {
            return Some(change.clone());
        }
        let listed = self
            .projects
            .read(cx)
            .files(&self.worktree)
            .is_some_and(|files| files.files.contains(&key.path));
        (key.source == Source::Uncommitted && listed).then(|| FileChange {
            path: key.path.clone(),
            renamed_from: None,
            index: None,
            worktree: None,
            added: 0,
            removed: 0,
            symbols: Vec::new(),
        })
    }

    fn copy_path(&mut self, _: &CopyPath, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.tooltip.as_ref().and_then(|key| self.file(key, cx)) else {
            cx.propagate();
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(file.path.display().to_string()));
        self.copied = Some(clear_after(COPIED_FOR, |this| this.copied = None, cx));
        cx.notify();
    }

    fn use_control(&mut self, control: Control, cx: &mut Context<Self>) {
        let clear = clear_after(NOTICE_FOR, |this| this.notice = None, cx);
        self.notice = Some((control, control.notice(), clear));
        cx.notify();
    }

    fn commit_staged(&mut self, _: &CommitStaged, _window: &mut Window, cx: &mut Context<Self>) {
        self.use_control(Control::Commit, cx);
    }

    /// Shows `panel` beside the rail, or answers with a notice for one with nothing in it yet.
    pub fn show_panel(&mut self, panel: Panel, cx: &mut Context<Self>) {
        match panel {
            Panel::Changes | Panel::Files => {
                self.panel = panel;
                cx.notify();
            }
            Panel::PullRequests => self.use_control(Control::Panel(panel), cx),
        }
    }

    fn filter_files(&mut self, _: &FilterFiles, window: &mut Window, cx: &mut Context<Self>) {
        self.show_panel(Panel::Files, cx);
        window.focus(&self.file_filter.focus_handle(cx), cx);
    }

    /// The panels on the rail, those with nothing in them yet answering with a notice, and the
    /// gear at the foot.
    fn rail(&self, cx: &mut Context<Self>) -> Rail {
        let items = Panel::VARIANTS
            .iter()
            .map(|panel| RailItem {
                icon: panel.icon(),
                name: panel.name().into(),
                dimmed: false,
            })
            .collect();
        let notice = self
            .notice
            .as_ref()
            .and_then(|(control, notice, _)| match control {
                Control::Panel(panel) => {
                    Some((panel.index(), notices::tooltip(notice).into_any_element()))
                }
                _ => None,
            });
        Rail::new(items, self.panel.index())
            .hovered(self.rail_hovered)
            .notice(notice)
            .tools([rail_gear(
                false,
                false,
                self.gear_hovered,
                |view: &mut Self, hovered| view.gear_hovered = hovered,
                cx,
            )])
            .on_select(view_callback_with(cx, |this: &mut Self, index, _, cx| {
                this.show_panel(Panel::VARIANTS[index], cx)
            }))
            .on_hover(view_callback_with(cx, |this: &mut Self, index, _, cx| {
                this.rail_hovered = index;
                cx.notify();
            }))
    }
}

impl EventEmitter<GearClicked> for ProjectView {}

impl Focusable for ProjectView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ProjectView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let changes = self.changes(cx);
        div()
            .id("project")
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::copy_path))
            .on_action(cx.listener(Self::commit_staged))
            .on_action(cx.listener(Self::filter_files))
            .flex()
            .flex_1()
            .min_h_0()
            .child(self.rail(cx))
            .child(match self.panel {
                Panel::Files => self.render_files_panel(window, cx).into_any_element(),
                _ => self
                    .render_changes_panel(&changes, window, cx)
                    .into_any_element(),
            })
            .child(self.render_main_view(cx))
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use model::{
        GitBackend,
        fixtures::{FakeGit, PENSIVE_ROOT},
    };

    use super::*;

    #[gpui::test]
    async fn staging_outside_pensive_shows_when_the_window_is_focused_again(
        cx: &mut TestAppContext,
    ) {
        crate::test_support::init(cx);
        let git = Arc::new(FakeGit::default());
        let projects = cx.new(|_| Projects::new(git.clone()));
        let open = projects.update(cx, |projects, cx| projects.open(PENSIVE_ROOT.into(), cx));
        let project = open.await.unwrap();
        let (_, cx) = cx
            .add_window_view(|window, cx| ProjectView::new(projects.clone(), project, window, cx));
        cx.run_until_parked();
        let root = Path::new(PENSIVE_ROOT);
        let staging = |path: &Path, cx: &mut gpui::VisualTestContext| {
            projects.read_with(cx, |projects, _| {
                projects
                    .changes(root)
                    .unwrap()
                    .file(path)
                    .unwrap()
                    .staging()
            })
        };
        let path = projects.read_with(cx, |projects, _| {
            let changes = projects.changes(root).unwrap();
            let mut uncommitted = changes.uncommitted.iter();
            let unstaged = uncommitted.find(|file| file.staging() == Staging::Unstaged);
            unstaged.unwrap().path.clone()
        });

        cx.deactivate_window();
        git.set_staged(root, std::slice::from_ref(&path), true)
            .unwrap();
        cx.run_until_parked();
        assert_eq!(staging(&path, cx), Staging::Unstaged);

        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        assert_eq!(staging(&path, cx), Staging::Staged);
    }
}

//! The open project: the rail of panels, the branch timeline in the Changes panel, and the
//! selected file's diff beside them.

pub(crate) mod background_fetch;
pub(crate) mod base_branch;
mod changes_panel;
mod conflicts;
mod file_tree;
mod files;
pub(crate) mod files_options;
mod files_panel;
mod main_view;
#[cfg(feature = "mocks")]
mod mocks;
mod new_file;
mod reconcile;
mod side_panel;
mod stash;
mod tree;
mod tree_menu;
pub(crate) mod worktree_folder;

use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use components::{Button, IconName, Rail, RailItem};
use gpui::{
    Anchor, App, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable,
    SharedString, Subscription, Task, Window, actions, anchored, deferred, div, prelude::*,
};
use model::{
    Changes, Checkout, Claim, FileChange, FileKey, Finished, GitWork, Load, Merged, Notice,
    Notices, Operation, Origin, ProjectId, Projects, Severity, Source, Staging, WorktreeFiles,
};
use settings::Scope;
use strum::VariantArray;
use theme::Dp;

use self::{changes_panel::ChangesPanel, files_panel::FilesPanel};
use crate::{
    PANEL, clear_after,
    control_notice::ControlNotice,
    editor::{ConflictStep, ConflictsPassed, Editor, Mode, OpenDefinition},
    key_binding,
    rail_gear::{GearClicked, rail_gear},
    text_input::TextInput,
    view_callback_with,
};

#[cfg(feature = "mocks")]
pub(crate) use mocks::mocks;

actions!(project, [CopyPath, CommitStaged, FilterFiles]);

pub(crate) use stash::StashVerb;

const CONTEXT: &str = "ProjectView";
/// How long the pointer rests on a file before its path shows.
const TOOLTIP_DELAY: Duration = Duration::from_millis(500);
/// How long the tooltip says the path was copied before showing the path again.
const COPIED_FOR: Duration = Duration::from_secs(1);

pub(crate) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        key_binding("secondary-shift-c", CopyPath, Some(CONTEXT), cx),
        key_binding("secondary-enter", CommitStaged, Some(CONTEXT), cx),
        key_binding("secondary-p", FilterFiles, Some(CONTEXT), cx),
    ]);
    new_file::bind_keys(cx);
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
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, VariantArray)]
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

/// A control that can show a notice beside it, such as why it failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Control {
    Fetch,
    Pull,
    Push,
    /// Stands where Pull does while a merge or a rebase is left to finish.
    Abort,
    /// Continues a rebase too, while one is left to finish.
    Commit,
    Stash,
    /// The Stashed row's Pop, where what's done to any stash reports.
    Stashed(StashVerb),
    NewFile,
    /// A panel on the rail with nothing in it yet.
    Panel(Panel),
}

impl Control {
    fn name(self) -> &'static str {
        match self {
            Control::Fetch => "Fetch",
            Control::Pull => "Pull",
            Control::Push => "Push",
            Control::Abort => "Abort",
            Control::Commit => "Commit",
            Control::Stash => "Stash",
            Control::Stashed(verb) => verb.name(),
            Control::NewFile => "New file",
            Control::Panel(_) => "This panel",
        }
    }

    /// Whether it's in the Changes header, whose tooltip shows under the header's right edge.
    fn in_header(self) -> bool {
        matches!(
            self,
            Control::Fetch | Control::Pull | Control::Push | Control::Abort
        )
    }

    /// The Git work it's named for, for a control that runs Git: the first it starts.
    fn work(self) -> Option<GitWork> {
        GitWork::ALL
            .into_iter()
            .find(|&work| Control::starting(work) == self)
    }

    /// The Git work whose results it shows. The Stashed row's button shows any stash's.
    fn shows(self) -> Vec<GitWork> {
        let shows = |work| match (Control::starting(work), self) {
            (Control::Stashed(_), Control::Stashed(_)) => true,
            (starting, control) => starting == control,
        };
        GitWork::ALL
            .into_iter()
            .filter(|&work| shows(work))
            .collect()
    }

    /// The control that starts `work`.
    fn starting(work: GitWork) -> Self {
        match work {
            GitWork::Fetch => Control::Fetch,
            GitWork::Pull => Control::Pull,
            GitWork::Push => Control::Push,
            GitWork::Commit => Control::Commit,
            GitWork::Stash => Control::Stash,
            GitWork::PopStash => Control::Stashed(StashVerb::Pop),
            GitWork::ApplyStash => Control::Stashed(StashVerb::Apply),
            GitWork::DropStash => Control::Stashed(StashVerb::Drop),
            GitWork::ContinueRebase => Control::Commit,
            GitWork::AbortMerge | GitWork::AbortRebase => Control::Abort,
        }
    }
}

pub struct ProjectView {
    projects: Entity<Projects>,
    project: ProjectId,
    /// The worktree shown, the project's main one or a linked one.
    worktree: PathBuf,
    changes_panel: ChangesPanel,
    files_panel: FilesPanel,
    selected: Option<FileKey>,
    /// A symbol of the selected file, picked in the symbol layout.
    selected_symbol: Option<usize>,
    hovered: Option<FileKey>,
    tooltip: Option<FileKey>,
    tooltip_delay: Option<Task<()>>,
    /// Set after Ctrl Shift C, until the tooltip goes back to the path.
    copied: Option<Task<()>>,
    notice: ControlNotice<Control>,
    /// Claims on the results of the Git work behind each control the last frame drew, while the
    /// window is active, so a failure one of them shows doesn't also toast.
    claims: RefCell<Vec<Claim>>,
    /// Whether the frame being drawn claims, as it does while the window is active.
    claiming: Cell<bool>,
    /// The file being created, while the backend makes it.
    creating_file: Option<Task<()>>,
    /// What the panel beside the rail shows.
    panel: Panel,
    /// How wide its edge was dragged, before it's kept within the window.
    panel_width: Dp,
    rail_hovered: Option<usize>,
    gear_hovered: bool,
    message: Entity<TextInput>,
    /// Shows the selected file.
    editor: Entity<Editor>,
    focus_handle: FocusHandle,
    /// The conflicted file a step between conflicts is on its way into, and which end of it to
    /// land on once it's open.
    entering_conflicts: Option<(FileKey, ConflictStep)>,
    /// Waits for the file being marked resolved to save, so it's staged as edited.
    resolving: Option<Subscription>,
    /// Whether Abort was pressed once, so it asks before it aborts.
    abort_armed: bool,
    /// Whether the Pull button's menu is open, and the action filled in it for a mock.
    pull_menu: bool,
    pull_menu_highlighted: Option<usize>,
    /// The conflicted file whose two sides the editor has or is being read, and the read.
    conflict_sides: Option<(FileKey, Task<()>)>,
    _subscriptions: [Subscription; 6],
}

impl ProjectView {
    /// The view on `project`'s worktree at `worktree`. Its changes are read the first time it's
    /// shown.
    pub fn new(
        projects: Entity<Projects>,
        project: ProjectId,
        worktree: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let message = cx.new(|cx| {
            let mut input = TextInput::new(cx);
            input.set_placeholder("Commit message", cx);
            input
        });
        let changes_panel = ChangesPanel::new();
        let earlier = changes_panel.earlier_to_read();
        projects.update(cx, |projects, cx| {
            projects.set_earlier(worktree.clone(), earlier, cx)
        });
        let read = projects.read(cx).changes_load(&worktree);
        if !matches!(read, Some(Load::Loading | Load::Ready(_))) {
            // A failure shows in place of the timeline, and Projects reports it.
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
        let finished = cx.subscribe(&projects, Self::finished);
        if projects.read(cx).files(&worktree).is_none() {
            projects
                .update(cx, |projects, cx| projects.read_files(worktree.clone(), cx))
                .detach();
        }
        let editor = cx.new(|cx| Editor::new(Scope::Project(project.0), window, cx));
        // The header shows whether the file has unsaved edits.
        let editing = cx.observe(&editor, |_, _, cx| cx.notify());
        let definition = cx.subscribe(&editor, |this, _, OpenDefinition(key), cx| {
            this.select(key.clone(), None, cx)
        });
        let conflicts = cx.subscribe(&editor, |this, _, ConflictsPassed(step), cx| {
            this.leave_conflicts(*step, cx)
        });
        background_fetch::fetch(&projects, &worktree, cx);
        // Git may have changed while another app had focus, and the remotes while Tarkka was
        // away.
        let refocused = cx.observe_window_activation(window, |this: &mut Self, window, cx| {
            if window.is_window_active() {
                let worktree = this.worktree.clone();
                this.projects.update(cx, |projects, cx| {
                    projects.refresh(this.project, worktree.clone(), cx)
                });
                background_fetch::fetch(&this.projects, &worktree, cx);
            }
        });
        let mut view = Self {
            projects,
            project,
            worktree,
            changes_panel,
            files_panel: FilesPanel::new(cx),
            selected: None,
            selected_symbol: None,
            hovered: None,
            tooltip: None,
            tooltip_delay: None,
            copied: None,
            notice: ControlNotice::default(),
            claims: RefCell::default(),
            claiming: Cell::new(false),
            creating_file: None,
            panel: Panel::Changes,
            panel_width: PANEL,
            rail_hovered: None,
            gear_hovered: false,
            message,
            editor,
            focus_handle: cx.focus_handle(),
            entering_conflicts: None,
            resolving: None,
            abort_armed: false,
            pull_menu: false,
            pull_menu_highlighted: None,
            conflict_sides: None,
            _subscriptions: [
                subscription,
                editing,
                definition,
                conflicts,
                refocused,
                finished,
            ],
        };
        view.select_first(cx);
        view
    }

    pub(crate) fn editor(&self) -> &Entity<Editor> {
        &self.editor
    }

    /// The settings it reads, its project's.
    fn scope(&self) -> Scope {
        Scope::Project(self.project.0)
    }

    pub(crate) fn worktree(&self) -> &Path {
        &self.worktree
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

    /// Reads the worktree's changes again, as Try again does after a read failed.
    fn read_changes(&mut self, cx: &mut Context<Self>) {
        let worktree = self.worktree.clone();
        self.projects
            .update(cx, |projects, cx| projects.read_changes(worktree, cx))
            .detach();
    }

    /// The branch checked out in the worktree, or none when its head is detached.
    fn branch(&self, cx: &App) -> Option<SharedString> {
        let projects = self.projects.read(cx);
        projects.branch(self.project, &self.worktree).cloned()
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

    /// The worktree's files as cached, or none until they've been read.
    fn files(&self, cx: &App) -> Option<Arc<WorktreeFiles>> {
        self.projects.read(cx).files(&self.worktree).cloned()
    }

    pub fn set_all_staged(&mut self, staged: bool, cx: &mut Context<Self>) {
        if !self.trusted_or_ask(cx) {
            return;
        }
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

    /// Shows that `control` isn't wired up yet, as if it had just been used.
    #[cfg(feature = "mocks")]
    pub fn show_not_wired(&mut self, control: Control, cx: &mut Context<Self>) {
        self.show_lasting(control, Notice::not_wired(control.name()), cx);
    }

    /// Shows that `control` failed with Git's `error`, as if it had just been used.
    #[cfg(feature = "mocks")]
    pub fn show_failure(&mut self, control: Control, error: &str, cx: &mut Context<Self>) {
        let error = anyhow::anyhow!(error.to_owned());
        let failed = control.work().expect("the control runs Git").failed();
        let notice = Notice::failed(failed, Origin::Git, &error);
        self.show_lasting(control, notice, cx);
    }

    /// Shows that Git did what `control` asked, as if it had just answered.
    #[cfg(feature = "mocks")]
    pub fn show_done(&mut self, control: Control, cx: &mut Context<Self>) {
        let done = control.work().expect("the control runs Git").done();
        self.show_lasting(control, Notice::done(done, Origin::Git), cx);
    }

    /// Shows `notice` on `control`, as if it had just been used.
    #[cfg(feature = "mocks")]
    pub fn show_lasting(&mut self, control: Control, notice: Notice, cx: &mut Context<Self>) {
        self.notice.show_lasting(control, notice);
        cx.notify();
    }

    /// Shows the Git command `control` starts running, as if it had just been used.
    #[cfg(feature = "mocks")]
    pub fn show_running(&mut self, control: Control, cx: &mut Context<Self>) {
        let work = control.work().expect("the control runs Git");
        let operation = Operation::git(&self.worktree, work);
        self.projects
            .update(cx, |projects, _| projects.show_running(operation));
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

    /// Picks how the shown panel shows files, as the mode switcher does. The other panel keeps
    /// its own mode.
    fn set_editor_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        *self.panel_editor_mode() = mode;
        self.show_panel_editor_mode(cx);
    }

    fn panel_editor_mode(&mut self) -> &mut Mode {
        match self.panel {
            Panel::Files => &mut self.files_panel.editor_mode,
            // Pull requests is never the shown panel yet.
            Panel::Changes | Panel::PullRequests => &mut self.changes_panel.editor_mode,
        }
    }

    fn show_panel_editor_mode(&mut self, cx: &mut Context<Self>) {
        let mode = *self.panel_editor_mode();
        self.editor.update(cx, |editor, cx| {
            if editor.mode() != mode {
                editor.set_mode(mode, cx)
            }
        });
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
        self.open(key.clone(), cx);
        if key.source == Source::Uncommitted {
            self.files_panel.follow(&key.path, self.scope(), cx);
        }
        self.entering_conflicts
            .take_if(|(entering, _)| *entering != key);
        self.selected = Some(key);
        self.selected_symbol = symbol;
        self.resolving = None;
        self.show_selected(cx);
        cx.notify();
    }

    /// Opens the file `key` names unless it's open, or again after it failed to open. A failure
    /// shows in the main view, and Projects reports it.
    fn open(&mut self, key: FileKey, cx: &mut Context<Self>) {
        let worktree = self.worktree.clone();
        self.projects
            .update(cx, |projects, cx| projects.open_document(worktree, key, cx))
            .detach();
    }

    /// Puts the selected file's document in the editor, once it's open, and says whether its
    /// conflicts are there to settle.
    fn show_selected(&mut self, cx: &mut Context<Self>) {
        let document = self.selected.as_ref().and_then(|key| {
            self.projects
                .read(cx)
                .document(&self.worktree, key)
                .cloned()
        });
        let selected = self.selected.as_ref().and_then(|key| self.file(key, cx));
        let conflicted = selected.is_some_and(|file| file.is_conflicted());
        let arrived = document.is_some()
            && self.entering_conflicts.as_ref().map(|(key, _)| key) == self.selected.as_ref();
        let entering = arrived.then(|| self.entering_conflicts.take()).flatten();
        let shown = document.is_some();
        self.editor.update(cx, |editor, cx| {
            editor.set_document(document, cx);
            editor.set_conflicted(conflicted, cx);
            if let Some((_, step)) = entering {
                editor.enter_conflicts(step, cx);
            }
        });
        self.read_conflict_sides(conflicted && shown, cx);
    }

    /// Stages all of the file at `path`, or unstages it once it's fully staged.
    fn toggle_staged(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(staging) = self.changes(cx).file(path).map(FileChange::staging) else {
            return;
        };
        if !self.trusted_or_ask(cx) {
            return;
        }
        let worktree = self.worktree.clone();
        self.projects.update(cx, |projects, cx| {
            projects.set_staged(&worktree, path, staging != Staging::Staged, cx)
        });
    }

    /// Whether the repository is trusted, so it may be changed. Otherwise the window asks for
    /// trust, even before the list of trusted repositories is read.
    fn trusted_or_ask(&self, cx: &mut Context<Self>) -> bool {
        let trusted = self.projects.read(cx).trusts(self.project) == Some(true);
        if !trusted {
            cx.emit(TrustWanted);
        }
        trusted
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

    /// The change to the file `key` names. An uncommitted file with no changes, opened from the
    /// Files panel, has an empty one.
    fn file(&self, key: &FileKey, cx: &App) -> Option<FileChange> {
        if let Some(change) = self.changes(cx).find(key) {
            return Some(change.clone());
        }
        let listed = self
            .files(cx)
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

    /// Shows `notice` beside `control` for a while.
    fn show_notice(&mut self, control: Control, notice: Notice, cx: &mut Context<Self>) {
        self.notice
            .show(control, notice, |this| &mut this.notice, cx);
        cx.notify();
    }

    /// Lets go of the claims the last frame made, for a window that no longer draws this view.
    pub(crate) fn release_claims(&mut self, _: &mut Context<Self>) {
        self.claims.get_mut().clear();
    }

    /// Takes away the notice on `control`, if it shows one.
    fn clear_notice(&mut self, control: Control) {
        self.notice.clear(control);
    }

    fn notice_on(&self, control: Control) -> Option<&Notice> {
        self.notice.on(control)
    }

    /// Answers a control with nothing behind it yet.
    fn use_control(&mut self, control: Control, cx: &mut Context<Self>) {
        self.show_notice(control, Notice::not_wired(control.name()), cx);
    }

    /// The button for `control`, saying `rest` unless how its last use went shows on it.
    pub(super) fn result_button(
        &self,
        id: &'static str,
        control: Control,
        rest: impl Into<SharedString>,
    ) -> Button {
        let notice = self.notice.on(control);
        let severity = notice.map(|notice| notice.severity);
        // In the notice's own words, since a control can start more than one kind of work. Only
        // the failure whose tooltip shows says so, so two fit side by side.
        let says = match severity {
            Some(Severity::Success) => true,
            Some(Severity::Error) => control.work().is_some() && self.notice.says_why(control),
            _ => false,
        };
        let label: SharedString = match notice.filter(|_| says) {
            Some(notice) => notice.title.clone(),
            None => rest.into(),
        };
        Button::new(id, label).outcome(self.notice.tone(control))
    }

    /// `control` with its notice in a tooltip, right-aligned above it at the foot of the panel or
    /// beside it in a row. The header's controls share [`Self::header_tooltip`]. Drawing it
    /// claims the results it shows.
    pub(super) fn with_notice(
        &self,
        control: Control,
        element: impl IntoElement,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        if self.claiming.get() {
            let projects = self.projects.read(cx);
            let claims = control
                .shows()
                .into_iter()
                .map(|work| projects.claim(&self.worktree, work));
            self.claims.borrow_mut().extend(claims);
        }
        let notice = self
            .notice
            .tooltip(control)
            .filter(|_| !control.in_header());
        div()
            .id(SharedString::from(format!("notice-{control:?}")))
            .debug_selector(|| format!("{control:?}"))
            .relative()
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                this.notice.hover(control, *hovered);
                cx.notify();
            }))
            .child(element)
            .children(notice.map(|tooltip| {
                div()
                    .absolute()
                    .right_0()
                    .map(|anchor| {
                        if control == Control::Commit {
                            anchor.bottom_full().mb_1()
                        } else {
                            anchor.top_full().mt_1()
                        }
                    })
                    .child(deferred(tooltip).priority(1))
            }))
    }

    /// The tooltip of the header control that says why, under the header's right edge, so it
    /// stays in the panel however tight the header is.
    pub(super) fn header_tooltip(&self) -> Option<impl IntoElement + use<>> {
        let says_why = |control: Control| control.in_header() && self.notice.says_why(control);
        let (control, _) = self.notice.newest(says_why)?;
        let tooltip = self.notice.tooltip(control)?;
        Some(
            div().absolute().right_2().top_full().mt_1().child(
                // A tooltip wider than the panel reaches over the rail, but never past the window.
                deferred(
                    anchored()
                        .anchor(Anchor::TopRight)
                        .snap_to_window()
                        .child(tooltip),
                )
                .priority(1),
            ),
        )
    }

    /// Commits what's staged with the message typed, then clears the message. With nothing
    /// staged or no message, the button says so instead.
    fn commit_staged(&mut self, _: &CommitStaged, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_running(Control::Commit, cx) {
            return;
        }
        let changes = self.changes(cx);
        if changes.can_continue_rebase() {
            return self.continue_rebase(cx);
        }
        if !changes.offers_commit() {
            let hint = match changes.conflicted_count() {
                0 => "Stage a file to commit",
                _ => "Resolve the conflicts first",
            };
            return self.show_notice(Control::Commit, Notice::hint(hint), cx);
        }
        let typed = self.message.read(cx).text().to_string();
        let message = match changes.merging() {
            _ if !typed.trim().is_empty() => typed,
            Some(merging) => merging.message.to_string(),
            None => {
                window.focus(&self.message.focus_handle(cx), cx);
                let notice = Notice::hint("Write a commit message first");
                return self.show_notice(Control::Commit, notice, cx);
            }
        };
        self.run_git(
            Control::Commit,
            |projects, worktree, cx| projects.commit(worktree, message, cx),
            |this, (), cx| this.committed(cx),
            cx,
        );
    }

    /// Fetches, pulls or pushes, as the Changes header's buttons and the palette do.
    pub(crate) fn sync(&mut self, control: Control, cx: &mut Context<Self>) {
        let sync = match control {
            Control::Fetch => Projects::fetch,
            Control::Pull => Projects::pull,
            Control::Push => Projects::push,
            _ => return,
        };
        self.run_git(control, sync, |_, (), _| {}, cx);
    }

    /// Whether Git work `control` starts is running in this worktree, from any window.
    fn is_running(&self, control: Control, cx: &App) -> bool {
        let starts = |work: &GitWork| Control::starting(*work) == control;
        GitWork::ALL.into_iter().filter(starts).any(|work| {
            let operation = Operation::git(&self.worktree, work);
            self.projects.read(cx).running(&operation)
        })
    }

    /// Starts the Git work `start` begins for `control`, unless it's already running. Projects
    /// runs it to the end, and the control shows busy until then. If this view is still here
    /// once Git did it, `done` runs. How it went shows through [`Self::finished`].
    fn run_git<T: 'static>(
        &mut self,
        control: Control,
        start: impl FnOnce(&mut Projects, &Path, &mut Context<Projects>) -> Task<anyhow::Result<T>>,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.is_running(control, cx) || !self.trusted_or_ask(cx) {
            return;
        }
        self.clear_notice(control);
        let worktree = self.worktree.clone();
        let run = self
            .projects
            .update(cx, |projects, cx| start(projects, &worktree, cx));
        cx.spawn(async move |this, cx| {
            if let Ok(value) = run.await {
                this.update(cx, |this, cx| done(this, value, cx)).ok();
            }
        })
        .detach();
    }

    /// Shows how Git work in this worktree went on the control that starts it, whichever window
    /// started it.
    fn finished(&mut self, _: Entity<Projects>, finished: &Finished, cx: &mut Context<Self>) {
        let Operation::Git { worktree, work } = &finished.operation else {
            return;
        };
        if *worktree == self.worktree {
            self.show_notice(Control::starting(*work), finished.notice.clone(), cx);
        }
    }

    /// Clears the message, and moves off a selected file the commit took.
    fn committed(&mut self, cx: &mut Context<Self>) {
        self.message
            .update(cx, |message, cx| message.set_text("", cx));
        self.reselect_if_gone(cx);
    }

    /// Moves off a selected uncommitted file that's no longer uncommitted.
    fn reselect_if_gone(&mut self, cx: &mut Context<Self>) {
        let changes = self.changes(cx);
        let gone = self
            .selected
            .as_ref()
            .is_some_and(|key| key.source == Source::Uncommitted && changes.find(key).is_none());
        if gone {
            self.selected = None;
            self.select_first(cx);
            self.show_selected(cx);
        }
    }

    /// Checks out a branch, then shows its changes from the top. Git's refusal toasts, since no
    /// control here started it.
    pub(crate) fn check_out(&mut self, checkout: Checkout, cx: &mut Context<Self>) {
        if !self.trusted_or_ask(cx) {
            return;
        }
        let (project, worktree) = (self.project, self.worktree.clone());
        let change = self.projects.update(cx, |projects, cx| {
            projects.check_out(project, &worktree, checkout, cx)
        });
        cx.spawn(async move |this, cx| {
            if change.await.is_ok() {
                this.update(cx, |this, cx| {
                    this.changes_panel.close_commit();
                    this.selected = None;
                    this.select_first(cx);
                    this.show_selected(cx);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    /// Merges `branch` into the worktree's. Stopping on conflicts leaves them to resolve, with
    /// Git's message for the merge in place of an empty commit message.
    pub(crate) fn merge(&mut self, branch: SharedString, cx: &mut Context<Self>) {
        if !self.trusted_or_ask(cx) {
            return;
        }
        let worktree = self.worktree.clone();
        let merge = self
            .projects
            .update(cx, |projects, cx| projects.merge(&worktree, branch, cx));
        cx.spawn(async move |this, cx| {
            if merge.await.ok() != Some(Merged::Conflicted) {
                return;
            }
            this.update(cx, |this, cx| this.merge_stopped(cx)).ok();
        })
        .detach();
    }

    /// Says how many conflicted files the merge stopped on, and offers Git's message to commit it
    /// with.
    pub(crate) fn merge_stopped(&mut self, cx: &mut Context<Self>) {
        let changes = self.changes(cx);
        if changes.merging().is_none() {
            return;
        }
        let conflicts = changes.conflicted_count();
        Notices::post(
            Notice {
                severity: Severity::Warning,
                origin: Origin::Git,
                title: match conflicts {
                    1 => "Merge stopped on 1 conflicted file".into(),
                    conflicts => format!("Merge stopped on {conflicts} conflicted files").into(),
                },
                detail: Some("Settle each file's conflicts, then commit".into()),
            },
            cx,
        );
        self.offer_merge_message(cx);
    }

    /// Puts Git's message for the merge left to finish in the commit box, unless one is typed.
    pub(super) fn offer_merge_message(&mut self, cx: &mut Context<Self>) {
        let Some(merging) = self.changes(cx).merging().cloned() else {
            return;
        };
        self.message.update(cx, |message, cx| {
            if message.text().is_empty() {
                message.set_text(merging.message.to_string(), cx);
            }
        });
    }

    /// Puts the worktree back as it was before the merge left to finish.
    pub(super) fn abort_merge(&mut self, cx: &mut Context<Self>) {
        let merge_message = self.changes(cx).merging().map(|it| it.message.clone());
        self.run_git(
            Control::Abort,
            |projects, worktree, cx| projects.abort_merge(worktree, cx),
            move |this, (), cx| {
                // The message it offered goes with the merge.
                this.message.update(cx, |message, cx| {
                    if Some(message.text()) == merge_message.as_ref() {
                        message.set_text("", cx);
                    }
                })
            },
            cx,
        );
    }

    /// Puts the cursor on `line` of the editor's file, counted from zero, and focuses the editor,
    /// as the palette's `line:` does.
    pub(crate) fn go_to_line(&mut self, line: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.editor
            .update(cx, |editor, cx| editor.go_to_line(line, window, cx));
        window.focus(&self.editor.focus_handle(cx), cx);
    }

    /// Shows the Changes panel with the commit message focused, as the palette's Commit does.
    pub(crate) fn focus_commit_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_panel(Panel::Changes, cx);
        window.focus(&self.message.focus_handle(cx), cx);
    }

    /// Shows `panel` beside the rail, or answers with a notice for one with nothing in it yet.
    pub fn show_panel(&mut self, panel: Panel, cx: &mut Context<Self>) {
        match panel {
            Panel::Changes | Panel::Files => {
                self.panel = panel;
                self.show_panel_editor_mode(cx);
                cx.notify();
            }
            Panel::PullRequests => self.use_control(Control::Panel(panel), cx),
        }
    }

    fn filter_files(&mut self, _: &FilterFiles, window: &mut Window, cx: &mut Context<Self>) {
        self.show_panel(Panel::Files, cx);
        self.files_panel.focus_filter(window, cx);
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
        let notice = Panel::VARIANTS.iter().find_map(|&panel| {
            let control = Control::Panel(panel);
            let tooltip = self.notice.tooltip(control)?;
            Some((
                panel.index(),
                self.notice.tone(control),
                tooltip.into_any_element(),
            ))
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

/// A control would change the repository, which isn't trusted. The window asks for trust.
pub(crate) struct TrustWanted;

impl EventEmitter<TrustWanted> for ProjectView {}

impl Focusable for ProjectView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ProjectView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The controls drawn claim again, as this frame draws them.
        self.claims.get_mut().clear();
        self.claiming.set(window.is_window_active());
        let changes = self.changes(cx);
        div()
            .id("project")
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::copy_path))
            .on_action(cx.listener(Self::commit_staged))
            .on_action(cx.listener(Self::filter_files))
            .on_action(cx.listener(Self::on_new_file))
            .flex()
            .flex_1()
            .min_h_0()
            .child(self.rail(cx))
            .child({
                let panel = match self.panel {
                    Panel::Files => self.render_files_panel(window, cx).into_any_element(),
                    _ => self
                        .render_changes_panel(&changes, window, cx)
                        .into_any_element(),
                };
                self.side_panel(panel, window, cx)
            })
            .child(self.render_main_view(cx))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{
        Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, Point, TestAppContext,
        VisualTestContext, point,
    };
    use model::{
        GitBackend, Trust,
        fixtures::{self, FailingRead, FakeGit, RefusedWrite, TARKKA, TARKKA_ROOT},
    };

    use super::*;
    use crate::{popover::PopoverHost as _, text_editing::TextEditing as _};

    /// A window on the tarkka sample's view, with the fake Git it reads.
    async fn project_window(
        cx: &mut TestAppContext,
    ) -> (
        Entity<ProjectView>,
        Entity<Projects>,
        Arc<FakeGit>,
        &mut VisualTestContext,
    ) {
        project_window_on(FakeGit::default(), cx).await
    }

    /// [`project_window`] reading `git`.
    async fn project_window_on(
        git: FakeGit,
        cx: &mut TestAppContext,
    ) -> (
        Entity<ProjectView>,
        Entity<Projects>,
        Arc<FakeGit>,
        &mut VisualTestContext,
    ) {
        crate::test_support::init(cx);
        let git = Arc::new(git);
        // Trusted, so the tests can stage, commit and push.
        let projects = cx.new(|_| fixtures::trusting(git.clone()));
        let open = projects.update(cx, |projects, cx| projects.open(TARKKA_ROOT.into(), cx));
        let project = open.await.unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| {
            ProjectView::new(projects.clone(), project, TARKKA_ROOT.into(), window, cx)
        });
        cx.run_until_parked();
        (view, projects, git, cx)
    }

    fn changes(projects: &Entity<Projects>, cx: &mut VisualTestContext) -> Arc<Changes> {
        projects.read_with(cx, |projects, _| {
            projects.changes(Path::new(TARKKA_ROOT)).unwrap().clone()
        })
    }

    fn type_message(view: &Entity<ProjectView>, text: &str, cx: &mut VisualTestContext) {
        view.update(cx, |view, cx| {
            view.message
                .update(cx, |message, cx| message.set_text(text.to_owned(), cx))
        });
    }

    fn press_commit(view: &Entity<ProjectView>, cx: &mut VisualTestContext) {
        view.update_in(cx, |view, window, cx| {
            view.commit_staged(&CommitStaged, window, cx)
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    async fn staging_outside_tarkka_shows_when_the_window_is_focused_again(
        cx: &mut TestAppContext,
    ) {
        let (_, projects, git, cx) = project_window(cx).await;
        let root = Path::new(TARKKA_ROOT);
        let unstaged = changes(&projects, cx);
        let unstaged = unstaged.uncommitted.iter();
        let path = unstaged
            .filter(|file| file.staging() == Staging::Unstaged)
            .map(|file| file.path.clone())
            .next()
            .unwrap();
        let staging =
            |cx: &mut VisualTestContext| changes(&projects, cx).file(&path).unwrap().staging();

        cx.deactivate_window();
        git.set_staged(root, Trust::Trusted, std::slice::from_ref(&path), true)
            .unwrap();
        cx.run_until_parked();
        assert_eq!(staging(cx), Staging::Unstaged);

        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        assert_eq!(staging(cx), Staging::Staged);
    }

    #[gpui::test]
    async fn ctrl_shift_c_copies_the_hovered_path_and_says_so(cx: &mut TestAppContext) {
        let (view, _, _, cx) = project_window(cx).await;
        view.update_in(cx, |view, window, cx| window.focus(&view.focus_handle, cx));
        let rem = cx.update(|window, _| window.rem_size());
        let at = |x: f32, y: f32| point(theme::dp(x).to_pixels(rem), theme::dp(y).to_pixels(rem));
        // Walks the pointer down the panel until it rests on a file.
        let hovered = (0..100).find_map(|step| {
            cx.simulate_mouse_move(at(120., step as f32 * 8.), None, Modifiers::none());
            view.read_with(cx, |view, _| view.hovered.clone())
        });
        let path = hovered.expect("the sample lists uncommitted files").path;
        cx.executor().advance_clock(TOOLTIP_DELAY);
        cx.run_until_parked();

        cx.simulate_keystrokes(&crate::test_support::secondary("shift-c"));
        cx.run_until_parked();
        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(copied, Some(path.display().to_string()));
        view.read_with(cx, |view, _| {
            assert!(
                view.copied.is_some(),
                "the tooltip says the path was copied"
            );
        });
    }

    #[gpui::test]
    async fn ctrl_enter_commits_whats_staged_and_clears_the_message(cx: &mut TestAppContext) {
        let (view, projects, _, cx) = project_window(cx).await;
        let staged = changes(&projects, cx).staged_count();
        assert!(staged > 0, "the sample stages some files");
        type_message(&view, "Commit from the view", cx);

        press_commit(&view, cx);
        let after = changes(&projects, cx);
        assert_eq!(after.commits[0].title, "Commit from the view");
        assert_eq!(after.commits[0].files.len(), staged);
        view.read_with(cx, |view, cx| {
            assert!(view.message.read(cx).text().is_empty());
            assert!(!view.is_running(Control::Commit, cx));
            assert_eq!(view.notice.on(Control::Commit).unwrap().title, "Committed");
        });
    }

    #[gpui::test]
    async fn a_stash_sets_every_file_aside_and_pop_brings_them_back(cx: &mut TestAppContext) {
        let (view, projects, _, cx) = project_window(cx).await;
        view.update(cx, |view, _| assert!(view.selected.is_some()));
        let paths = |changes: &Changes| -> Vec<_> {
            let files = changes.uncommitted.iter();
            files.map(|file| file.path.clone()).collect()
        };
        let before = paths(&changes(&projects, cx));

        view.update(cx, |view, cx| view.stash(cx));
        cx.run_until_parked();
        let stashed = changes(&projects, cx);
        assert_eq!(paths(&stashed), Vec::<PathBuf>::new());
        view.update(cx, |view, _| assert_eq!(view.selected, None));
        let sha = stashed.stashes_on("feat/command-palette").next().unwrap();
        let sha = sha.sha.clone();
        view.update(cx, |view, cx| {
            view.stash(cx);
            let notice = view.notice.on(Control::Stash).unwrap();
            assert_eq!(notice.title, "Nothing to stash");
            view.use_stash(StashVerb::Pop, sha, cx);
        });
        cx.run_until_parked();
        let popped = changes(&projects, cx);
        assert_eq!(paths(&popped), before);
        assert_eq!(popped.stashes, []);
    }

    #[gpui::test]
    async fn ctrl_enter_without_a_message_commits_nothing(cx: &mut TestAppContext) {
        let (view, projects, _, cx) = project_window(cx).await;
        let before = changes(&projects, cx).commits.len();
        type_message(&view, "  ", cx);

        press_commit(&view, cx);
        assert_eq!(changes(&projects, cx).commits.len(), before);
        view.read_with(cx, |view, _| {
            let notice = view.notice.on(Control::Commit).unwrap();
            assert_eq!(notice.title, "Write a commit message first");
        });
    }

    #[gpui::test]
    async fn push_sends_every_commit_and_shows_busy_until_git_answers(cx: &mut TestAppContext) {
        let (view, projects, _, cx) = project_window(cx).await;
        assert!(changes(&projects, cx).ahead_of_upstream() > 0);

        view.update(cx, |view, cx| {
            view.sync(Control::Push, cx);
            assert!(view.is_running(Control::Push, cx));
        });
        cx.run_until_parked();
        assert_eq!(changes(&projects, cx).ahead_of_upstream(), 0);
        view.read_with(cx, |view, cx| {
            assert!(!view.is_running(Control::Push, cx));
            assert_eq!(view.notice.on(Control::Push).unwrap().title, "Pushed");
        });
    }

    #[test]
    fn each_git_work_is_shown_by_the_control_that_starts_it() {
        for work in GitWork::ALL {
            let control = Control::starting(work);
            assert!(control.shows().contains(&work));
            // A control can start more than one kind, and is named for the first.
            let named_for = control.work().expect("the control runs Git");
            assert_eq!(Control::starting(named_for), control);
        }
    }

    #[gpui::test]
    async fn a_push_outlives_the_view_that_started_it(cx: &mut TestAppContext) {
        let (view, projects, _, cx) = project_window(cx).await;
        let project = view.read_with(cx, |view, _| view.project);
        // Another view on the same worktree, as a window switching worktree drops.
        let starter = cx.update(|window, cx| {
            cx.new(|cx| ProjectView::new(projects.clone(), project, TARKKA_ROOT.into(), window, cx))
        });
        starter.update(cx, |starter, cx| starter.sync(Control::Push, cx));
        drop(starter);
        view.read_with(cx, |view, cx| assert!(view.is_running(Control::Push, cx)));

        cx.run_until_parked();
        assert_eq!(changes(&projects, cx).ahead_of_upstream(), 0);
        view.read_with(cx, |view, cx| {
            assert!(!view.is_running(Control::Push, cx));
            assert_eq!(view.notice.on(Control::Push).unwrap().title, "Pushed");
        });
    }

    #[gpui::test]
    async fn try_again_reads_the_changes_a_failed_read_left_out(cx: &mut TestAppContext) {
        let failing = FakeGit::failing(FailingRead::Changes);
        let (view, projects, git, cx) = project_window_on(failing, cx).await;
        let root = Path::new(TARKKA_ROOT);
        let load = |cx: &mut VisualTestContext| {
            projects.read_with(cx, |projects, _| projects.changes_load(root).cloned())
        };
        assert!(matches!(load(cx), Some(Load::Failed(_))));

        git.fail(None);
        view.update(cx, |view, cx| view.read_changes(cx));
        cx.run_until_parked();
        assert!(matches!(load(cx), Some(Load::Ready(_))));
        let selected = view.read_with(cx, |view, _| view.selected.clone());
        assert!(selected.is_some(), "the first file wasn't selected");
    }

    #[gpui::test]
    fn a_view_waits_for_the_read_already_loading(cx: &mut TestAppContext) {
        crate::test_support::init(cx);
        let projects = cx.new(|_| fixtures::loading_projects());
        let (_, cx) = cx.add_window_view(|window, cx| {
            ProjectView::new(projects.clone(), TARKKA, TARKKA_ROOT.into(), window, cx)
        });
        cx.run_until_parked();
        let load = projects.read_with(cx, |projects, _| {
            projects.changes_load(Path::new(TARKKA_ROOT)).cloned()
        });
        assert!(matches!(load, Some(Load::Loading)), "a second read started");
    }

    #[gpui::test]
    async fn dragging_the_panel_edge_resizes_it_and_a_double_click_resets_it(
        cx: &mut TestAppContext,
    ) {
        let (view, _, _, cx) = project_window(cx).await;
        let width = |cx: &mut VisualTestContext| view.read_with(cx, |view, _| view.panel_width());
        let rem = cx.update(|window, _| window.rem_size());
        let edge = cx.debug_bounds("panel-edge").unwrap();
        let start = edge.center();
        let farther = |by: f32| start + point(theme::dp(by).to_pixels(rem), Pixels::ZERO);
        cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
        // The first move past GPUI's threshold starts the drag, and the next moves the edge.
        cx.simulate_mouse_move(farther(10.), MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(farther(40.), MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(farther(40.), MouseButton::Left, Modifiers::none());
        let moved = farther(40.).x - edge.right();
        assert_eq!(width(cx), PANEL + Dp::from_pixels(moved, rem));

        let edge = cx.debug_bounds("panel-edge").unwrap().center();
        for click_count in [1, 2] {
            cx.simulate_event(MouseDownEvent {
                position: edge,
                button: MouseButton::Left,
                modifiers: Modifiers::none(),
                click_count,
                first_mouse: false,
            });
            cx.simulate_event(MouseUpEvent {
                position: edge,
                button: MouseButton::Left,
                modifiers: Modifiers::none(),
                click_count,
            });
        }
        assert_eq!(width(cx), PANEL);
    }

    fn editor_mode(view: &Entity<ProjectView>, cx: &mut VisualTestContext) -> Mode {
        view.read_with(cx, |view, cx| view.editor.read(cx).mode())
    }

    fn open_from_files(view: &Entity<ProjectView>, cx: &mut VisualTestContext) {
        view.update(cx, |view, cx| {
            view.show_panel(Panel::Files, cx);
            view.open_file(fixtures::LANGUAGE_SAMPLE.into(), cx);
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    async fn a_file_opened_from_the_files_panel_shows_plain(cx: &mut TestAppContext) {
        let (view, _, _, cx) = project_window(cx).await;
        open_from_files(&view, cx);
        view.read_with(cx, |view, cx| {
            let document = view.editor.read(cx).document().expect("the file opened");
            assert_eq!(
                document.read(cx).key().path,
                Path::new(fixtures::LANGUAGE_SAMPLE)
            );
        });
        assert_eq!(editor_mode(&view, cx), Mode::Plain);
    }

    #[gpui::test]
    async fn a_file_opened_from_the_changes_panel_shows_its_changes(cx: &mut TestAppContext) {
        let (view, _, _, cx) = project_window(cx).await;
        open_from_files(&view, cx);
        view.update(cx, |view, cx| {
            view.show_panel(Panel::Changes, cx);
            view.select_first(cx);
        });
        cx.run_until_parked();
        assert_eq!(editor_mode(&view, cx), Mode::Changes);
    }

    #[gpui::test]
    async fn each_panel_keeps_the_mode_picked_in_it(cx: &mut TestAppContext) {
        let (view, _, _, cx) = project_window(cx).await;
        open_from_files(&view, cx);
        view.update(cx, |view, cx| view.set_editor_mode(Mode::File, cx));
        view.update(cx, |view, cx| view.show_panel(Panel::Changes, cx));
        assert_eq!(editor_mode(&view, cx), Mode::Changes);

        view.update(cx, |view, cx| view.set_editor_mode(Mode::Plain, cx));
        view.update(cx, |view, cx| view.show_panel(Panel::Files, cx));
        assert_eq!(editor_mode(&view, cx), Mode::File);
        view.update(cx, |view, cx| view.show_panel(Panel::Changes, cx));
        assert_eq!(editor_mode(&view, cx), Mode::Plain);
    }

    #[gpui::test]
    async fn a_definition_in_another_file_opens_it_with_the_cursor_there(cx: &mut TestAppContext) {
        let (view, _, git, cx) = project_window(cx).await;
        let key = FileKey {
            source: Source::Uncommitted,
            path: fixtures::LANGUAGE_SAMPLE.into(),
        };
        let editor = view.read_with(cx, |view, _| view.editor.clone());
        let model::Version::Text(text) = git.read_file(Path::new(TARKKA_ROOT), &key.path).unwrap()
        else {
            panic!("the sample is text");
        };
        let offset = text.find("fn shorten").unwrap() + "fn ".len();
        editor.update_in(cx, |editor, window, cx| {
            let definition = model::Definition {
                path: key.path.clone(),
                offset,
            };
            editor.show_definition(definition, window, cx)
        });
        cx.run_until_parked();
        assert_eq!(
            view.read_with(cx, |view, _| view.selected.clone()),
            Some(key.clone())
        );
        editor.read_with(cx, |editor, cx| {
            assert_eq!(editor.document().unwrap().read(cx).key(), &key);
            assert_eq!(editor.selection().cursor(), offset);
        });
    }

    /// Presses Ctrl N in `view`, types `name` and presses Enter.
    fn name_new_file(view: &Entity<ProjectView>, name: &str, cx: &mut VisualTestContext) {
        view.update_in(cx, |view, window, cx| window.focus(&view.focus_handle, cx));
        cx.simulate_keystrokes(&crate::test_support::secondary("n"));
        cx.simulate_input(name);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
    }

    fn new_file_folder(view: &Entity<ProjectView>, cx: &mut VisualTestContext) -> Option<PathBuf> {
        view.read_with(cx, |view, _| {
            let row = view.files_panel.new_file.as_ref();
            row.map(|row| row.folder.clone())
        })
    }

    #[gpui::test]
    async fn ctrl_n_creates_a_file_beside_the_open_one_and_opens_it(cx: &mut TestAppContext) {
        let (view, projects, _, cx) = project_window(cx).await;
        let open = view.read_with(cx, |view, _| view.selected.clone().unwrap().path);
        let folder = open.parent().unwrap().to_path_buf();
        view.update_in(cx, |view, window, cx| window.focus(&view.focus_handle, cx));
        cx.simulate_keystrokes(&crate::test_support::secondary("n"));
        assert_eq!(new_file_folder(&view, cx), Some(folder.clone()));

        cx.simulate_input("rows/new.rs");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        let path = folder.join("rows/new.rs");
        let listed = projects.read_with(cx, |projects, _| {
            let files = projects.files(Path::new(TARKKA_ROOT)).unwrap();
            files.files.contains(&path)
        });
        assert!(listed, "the tree doesn't list {}", path.display());
        let status = changes(&projects, cx).file(&path).map(FileChange::status);
        assert_eq!(status, Some(model::FileStatus::Untracked));
        assert_eq!(new_file_folder(&view, cx), None, "the row stayed open");
        let editor = view.read_with(cx, |view, _| view.editor.clone());
        editor.read_with(cx, |editor, cx| {
            let document = editor.document().expect("the new file opened");
            assert_eq!(document.read(cx).key().path, path);
        });
    }

    #[gpui::test]
    async fn a_name_thats_taken_keeps_the_row_open_and_escape_closes_it(cx: &mut TestAppContext) {
        let (view, _, git, cx) = project_window(cx).await;
        let open = view.read_with(cx, |view, _| view.selected.clone().unwrap().path);
        let text = git.read_file(Path::new(TARKKA_ROOT), &open).unwrap();

        name_new_file(&view, &open.file_name().unwrap().to_string_lossy(), cx);
        assert!(new_file_folder(&view, cx).is_some(), "the row closed");
        view.read_with(cx, |view, _| {
            let notice = view
                .notice_on(Control::NewFile)
                .expect("no notice says why");
            assert_eq!(notice.title, "Couldn't create file");
        });
        assert_eq!(git.read_file(Path::new(TARKKA_ROOT), &open).unwrap(), text);

        cx.simulate_keystrokes("escape");
        assert_eq!(new_file_folder(&view, cx), None);
        view.read_with(cx, |view, _| assert!(view.notice.shown().is_none()));
    }

    #[gpui::test]
    async fn a_file_the_tree_doesnt_list_yet_is_refused_by_the_backend(cx: &mut TestAppContext) {
        let (view, _, git, cx) = project_window(cx).await;
        let open = view.read_with(cx, |view, _| view.selected.clone().unwrap().path);
        let unlisted = open.parent().unwrap().join("unlisted.rs");
        git.write_file(Path::new(TARKKA_ROOT), &unlisted, "kept\n")
            .unwrap();

        name_new_file(&view, "unlisted.rs", cx);
        assert!(new_file_folder(&view, cx).is_some(), "the row closed");
        view.read_with(cx, |view, _| {
            let notice = view
                .notice_on(Control::NewFile)
                .expect("no notice says why");
            assert_eq!(notice.title, "Couldn't create file");
            assert_eq!(notice.origin, Origin::Git);
        });
        let kept = git.read_file(Path::new(TARKKA_ROOT), &unlisted).unwrap();
        assert_eq!(kept, model::Version::Text("kept\n".into()));
    }

    #[gpui::test]
    async fn the_tree_menu_names_a_new_file_in_the_folder_clicked_or_beside_the_file(
        cx: &mut TestAppContext,
    ) {
        let (view, _, _, cx) = project_window(cx).await;
        for (path, folder, expected) in [
            ("crates/theme/src", true, "crates/theme/src"),
            ("crates/theme/src/colors.rs", false, "crates/theme/src"),
        ] {
            view.update_in(cx, |view, window, cx| {
                view.open_tree_menu(path.into(), folder, Point::default(), window, cx);
                view.pick(0, window, cx);
            });
            assert_eq!(
                new_file_folder(&view, cx),
                Some(expected.into()),
                "from {path}"
            );
        }
    }

    /// Right-clicks down the Files panel until a row opens the menu on itself, and returns its
    /// path. The space under the rows opens it on the root, which is closed and passed over.
    fn right_click_a_row(view: &Entity<ProjectView>, cx: &mut VisualTestContext) -> PathBuf {
        let rem = cx.update(|window, _| window.rem_size());
        let at = |y: f32| point(theme::dp(120.).to_pixels(rem), theme::dp(y).to_pixels(rem));
        (0..100)
            .find_map(|step| {
                let position = at(step as f32 * 8.);
                cx.simulate_mouse_down(position, MouseButton::Right, Modifiers::none());
                cx.simulate_mouse_up(position, MouseButton::Right, Modifiers::none());
                cx.run_until_parked();
                let path = view.read_with(cx, |view, _| {
                    view.files_panel.menu.key().map(|menu| menu.path.clone())
                });
                view.update_in(cx, |view, window, cx| {
                    if path
                        .as_ref()
                        .is_some_and(|path| path.as_os_str().is_empty())
                    {
                        view.close_popover(window, cx)
                    }
                });
                path.filter(|path| !path.as_os_str().is_empty())
            })
            .expect("no row opened the menu")
    }

    #[gpui::test]
    async fn copy_path_copies_the_path_of_the_row_right_clicked(cx: &mut TestAppContext) {
        let (view, _, _, cx) = project_window(cx).await;
        view.update(cx, |view, cx| view.show_panel(Panel::Files, cx));
        let path = right_click_a_row(&view, cx);
        view.update_in(cx, |view, window, cx| view.pick(1, window, cx));
        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(copied, Some(path.display().to_string()));
        view.read_with(cx, |view, _| assert!(view.files_panel.menu.key().is_none()));
    }

    /// Makes the window active and draws it, as a window the user is looking at.
    fn activate(view: &Entity<ProjectView>, cx: &mut VisualTestContext) {
        cx.update(|window, _| window.activate_window());
        view.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
    }

    /// How many notices are toasting, and how many errors are held for the badge.
    fn toasts_and_errors(cx: &mut VisualTestContext) -> (usize, usize) {
        let notices = cx.update(|_, cx| model::Notices::global(cx));
        notices.read_with(cx, |notices, _| {
            (notices.toasts().len(), notices.counts().0)
        })
    }

    /// The tarkka sample, in which Git refuses `write`.
    async fn refusing(
        write: RefusedWrite,
        cx: &mut TestAppContext,
    ) -> (Entity<ProjectView>, &mut VisualTestContext) {
        let git = FakeGit::default();
        git.refuse_writes(Some(write));
        let (view, _, _, cx) = project_window_on(git, cx).await;
        (view, cx)
    }

    /// Starts Git work with `start` and waits for its answer.
    fn answer(
        view: &Entity<ProjectView>,
        cx: &mut VisualTestContext,
        start: impl FnOnce(&mut ProjectView, &mut Context<ProjectView>),
    ) {
        view.update(cx, start);
        cx.run_until_parked();
    }

    fn push(view: &mut ProjectView, cx: &mut Context<ProjectView>) {
        view.sync(Control::Push, cx)
    }

    fn claims(view: &Entity<ProjectView>, cx: &mut VisualTestContext) -> usize {
        view.read_with(cx, |view, _| view.claims.borrow().len())
    }

    #[gpui::test]
    async fn an_active_window_claims_the_changes_panels_controls_it_draws(cx: &mut TestAppContext) {
        let (view, _, _, cx) = project_window(cx).await;
        view.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        assert_eq!(claims(&view, cx), 0, "the window isn't active");

        activate(&view, cx);
        // Fetch, Pull and Push in the header, Commit at the foot, which continues a rebase too,
        // and Stash on the Uncommitted row, which the list draws as it lays out.
        assert_eq!(claims(&view, cx), 6);
        view.update(cx, |view, cx| view.show_panel(Panel::Files, cx));
        cx.run_until_parked();
        assert_eq!(claims(&view, cx), 0);
    }

    #[gpui::test]
    async fn a_refused_push_says_why_on_its_button(cx: &mut TestAppContext) {
        let (view, cx) = refusing(RefusedWrite::Push, cx).await;
        activate(&view, cx);

        answer(&view, cx, push);
        view.read_with(cx, |view, cx| {
            let notice = view.notice.on(Control::Push).unwrap();
            assert_eq!(notice.title, "Couldn't push");
            assert!(!view.is_running(Control::Push, cx));
        });
        // The button already says why, so the failure goes to the badge without a toast.
        assert_eq!(toasts_and_errors(cx), (0, 1));
    }

    #[gpui::test]
    async fn a_refused_push_in_a_window_never_active_toasts(cx: &mut TestAppContext) {
        let (view, cx) = refusing(RefusedWrite::Push, cx).await;
        view.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();

        answer(&view, cx, push);
        let shown = view.read_with(cx, |view, _| view.notice.on(Control::Push).cloned());
        assert_eq!(shown.unwrap().title, "Couldn't push");
        assert_eq!(toasts_and_errors(cx), (1, 1));
    }

    #[gpui::test]
    async fn a_window_that_loses_focus_lets_go_of_its_claims(cx: &mut TestAppContext) {
        let (view, cx) = refusing(RefusedWrite::Push, cx).await;
        activate(&view, cx);
        assert!(claims(&view, cx) > 0);

        cx.deactivate_window();
        cx.run_until_parked();
        assert_eq!(claims(&view, cx), 0);
        answer(&view, cx, push);
        assert_eq!(toasts_and_errors(cx), (1, 1));
    }

    #[gpui::test]
    async fn a_refused_push_from_the_palette_with_the_files_panel_open_toasts(
        cx: &mut TestAppContext,
    ) {
        let (view, cx) = refusing(RefusedWrite::Push, cx).await;
        view.update(cx, |view, cx| view.show_panel(Panel::Files, cx));
        activate(&view, cx);

        answer(&view, cx, push);
        assert_eq!(toasts_and_errors(cx), (1, 1));
    }

    #[gpui::test]
    async fn a_refused_push_and_a_fetch_just_after_both_show(cx: &mut TestAppContext) {
        let (view, cx) = refusing(RefusedWrite::Push, cx).await;
        activate(&view, cx);

        answer(&view, cx, push);
        cx.executor().advance_clock(Duration::from_millis(200));
        answer(&view, cx, |view, cx| view.sync(Control::Fetch, cx));
        view.read_with(cx, |view, _| {
            assert_eq!(
                view.notice.on(Control::Push).unwrap().title,
                "Couldn't push"
            );
            assert_eq!(view.notice.on(Control::Fetch).unwrap().title, "Fetched");
        });
        assert_eq!(toasts_and_errors(cx), (0, 1));
    }

    #[gpui::test]
    #[expect(clippy::disallowed_methods, reason = "a window's size is in pixels")]
    async fn a_refused_stash_with_its_button_scrolled_away_toasts(cx: &mut TestAppContext) {
        let (view, cx) = refusing(RefusedWrite::Stash, cx).await;
        // Short enough that the timeline scrolls.
        cx.simulate_resize(gpui::size(gpui::px(1000.), gpui::px(300.)));
        activate(&view, cx);
        let before = claims(&view, cx);

        view.update(cx, |view, cx| {
            view.changes_panel.scroll_timeline_to_end();
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(
            claims(&view, cx),
            before - 1,
            "the Stash button still claims"
        );
        answer(&view, cx, |view, cx| view.stash(cx));
        assert_eq!(toasts_and_errors(cx), (1, 1));
    }
}

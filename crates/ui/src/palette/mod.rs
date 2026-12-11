//! The command palette's view: the query, tab, keyword and selection, and what the keys do. It
//! also shows as a menu under the title bar, which lists in place of a tab or keyword.

mod commands;
mod deletion;
mod items;
mod keyword;
mod lines;
mod menu;
mod merges;
mod options;
mod results;
mod worktrees;

use std::path::PathBuf;

use components::{
    Button, ButtonStyle, CommandPalette, IconButton, IconName, KeyHint, PaletteEntry,
    PaletteSection,
};
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, Pixels, SharedString,
    Subscription, WeakEntity, Window, actions, div, prelude::*,
};
use model::{Checkout, Desktop, Loss, ProjectId, Projects};
use serde::{Deserialize, Serialize};
use settings::{AnySetting, ControlState, Scope, Settings};

use crate::{
    editor::Editor,
    key_binding,
    popover::{self, Popover, PopoverHost},
    project::{Control, StashVerb, worktree_folder::worktree_parent},
    projects_folder::ProjectsFolder,
    setting_control::{SettingMenus, setting_control},
    settings::Place,
    smooth_scroll::SmoothScroll,
    text_editing,
    text_input::{Changed, TextInput},
    view_callback, view_callback_with,
};
pub use deletion::{Deletion, Target};
pub use keyword::Keyword;
pub use menu::TitleMenu;
pub(crate) use options::{CATEGORY, OPEN_ON, declare as declare_settings, scrim};
use results::{Item, Query, Results, SettingRow, results};

actions!(
    command_palette,
    [
        SelectNext,
        SelectPrevious,
        NextTab,
        PreviousTab,
        Confirm,
        ConfirmSecondary,
        CreateBranch,
        DeleteRow,
        Dismiss,
    ]
);

const CONTEXT: &str = "CommandPalette";

pub(crate) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        key_binding("down", SelectNext, Some(CONTEXT), cx),
        key_binding("up", SelectPrevious, Some(CONTEXT), cx),
        key_binding("tab", NextTab, Some(CONTEXT), cx),
        key_binding("shift-tab", PreviousTab, Some(CONTEXT), cx),
        key_binding("enter", Confirm, Some(CONTEXT), cx),
        key_binding("secondary-enter", ConfirmSecondary, Some(CONTEXT), cx),
        key_binding("secondary-n", CreateBranch, Some(CONTEXT), cx),
        key_binding("shift-delete", DeleteRow, Some(CONTEXT), cx),
        key_binding("escape", Dismiss, Some(CONTEXT), cx),
    ]);
    // As Finder moves a file to the Trash. Bound last, so it's the one the row names.
    if cfg!(target_os = "macos") {
        cx.bind_keys([key_binding("cmd-backspace", DeleteRow, Some(CONTEXT), cx)]);
    }
}

/// The three fixed tabs. Plugins add keywords, not tabs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tab {
    All,
    Active,
    Commands,
}

impl Tab {
    const ALL: [Tab; 3] = [Tab::All, Tab::Active, Tab::Commands];
    const LABELS: [&str; 3] = ["All", "Active", "Commands"];

    fn index(self) -> usize {
        Self::ALL.iter().position(|tab| *tab == self).unwrap_or(0)
    }

    fn placeholder(self) -> &'static str {
        match self {
            Tab::All => "Search, or paste a clone URL",
            Tab::Active => "Filter recent work",
            Tab::Commands => "Search commands",
        }
    }
}

/// A keyword typed at the start of the query, which becomes a chip or switches tab.
#[derive(Debug, PartialEq, Eq)]
enum Typed {
    Keyword(Keyword),
    Tab(Tab),
}

impl Typed {
    /// The keyword `text` starts with, and the query after it.
    fn parse(text: &str) -> Option<(Typed, &str)> {
        let keywords = Keyword::TYPED
            .into_iter()
            .map(|keyword| (keyword.prefix(), Typed::Keyword(keyword)));
        let short = [
            ("active:", Typed::Tab(Tab::Active)),
            (">", Typed::Tab(Tab::Commands)),
            // As editors take `:128`.
            (":", Typed::Keyword(Keyword::Line)),
        ];
        keywords
            .chain(short)
            .find_map(|(prefix, typed)| Some((typed, text.strip_prefix(prefix)?.trim_start())))
    }
}

/// What choosing a row does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    /// Shows the project, at its linked worktree at `worktree` when there's one.
    Open {
        project: ProjectId,
        worktree: Option<PathBuf>,
        new_window: bool,
    },
    Narrow(Keyword),
    /// Drops the keyword and keeps the query, to search everywhere.
    ClearKeyword,
    /// Flips the setting with this key, or moves it to its next choice.
    Step(&'static str),
    OpenSettings,
    /// Opens Settings at the setting with this key, where this window's project takes it from.
    ShowSetting(&'static str),
    OpenFolder,
    /// Checks out a branch that isn't checked out anywhere, or a new one named after the query.
    CheckOut {
        project: ProjectId,
        checkout: Checkout,
    },
    /// Checks out a branch in a new worktree at `folder`, then shows it.
    AddWorktree {
        project: ProjectId,
        folder: PathBuf,
        checkout: Checkout,
        new_window: bool,
    },
    /// Merges `branch` into the branch the window shows.
    Merge {
        project: ProjectId,
        branch: SharedString,
    },
    /// Ends the merge left to finish in the worktree the window shows.
    AbortMerge,
    /// Goes to the commit message.
    Commit,
    /// Starts naming a new file in the Files panel.
    NewFile,
    /// Puts the editor's cursor on this line, counted from zero.
    GoToLine(usize),
    /// Fetches, pulls or pushes, as that button in the Changes panel does.
    Sync(Control),
    /// Stashes the uncommitted changes.
    Stash,
    /// Pops, applies or drops the stash with this sha.
    Stashed(StashVerb, SharedString),
    /// Clones a repository or makes a new one.
    MakeRepository(NewRepository),
    /// Nothing, for a row with no second action.
    None,
}

/// A repository to make, and where: a clone of the one at `url`, or an empty one without.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewRepository {
    pub url: Option<String>,
    /// The folder it makes, which names the repository.
    pub name: String,
    /// The folder to make it in, or `None` to ask for one.
    pub into: Option<PathBuf>,
}

pub enum PaletteEvent {
    /// Shows the project, at its linked worktree at `worktree` when there's one.
    Open {
        project: ProjectId,
        worktree: Option<PathBuf>,
        new_window: bool,
    },
    /// Opens Settings, at `at` when it names a place.
    OpenSettings {
        at: Option<Place>,
    },
    OpenFolder,
    /// Checks out the branch in the project's worktree already shown, or else in its main one.
    CheckOut {
        project: ProjectId,
        checkout: Checkout,
    },
    /// Checks out the branch in a new worktree at `folder`, then shows it, in a new window when
    /// `new_window` says so. A new branch starts where the worktree shown is.
    AddWorktree {
        project: ProjectId,
        folder: PathBuf,
        checkout: Checkout,
        new_window: bool,
    },
    /// Merges `branch` into the branch of the project's worktree already shown.
    Merge {
        project: ProjectId,
        branch: SharedString,
    },
    /// Closes the palette and aborts the shown worktree's merge.
    AbortMerge,
    /// Closes the palette on the project's commit message.
    Commit,
    /// Closes the palette on a row in the Files panel for naming a new file.
    NewFile,
    /// Closes the palette with the editor's cursor on this line, counted from zero.
    GoToLine(usize),
    /// Closes the palette and fetches, pulls or pushes the project.
    Sync(Control),
    /// Closes the palette and stashes the uncommitted changes.
    Stash,
    /// Closes the palette and pops, applies or drops the stash with this sha.
    Stashed(StashVerb, SharedString),
    /// Closes the palette and clones a repository or makes a new one.
    MakeRepository(NewRepository),
    /// Deletes a worktree or a branch, losing work only as the `Loss` accepts. The palette stays
    /// open on the list.
    Delete(Deletion, Loss),
    Dismiss,
}

pub struct PaletteView {
    projects: Entity<Projects>,
    /// The project open in this window, and the worktree of it shown.
    shown: Option<(ProjectId, PathBuf)>,
    /// This window's editor, whose file `line:` goes to a line of.
    editor: Option<WeakEntity<Editor>>,
    input: Entity<TextInput>,
    tab: Tab,
    keyword: Option<Keyword>,
    /// The title bar menu it's shown as, until a row of it goes on to one of the palette's lists.
    menu: Option<TitleMenu>,
    selected: usize,
    scroll: SmoothScroll,
    /// The menu of the setting dropdown that's open, by the setting's key.
    menus: Popover<&'static str>,
    /// The deletion the selected row is asking about, until it's confirmed or the row is left.
    asking: Option<Deletion>,
    overlay: bool,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<PaletteEvent> for PaletteView {}

impl PaletteView {
    pub fn new(projects: Entity<Projects>, cx: &mut Context<Self>) -> Self {
        let input = cx.new(TextInput::new);
        let typed = cx.subscribe(&input, |palette, _, _: &Changed, cx| {
            palette.query_changed(cx)
        });
        // A row goes once its worktree or branch does, while the palette stays open.
        let read = cx.observe(&projects, |_, _, cx| cx.notify());
        let mut palette = Self {
            projects,
            shown: None,
            editor: None,
            input,
            tab: Tab::All,
            keyword: None,
            menu: None,
            selected: 0,
            scroll: SmoothScroll::new(),
            menus: Popover::default(),
            asking: None,
            overlay: false,
            _subscriptions: [typed, read],
        };
        palette.update_placeholder(cx);
        palette
    }

    /// Starts over on `tab`, for the project and worktree open in this window and its editor.
    /// `overlay` adds the shadow the palette casts over a window.
    pub fn reset(
        &mut self,
        shown: Option<(ProjectId, PathBuf)>,
        editor: Option<WeakEntity<Editor>>,
        tab: Tab,
        overlay: bool,
        cx: &mut Context<Self>,
    ) {
        self.shown = shown;
        self.editor = editor;
        self.tab = tab;
        self.keyword = None;
        self.menu = None;
        self.selected = 0;
        self.asking = None;
        self.overlay = overlay;
        self.input.update(cx, |input, cx| input.set_text("", cx));
        self.update_placeholder(cx);
    }

    /// Shows it as `menu` from here on, once [`Self::reset`] has started it over.
    pub fn open_menu(&mut self, menu: TitleMenu, cx: &mut Context<Self>) {
        self.menu = Some(menu);
        self.update_placeholder(cx);
        if menu == TitleMenu::Worktrees {
            self.read_unmerged(cx);
        }
    }

    /// The title bar menu it's shown as, if it is.
    pub fn menu(&self) -> Option<TitleMenu> {
        self.menu
    }

    /// A list of worktrees says which branches are merged, so it counts what the base lacks.
    fn read_unmerged(&self, cx: &mut Context<Self>) {
        if let Some((project, _)) = self.shown {
            self.projects
                .update(cx, |projects, cx| projects.read_unmerged(project, cx))
                .detach();
        }
    }

    /// A keyword set from a menu's row leaves the menu for the palette's list.
    pub fn set_keyword(&mut self, keyword: Option<Keyword>, cx: &mut Context<Self>) {
        if keyword == Some(Keyword::Worktree) {
            self.read_unmerged(cx);
        }
        self.keyword = keyword;
        self.menu = None;
        self.selected = 0;
        self.asking = None;
        self.update_placeholder(cx);
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn keyword(&self) -> Option<&Keyword> {
        self.keyword.as_ref()
    }

    #[cfg(test)]
    pub(crate) fn tab(&self) -> Tab {
        self.tab
    }

    pub fn set_query(&mut self, text: &str, cx: &mut Context<Self>) {
        self.input
            .update(cx, |input, cx| input.set_text(text.to_string(), cx));
    }

    fn set_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.tab = tab;
        self.keyword = None;
        self.selected = 0;
        self.asking = None;
        self.update_placeholder(cx);
        cx.notify();
    }

    /// Turns a keyword typed at the start of the query into its chip or tab. A menu has neither,
    /// so there it's searched for as typed.
    fn query_changed(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).text().clone();
        if let Some((typed, rest)) = Typed::parse(&text).filter(|_| self.menu.is_none()) {
            match typed {
                Typed::Tab(tab) => self.set_tab(tab, cx),
                Typed::Keyword(keyword) => self.set_keyword(Some(keyword), cx),
            }
            self.set_query(rest, cx);
        }
        self.selected = 0;
        self.asking = None;
        self.scroll.jump_to(Pixels::ZERO);
        cx.notify();
    }

    fn update_placeholder(&mut self, cx: &mut Context<Self>) {
        let placeholder = match (self.menu, &self.keyword) {
            (Some(menu), _) => menu.placeholder(),
            (None, Some(keyword)) => keyword.placeholder(),
            (None, None) => self.tab.placeholder(),
        };
        self.input
            .update(cx, |input, cx| input.set_placeholder(placeholder, cx));
    }

    /// The scope of this window's project.
    fn scope(&self) -> Scope {
        self.shown
            .as_ref()
            .map_or(Scope::Everywhere, |(project, _)| Scope::Project(project.0))
    }

    fn results(&self, cx: &App) -> Results {
        let text = self.input.read(cx).text();
        let shown = self.scope();
        let setting_rows: Vec<SettingRow> = cx
            .try_global::<Settings>()
            .into_iter()
            .flat_map(|settings| {
                let declared = settings.declared();
                let applies =
                    declared.filter(move |(_, setting)| settings.applies(*setting, shown));
                applies.map(move |(page, setting)| SettingRow {
                    section: page.category.name(),
                    setting,
                    state: setting.state(shown, cx),
                })
            })
            .collect();
        let projects_folder = ProjectsFolder::get(cx);
        let keymap = cx.key_bindings();
        let keymap = keymap.borrow();
        let worktree_parent =
            (self.shown.as_ref()).and_then(|(project, _)| worktree_parent(*project, cx));
        let editor = self.editor.as_ref().and_then(WeakEntity::upgrade);
        let file = editor
            .as_ref()
            .and_then(|editor| editor.read(cx).document());
        results(&Query {
            file: file.map(|file| file.read(cx)),
            projects_folder: projects_folder.as_ref(),
            keymap: &keymap,
            projects: self.projects.read(cx),
            shown: (self.shown.as_ref()).map(|(project, worktree)| (*project, worktree.as_path())),
            worktree_parent: worktree_parent.as_deref(),
            desktop: &Desktop::global(cx),
            tab: self.tab,
            keyword: self.keyword.as_ref(),
            menu: self.menu,
            text,
            settings: &setting_rows,
            active_days: options::ACTIVE_DAYS.get_in(shown, cx).max(1),
        })
    }

    /// The result at `index`, counting down through every section.
    fn item(&self, index: usize, cx: &App) -> Option<Item> {
        self.results(cx).into_items().nth(index)
    }

    fn select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        self.move_selection(1, cx);
    }

    fn select_previous(&mut self, _: &SelectPrevious, _: &mut Window, cx: &mut Context<Self>) {
        self.move_selection(-1, cx);
    }

    /// Moves the selection by `step` rows, wrapping around, and scrolls it into view.
    fn move_selection(&mut self, step: isize, cx: &mut Context<Self>) {
        let count = self.results(cx).into_items().count() as isize;
        if count == 0 {
            return;
        }
        self.selected = (self.selected as isize + step).rem_euclid(count) as usize;
        self.asking = None;
        self.reveal_selected(cx);
        cx.notify();
    }

    /// Scrolls the selected row into view, as it was last drawn.
    fn reveal_selected(&mut self, cx: &mut Context<Self>) {
        let results = self.results(cx);
        let sizes = results.sections.iter().map(|s| s.items.len());
        let shown = CommandPalette::reveal(
            self.scroll.handle(),
            results.empty.is_some(),
            sizes,
            self.selected,
        );
        if let Some(to) = shown {
            self.scroll.jump_to(to);
            cx.notify();
        }
    }

    fn next_tab(&mut self, _: &NextTab, _: &mut Window, cx: &mut Context<Self>) {
        self.cycle_tab(1, cx);
    }

    fn previous_tab(&mut self, _: &PreviousTab, _: &mut Window, cx: &mut Context<Self>) {
        self.cycle_tab(-1, cx);
    }

    /// Moves `step` tabs over, wrapping around. With a keyword set, Tab drops it and goes to All.
    /// A menu has no tabs.
    fn cycle_tab(&mut self, step: isize, cx: &mut Context<Self>) {
        if self.menu.is_some() {
            return;
        }
        let tab = match self.keyword {
            Some(_) => Tab::All,
            None => {
                let index = (self.tab.index() as isize + step).rem_euclid(Tab::ALL.len() as isize);
                Tab::ALL[index as usize]
            }
        };
        self.set_tab(tab, cx);
    }

    /// Enter on a row that's asking deletes what it asked about.
    fn confirm(&mut self, _: &Confirm, _: &mut Window, cx: &mut Context<Self>) {
        match self.take_asked(cx) {
            Some(deletion) => self.delete(deletion, cx),
            None => self.activate(self.selected, false, cx),
        }
    }

    /// Whether the selected row still asks what it asked. It doesn't once the list has changed
    /// under it, as when another file is saved in its worktree: what it would discard is no
    /// longer what it said.
    fn asks(&self, cx: &App) -> bool {
        let selected = self.item(self.selected, cx);
        let deletion = selected.and_then(|item| self.deletion(&item.action, cx));
        self.asking.is_some() && deletion == self.asking
    }

    /// What the selected row is asking about, with the question taken back.
    fn take_asked(&mut self, cx: &App) -> Option<Deletion> {
        let asks = self.asks(cx);
        self.asking.take().filter(|_| asks)
    }

    fn confirm_secondary(&mut self, _: &ConfirmSecondary, _: &mut Window, cx: &mut Context<Self>) {
        self.activate(self.selected, true, cx);
    }

    /// Ctrl N: the row that creates a branch from the query where this window is, wherever it is
    /// in the results.
    fn confirm_create(&mut self, _: &CreateBranch, _: &mut Window, cx: &mut Context<Self>) {
        let mut items = self.results(cx).into_items();
        let create = items.position(|item| match item.action {
            Action::CheckOut { checkout, .. } | Action::AddWorktree { checkout, .. } => {
                matches!(checkout, Checkout::New(_))
            }
            _ => false,
        });
        if let Some(index) = create {
            self.activate(index, false, cx);
        }
    }

    /// Esc takes back a row's question before it closes the palette.
    fn dismiss(&mut self, _: &Dismiss, _: &mut Window, cx: &mut Context<Self>) {
        match self.take_asked(cx) {
            Some(_) => cx.notify(),
            None => cx.emit(PaletteEvent::Dismiss),
        }
    }

    /// What the trash deletes on the row that does `action`. Only the worktree list and the
    /// worktree menu have one.
    fn deletion(&self, action: &Action, cx: &App) -> Option<Deletion> {
        let listed =
            self.keyword == Some(Keyword::Worktree) || self.menu == Some(TitleMenu::Worktrees);
        let shown = self.shown.as_ref();
        let shown = shown.map(|(project, worktree)| (*project, worktree.as_path()));
        Deletion::of(self.projects.read(cx), shown, action).filter(|_| listed)
    }

    fn delete_selected(&mut self, _: &DeleteRow, _: &mut Window, cx: &mut Context<Self>) {
        self.delete_row(self.selected, cx);
    }

    /// Presses the trash of the row at `index`, if it has one.
    pub(crate) fn delete_row(&mut self, index: usize, cx: &mut Context<Self>) {
        let row = self.item(index, cx);
        if let Some(deletion) = row.and_then(|item| self.deletion(&item.action, cx)) {
            self.ask_or_delete(deletion, cx);
        }
    }

    /// Selects the row at `index`, as the arrow keys would.
    #[cfg(feature = "mocks")]
    pub(crate) fn select(&mut self, index: usize) {
        self.selected = index;
    }

    /// Deletes at once when nothing would be lost. Otherwise the row asks first, selected so
    /// that Enter answers it, and a second press of the trash is not an answer.
    fn ask_or_delete(&mut self, deletion: Deletion, cx: &mut Context<Self>) {
        if deletion.loses.is_none() {
            return self.delete(deletion, cx);
        }
        let mut items = self.results(cx).into_items();
        let row =
            items.position(|item| self.deletion(&item.action, cx).as_ref() == Some(&deletion));
        if let Some(row) = row {
            self.selected = row;
            self.asking = Some(deletion);
            cx.notify();
        }
    }

    fn delete(&mut self, deletion: Deletion, cx: &mut Context<Self>) {
        self.asking = None;
        let loss = deletion.loss();
        cx.emit(PaletteEvent::Delete(deletion, loss));
        cx.notify();
    }

    /// A click on a row that's asking is no answer: its button is. `secondary` is a click with
    /// Ctrl held, or Cmd on macOS, which does what those do with Enter.
    fn click(&mut self, index: usize, secondary: bool, cx: &mut Context<Self>) {
        if index != self.selected || !self.asks(cx) {
            self.activate(index, secondary, cx);
        }
    }

    /// The row as the worktree list draws it: asking what its deletion would discard, or with
    /// its trash.
    fn deletable(
        &self,
        entry: PaletteEntry,
        deletion: Deletion,
        cx: &mut Context<Self>,
    ) -> PaletteEntry {
        if self.asking.as_ref() != Some(&deletion) {
            let tooltip = match deletion.target {
                Target::Worktree { .. } => "Delete worktree",
                Target::Branch(_) => "Delete branch",
            };
            let delete = view_callback(cx, move |palette: &mut Self, _, cx| {
                palette.ask_or_delete(deletion.clone(), cx)
            });
            let trash = IconButton::new("delete", IconName::Trash2).tooltip(tooltip);
            return entry.hover_control(trash.on_click(delete));
        }
        let hint = |action: &dyn gpui::Action, label: &'static str| {
            Some(KeyHint::new(crate::shortcut::shortcut(action, cx)?, label))
        };
        let hints = [hint(&Confirm, "Delete"), hint(&Dismiss, "Cancel")];
        let confirm = view_callback(cx, move |palette: &mut Self, _, cx| {
            if let Some(deletion) = palette.take_asked(cx) {
                palette.delete(deletion, cx);
            }
        });
        let button = Button::new("confirm-delete", "Delete")
            .style(ButtonStyle::Danger)
            .small()
            .on_click(confirm);
        (deletion.asking())
            .hints(hints.into_iter().flatten())
            .control(button)
    }

    fn activate(&mut self, index: usize, secondary: bool, cx: &mut Context<Self>) {
        let Some(item) = self.item(index, cx) else {
            return;
        };
        let action = if secondary {
            item.secondary
        } else {
            item.action
        };
        match action {
            Action::Open {
                project,
                worktree,
                new_window,
            } => cx.emit(PaletteEvent::Open {
                project,
                worktree,
                new_window,
            }),
            Action::Narrow(keyword) => {
                let keeps_query = keyword.keeps_query();
                self.set_keyword(Some(keyword), cx);
                if !keeps_query {
                    self.set_query("", cx);
                }
            }
            Action::ClearKeyword => self.set_keyword(None, cx),
            Action::Step(key) => self.step_setting(key, 1, cx),
            Action::OpenSettings => cx.emit(PaletteEvent::OpenSettings { at: None }),
            Action::ShowSetting(key) => {
                let scope = cx.global::<Settings>().owner(self.scope(), key);
                cx.emit(PaletteEvent::OpenSettings {
                    at: Some(Place::Setting { key, scope }),
                })
            }
            Action::OpenFolder => cx.emit(PaletteEvent::OpenFolder),
            Action::CheckOut { project, checkout } => {
                cx.emit(PaletteEvent::CheckOut { project, checkout })
            }
            Action::AddWorktree {
                project,
                folder,
                checkout,
                new_window,
            } => cx.emit(PaletteEvent::AddWorktree {
                project,
                folder,
                checkout,
                new_window,
            }),
            Action::Merge { project, branch } => cx.emit(PaletteEvent::Merge { project, branch }),
            Action::AbortMerge => cx.emit(PaletteEvent::AbortMerge),
            Action::Commit => cx.emit(PaletteEvent::Commit),
            Action::NewFile => cx.emit(PaletteEvent::NewFile),
            Action::GoToLine(line) => cx.emit(PaletteEvent::GoToLine(line)),
            Action::Sync(control) => cx.emit(PaletteEvent::Sync(control)),
            Action::Stash => cx.emit(PaletteEvent::Stash),
            Action::Stashed(verb, sha) => cx.emit(PaletteEvent::Stashed(verb, sha)),
            Action::MakeRepository(request) => cx.emit(PaletteEvent::MakeRepository(request)),
            Action::None => {}
        }
    }

    /// Steps the setting where its value comes from in this window's project, so the change shows.
    fn step_setting(&mut self, key: &str, step: isize, cx: &mut Context<Self>) {
        let Some(setting) = find_setting(key, cx) else {
            return;
        };
        let shown = self.scope();
        let scope = cx.global::<Settings>().owner(shown, key);
        if matches!(setting.state(shown, cx), ControlState::Folder { .. }) {
            crate::setting_control::pick_folder(setting, scope, cx);
        } else {
            Settings::edit_in(scope, cx, |cx| setting.step(step, shown, cx));
        }
        cx.notify();
    }

    /// ← and → change the selected setting's choice while the query is empty. With text in the
    /// query, they move the cursor.
    fn change_choice(&mut self, step: isize, cx: &mut Context<Self>) -> bool {
        if !self.input.read(cx).text().is_empty() {
            return false;
        }
        let selected = self.item(self.selected, cx);
        let Some(Action::Step(key)) = selected.map(|item| item.action) else {
            return false;
        };
        // A toggle flips and a folder opens a dialog, on Enter only.
        let fixed = find_setting(key, cx).is_some_and(|setting| {
            matches!(
                setting.state(self.scope(), cx),
                ControlState::Toggle(_) | ControlState::Folder { .. }
            )
        });
        if !fixed {
            self.step_setting(key, step, cx);
        }
        !fixed
    }

    /// → at the end of the query applies the selected row's keyword, such as `project:`, or
    /// moves the selected setting to its next choice.
    fn narrow(&mut self, _: &text_editing::Right, _: &mut Window, cx: &mut Context<Self>) {
        if self.change_choice(1, cx) {
            return;
        }
        let at_end = self.input.read(cx).cursor_at_end() && self.menu.is_none();
        let narrow = at_end
            .then(|| self.item(self.selected, cx))
            .flatten()
            .and_then(|item| item.narrow);
        match narrow {
            Some(keyword) => {
                self.set_keyword(Some(keyword), cx);
                self.set_query("", cx);
            }
            None => cx.propagate(),
        }
    }

    fn previous_choice(&mut self, _: &text_editing::Left, _: &mut Window, cx: &mut Context<Self>) {
        if !self.change_choice(-1, cx) {
            cx.propagate();
        }
    }

    /// Backspace in an empty query removes the keyword.
    fn remove_keyword(
        &mut self,
        _: &text_editing::Backspace,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.keyword.is_some() && self.input.read(cx).text().is_empty() {
            self.set_keyword(None, cx);
        } else {
            cx.propagate();
        }
    }
}

fn find_setting(key: &str, cx: &App) -> Option<&'static dyn AnySetting> {
    cx.try_global::<Settings>()?.find(key)
}

/// The control of the setting with `key`, in the scope of this window's project.
fn setting_control_for(
    palette: &PaletteView,
    key: &str,
    menus: &SettingMenus,
    cx: &App,
) -> Option<AnyElement> {
    let setting = find_setting(key, cx)?;
    let shown = palette.scope();
    let scope = cx.global::<Settings>().owner(shown, key);
    let state = setting.state(shown, cx);
    Some(setting_control(setting, &state, shown, scope, menus))
}

/// Drops the stash with `sha`, from its row.
fn drop_button(sha: SharedString, cx: &mut Context<PaletteView>) -> IconButton {
    IconButton::new("drop", IconName::Trash2)
        .tooltip("Drop stash")
        .on_click(view_callback(cx, move |_: &mut PaletteView, _, cx| {
            cx.emit(PaletteEvent::Stashed(StashVerb::Drop, sha.clone()))
        }))
}

impl PopoverHost for PaletteView {
    type Key = &'static str;

    fn popover(&mut self) -> &mut Popover<&'static str> {
        &mut self.menus
    }
}

impl Focusable for PaletteView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

impl Render for PaletteView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A row that asks grows a line, and may be anywhere in the list when its trash is
        // pressed, so it's brought into view once it's drawn at its new height.
        if self.asking.is_some() {
            cx.on_next_frame(window, |palette, _, cx| palette.reveal_selected(cx));
        }
        let results = self.results(cx);
        let count = results
            .sections
            .iter()
            .map(|s| s.items.len())
            .sum::<usize>();
        let selected = self.selected.min(count.saturating_sub(1));
        let projects = self.projects.read(cx);
        let chip = self.keyword.as_ref().map(|keyword| keyword.chip(projects));
        let tab = self.keyword.is_none().then(|| self.tab.index());
        let on_tab = view_callback_with(cx, |palette: &mut Self, index: usize, _, cx| {
            palette.set_tab(Tab::ALL[index], cx)
        });
        let on_activate = view_callback_with(cx, |palette: &mut Self, index: usize, window, cx| {
            palette.click(index, window.modifiers().secondary(cx), cx)
        });

        let tabs: &[&str] = if options::SHOW_TABS.get_in(self.scope(), cx) {
            &Tab::LABELS
        } else {
            &[]
        };
        let mut palette = CommandPalette::new()
            .input(self.input.clone())
            .scroll(self.scroll.handle().clone())
            .on_wheel({
                let close = popover::close_on_scroll(cx);
                let wheel = self.scroll.wheel_listener(cx);
                move |event, window, cx| {
                    close(event, window, cx);
                    wheel(event, window, cx)
                }
            })
            .on_activate(on_activate);
        palette = match self.menu {
            Some(menu) => palette
                .menu(menu.width())
                .on_click_out(view_callback(cx, |_: &mut Self, _, cx| {
                    cx.emit(PaletteEvent::Dismiss)
                })),
            None => palette
                .fill()
                .tabs(tabs.iter().copied(), tab)
                .on_tab(on_tab)
                .on_settings(view_callback(cx, |_: &mut Self, _, cx| {
                    cx.emit(PaletteEvent::OpenSettings {
                        at: Some(Place::Category(&CATEGORY)),
                    })
                })),
        };
        if let Some(chip) = chip {
            palette = palette.chip(chip);
        }
        if let Some((title, detail)) = results.empty {
            palette = palette.empty(title, detail);
        }
        let menus = SettingMenus::new(&self.menus, cx);
        for section in results.sections {
            let entries = section.items.into_iter().map(|item| match item.action {
                ref action if let Some(deletion) = self.deletion(action, cx) => {
                    self.deletable(item.entry, deletion, cx)
                }
                Action::Stashed(_, sha) => item.entry.hover_control(drop_button(sha, cx)),
                Action::Step(key) => match setting_control_for(self, key, &menus, cx) {
                    Some(control) => item.entry.control(control),
                    None => item.entry,
                },
                _ => item.entry,
            });
            let mut palette_section = match section.label {
                Some(label) => PaletteSection::new(label, entries),
                None => PaletteSection::ruled(entries),
            };
            if let Some(aside) = section.aside {
                palette_section = palette_section.aside(aside);
            }
            palette = palette.section(palette_section);
        }
        if count > 0 {
            palette = palette.selected(selected);
        }
        if self.overlay && self.menu.is_none() {
            palette =
                palette
                    .overlay()
                    .opacity(options::fraction(&options::OPACITY, self.scope(), cx));
        }

        div()
            .flex()
            .flex_col()
            .min_h_0()
            .flex_grow_1()
            .key_context(CONTEXT)
            .on_action(cx.listener(Self::select_next))
            .on_action(cx.listener(Self::select_previous))
            .on_action(cx.listener(Self::next_tab))
            .on_action(cx.listener(Self::previous_tab))
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::confirm_secondary))
            .on_action(cx.listener(Self::confirm_create))
            .on_action(cx.listener(Self::delete_selected))
            .on_action(cx.listener(Self::dismiss))
            .on_action(popover::close_on_escape(cx))
            .capture_action(cx.listener(Self::narrow))
            .capture_action(cx.listener(Self::previous_choice))
            .capture_action(cx.listener(Self::remove_keyword))
            .child(palette)
    }
}

#[cfg(test)]
#[expect(clippy::disallowed_methods, reason = "tests size the window in pixels")]
mod tests {
    use std::{collections::HashSet, mem};

    use gpui::{TestAppContext, VisualTestContext, px, size};
    use model::fixtures;

    use super::*;
    use crate::test_support::word;

    /// The palette alone in a window, on the sample projects, with its input focused.
    fn palette_window(cx: &mut TestAppContext) -> (Entity<PaletteView>, &mut VisualTestContext) {
        crate::test_support::init(cx);
        let projects = cx.new(|_| fixtures::projects());
        let (view, cx) = cx.add_window_view(|_, cx| PaletteView::new(projects, cx));
        view.update_in(cx, |view, window, cx| {
            window.focus(&view.focus_handle(cx), cx)
        });
        cx.run_until_parked();
        (view, cx)
    }

    #[gpui::test]
    fn a_setting_changes_where_the_windows_project_takes_it_from(cx: &mut TestAppContext) {
        let (view, cx) = palette_window(cx);
        let project = fixtures::TARKKA;
        cx.update(|_, cx| {
            Settings::load_project(project.0, "density = \"dense\"\n", cx);
        });
        view.update(cx, |view, cx| {
            view.shown = Some((project, PathBuf::from(fixtures::TARKKA_ROOT)));
            view.step_setting("density", 1, cx);
            view.step_setting("palette.show_tabs", 1, cx);
        });
        cx.update(|_, cx| {
            let settings = cx.global::<Settings>();
            // Calm is the user's value too, so the project no longer sets it.
            assert_eq!(settings.project_source(project.0), Some(""));
            assert!(
                settings.source().contains("show_tabs"),
                "{}",
                settings.source()
            );
            assert!(
                !settings.source().contains("density"),
                "{}",
                settings.source()
            );
        });
    }

    #[gpui::test]
    fn a_stepper_moves_from_the_value_the_windows_project_shows(cx: &mut TestAppContext) {
        let (view, cx) = palette_window(cx);
        let project = fixtures::TARKKA;
        cx.update(|_, cx| {
            Settings::load_project(project.0, "density = \"dense\"\n", cx);
        });
        let dense = theme::DensityPreset::Dense.density().code.size.0 as u32;
        view.update(cx, |view, cx| {
            view.shown = Some((project, PathBuf::from(fixtures::TARKKA_ROOT)));
            view.step_setting("code_size", 1, cx);
        });
        cx.update(|_, cx| {
            let state = find_setting("code_size", cx)
                .unwrap()
                .state(Scope::Project(project.0), cx);
            let ControlState::Stepper { label, .. } = state else {
                panic!("code size shows {state:?}");
            };
            assert_eq!(label, format!("{} px", dense + 1));
        });
    }

    #[gpui::test]
    fn arrow_keys_move_the_selection_and_wrap(cx: &mut TestAppContext) {
        let (view, cx) = palette_window(cx);
        let selected = |cx: &mut VisualTestContext| view.read_with(cx, |view, _| view.selected);
        cx.simulate_keystrokes("down down up");
        assert_eq!(selected(cx), 1);
        cx.simulate_keystrokes("up up");
        let count = view.update(cx, |view, cx| view.results(cx).into_items().count());
        assert_eq!(selected(cx), count - 1);
    }

    #[gpui::test]
    fn arrow_keys_scroll_the_selection_into_view(cx: &mut TestAppContext) {
        let (view, cx) = palette_window(cx);
        // Short enough that the results overflow.
        cx.simulate_resize(size(px(800.), px(300.)));
        cx.run_until_parked();
        let scroll = view.read_with(cx, |view, _| view.scroll.handle().clone());
        assert!(scroll.max_offset().y > Pixels::ZERO, "the results overflow");
        cx.simulate_keystrokes("up");
        // Rows keep their unscrolled bounds, so add the offset to see where one shows.
        let last = scroll.bounds_for_item(scroll.children_count() - 1).unwrap();
        assert!(scroll.offset().y < Pixels::ZERO);
        assert!(
            last.bottom() + scroll.offset().y <= scroll.bounds().bottom(),
            "the last row shows"
        );
        cx.simulate_keystrokes("down");
        // The first section's heading comes before its first row.
        let first = scroll.bounds_for_item(1).unwrap();
        assert!(
            first.top() + scroll.offset().y >= scroll.bounds().top(),
            "the first row shows"
        );
    }

    #[gpui::test]
    fn tab_and_shift_tab_cycle_the_tabs(cx: &mut TestAppContext) {
        let (view, cx) = palette_window(cx);
        let tab = |cx: &mut VisualTestContext| view.read_with(cx, |view, _| view.tab);
        let first = tab(cx);
        cx.simulate_keystrokes("tab");
        assert_ne!(tab(cx), first);
        cx.simulate_keystrokes("shift-tab");
        assert_eq!(tab(cx), first);
        cx.simulate_keystrokes("shift-tab");
        assert_eq!(tab(cx), *Tab::ALL.last().unwrap());
    }

    #[gpui::test]
    fn the_query_moves_by_word(cx: &mut TestAppContext) {
        let (view, cx) = palette_window(cx);
        cx.simulate_input("open the file");
        cx.simulate_keystrokes(&word("left"));
        cx.simulate_input("x");
        let query = view.read_with(cx, |view, cx| view.input.read(cx).text().to_string());
        assert_eq!(query, "open the xfile");
    }

    #[gpui::test]
    fn right_applies_the_selected_rows_keyword(cx: &mut TestAppContext) {
        let (view, cx) = palette_window(cx);
        view.update(cx, |view, cx| {
            view.set_keyword(Some(Keyword::Project(None)), cx)
        });
        cx.simulate_keystrokes("right");
        let keyword = view.read_with(cx, |view, _| view.keyword.clone());
        assert!(
            matches!(keyword, Some(Keyword::Project(Some(_)))),
            "{keyword:?}"
        );
    }

    #[gpui::test]
    fn left_steps_the_selected_settings_choice(cx: &mut TestAppContext) {
        let (view, cx) = palette_window(cx);
        view.update(cx, |view, cx| {
            view.set_keyword(Some(Keyword::Setting), cx);
            view.selected = view
                .results(cx)
                .into_items()
                .position(|item| item.action == Action::Step(OPEN_ON.key))
                .expect("the settings list has Open on");
        });
        let before = cx.update(|window, cx| OPEN_ON.get(window, cx));
        cx.simulate_keystrokes("left");
        assert_ne!(cx.update(|window, cx| OPEN_ON.get(window, cx)), before);
    }

    #[gpui::test]
    fn backspace_in_an_empty_query_removes_the_keyword(cx: &mut TestAppContext) {
        let (view, cx) = palette_window(cx);
        view.update(cx, |view, cx| view.set_keyword(Some(Keyword::Branch), cx));
        cx.simulate_keystrokes("backspace");
        assert_eq!(view.read_with(cx, |view, _| view.keyword.clone()), None);
    }

    #[test]
    fn a_typed_keyword_becomes_a_chip_and_keeps_the_rest() {
        assert_eq!(
            Typed::parse("project: multi"),
            Some((Typed::Keyword(Keyword::Project(None)), "multi"))
        );
        assert_eq!(
            Typed::parse(">fetch"),
            Some((Typed::Tab(Tab::Commands), "fetch"))
        );
        assert_eq!(Typed::parse("active:"), Some((Typed::Tab(Tab::Active), "")));
        assert_eq!(
            Typed::parse("setting:scrim"),
            Some((Typed::Keyword(Keyword::Setting), "scrim"))
        );
        assert_eq!(
            Typed::parse("stash: row"),
            Some((Typed::Keyword(Keyword::Stash), "row"))
        );
        assert_eq!(
            Typed::parse(":128"),
            Some((Typed::Keyword(Keyword::Line), "128"))
        );
        assert_eq!(Typed::parse("projects"), None);
    }

    #[test]
    fn every_keyword_parses_from_its_own_prefix() {
        let variants: HashSet<_> = Keyword::TYPED.iter().map(mem::discriminant).collect();
        assert_eq!(
            variants.len(),
            Keyword::TYPED.len(),
            "a keyword is listed twice"
        );
        for keyword in Keyword::TYPED {
            let prefix = keyword.prefix();
            assert_eq!(
                Typed::parse(prefix),
                Some((Typed::Keyword(keyword), "")),
                "{prefix}"
            );
        }
    }
}

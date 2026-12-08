//! The command palette's view: the query, tab, keyword and selection, and what the keys do.

mod commands;
mod items;
mod merges;
mod options;
mod results;
mod worktrees;

use std::path::PathBuf;

use components::{CommandPalette, IconButton, IconName, PaletteChip, PaletteSection};
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, Pixels, SharedString,
    Subscription, Window, actions, div, prelude::*,
};
use model::{Checkout, Desktop, ProjectId, Projects};
use serde::{Deserialize, Serialize};
use settings::{AnySetting, ControlState, Scope, Settings};

use crate::{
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
        key_binding("escape", Dismiss, Some(CONTEXT), cx),
    ]);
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

/// A keyword narrowing the results. While one is set, no tab is selected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Keyword {
    /// One project's branches and worktrees, or the project list until one is picked.
    Project(Option<ProjectId>),
    /// Branches and worktrees in every project.
    Branch,
    /// Every setting, each with its control.
    Setting,
    /// Branches to check out in a new worktree of this window's project.
    Worktree,
    /// Local and remote branches to merge into the branch this window shows.
    Merge,
    /// The repository's stashes, this branch's first.
    Stash,
    /// A repository to clone, from the URL typed after it.
    Clone,
    /// A new repository, named by what's typed after it.
    New,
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
        [
            ("project:", Typed::Keyword(Keyword::Project(None))),
            ("branch:", Typed::Keyword(Keyword::Branch)),
            ("setting:", Typed::Keyword(Keyword::Setting)),
            ("worktree:", Typed::Keyword(Keyword::Worktree)),
            ("merge:", Typed::Keyword(Keyword::Merge)),
            ("stash:", Typed::Keyword(Keyword::Stash)),
            ("clone:", Typed::Keyword(Keyword::Clone)),
            ("new:", Typed::Keyword(Keyword::New)),
            ("active:", Typed::Tab(Tab::Active)),
            (">", Typed::Tab(Tab::Commands)),
        ]
        .into_iter()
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
    /// Closes the palette and fetches, pulls or pushes the project.
    Sync(Control),
    /// Closes the palette and stashes the uncommitted changes.
    Stash,
    /// Closes the palette and pops, applies or drops the stash with this sha.
    Stashed(StashVerb, SharedString),
    /// Closes the palette and clones a repository or makes a new one.
    MakeRepository(NewRepository),
    Dismiss,
}

pub struct PaletteView {
    projects: Entity<Projects>,
    /// The project open in this window, and the worktree of it shown.
    shown: Option<(ProjectId, PathBuf)>,
    input: Entity<TextInput>,
    tab: Tab,
    keyword: Option<Keyword>,
    selected: usize,
    scroll: SmoothScroll,
    /// The menu of the setting dropdown that's open, by the setting's key.
    menus: Popover<&'static str>,
    overlay: bool,
    _subscription: Subscription,
}

impl EventEmitter<PaletteEvent> for PaletteView {}

impl PaletteView {
    pub fn new(projects: Entity<Projects>, cx: &mut Context<Self>) -> Self {
        let input = cx.new(TextInput::new);
        let subscription = cx.subscribe(&input, |palette, _, _: &Changed, cx| {
            palette.query_changed(cx)
        });
        let mut palette = Self {
            projects,
            shown: None,
            input,
            tab: Tab::All,
            keyword: None,
            selected: 0,
            scroll: SmoothScroll::new(),
            menus: Popover::default(),
            overlay: false,
            _subscription: subscription,
        };
        palette.update_placeholder(cx);
        palette
    }

    /// Starts over on `tab`, for the project and worktree open in this window. `overlay` adds the
    /// shadow the palette casts over a window.
    pub fn reset(
        &mut self,
        shown: Option<(ProjectId, PathBuf)>,
        tab: Tab,
        overlay: bool,
        cx: &mut Context<Self>,
    ) {
        self.shown = shown;
        self.tab = tab;
        self.keyword = None;
        self.selected = 0;
        self.overlay = overlay;
        self.input.update(cx, |input, cx| input.set_text("", cx));
        self.update_placeholder(cx);
    }

    pub fn set_keyword(&mut self, keyword: Option<Keyword>, cx: &mut Context<Self>) {
        self.keyword = keyword;
        self.selected = 0;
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
        self.update_placeholder(cx);
        cx.notify();
    }

    /// Turns a keyword typed at the start of the query into its chip or tab.
    fn query_changed(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).text().clone();
        if let Some((typed, rest)) = Typed::parse(&text) {
            match typed {
                Typed::Tab(tab) => self.set_tab(tab, cx),
                Typed::Keyword(keyword) => self.set_keyword(Some(keyword), cx),
            }
            self.set_query(rest, cx);
        }
        self.selected = 0;
        self.scroll.jump_to(Pixels::ZERO);
        cx.notify();
    }

    fn update_placeholder(&mut self, cx: &mut Context<Self>) {
        let placeholder = match &self.keyword {
            Some(Keyword::Project(Some(_))) => "Filter branches and worktrees",
            Some(Keyword::Project(None)) => "Search projects",
            Some(Keyword::Branch) => "Search branches and worktrees",
            Some(Keyword::Setting) => "Search settings",
            Some(Keyword::Worktree) => "Branch name",
            Some(Keyword::Merge) => "Search branches to merge in",
            Some(Keyword::Stash) => "Search stashes",
            Some(Keyword::Clone) => "Paste a clone URL",
            Some(Keyword::New) => "Name the repository",
            None => self.tab.placeholder(),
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
        results(&Query {
            projects_folder: projects_folder.as_ref(),
            keymap: &keymap,
            projects: self.projects.read(cx),
            shown: (self.shown.as_ref()).map(|(project, worktree)| (*project, worktree.as_path())),
            worktree_parent: worktree_parent.as_deref(),
            desktop: &Desktop::global(cx),
            tab: self.tab,
            keyword: self.keyword.as_ref(),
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
        let results = self.results(cx);
        let sizes: Vec<usize> = results.sections.iter().map(|s| s.items.len()).collect();
        let count = sizes.iter().sum::<usize>() as isize;
        if count == 0 {
            return;
        }
        self.selected = (self.selected as isize + step).rem_euclid(count) as usize;
        let shown = CommandPalette::reveal(
            self.scroll.handle(),
            results.empty.is_some(),
            sizes,
            self.selected,
        );
        if let Some(to) = shown {
            self.scroll.jump_to(to);
        }
        cx.notify();
    }

    fn next_tab(&mut self, _: &NextTab, _: &mut Window, cx: &mut Context<Self>) {
        self.cycle_tab(1, cx);
    }

    fn previous_tab(&mut self, _: &PreviousTab, _: &mut Window, cx: &mut Context<Self>) {
        self.cycle_tab(-1, cx);
    }

    /// Moves `step` tabs over, wrapping around. With a keyword set, Tab drops it and goes to All.
    fn cycle_tab(&mut self, step: isize, cx: &mut Context<Self>) {
        let tab = match self.keyword {
            Some(_) => Tab::All,
            None => {
                let index = (self.tab.index() as isize + step).rem_euclid(Tab::ALL.len() as isize);
                Tab::ALL[index as usize]
            }
        };
        self.set_tab(tab, cx);
    }

    fn confirm(&mut self, _: &Confirm, _: &mut Window, cx: &mut Context<Self>) {
        self.activate(self.selected, false, cx);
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

    fn dismiss(&mut self, _: &Dismiss, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(PaletteEvent::Dismiss);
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
                self.set_keyword(Some(keyword), cx);
                if self.keyword != Some(Keyword::Project(None))
                    && self.keyword != Some(Keyword::Branch)
                {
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
        let at_end = self.input.read(cx).cursor_at_end();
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
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let results = self.results(cx);
        let count = results
            .sections
            .iter()
            .map(|s| s.items.len())
            .sum::<usize>();
        let selected = self.selected.min(count.saturating_sub(1));
        let chip = self.keyword.as_ref().map(|keyword| match keyword {
            Keyword::Project(Some(id)) => {
                let name = self
                    .projects
                    .read(cx)
                    .project(*id)
                    .map(|project| project.name.clone())
                    .unwrap_or_default();
                PaletteChip::new("project:").value(name).removable()
            }
            Keyword::Project(None) => PaletteChip::new("project:").removable(),
            Keyword::Branch => PaletteChip::new("branch:").removable(),
            Keyword::Setting => PaletteChip::new("setting:").removable(),
            Keyword::Worktree => PaletteChip::new("worktree:").removable(),
            Keyword::Merge => PaletteChip::new("merge:").removable(),
            Keyword::Stash => PaletteChip::new("stash:").removable(),
            Keyword::Clone => PaletteChip::new("clone:").removable(),
            Keyword::New => PaletteChip::new("new:").removable(),
        });
        let tab = self.keyword.is_none().then(|| self.tab.index());
        let on_tab = view_callback_with(cx, |palette: &mut Self, index: usize, _, cx| {
            palette.set_tab(Tab::ALL[index], cx)
        });
        let on_activate = view_callback_with(cx, |palette: &mut Self, index: usize, _, cx| {
            palette.activate(index, false, cx)
        });

        let tabs: &[&str] = if options::SHOW_TABS.get_in(self.scope(), cx) {
            &Tab::LABELS
        } else {
            &[]
        };
        let mut palette = CommandPalette::new()
            .fill()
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
            .tabs(tabs.iter().copied(), tab)
            .on_tab(on_tab)
            .on_activate(on_activate)
            .on_settings(view_callback(cx, |_: &mut Self, _, cx| {
                cx.emit(PaletteEvent::OpenSettings {
                    at: Some(Place::Category(&CATEGORY)),
                })
            }));
        if let Some(chip) = chip {
            palette = palette.chip(chip);
        }
        if let Some((title, detail)) = results.empty {
            palette = palette.empty(title, detail);
        }
        let menus = SettingMenus::new(&self.menus, cx);
        for section in results.sections {
            let mut palette_section = PaletteSection::new(
                section.label,
                section.items.into_iter().map(|item| match item.action {
                    Action::Stashed(_, sha) => item.entry.hover_control(drop_button(sha, cx)),
                    Action::Step(key) => match setting_control_for(self, key, &menus, cx) {
                        Some(control) => item.entry.control(control),
                        None => item.entry,
                    },
                    _ => item.entry,
                }),
            );
            if let Some(aside) = section.aside {
                palette_section = palette_section.aside(aside);
            }
            palette = palette.section(palette_section);
        }
        if count > 0 {
            palette = palette.selected(selected);
        }
        if self.overlay {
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
        let project = fixtures::PENSIVE;
        cx.update(|_, cx| {
            Settings::load_project(project.0, "density = \"dense\"\n", cx);
        });
        view.update(cx, |view, cx| {
            view.shown = Some((project, PathBuf::from(fixtures::PENSIVE_ROOT)));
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
        let project = fixtures::PENSIVE;
        cx.update(|_, cx| {
            Settings::load_project(project.0, "density = \"dense\"\n", cx);
        });
        let dense = theme::DensityPreset::Dense.density().code.size.0 as u32;
        view.update(cx, |view, cx| {
            view.shown = Some((project, PathBuf::from(fixtures::PENSIVE_ROOT)));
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
        assert_eq!(Typed::parse("projects"), None);
    }
}

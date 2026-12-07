//! The command palette's view: the query, tab, keyword and selection, and what the keys do.

mod commands;
mod items;
mod options;
mod results;

use std::path::PathBuf;

use components::{CommandPalette, PaletteChip, PaletteSection};
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, Pixels, SharedString, Subscription,
    Window, actions, div, prelude::*,
};
use model::{Checkout, Notice, Notices, ProjectId, Projects};
use serde::{Deserialize, Serialize};
use settings::{AnySetting, ControlState, Scope, Settings};

use crate::{
    key_binding,
    project::{Control, StashVerb},
    settings::Place,
    smooth_scroll::SmoothScroll,
    text_editing,
    text_input::{Changed, TextInput},
    view_callback, view_callback_with,
};
pub(crate) use options::{CATEGORY, OPEN_ON, declare as declare_settings, scrim};
use results::{Query, Results, SettingRow, results};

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
        DropStash,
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
        key_binding("secondary-backspace", DropStash, Some(CONTEXT), cx),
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
    /// The repository's stashes, this branch's first.
    Stash,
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
            ("stash:", Typed::Keyword(Keyword::Stash)),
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
    /// Goes to the commit message.
    Commit,
    /// Fetches, pulls or pushes, as that button in the Changes panel does.
    Sync(Control),
    /// Stashes the uncommitted changes.
    Stash,
    /// Pops, applies or drops the stash with this sha.
    Stashed(StashVerb, SharedString),
    /// Closes the palette on a notice that this, such as "Push", isn't wired up yet.
    NotWired(&'static str),
    /// Nothing, for a row with no second action.
    None,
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
    /// Closes the palette on the project's commit message.
    Commit,
    /// Closes the palette and fetches, pulls or pushes the project.
    Sync(Control),
    /// Closes the palette and stashes the uncommitted changes.
    Stash,
    /// Closes the palette and pops, applies or drops the stash with this sha.
    Stashed(StashVerb, SharedString),
    Dismiss,
}

pub struct PaletteView {
    projects: Entity<Projects>,
    current: Option<ProjectId>,
    /// The worktree of `current` this window shows.
    worktree: Option<PathBuf>,
    input: Entity<TextInput>,
    tab: Tab,
    keyword: Option<Keyword>,
    selected: usize,
    scroll: SmoothScroll,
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
            current: None,
            worktree: None,
            input,
            tab: Tab::All,
            keyword: None,
            selected: 0,
            scroll: SmoothScroll::new(),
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
        current: Option<(ProjectId, PathBuf)>,
        tab: Tab,
        overlay: bool,
        cx: &mut Context<Self>,
    ) {
        (self.current, self.worktree) = current.unzip();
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
            Some(Keyword::Stash) => "Search stashes",
            None => self.tab.placeholder(),
        };
        self.input
            .update(cx, |input, cx| input.set_placeholder(placeholder, cx));
    }

    /// The scope of this window's project.
    fn scope(&self) -> Scope {
        self.current
            .map_or(Scope::Everywhere, |project| Scope::Project(project.0))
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
                    state: setting.state(cx),
                    shown,
                    scope: settings.owner(shown, setting.key()),
                })
            })
            .collect();
        let keymap = cx.key_bindings();
        let keymap = keymap.borrow();
        results(&Query {
            keymap: &keymap,
            projects: self.projects.read(cx),
            current: self.current,
            worktree: self.worktree.as_deref(),
            tab: self.tab,
            keyword: self.keyword.as_ref(),
            text,
            settings: &setting_rows,
            active_days: options::ACTIVE_DAYS.get(cx).max(1),
        })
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

    /// Ctrl N: the row that creates a branch from the query, wherever it is in the results.
    fn confirm_create(&mut self, _: &CreateBranch, _: &mut Window, cx: &mut Context<Self>) {
        let mut items = self.results(cx).into_items();
        let create = items.position(|item| {
            matches!(
                item.action,
                Action::CheckOut {
                    checkout: Checkout::New(_),
                    ..
                }
            )
        });
        if let Some(index) = create {
            self.activate(index, false, cx);
        }
    }

    fn drop_stash(&mut self, _: &DropStash, _: &mut Window, cx: &mut Context<Self>) {
        let selected = self.results(cx).into_items().nth(self.selected);
        if let Some(Action::Stashed(_, sha)) = selected.map(|item| item.action) {
            cx.emit(PaletteEvent::Stashed(StashVerb::Drop, sha));
        }
    }

    /// Ctrl Backspace deletes a word in the query on Linux and Windows, where the query's own
    /// binding wins over [`DropStash`]. In `stash:` it drops the selected stash instead.
    fn drop_stash_for_word(
        &mut self,
        _: &text_editing::DeleteWordLeft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if cfg!(target_os = "macos") || self.keyword != Some(Keyword::Stash) {
            return cx.propagate();
        }
        self.drop_stash(&DropStash, window, cx);
    }

    fn dismiss(&mut self, _: &Dismiss, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(PaletteEvent::Dismiss);
    }

    fn activate(&mut self, index: usize, secondary: bool, cx: &mut Context<Self>) {
        let Some(item) = self.results(cx).into_items().nth(index) else {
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
            Action::Commit => cx.emit(PaletteEvent::Commit),
            Action::Sync(control) => cx.emit(PaletteEvent::Sync(control)),
            Action::Stash => cx.emit(PaletteEvent::Stash),
            Action::Stashed(verb, sha) => cx.emit(PaletteEvent::Stashed(verb, sha)),
            // The palette's scrim would cover the toast, so it closes.
            Action::NotWired(what) => {
                Notices::post(Notice::not_wired(what), cx);
                cx.emit(PaletteEvent::Dismiss);
            }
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
        if matches!(setting.state(cx), ControlState::Folder { .. }) {
            crate::setting_control::pick_folder(setting, shown, scope, cx);
        } else {
            shown.while_reading(cx, |cx| {
                Settings::edit_in(scope, cx, |cx| setting.step(step, cx))
            });
        }
        cx.notify();
    }

    /// ← and → change the selected setting's choice while the query is empty. With text in the
    /// query, they move the cursor.
    fn change_choice(&mut self, step: isize, cx: &mut Context<Self>) -> bool {
        if !self.input.read(cx).text().is_empty() {
            return false;
        }
        let selected = self.results(cx).into_items().nth(self.selected);
        let Some(Action::Step(key)) = selected.map(|item| item.action) else {
            return false;
        };
        // A toggle flips and a folder opens a dialog, on Enter only.
        let fixed = find_setting(key, cx).is_some_and(|setting| {
            matches!(
                setting.state(cx),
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
            .then(|| self.results(cx).into_items().nth(self.selected))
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
            Keyword::Stash => PaletteChip::new("stash:").removable(),
        });
        let tab = self.keyword.is_none().then(|| self.tab.index());
        let on_tab = view_callback_with(cx, |palette: &mut Self, index: usize, _, cx| {
            palette.set_tab(Tab::ALL[index], cx)
        });
        let on_activate = view_callback_with(cx, |palette: &mut Self, index: usize, _, cx| {
            palette.activate(index, false, cx)
        });

        let tabs: &[&str] = if options::SHOW_TABS.get(cx) {
            &Tab::LABELS
        } else {
            &[]
        };
        let mut palette = CommandPalette::new()
            .fill()
            .input(self.input.clone())
            .scroll(self.scroll.handle().clone())
            .on_wheel(self.scroll.wheel_listener(cx))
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
        for section in results.sections {
            let mut palette_section = PaletteSection::new(
                section.label,
                section.items.into_iter().map(|item| item.entry),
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
            palette = palette
                .overlay()
                .opacity(options::fraction(&options::OPACITY, cx));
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
            .on_action(cx.listener(Self::drop_stash))
            .capture_action(cx.listener(Self::drop_stash_for_word))
            .on_action(cx.listener(Self::dismiss))
            .capture_action(cx.listener(Self::narrow))
            .capture_action(cx.listener(Self::previous_choice))
            .capture_action(cx.listener(Self::remove_keyword))
            .child(palette)
    }
}

#[cfg(test)]
#[expect(clippy::disallowed_methods, reason = "tests size the window in pixels")]
mod tests {
    use std::{cell::RefCell, rc::Rc};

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
            view.current = Some(project);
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
        let before = cx.update(|_, cx| OPEN_ON.get(cx));
        cx.simulate_keystrokes("left");
        assert_ne!(cx.update(|_, cx| OPEN_ON.get(cx)), before);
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

    #[gpui::test]
    fn ctrl_backspace_drops_the_selected_stash(cx: &mut TestAppContext) {
        crate::test_support::init(cx);
        let projects = cx.new(|_| fixtures::stashed_projects(|_| {}));
        let (view, cx) = cx.add_window_view(|_, cx| PaletteView::new(projects, cx));
        let used = Rc::new(RefCell::new(None));
        cx.update(|_, cx| {
            let used = used.clone();
            cx.subscribe(&view, move |_, event: &PaletteEvent, _| {
                if let PaletteEvent::Stashed(verb, sha) = event {
                    *used.borrow_mut() = Some((*verb, sha.clone()));
                }
            })
            .detach();
        });
        view.update_in(cx, |view, window, cx| {
            let shown = (fixtures::PENSIVE, PathBuf::from(fixtures::PENSIVE_ROOT));
            view.reset(Some(shown), Tab::All, false, cx);
            view.set_keyword(Some(Keyword::Stash), cx);
            window.focus(&view.focus_handle(cx), cx);
        });

        cx.simulate_keystrokes("down");
        cx.simulate_keystrokes(&crate::test_support::secondary("backspace"));
        let second = fixtures::stashes()[1].sha.clone();
        assert_eq!(*used.borrow(), Some((StashVerb::Drop, second)));
    }
}

//! One setting: its key in the file, what the palette and settings window show for it, and how
//! its value is read and changed.

use std::path::{Path, PathBuf};

use gpui::{App, SharedString, UpdateGlobal, Window};
use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned, de::Error as _};

use crate::{Scope, Settings};

/// A group of pages, such as Appearance, declared as a `static` in the crate that owns it.
#[derive(Debug, PartialEq, Eq)]
pub struct Category {
    name: &'static str,
    description: &'static str,
}

impl Category {
    /// Every category shows a description under its name, so an empty one fails to compile.
    ///
    /// ```compile_fail
    /// static PLUGINS: settings::Category = settings::Category::new("Plugins", "");
    /// ```
    pub const fn new(name: &'static str, description: &'static str) -> Self {
        assert!(
            !description.is_empty(),
            "a settings category needs a description"
        );
        Self { name, description }
    }

    pub const fn name(&self) -> &'static str {
        self.name
    }

    pub const fn description(&self) -> &'static str {
        self.description
    }
}

/// Where a setting is listed: a category, such as Appearance, and a page within it, such as Fonts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Page {
    pub category: &'static Category,
    pub name: &'static str,
}

impl Page {
    pub const fn new(category: &'static Category, name: &'static str) -> Self {
        Self { category, name }
    }
}

/// A setting, declared as a `static` in the crate that reads it.
pub struct Setting<T: 'static> {
    /// Its dotted path in `settings.toml`, like `palette.show_tabs`.
    pub key: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub default: T,
    pub control: Control<T>,
}

/// How a setting is changed, and which values the file can give it.
///
/// Every control except [`Control::Select`] and [`Control::Folder`] only accepts its choices. `Settings::load` reads those
/// lists while other settings still read as their defaults, so the values a list accepts can't
/// depend on another setting. Its labels and order can.
pub enum Control<T: 'static> {
    /// Two values to flip between, off first. [`Control::Toggle`] is this for a `bool`.
    Switch(fn(&App) -> [Choice<T>; 2]),
    /// Two to four short choices side by side.
    Segmented(fn(&App) -> Vec<Choice<T>>),
    /// A longer list of choices, or one only known at runtime. The file can hold a value that
    /// isn't listed, such as an installed font, and the control shows it as written.
    Select(fn(&App) -> Vec<Choice<T>>),
    /// Ordered choices stepped through one at a time, stopping at either end.
    Stepper(fn(&App) -> Vec<Choice<T>>),
    /// A folder, picked with the system's folder dialog. `pick` makes the value for the folder
    /// picked, and `unset` names what the default stands for, such as the folder it falls back
    /// to. The file can hold any value of the setting's type.
    Folder {
        pick: fn(PathBuf) -> T,
        unset: fn(&App) -> SharedString,
    },
}

/// The value of a [`Control::Folder`] setting: an absolute path, since a relative one would depend
/// on where Pensive was started.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(transparent)]
pub struct Folder(PathBuf);

impl Folder {
    /// For [`Control::Folder`]'s `pick`, which the system's dialog gives an absolute path.
    pub fn picked(path: PathBuf) -> Option<Self> {
        Some(Self(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl<'de> Deserialize<'de> for Folder {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let path = PathBuf::deserialize(deserializer)?;
        if !path.is_absolute() {
            return Err(D::Error::custom("it must be an absolute path"));
        }
        Ok(Self(path))
    }
}

impl Control<bool> {
    /// On or off. Only a `bool` setting can use it, so this fails to compile:
    ///
    /// ```compile_fail
    /// static STEPS: settings::Setting<u32> = settings::Setting {
    ///     key: "steps",
    ///     name: "Steps",
    ///     description: "",
    ///     default: 0,
    ///     control: settings::Control::Toggle,
    /// };
    /// ```
    #[expect(
        non_upper_case_globals,
        reason = "declarations name it the way they name the other controls"
    )]
    pub const Toggle: Self = Self::Switch(|_| [Choice::new(false, "Off"), Choice::new(true, "On")]);
}

pub struct Choice<T> {
    pub value: T,
    pub label: SharedString,
    also: Option<T>,
    section: Option<SharedString>,
    note: Option<Note>,
    only_in: Option<Scope>,
}

/// A line a setting's row shows under its description while the setting holds a choice.
#[derive(Clone, Debug, PartialEq)]
pub enum Note {
    Info(SharedString),
    /// `label`, then a link that opens `path` in the file manager.
    File {
        label: SharedString,
        path: PathBuf,
    },
    /// What the choice costs.
    Warning(SharedString),
}

impl<T> Choice<T> {
    pub fn new(value: T, label: impl Into<SharedString>) -> Self {
        Self {
            value,
            label: label.into(),
            also: None,
            section: None,
            note: None,
            only_in: None,
        }
    }

    /// Lists the choice under `name` in a select's menu, with the choices after it that share it.
    pub fn section(mut self, name: impl Into<SharedString>) -> Self {
        self.section = Some(name.into());
        self
    }

    /// Makes the choice only make sense in `scope`, such as a project's own theme, so picking it
    /// always sets it there, wherever edits go otherwise.
    pub fn only_in(mut self, scope: Scope) -> Self {
        self.only_in = Some(scope);
        self
    }

    /// Something worth knowing about this choice, which the setting's row shows while it's held.
    pub fn note(mut self, note: impl Into<SharedString>) -> Self {
        self.note = Some(Note::Info(note.into()));
        self
    }

    /// Where the file behind this choice is, which the setting's row links to while it's held.
    pub fn file_note(mut self, label: impl Into<SharedString>, path: PathBuf) -> Self {
        self.note = Some(Note::File {
            label: label.into(),
            path,
        });
        self
    }

    /// What holding this choice costs, which the setting's row shows while it's held.
    pub fn warning(mut self, warning: impl Into<SharedString>) -> Self {
        self.note = Some(Note::Warning(warning.into()));
        self
    }

    /// Makes `value` count as this choice too. Picking the choice still sets [`Choice::value`].
    pub fn also(mut self, value: T) -> Self {
        self.also = Some(value);
        self
    }

    fn values(&self) -> impl Iterator<Item = &T> {
        std::iter::once(&self.value).chain(&self.also)
    }
}

impl<T: PartialEq> Choice<T> {
    fn holds(&self, value: &T) -> bool {
        self.values().any(|held| held == value)
    }
}

/// What a setting's control shows right now.
#[derive(Clone, Debug, PartialEq)]
pub enum ControlState {
    Toggle(bool),
    Segmented {
        labels: Vec<SharedString>,
        selected: Option<usize>,
    },
    Select {
        label: SharedString,
        options: Vec<SharedString>,
        selected: Option<usize>,
        /// Section names, each with the index of the first option under it.
        sections: Vec<(usize, SharedString)>,
        /// The actions at the foot of the menu, as their icon and label.
        actions: Vec<(&'static str, SharedString)>,
    },
    Stepper {
        label: SharedString,
        can_decrease: bool,
        can_increase: bool,
    },
    /// The folder, or what the default stands for.
    Folder {
        label: SharedString,
    },
}

impl<T: Clone + PartialEq + Serialize + DeserializeOwned + Sync> Setting<T> {
    /// The value for the project `window` shows: the project's, else the user's, else the default
    /// when neither sets a valid one.
    pub fn get(&self, window: &Window, cx: &App) -> T {
        self.get_in(Scope::of(window, cx), cx)
    }

    /// The value as `scope` reads it.
    pub fn get_in(&self, scope: Scope, cx: &App) -> T {
        cx.try_global::<Settings>()
            .and_then(|settings| settings.value(scope, self.key))
            .and_then(|value| value.clone().try_into().ok())
            .unwrap_or_else(|| self.default.clone())
    }

    /// What the value falls back to in `scope` when its own file doesn't set it.
    fn underneath(&self, scope: Scope, cx: &App) -> T {
        match scope {
            Scope::Everywhere => self.default.clone(),
            Scope::Project(_) => self.get_in(Scope::Everywhere, cx),
        }
    }

    /// Changes the value where edits go. Setting what it would fall back to removes the key, so
    /// each file only holds changes. A value TOML can't hold, such as `None`, removes it too.
    pub fn set(&self, value: T, cx: &mut App) {
        let scope = cx.default_global::<Settings>().editing();
        let value = (value != self.underneath(scope, cx))
            .then(|| toml::Value::try_from(value).ok())
            .flatten();
        Settings::update_global(cx, |settings, _| settings.edit(scope, self.key, value));
    }

    /// What a control shows for `value`: a choice's label, or the value as written.
    fn label(&self, value: &T, cx: &App) -> SharedString {
        if let Control::Folder { unset, .. } = self.control
            && *value == self.default
        {
            return unset(cx);
        }
        match self
            .choices(cx)
            .into_iter()
            .find(|choice| choice.holds(value))
        {
            Some(choice) => choice.label,
            None => match toml::Value::try_from(value) {
                Ok(toml::Value::String(text)) => text.into(),
                Ok(value) => value.to_string().into(),
                Err(_) => SharedString::default(),
            },
        }
    }

    fn choices(&self, cx: &App) -> Vec<Choice<T>> {
        match self.control {
            Control::Switch(choices) => choices(cx).into(),
            Control::Segmented(choices) | Control::Select(choices) | Control::Stepper(choices) => {
                choices(cx)
            }
            Control::Folder { .. } => Vec::new(),
        }
    }

    /// Moves `step` choices over from the value where edits go, around the ends when `wrap` is
    /// set. It passes over choices that only make sense in another scope, so stepping never moves
    /// where the setting is set.
    fn move_by(&self, step: isize, wrap: bool, cx: &mut App) {
        let editing = cx.default_global::<Settings>().editing();
        let value = self.get_in(editing, cx);
        let mut choices = self.choices(cx);
        choices.retain(|choice| choice.only_in.is_none_or(|scope| scope == editing));
        if choices.is_empty() {
            return;
        }
        let last = choices.len() as isize - 1;
        let index = match choices.iter().position(|choice| choice.holds(&value)) {
            Some(index) if wrap => (index as isize + step).rem_euclid(last + 1),
            Some(index) => (index as isize + step).clamp(0, last),
            None => 0,
        };
        self.set(choices.swap_remove(index as usize).value, cx);
    }
}

/// Where each run of choices sharing a section starts, and its name.
fn sections<T>(choices: &[Choice<T>]) -> Vec<(usize, SharedString)> {
    let mut sections: Vec<(usize, SharedString)> = Vec::new();
    for (index, choice) in choices.iter().enumerate() {
        let previous = index
            .checked_sub(1)
            .and_then(|index| choices[index].section.as_ref());
        if let Some(section) = &choice.section
            && previous != Some(section)
        {
            sections.push((index, section.clone()));
        }
    }
    sections
}

/// A setting of any type, for listing settings and changing them from a control.
pub trait AnySetting: Sync {
    fn key(&self) -> &'static str;
    fn name(&self) -> &'static str;
    fn description(&self) -> &'static str;
    fn state(&self, cx: &App) -> ControlState;
    /// Flips a toggle, or moves `step` choices over. A stepper stops at either end, and the others
    /// wrap around.
    fn step(&self, step: isize, cx: &mut App);
    /// Like [`AnySetting::step`], but every control stops at the first and last choice.
    fn step_clamped(&self, step: isize, cx: &mut App);
    /// Picks the choice at `index`.
    fn choose(&self, index: usize, cx: &mut App);
    /// Sets a folder control to `folder`. Other controls ignore it.
    fn pick_folder(&self, folder: PathBuf, cx: &mut App);
    /// What the value falls back to in the scope reads go through, as a label, when that scope's
    /// own file changes it.
    fn changed_from(&self, cx: &App) -> Option<SharedString>;
    /// The note of the choice the setting holds, if it has one.
    fn note(&self, cx: &App) -> Option<Note>;
    /// Runs the action at `index` at the foot of a select's menu.
    fn run_action(&self, index: usize, cx: &mut App);
    /// Goes back to what the value falls back to where edits go, which removes the key from that
    /// file.
    fn reset(&self, cx: &mut App);
    /// Whether the file can give this setting `value`, and why not.
    fn check(&self, value: &toml::Value, cx: &App) -> Result<(), String>;
}

impl<T: Clone + PartialEq + Serialize + DeserializeOwned + Sync> AnySetting for Setting<T> {
    fn key(&self) -> &'static str {
        self.key
    }

    fn name(&self) -> &'static str {
        self.name
    }

    fn description(&self) -> &'static str {
        self.description
    }

    fn state(&self, cx: &App) -> ControlState {
        let value = self.get_in(Scope::reading(cx), cx);
        let choices = self.choices(cx);
        let selected = choices.iter().position(|choice| choice.holds(&value));
        match self.control {
            Control::Switch(_) => ControlState::Toggle(selected == Some(1)),
            Control::Segmented(_) => ControlState::Segmented {
                labels: choices.into_iter().map(|choice| choice.label).collect(),
                selected,
            },
            Control::Select(_) => ControlState::Select {
                label: self.label(&value, cx),
                sections: sections(&choices),
                options: choices.into_iter().map(|choice| choice.label).collect(),
                selected,
                actions: cx
                    .try_global::<Settings>()
                    .map(|settings| settings.actions(self.key))
                    .unwrap_or_default()
                    .iter()
                    .map(|action| (action.icon, (action.label)(cx)))
                    .collect(),
            },
            Control::Stepper(_) => ControlState::Stepper {
                label: self.label(&value, cx),
                can_decrease: selected.is_some_and(|index| index > 0),
                can_increase: selected.is_some_and(|index| index + 1 < choices.len()),
            },
            Control::Folder { .. } => ControlState::Folder {
                label: self.label(&value, cx),
            },
        }
    }

    fn step(&self, step: isize, cx: &mut App) {
        let wrap = !matches!(self.control, Control::Stepper(_));
        self.move_by(step, wrap, cx);
    }

    fn step_clamped(&self, step: isize, cx: &mut App) {
        self.move_by(step, false, cx);
    }

    fn choose(&self, index: usize, cx: &mut App) {
        let Some(choice) = self.choices(cx).into_iter().nth(index) else {
            return;
        };
        match choice.only_in {
            Some(scope) => Settings::edit_in(scope, cx, |cx| self.set(choice.value, cx)),
            None => self.set(choice.value, cx),
        }
    }

    fn pick_folder(&self, folder: PathBuf, cx: &mut App) {
        if let Control::Folder { pick, .. } = self.control {
            self.set(pick(folder), cx);
        }
    }

    fn changed_from(&self, cx: &App) -> Option<SharedString> {
        let scope = Scope::reading(cx);
        let underneath = self.underneath(scope, cx);
        let changed = match scope {
            Scope::Everywhere => self.get_in(scope, cx) != underneath,
            Scope::Project(_) => cx.global::<Settings>().own_value(scope, self.key).is_some(),
        };
        changed.then(|| self.label(&underneath, cx))
    }

    fn note(&self, cx: &App) -> Option<Note> {
        let value = self.get_in(Scope::reading(cx), cx);
        self.choices(cx)
            .into_iter()
            .find(|choice| choice.holds(&value))
            .and_then(|choice| choice.note)
    }

    fn run_action(&self, index: usize, cx: &mut App) {
        let run = cx
            .try_global::<Settings>()
            .and_then(|settings| settings.actions(self.key).get(index))
            .map(|action| action.run.clone());
        if let Some(run) = run {
            run(cx);
        }
    }

    fn reset(&self, cx: &mut App) {
        let scope = cx.default_global::<Settings>().editing();
        self.set(self.underneath(scope, cx), cx);
    }

    fn check(&self, value: &toml::Value, cx: &App) -> Result<(), String> {
        let value: T = value
            .clone()
            .try_into()
            .map_err(|error: toml::de::Error| error.message().to_string())?;
        if matches!(self.control, Control::Select(_) | Control::Folder { .. }) {
            return Ok(());
        }
        let choices = self.choices(cx);
        if choices.iter().any(|choice| choice.holds(&value)) {
            return Ok(());
        }
        let accepted: Vec<String> = choices
            .iter()
            .flat_map(Choice::values)
            .filter_map(|value| toml::Value::try_from(value).ok())
            .map(|value| value.to_string())
            .collect();
        Err(format!("expected one of {}", accepted.join(", ")))
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, rc::Rc};

    use gpui::TestAppContext;

    use super::*;
    use crate::SelectAction;

    static STEPS: Setting<u32> = Setting {
        key: "steps",
        name: "Steps",
        description: "",
        default: 2,
        control: Control::Stepper(|_| {
            (1..=3)
                .map(|step| Choice::new(step, step.to_string()))
                .collect()
        }),
    };

    static FONT: Setting<Option<SharedString>> = Setting {
        key: "font",
        name: "Font",
        description: "",
        default: None,
        control: Control::Select(|_| vec![Choice::new(None, "From the theme")]),
    };

    #[gpui::test]
    fn a_select_shows_a_value_outside_its_choices_as_written(cx: &mut TestAppContext) {
        cx.update(|cx| {
            FONT.set(Some("Fira Code".into()), cx);
            assert_eq!(
                FONT.state(cx),
                ControlState::Select {
                    label: "Fira Code".into(),
                    options: vec!["From the theme".into()],
                    selected: None,
                    sections: Vec::new(),
                    actions: Vec::new(),
                }
            );
        });
    }

    static LOCAL: Setting<u32> = Setting {
        key: "local",
        name: "Local",
        description: "",
        default: 1,
        control: Control::Select(|_| {
            vec![
                Choice::new(1, "One"),
                Choice::new(2, "Two").only_in(Scope::Project(3)),
                Choice::new(3, "Three"),
            ]
        }),
    };

    #[gpui::test]
    fn stepping_passes_over_choices_for_another_scope(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let project = Scope::Project(3);
            LOCAL.step(1, cx);
            assert_eq!(LOCAL.get_in(Scope::Everywhere, cx), 3);
            assert_eq!(
                cx.global::<Settings>().owner(project, "local"),
                Scope::Everywhere
            );
            LOCAL.step(-1, cx);
            Settings::edit_in(project, cx, |cx| LOCAL.step(1, cx));
            assert_eq!(LOCAL.get_in(project, cx), 2);
            assert_eq!(LOCAL.get_in(Scope::Everywhere, cx), 1);
        });
    }

    static SWATCH: Setting<u32> = Setting {
        key: "swatch",
        name: "Swatch",
        description: "",
        default: 1,
        control: Control::Select(|_| {
            vec![
                Choice::new(1, "Ink"),
                Choice::new(2, "Moss").section("Faint"),
                Choice::new(3, "Fog")
                    .section("Faint")
                    .warning("Hard to read"),
                Choice::new(4, "Snow").section("Bright"),
            ]
        }),
    };

    #[gpui::test]
    fn a_select_groups_its_sections_and_warns_about_the_held_choice(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let ControlState::Select { sections, .. } = SWATCH.state(cx) else {
                panic!("a select's state");
            };
            assert_eq!(sections, [(1, "Faint".into()), (3, "Bright".into())]);
            assert_eq!(SWATCH.note(cx), None);
            SWATCH.set(3, cx);
            assert_eq!(SWATCH.note(cx), Some(Note::Warning("Hard to read".into())));
        });
    }

    #[gpui::test]
    fn a_select_lists_and_runs_the_actions_added_for_it(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let ran = Rc::new(Cell::new(false));
            let action = SelectAction {
                icon: "copy",
                label: |_| "Copy".into(),
                run: Rc::new({
                    let ran = ran.clone();
                    move |_| ran.set(true)
                }),
            };
            Settings::add_action(FONT.key, action, cx);
            let ControlState::Select { actions, .. } = FONT.state(cx) else {
                panic!("a select's state");
            };
            assert_eq!(actions, [("copy", "Copy".into())]);
            FONT.run_action(0, cx);
            assert!(ran.get());
        });
    }

    #[gpui::test]
    fn a_project_reads_its_own_value_then_the_users(cx: &mut TestAppContext) {
        cx.update(|cx| {
            STEPS.set(1, cx);
            Settings::edit_in(Scope::Project(7), cx, |cx| STEPS.set(3, cx));
            assert_eq!(STEPS.get_in(Scope::Project(7), cx), 3);
            assert_eq!(STEPS.get_in(Scope::Project(8), cx), 1);
            assert_eq!(STEPS.get_in(Scope::Everywhere, cx), 1);
        });
    }

    #[gpui::test]
    fn an_edit_in_a_project_keeps_only_what_differs_from_the_users(cx: &mut TestAppContext) {
        cx.update(|cx| {
            STEPS.set(1, cx);
            Scope::Project(7).read(cx);
            Settings::edit_in(Scope::Project(7), cx, |cx| STEPS.set(3, cx));
            let settings = cx.global::<Settings>();
            assert_eq!(settings.project_source(7), Some("steps = 3\n"));
            assert_eq!(settings.source(), "steps = 1\n");
            assert_eq!(STEPS.changed_from(cx), Some("1".into()));

            Settings::edit_in(Scope::Project(7), cx, |cx| STEPS.reset(cx));
            assert_eq!(STEPS.get_in(Scope::Project(7), cx), 1);
            assert_eq!(cx.global::<Settings>().editing(), Scope::Everywhere);
            assert_eq!(STEPS.changed_from(cx), None);
            assert_eq!(cx.global::<Settings>().project_source(7), Some(""));
        });
    }

    static SHOWN: Setting<bool> = Setting {
        key: "shown",
        name: "Shown",
        description: "",
        default: true,
        control: Control::Toggle,
    };

    #[gpui::test]
    fn a_toggle_flips_between_its_two_choices(cx: &mut TestAppContext) {
        cx.update(|cx| {
            assert_eq!(SHOWN.state(cx), ControlState::Toggle(true));
            SHOWN.step(1, cx);
            assert_eq!(SHOWN.state(cx), ControlState::Toggle(false));
            assert_eq!(SHOWN.changed_from(cx), Some("On".into()));
            SHOWN.step(-1, cx);
            assert!(SHOWN.get_in(Scope::Everywhere, cx));
        });
    }

    static LEVEL: Setting<u32> = Setting {
        key: "level",
        name: "Level",
        description: "",
        default: 5,
        control: Control::Switch(|_| [Choice::new(1, "Low"), Choice::new(2, "High")]),
    };

    #[gpui::test]
    fn a_switch_over_numbers_starts_from_off_when_its_default_isnt_listed(cx: &mut TestAppContext) {
        cx.update(|cx| {
            assert_eq!(LEVEL.state(cx), ControlState::Toggle(false));
            LEVEL.step(1, cx);
            assert_eq!(LEVEL.get_in(Scope::Everywhere, cx), 1);
            LEVEL.step(1, cx);
            assert_eq!(LEVEL.state(cx), ControlState::Toggle(true));
        });
    }

    static LIMIT: Setting<Option<u32>> = Setting {
        key: "limit",
        name: "Limit",
        description: "",
        default: Some(3),
        control: Control::Stepper(|_| vec![Choice::new(None, "None"), Choice::new(Some(3), "3")]),
    };

    #[gpui::test]
    fn setting_none_over_a_default_goes_back_to_the_default(cx: &mut TestAppContext) {
        cx.update(|cx| {
            LIMIT.set(Some(9), cx);
            LIMIT.set(None, cx);
            assert_eq!(LIMIT.get_in(Scope::Everywhere, cx), Some(3));
            assert_eq!(cx.global::<Settings>().source(), "");
        });
    }

    static SIZE: Setting<Option<u32>> = Setting {
        key: "size",
        name: "Size",
        description: "",
        default: None,
        control: Control::Stepper(|_| {
            vec![
                Choice::new(Some(1), "1 px"),
                Choice::new(None, "2 px").also(Some(2)),
                Choice::new(Some(3), "3 px"),
            ]
        }),
    };

    #[gpui::test]
    fn a_value_a_choice_also_stands_for_shows_as_that_choice(cx: &mut TestAppContext) {
        cx.update(|cx| {
            SIZE.set(Some(2), cx);
            assert_eq!(
                SIZE.state(cx),
                ControlState::Stepper {
                    label: "2 px".into(),
                    can_decrease: true,
                    can_increase: true,
                }
            );
            SIZE.step(1, cx);
            assert_eq!(SIZE.get_in(Scope::Everywhere, cx), Some(3));
            SIZE.step(-1, cx);
            assert_eq!(SIZE.get_in(Scope::Everywhere, cx), None);
            assert!(SIZE.check(&2.into(), cx).is_ok());
            assert_eq!(
                SIZE.check(&4.into(), cx),
                Err("expected one of 1, 2, 3".to_string())
            );
        });
    }

    static CACHE: Setting<Option<PathBuf>> = Setting {
        key: "cache",
        name: "Cache",
        description: "",
        default: None,
        control: Control::Folder {
            pick: Some,
            unset: |_| "The user's cache".into(),
        },
    };

    #[gpui::test]
    fn a_folder_shows_what_the_default_stands_for_until_one_is_picked(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let unset = ControlState::Folder {
                label: "The user's cache".into(),
            };
            assert_eq!(CACHE.state(cx), unset);
            CACHE.step(1, cx);
            assert_eq!(CACHE.get_in(Scope::Everywhere, cx), None);

            let folder = PathBuf::from("cache");
            CACHE.pick_folder(folder.clone(), cx);
            assert_eq!(CACHE.get_in(Scope::Everywhere, cx), Some(folder));
            assert_eq!(
                CACHE.state(cx),
                ControlState::Folder {
                    label: "cache".into(),
                }
            );
            assert_eq!(CACHE.changed_from(cx), Some("The user's cache".into()));
            assert!(CACHE.check(&"elsewhere".into(), cx).is_ok());
            CACHE.reset(cx);
            assert_eq!(CACHE.state(cx), unset);
        });
    }

    #[gpui::test]
    fn a_stepper_stops_at_either_end(cx: &mut TestAppContext) {
        cx.update(|cx| {
            STEPS.step(1, cx);
            assert_eq!(STEPS.get_in(Scope::Everywhere, cx), 3);
            assert_eq!(
                STEPS.state(cx),
                ControlState::Stepper {
                    label: "3".into(),
                    can_decrease: true,
                    can_increase: false,
                }
            );
            STEPS.step(1, cx);
            assert_eq!(STEPS.get_in(Scope::Everywhere, cx), 3);
            STEPS.step(-5, cx);
            assert_eq!(STEPS.get_in(Scope::Everywhere, cx), 1);
        });
    }
}

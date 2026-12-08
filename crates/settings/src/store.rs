//! The user's settings file and each project's, as their text and as checked values, and every
//! declared setting.

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    rc::Rc,
};

use gpui::{App, Global, SharedString, UpdateGlobal};
use toml_edit::{DocumentMut, Item, TableLike};

use crate::{AnySetting, Page, Scope};

#[derive(Default)]
pub struct Settings {
    /// Each setting with the page it's listed on.
    declared: Vec<(Page, &'static dyn AnySetting)>,
    /// Keys that a second setting tried to declare.
    clashes: BTreeSet<&'static str>,
    /// Keys of settings that only a project's file can set.
    per_project: HashSet<&'static str>,
    /// The user's settings file, which applies everywhere.
    user: File,
    /// Each project's settings file, over the user's, by the project's id.
    projects: HashMap<usize, File>,
    /// Where edits go.
    editing: Scope,
    /// The actions at the foot of each select's menu, by the setting's key.
    actions: HashMap<&'static str, Vec<SelectAction>>,
}

/// Something a select's menu offers besides its choices, such as duplicating the theme it holds.
/// It's added by whoever can do it, which may be a crate that doesn't own the setting.
pub struct SelectAction {
    /// An icon's file name, such as `copy`.
    pub icon: &'static str,
    /// Its label for the select as it shows in a scope.
    pub label: fn(Scope, &App) -> SharedString,
    /// Runs it for the select as it shows in a scope.
    pub run: Rc<RunAction>,
}

type RunAction = dyn Fn(Scope, &mut App);

impl Global for Settings {}

/// The table a project's settings file names its repository in, which isn't a setting.
pub const PROJECT_TABLE: &str = "project";

/// A settings file's text, and the values in it that are valid for a declared setting, by dotted
/// key.
#[derive(Default)]
struct File {
    source: String,
    values: HashMap<&'static str, toml::Value>,
}

/// How the settings and theme files report a value they can't use. `key` is its dotted path.
pub fn bad_value(key: &str, reason: impl std::fmt::Display) -> String {
    format!("`{key}` is ignored because its value is wrong: {reason}")
}

impl Settings {
    /// Adds `settings` to the ones the palette and the settings view list, on `page`. Call it
    /// before loading the file, so their keys are known. Declaring the same setting again, as a
    /// mock does in a running app, lists it once. When two settings share a key the first keeps
    /// it, and `load` reports the clash.
    pub fn declare(
        page: Page,
        settings: impl IntoIterator<Item = &'static dyn AnySetting>,
        cx: &mut App,
    ) {
        let store = cx.default_global::<Settings>();
        for setting in settings {
            match store.find(setting.key()) {
                None => store.declared.push((page, setting)),
                Some(known) if !std::ptr::addr_eq(known, setting) => {
                    store.clashes.insert(setting.key());
                }
                Some(_) => {}
            }
        }
    }

    /// Declares `settings` as [`Settings::declare`] does, as ones that only a project's file can
    /// set, such as a fact about a repository. They're only listed while a project's settings
    /// show, and the user's file reports them.
    pub fn declare_per_project(
        page: Page,
        settings: impl IntoIterator<Item = &'static dyn AnySetting>,
        cx: &mut App,
    ) {
        let settings: Vec<_> = settings.into_iter().collect();
        Self::declare(page, settings.iter().copied(), cx);
        let store = cx.global_mut::<Settings>();
        for setting in settings {
            // A clash leaves the key with the setting declared first.
            let known = store.find(setting.key());
            if known.is_some_and(|known| std::ptr::addr_eq(known, setting)) {
                store.per_project.insert(setting.key());
            }
        }
    }

    /// Whether `setting` can be set in `scope`.
    pub fn applies(&self, setting: &dyn AnySetting, scope: Scope) -> bool {
        scope != Scope::Everywhere || !self.per_project.contains(setting.key())
    }

    /// Lists `action` at the foot of the menu of the select whose key is `key`.
    pub fn add_action(key: &'static str, action: SelectAction, cx: &mut App) {
        let store = cx.default_global::<Settings>();
        store.actions.entry(key).or_default().push(action);
    }

    pub fn actions(&self, key: &str) -> &[SelectAction] {
        self.actions.get(key).map_or(&[], Vec::as_slice)
    }

    /// Every declared setting with its page, in the order they were declared.
    pub fn declared(&self) -> impl Iterator<Item = (Page, &'static dyn AnySetting)> {
        self.declared.iter().copied()
    }

    pub fn find(&self, key: &str) -> Option<&'static dyn AnySetting> {
        self.declared()
            .map(|(_, setting)| setting)
            .find(|setting| setting.key() == key)
    }

    /// The user's file's text, with any changes made in the app.
    pub fn source(&self) -> &str {
        &self.user.source
    }

    /// The text of `project`'s file, with any changes made in the app, once it has one.
    pub fn project_source(&self, project: usize) -> Option<&str> {
        Some(&self.projects.get(&project)?.source)
    }

    /// Reads `source` as the user's settings file and returns what's wrong with it. When it isn't
    /// valid TOML, the values stay as they were.
    pub fn load(source: &str, cx: &mut App) -> Vec<String> {
        cx.default_global::<Settings>();
        Settings::update_global(cx, |settings, cx| {
            let mut problems: Vec<String> = settings
                .clashes
                .iter()
                .map(|key| format!("Two settings are declared with the key `{key}`"))
                .collect();
            let mut file = std::mem::take(&mut settings.user);
            problems.extend(settings.read(&mut file, source, Scope::Everywhere, cx));
            settings.user = file;
            problems
        })
    }

    /// Reads `source` as `project`'s settings file, over the user's, and returns what's wrong with
    /// it.
    pub fn load_project(project: usize, source: &str, cx: &mut App) -> Vec<String> {
        cx.default_global::<Settings>();
        Settings::update_global(cx, |settings, cx| {
            let mut file = settings.projects.remove(&project).unwrap_or_default();
            let problems = settings.read(&mut file, source, Scope::Project(project), cx);
            settings.projects.insert(project, file);
            problems
        })
    }

    /// The projects that have settings of their own, by id.
    pub fn projects(&self) -> impl Iterator<Item = usize> + '_ {
        self.projects.keys().copied()
    }

    /// Where edits go: everywhere, except while `edit_in` runs an edit in a project.
    pub fn editing(&self) -> Scope {
        self.editing
    }

    /// Runs `edit` with edits going to `scope`, then sends them back where they went before. A
    /// control showing a project's settings edits through it, so a palette toggle or the zoom
    /// keys never land in a project.
    pub fn edit_in<R>(scope: Scope, cx: &mut App, edit: impl FnOnce(&mut App) -> R) -> R {
        let before = cx.default_global::<Settings>().editing;
        let set = |scope, cx: &mut App| {
            if cx.global::<Settings>().editing != scope {
                Settings::update_global(cx, |settings, _| settings.editing = scope);
            }
        };
        set(scope, cx);
        let edited = edit(cx);
        set(before, cx);
        edited
    }

    /// Keeps `source` in `file`, the file of `scope`, and its values when it's valid TOML. A
    /// project's file names its repository in its `PROJECT_TABLE`, which is left out.
    fn read(&self, file: &mut File, source: &str, scope: Scope, cx: &App) -> Vec<String> {
        file.source = source.to_string();
        let mut problems = Vec::new();
        match source.parse::<toml::Table>() {
            Ok(mut table) => {
                if scope != Scope::Everywhere {
                    table.remove(PROJECT_TABLE);
                }
                let mut values = HashMap::new();
                self.read_table(table, "", scope, &mut values, &mut problems, cx);
                if scope == Scope::Everywhere {
                    for key in &self.per_project {
                        if values.remove(key).is_some() {
                            problems.push(format!("`{key}` can only be set for a project"));
                        }
                    }
                }
                file.values = values;
            }
            Err(error) => problems.push(error.to_string()),
        }
        problems
    }

    /// `key`'s value as `scope` sees it: a project's own value, or else the user's.
    pub(crate) fn value(&self, scope: Scope, key: &str) -> Option<&toml::Value> {
        self.own_value(scope, key)
            .or_else(|| self.user.values.get(key))
    }

    /// The scope whose file gives `key` its value as `scope` reads it: a project's, when its own
    /// file sets it or only a project's can, else everywhere. An edit there changes the value `scope` shows.
    pub fn owner(&self, scope: Scope, key: &str) -> Scope {
        match self.own_value(scope, key) {
            Some(_) => scope,
            None if self.per_project.contains(key) => scope,
            None => Scope::Everywhere,
        }
    }

    /// `key`'s value in `scope`'s own file, without falling back to the user's.
    pub(crate) fn own_value(&self, scope: Scope, key: &str) -> Option<&toml::Value> {
        match scope {
            Scope::Everywhere => self.user.values.get(key),
            Scope::Project(project) => self.projects.get(&project)?.values.get(key),
        }
    }

    /// Sets `key` to `value`, or removes it for `None`, in `scope`'s file.
    pub(crate) fn edit(&mut self, scope: Scope, key: &'static str, value: Option<toml::Value>) {
        match scope {
            Scope::Everywhere => self.user.edit(key, value),
            Scope::Project(project) => self.projects.entry(project).or_default().edit(key, value),
        }
    }

    /// Adds the entries of `table` that are valid settings in `scope` to `values`, and reports the
    /// others in `problems`.
    fn read_table(
        &self,
        table: toml::Table,
        prefix: &str,
        scope: Scope,
        values: &mut HashMap<&'static str, toml::Value>,
        problems: &mut Vec<String>,
        cx: &App,
    ) {
        for (name, value) in table {
            let path = match prefix {
                "" => name.clone(),
                prefix => format!("{prefix}.{name}"),
            };
            // A quoted key with a dot in it is one key, and no setting has one.
            let setting = self.find(&path).filter(|_| !name.contains('.'));
            match (setting, value) {
                (Some(setting), value) => match setting.check(&value, scope, cx) {
                    Ok(()) => {
                        values.insert(setting.key(), value);
                    }
                    Err(reason) => problems.push(bad_value(&path, reason)),
                },
                (None, toml::Value::Table(table)) if !name.contains('.') => {
                    self.read_table(table, &path, scope, values, problems, cx);
                }
                (None, _) => problems.push(format!("`{path}` isn't a setting")),
            }
        }
    }
}

impl File {
    /// Sets `key` to `value`, or removes it for `None`, in the values and in the text. While the
    /// text isn't valid TOML the change stays in memory, so the file is left for the user to fix.
    fn edit(&mut self, key: &'static str, value: Option<toml::Value>) {
        match &value {
            Some(value) => self.values.insert(key, value.clone()),
            None => self.values.remove(key),
        };
        let Ok(mut document) = self.source.parse::<DocumentMut>() else {
            return;
        };
        let root = document.as_table_mut();
        match value {
            Some(value) => {
                if let Ok(value) = value.to_string().parse() {
                    write_item(root, key, value);
                }
            }
            None => {
                remove_item(root, key);
            }
        }
        self.source = document.to_string();
    }
}

/// Writes `value` at the dotted `key`, adding the tables it sits in and keeping the file's comments
/// and layout.
fn write_item(table: &mut dyn TableLike, key: &str, mut value: toml_edit::Value) {
    let Some((parent, rest)) = key.split_once('.') else {
        match table.get_mut(key).and_then(Item::as_value_mut) {
            Some(old) => {
                *value.decor_mut() = old.decor().clone();
                *old = value;
            }
            None => {
                table.insert(key, Item::Value(value));
            }
        }
        return;
    };
    if table.get(parent).and_then(Item::as_table_like).is_none() {
        table.insert(parent, toml_edit::table());
    }
    if let Some(child) = table.get_mut(parent).and_then(Item::as_table_like_mut) {
        write_item(child, rest, value);
    }
}

/// Removes the dotted `key`, and each table that leaves empty unless a comment sits on it. Returns
/// whether the key was there.
fn remove_item(table: &mut dyn TableLike, key: &str) -> bool {
    let Some((parent, rest)) = key.split_once('.') else {
        return table.remove(key).is_some();
    };
    let Some(child) = table.get_mut(parent).and_then(Item::as_table_like_mut) else {
        return false;
    };
    let removed = remove_item(child, rest);
    if removed && child.is_empty() && !has_comment(table, parent) {
        table.remove(parent);
    }
    removed
}

/// Whether a comment sits on the header or key of the entry `name`.
fn has_comment(table: &dyn TableLike, name: &str) -> bool {
    let item_decor = table.get(name).and_then(|item| match item {
        Item::Table(table) => Some(table.decor()),
        Item::Value(value) => Some(value.decor()),
        _ => None,
    });
    let key_decor = table.key(name).map(|key| key.leaf_decor());
    [item_decor, key_decor]
        .into_iter()
        .flatten()
        .flat_map(|decor| [decor.prefix(), decor.suffix()])
        .flatten()
        .any(|text| text.as_str().is_some_and(|text| text.contains('#')))
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::{Category, Choice, Control, Setting};

    static PALETTE_CATEGORY: Category = Category::new("Command palette", "Tabs and Active");
    static APPEARANCE: Category = Category::new("Appearance", "Size");
    const PALETTE: Page = Page::new(&PALETTE_CATEGORY, "Tabs");

    static SHOW_TABS: Setting<bool> = Setting {
        key: "palette.show_tabs",
        name: "Tabs",
        description: "",
        default: true,
        control: Control::Toggle,
    };

    static DAYS: Setting<u32> = Setting {
        key: "palette.active_days",
        name: "Active",
        description: "",
        default: 7,
        control: Control::Select(|_, _| vec![Choice::new(7, "7 days")]),
    };

    static SCRIM: Setting<u32> = Setting {
        key: "palette.scrim",
        name: "Scrim",
        description: "",
        default: 50,
        control: Control::Segmented(|_, _| vec![Choice::new(0, "None"), Choice::new(50, "50%")]),
    };

    static OPACITY: Setting<u32> = Setting {
        key: "palette.opacity",
        name: "Opacity",
        description: "",
        default: 100,
        control: Control::Stepper(|_, _| vec![Choice::new(70, "70%"), Choice::new(100, "100%")]),
    };

    static DENSITY: Setting<String> = Setting {
        key: "density",
        name: "Density",
        description: "",
        default: String::new(),
        control: Control::Select(|_, _| Vec::new()),
    };

    fn settings(source: &str, cx: &App) -> (Settings, Vec<String>) {
        let mut settings = Settings {
            declared: vec![
                (PALETTE, &SHOW_TABS),
                (PALETTE, &DAYS),
                (PALETTE, &SCRIM),
                (PALETTE, &OPACITY),
                (Page::new(&APPEARANCE, "Size"), &DENSITY),
            ],
            ..Default::default()
        };
        let mut file = File::default();
        let problems = settings.read(&mut file, source, Scope::Everywhere, cx);
        settings.user = file;
        (settings, problems)
    }

    /// The file's text after `edits`, each a key and its new value or `None` to remove it.
    fn edited(source: &str, edits: &[(&'static str, Option<toml::Value>)], cx: &App) -> String {
        let (mut settings, _) = settings(source, cx);
        for (key, value) in edits {
            settings.edit(Scope::Everywhere, key, value.clone());
        }
        settings.source().to_string()
    }

    #[gpui::test]
    fn unknown_keys_and_bad_values_are_reported_and_the_rest_apply(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let (settings, problems) = settings(
                r#"
                density = "dense"

                [palette]
                show_tab = false
                active_days = "a week"
                "#,
                cx,
            );
            assert_eq!(
                settings
                    .value(Scope::Everywhere, "density")
                    .unwrap()
                    .as_str(),
                Some("dense")
            );
            assert!(
                settings
                    .value(Scope::Everywhere, "palette.active_days")
                    .is_none()
            );
            assert_eq!(problems.len(), 2);
            assert!(problems[0].starts_with("`palette.show_tab` isn't a setting"));
            assert!(problems[1].starts_with("`palette.active_days` is ignored because"));
        });
    }

    #[gpui::test]
    fn values_outside_the_choices_are_reported_like_bad_values(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let (settings, problems) = settings("[palette]\nscrim = 999\nopacity = 0\n", cx);
            assert!(settings.value(Scope::Everywhere, "palette.scrim").is_none());
            assert!(
                settings
                    .value(Scope::Everywhere, "palette.opacity")
                    .is_none()
            );
            assert_eq!(
                problems,
                [
                    bad_value("palette.scrim", "expected one of 0, 50"),
                    bad_value("palette.opacity", "expected one of 70, 100"),
                ]
            );
        });
    }

    #[gpui::test]
    fn a_select_accepts_values_it_doesnt_list(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let (settings, problems) = settings("[palette]\nactive_days = 12\n", cx);
            assert!(problems.is_empty(), "{problems:?}");
            let days = settings
                .value(Scope::Everywhere, "palette.active_days")
                .unwrap();
            assert_eq!(days.as_integer(), Some(12));
        });
    }

    #[gpui::test]
    fn a_quoted_key_with_a_dot_isnt_the_setting(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let (settings, problems) = settings("\"palette.show_tabs\" = false\n", cx);
            assert!(
                settings
                    .value(Scope::Everywhere, "palette.show_tabs")
                    .is_none()
            );
            assert_eq!(problems, ["`palette.show_tabs` isn't a setting"]);
        });
    }

    static FIRST: Setting<bool> = Setting {
        key: "shared",
        name: "First",
        description: "",
        default: true,
        control: Control::Toggle,
    };

    static SECOND: Setting<bool> = Setting {
        key: "shared",
        name: "Second",
        description: "",
        default: true,
        control: Control::Toggle,
    };

    #[gpui::test]
    fn the_first_of_two_settings_with_one_key_wins_and_the_clash_is_reported(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            let settings: [&'static dyn AnySetting; 3] = [&FIRST, &FIRST, &SECOND];
            Settings::declare(PALETTE, settings, cx);
            Settings::declare(PALETTE, [&SECOND as &dyn AnySetting], cx);
            let store = cx.global::<Settings>();
            assert_eq!(store.find("shared").unwrap().name(), "First");
            assert_eq!(store.declared().count(), 1);
            assert_eq!(
                Settings::load("", cx),
                ["Two settings are declared with the key `shared`"]
            );
        });
    }

    #[gpui::test]
    fn a_per_project_setting_only_applies_in_a_project(cx: &mut TestAppContext) {
        cx.update(|cx| {
            Settings::declare_per_project(PALETTE, [&SHOW_TABS as &dyn AnySetting], cx);
            let problems = Settings::load("[palette]\nshow_tabs = false\n", cx);
            assert_eq!(
                problems,
                ["`palette.show_tabs` can only be set for a project"]
            );
            assert!(SHOW_TABS.get_in(Scope::Everywhere, cx));
            Settings::load_project(1, "[palette]\nshow_tabs = false\n", cx);
            assert!(!SHOW_TABS.get_in(Scope::Project(1), cx));
            let store = cx.global::<Settings>();
            assert!(!store.applies(&SHOW_TABS, Scope::Everywhere));
            assert!(store.applies(&SHOW_TABS, Scope::Project(1)));
            let key = SHOW_TABS.key;
            assert_eq!(store.owner(Scope::Project(2), key), Scope::Project(2));
        });
    }

    #[gpui::test]
    fn a_per_project_setting_that_clashes_leaves_the_first_alone(cx: &mut TestAppContext) {
        cx.update(|cx| {
            Settings::declare(PALETTE, [&FIRST as &dyn AnySetting], cx);
            Settings::declare_per_project(PALETTE, [&SECOND as &dyn AnySetting], cx);
            assert!(cx.global::<Settings>().applies(&FIRST, Scope::Everywhere));
        });
    }

    #[gpui::test]
    fn invalid_toml_keeps_the_last_good_values(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let (mut settings, _) = settings("density = \"dense\"", cx);
            let mut file = std::mem::take(&mut settings.user);
            let problems = settings.read(&mut file, "density = ", Scope::Everywhere, cx);
            settings.user = file;
            assert_eq!(problems.len(), 1);
            assert_eq!(
                settings
                    .value(Scope::Everywhere, "density")
                    .unwrap()
                    .as_str(),
                Some("dense")
            );
        });
    }

    #[gpui::test]
    fn edits_keep_comments_and_add_tables(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let (mut settings, _) = settings("# Mine\ndensity = \"dense\" # for the laptop\n", cx);
            settings.edit(Scope::Everywhere, "density", Some("calm".into()));
            settings.edit(Scope::Everywhere, "palette.show_tabs", Some(false.into()));
            assert_eq!(
                settings.source(),
                "# Mine\ndensity = \"calm\" # for the laptop\n\n[palette]\nshow_tabs = false\n"
            );
            settings.edit(Scope::Everywhere, "palette.show_tabs", None);
            assert!(
                settings
                    .value(Scope::Everywhere, "palette.show_tabs")
                    .is_none()
            );
            assert_eq!(
                settings.source(),
                "# Mine\ndensity = \"calm\" # for the laptop\n"
            );
        });
    }

    #[gpui::test]
    fn removing_a_tables_last_key_removes_the_table(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let remove = [("palette.show_tabs", None)];
            for source in [
                "[palette]\nshow_tabs = false\n",
                "palette = { show_tabs = false }\n",
                "palette.show_tabs = false\n",
            ] {
                assert_eq!(edited(source, &remove, cx), "", "{source}");
            }
            assert_eq!(
                edited("[palette]\nshow_tabs = false\nscrim = 0\n", &remove, cx),
                "[palette]\nscrim = 0\n"
            );
        });
    }

    #[gpui::test]
    fn a_table_with_a_comment_stays_when_its_last_key_goes(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let source = "# The palette\n[palette]\nshow_tabs = false\n";
            assert_eq!(
                edited(source, &[("palette.show_tabs", None)], cx),
                "# The palette\n[palette]\n"
            );
        });
    }

    #[gpui::test]
    fn removing_a_key_that_isnt_there_changes_nothing(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let remove = [("palette.show_tabs", None)];
            assert_eq!(edited("", &remove, cx), "");
            assert_eq!(edited("[palette]\n", &remove, cx), "[palette]\n");
        });
    }

    #[gpui::test]
    fn edits_replace_whatever_the_file_has_in_a_tables_place(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let write = [("palette.show_tabs", Some(false.into()))];
            for source in [
                "palette = 3\n",
                "[[palette]]\nscrim = 0\n",
                "palette = { scrim = 0 }\n",
            ] {
                let text = edited(source, &write, cx);
                let (settings, _) = settings(&text, cx);
                let value = settings.value(Scope::Everywhere, "palette.show_tabs");
                assert_eq!(value.and_then(toml::Value::as_bool), Some(false), "{text}");
            }
        });
    }

    #[gpui::test]
    fn a_table_value_is_written_so_it_reads_back(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let value: toml::Table = "size = 2\nnames = [\"a\"]".parse().unwrap();
            let value = toml::Value::Table(value);
            let text = edited("", &[("density", Some(value.clone()))], cx);
            assert_eq!(text.parse::<toml::Table>().unwrap()["density"], value);
        });
    }

    #[gpui::test]
    fn edits_to_a_broken_file_stay_in_memory(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let (mut settings, _) = settings("density = ", cx);
            settings.edit(Scope::Everywhere, "density", Some("dense".into()));
            assert_eq!(settings.source(), "density = ");
            assert_eq!(
                settings
                    .value(Scope::Everywhere, "density")
                    .unwrap()
                    .as_str(),
                Some("dense")
            );
        });
    }
}

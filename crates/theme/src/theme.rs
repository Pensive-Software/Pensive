//! A named set of colors and fonts, the themes Pensive ships, and the user themes layered over
//! them.

use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::LazyLock,
};

use gpui::{Global, Hsla, SharedString};
use refineable::Refineable;
use settings::Scope;

use crate::{ThemeColors, ThemeFile, ThemeFonts};

/// A theme that ships with Pensive, written as a theme file.
pub(crate) struct BuiltIn {
    /// The name `settings.toml` and `extends` use.
    pub(crate) key: &'static str,
    /// The name the app shows.
    pub(crate) name: &'static str,
    source: &'static str,
}

/// The themes the Theme setting lists. The first is the default, and the one a user theme
/// extends when it names none.
pub(crate) const BUILT_IN: [BuiltIn; 3] = [
    BuiltIn {
        key: "pensive-dark",
        name: "Pensive Dark",
        source: include_str!("../themes/pensive-dark.toml"),
    },
    BuiltIn {
        key: "pensive-light",
        name: "Pensive Light",
        source: include_str!("../themes/pensive-light.toml"),
    },
    BuiltIn {
        key: "pensive-paper",
        name: "Pensive Paper",
        source: include_str!("../themes/pensive-paper.toml"),
    },
];

/// The roles every theme shares, each naming a palette entry, with no colors of its own. Every
/// `extends` chain ends here, and the Theme setting doesn't list it.
static BLANK: BuiltIn = BuiltIn {
    key: "blank",
    name: "Blank",
    source: include_str!("../themes/blank.toml"),
};

impl BuiltIn {
    pub(crate) fn find(key: &str) -> Option<&'static Self> {
        BUILT_IN
            .iter()
            .chain([&BLANK])
            .find(|built_in| built_in.key == key)
    }

    fn file(&self) -> &'static ThemeFile {
        static FILES: LazyLock<BTreeMap<&str, ThemeFile>> = LazyLock::new(|| {
            BUILT_IN
                .iter()
                .chain([&BLANK])
                .map(|built_in| {
                    let (file, _) = ThemeFile::from_toml(built_in.source)
                        .expect("a built-in theme is valid TOML");
                    (built_in.key, file)
                })
                .collect()
        });
        &FILES[self.key]
    }

    pub(crate) fn theme(&self) -> Theme {
        Theme::named(self.key, &UserThemes::default()).0
    }
}

#[derive(Clone, Debug)]
pub struct Theme {
    pub name: SharedString,
    /// The named colors the roles were picked from.
    pub palette: BTreeMap<SharedString, Hsla>,
    pub colors: ThemeColors,
    pub fonts: ThemeFonts,
}

impl Global for Theme {}

/// The theme files each scope adds to the built-in themes: the user's everywhere, and the ones a
/// project's repository shares in that project.
#[derive(Debug, Default)]
pub struct UserThemes(HashMap<Scope, Folder>);

/// A folder of theme files, by the name settings use, and where it is when it's on disk.
#[derive(Debug, Default)]
pub(crate) struct Folder {
    pub(crate) themes: BTreeMap<SharedString, ThemeFile>,
    path: Option<PathBuf>,
    /// The name to show for the project sharing it. None for the user's own.
    pub(crate) project: Option<SharedString>,
}

/// What the names of a project's themes start with, so that no file of the user's shares one. It's
/// the same in every project, so a name still fits when the repository is cloned or moved.
pub(crate) const PROJECT_PREFIX: &str = "project/";

impl Global for UserThemes {}

impl Theme {
    pub fn pensive_dark() -> Self {
        BUILT_IN[0].theme()
    }

    pub fn pensive_light() -> Self {
        BUILT_IN[1].theme()
    }

    pub fn pensive_paper() -> Self {
        BUILT_IN[2].theme()
    }

    /// The theme called `name` as everywhere sees it, as [`Self::named_in`] builds it.
    pub fn named(name: &str, themes: &UserThemes) -> (Self, Vec<String>) {
        Self::named_in(Scope::Everywhere, name, themes)
    }

    /// The theme called `name` as `scope` sees it: every theme on its `extends` chain, from the end
    /// of the chain to `name`, each setting its palette, roles and fonts over the last. Roles then
    /// look up the palette the whole chain built, so changing a palette entry recolors every role
    /// that names it, whichever theme set the role. Returns what went wrong, such as a missing
    /// theme, a loop of themes extending each other, or roles nothing on the chain sets, which come
    /// from Pensive Dark.
    pub(crate) fn named_in(scope: Scope, name: &str, themes: &UserThemes) -> (Self, Vec<String>) {
        let mut problems = Vec::new();
        let (shown_name, file) = layered(scope, name, themes, &mut problems);
        let mut roles = file.resolve(&mut problems);
        let colors = match toml::Value::Table(roles.clone()).try_into() {
            Ok(colors) => colors,
            Err(_) => {
                let (_, default) = layered(scope, BUILT_IN[0].key, themes, &mut Vec::new());
                let missing =
                    fill_missing(&mut roles, &default.resolve(&mut Vec::new()), "colors.");
                problems.push(format!(
                    "Theme `{name}` doesn't set {}, so they come from Pensive Dark",
                    missing.join(", ")
                ));
                toml::Value::Table(roles)
                    .try_into()
                    .expect("Pensive Dark sets every role")
            }
        };
        let mut fonts = ThemeFonts::default_pair();
        fonts.refine(&file.fonts);
        let theme = Self {
            name: shown_name,
            palette: file.palette,
            colors,
            fonts,
        };
        (theme, problems)
    }
}

/// Every file on `name`'s `extends` chain layered into one, and the name the app shows for it. A
/// missing theme or a loop stops the chain there, over Pensive Dark.
fn layered(
    scope: Scope,
    name: &str,
    themes: &UserThemes,
    problems: &mut Vec<String>,
) -> (SharedString, ThemeFile) {
    let mut chain: Vec<(SharedString, &ThemeFile)> = Vec::new();
    let mut next = Some(SharedString::from(name.to_string()));
    while let Some(key) = next.take() {
        let default = (key != BUILT_IN[0].key).then(|| BUILT_IN[0].key.into());
        if chain.iter().any(|(seen, _)| *seen == key) {
            problems.push(format!("Theme `{key}` extends itself through other themes"));
            next = default;
            continue;
        }
        let file = match (BuiltIn::find(&key), themes.find(scope, &key)) {
            (Some(built_in), _) => built_in.file(),
            (None, Some(file)) => file,
            (None, None) => {
                problems.push(format!("There's no theme named `{key}`"));
                next = default;
                continue;
            }
        };
        next = match &file.extends {
            Some(parent) => Some(parent.clone()),
            None if key == BLANK.key => None,
            None => default,
        };
        chain.push((key, file));
    }
    let shown_name = chain.first().map_or(BUILT_IN[0].name.into(), |(key, _)| {
        BuiltIn::find(key).map_or(key.clone(), |built_in| built_in.name.into())
    });
    let mut file = ThemeFile::default();
    for (_, layer) in chain.iter().rev() {
        file.layer(layer);
    }
    (shown_name, file)
}

/// Copies each role `from` has and `roles` doesn't into `roles`, and returns their names.
/// `prefix` is the table `roles` came from, for reporting.
fn fill_missing(roles: &mut toml::Table, from: &toml::Table, prefix: &str) -> Vec<String> {
    let mut missing = Vec::new();
    for (key, value) in from {
        match (roles.get_mut(key), value) {
            (Some(toml::Value::Table(inner)), toml::Value::Table(from)) => {
                missing.extend(fill_missing(inner, from, &format!("{key}.")));
            }
            (Some(_), _) => {}
            (None, _) => {
                missing.push(format!("`{prefix}{key}`"));
                roles.insert(key.clone(), value.clone());
            }
        }
    }
    missing
}

impl UserThemes {
    /// Replaces the user's themes with the files given, as each file's name without `.toml` and
    /// its text, found in `folder` when they're on disk. A file that isn't valid TOML keeps its
    /// last good version. Returns what's wrong with the files, each problem naming its file.
    pub fn load(
        &mut self,
        files: impl IntoIterator<Item = (String, String)>,
        folder: Option<PathBuf>,
    ) -> Vec<String> {
        self.0
            .entry(Scope::Everywhere)
            .or_default()
            .load("", files, folder)
    }

    /// Like [`Self::load`], for the themes `project` shares. `name` is what to call the project.
    pub fn load_project(
        &mut self,
        project: usize,
        name: SharedString,
        files: impl IntoIterator<Item = (String, String)>,
        folder: PathBuf,
    ) -> Vec<String> {
        let shared = self.0.entry(Scope::Project(project)).or_default();
        shared.project = Some(name);
        shared.load(PROJECT_PREFIX, files, Some(folder))
    }

    /// The scopes whose themes have been read.
    pub(crate) fn scopes(&self) -> impl Iterator<Item = Scope> {
        self.0.keys().copied()
    }

    /// The folders `scope` can use: the user's, then its project's.
    pub(crate) fn folders(&self, scope: Scope) -> impl Iterator<Item = &Folder> {
        let project = (scope != Scope::Everywhere).then_some(scope);
        [Some(Scope::Everywhere), project]
            .into_iter()
            .flatten()
            .filter_map(|scope| self.0.get(&scope))
    }

    /// The theme called `name` as `scope` sees it.
    fn find(&self, scope: Scope, name: &str) -> Option<&ThemeFile> {
        self.folders(scope)
            .find_map(|folder| folder.themes.get(name))
    }
}

/// A theme's name without the prefix a project's has.
pub(crate) fn short_name(name: &str) -> &str {
    name.strip_prefix(PROJECT_PREFIX).unwrap_or(name)
}

impl Folder {
    /// Where its theme called `name` is, when it's on disk.
    pub(crate) fn path(&self, name: &str) -> Option<PathBuf> {
        Some(
            self.path
                .as_ref()?
                .join(format!("{}.toml", short_name(name))),
        )
    }

    fn load(
        &mut self,
        prefix: &str,
        files: impl IntoIterator<Item = (String, String)>,
        path: Option<PathBuf>,
    ) -> Vec<String> {
        let mut themes = BTreeMap::new();
        let mut problems = Vec::new();
        for (file, source) in files {
            let name = format!("{prefix}{file}");
            if BuiltIn::find(&name).is_some() {
                problems.push(format!(
                    "{file}.toml is skipped because `{file}` is a built-in theme's name"
                ));
                continue;
            }
            match ThemeFile::from_toml(&source) {
                Ok((theme, theme_problems)) => {
                    problems.extend(
                        theme_problems
                            .into_iter()
                            .map(|problem| format!("{file}.toml: {problem}")),
                    );
                    themes.insert(name.into(), theme);
                }
                Err(error) => {
                    problems.push(format!("{file}.toml: {error}"));
                    if let Some(last_good) = self.themes.remove(name.as_str()) {
                        themes.insert(name.into(), last_good);
                    }
                }
            }
        }
        self.themes = themes;
        self.path = path;
        problems
    }
}

#[cfg(test)]
#[expect(
    clippy::disallowed_methods,
    reason = "tests compare roles against the hex colors theme files hold"
)]
mod tests {
    use super::*;
    use gpui::rgb;

    fn load(themes: &mut UserThemes, files: &[(&str, &str)]) -> Vec<String> {
        let files = files
            .iter()
            .map(|(name, source)| (name.to_string(), source.to_string()));
        themes.load(files, None)
    }

    fn themes(files: &[(&str, &str)]) -> (UserThemes, Vec<String>) {
        let mut themes = UserThemes::default();
        let problems = load(&mut themes, files);
        (themes, problems)
    }

    /// The theme a single file named `theme` makes, with no problems loading or building it.
    fn theme(source: &str) -> Theme {
        let (themes, problems) = themes(&[("theme", source)]);
        assert_eq!(problems, Vec::<String>::new());
        let (theme, problems) = Theme::named("theme", &themes);
        assert_eq!(problems, Vec::<String>::new());
        theme
    }

    #[test]
    fn built_in_themes_set_every_role_without_problems() {
        for built_in in BUILT_IN.iter().chain([&BLANK]) {
            let (_, problems) = ThemeFile::from_toml(built_in.source).unwrap();
            assert_eq!(problems, Vec::<String>::new(), "{}", built_in.key);
        }
        for built_in in &BUILT_IN {
            let (_, problems) = Theme::named(built_in.key, &UserThemes::default());
            assert_eq!(problems, Vec::<String>::new(), "{}", built_in.key);
        }
    }

    #[test]
    fn a_theme_changes_only_the_roles_and_fonts_it_names() {
        let theme = theme(
            r##"
            [colors]
            text_muted = "#9a9a9a"

            [syntax]
            keyword = "#ffd2a8"

            [fonts]
            code = "Geist Mono"
            "##,
        );
        let base = Theme::pensive_dark();
        assert_eq!(theme.colors.text_muted, rgb(0x9a9a9a).into());
        assert_eq!(theme.colors.syntax.keyword, rgb(0xffd2a8).into());
        assert_eq!(theme.colors.text, base.colors.text);
        assert_eq!(theme.colors.syntax.string, base.colors.syntax.string);
        assert_eq!(theme.fonts.code, SharedString::from("Geist Mono"));
        assert_eq!(theme.fonts.ui, base.fonts.ui);
    }

    #[test]
    fn a_palette_entry_recolors_every_role_that_names_it() {
        let theme = theme("[palette]\ngray_11 = \"#cccccc\"\npurple = \"#aa00aa\"");
        assert_eq!(theme.colors.text, rgb(0xcccccc).into());
        assert_eq!(theme.colors.syntax.parameter, rgb(0xcccccc).into());
        assert_eq!(theme.colors.syntax.keyword, rgb(0xaa00aa).into());
        assert_eq!(
            theme.colors.text_strong,
            Theme::pensive_dark().colors.text_strong
        );
    }

    #[test]
    fn a_role_follows_the_palette_of_the_theme_extending_it() {
        let (themes, _) = themes(&[
            ("ink", "[colors]\ntext_muted = \"gray_12\""),
            (
                "ink-warm",
                "extends = \"ink\"\n[palette]\ngray_12 = \"#fff0dd\"",
            ),
        ]);
        let (theme, problems) = Theme::named("ink-warm", &themes);
        assert!(problems.is_empty());
        assert_eq!(theme.colors.text_muted, rgb(0xfff0dd).into());
    }

    #[test]
    fn a_theme_applies_over_the_themes_it_extends() {
        let (themes, problems) = themes(&[
            (
                "nord",
                "[colors]\ntext = \"#111111\"\ntext_muted = \"#222222\"",
            ),
            (
                "nord-warm",
                "extends = \"nord\"\n[colors]\ntext_muted = \"#333333\"",
            ),
        ]);
        assert!(problems.is_empty());
        let (theme, problems) = Theme::named("nord-warm", &themes);
        assert!(problems.is_empty());
        assert_eq!(theme.name, SharedString::from("nord-warm"));
        assert_eq!(theme.colors.text, rgb(0x111111).into());
        assert_eq!(theme.colors.text_muted, rgb(0x333333).into());
        assert_eq!(
            theme.colors.surface_app,
            Theme::pensive_dark().colors.surface_app
        );
    }

    #[test]
    fn a_theme_can_extend_any_built_in_theme() {
        let theme = theme("extends = \"pensive-light\"\n[colors]\ntext = \"#111111\"");
        assert_eq!(theme.colors.text, rgb(0x111111).into());
        assert_eq!(
            theme.colors.surface_app,
            Theme::pensive_light().colors.surface_app
        );
    }

    #[test]
    fn a_theme_extending_blank_takes_the_roles_it_leaves_out_from_pensive_dark() {
        let (themes, _) = themes(&[("bare", "extends = \"blank\"")]);
        let (theme, problems) = Theme::named("bare", &themes);
        assert_eq!(theme.colors.shadow, Theme::pensive_dark().colors.shadow);
        assert!(
            problems
                .iter()
                .any(|problem| problem.contains("`colors.shadow`")),
            "{problems:?}"
        );
        assert!(
            problems.iter().any(|problem| problem.contains("`gray_1`")),
            "{problems:?}"
        );
    }

    #[test]
    fn a_role_naming_a_missing_palette_entry_is_reported() {
        let (themes, _) = themes(&[("typo", "[colors]\ntext = \"grey_11\"")]);
        let (theme, problems) = Theme::named("typo", &themes);
        assert_eq!(theme.colors.text, Theme::pensive_dark().colors.text);
        assert_eq!(
            problems[0],
            "`colors.text` names `grey_11`, which isn't a palette entry or a role"
        );
    }

    #[test]
    fn a_role_naming_another_role_follows_it_unless_set() {
        let followed = theme("[syntax]\ncall = \"#123456\"\n[colors]\ntext_muted = \"accent_fg\"");
        assert_eq!(followed.colors.syntax.method_call, rgb(0x123456).into());
        assert_eq!(followed.colors.text_muted, followed.colors.accent_fg);
        let set = theme("[syntax]\ncall = \"#123456\"\nmethod_call = \"#654321\"");
        assert_eq!(set.colors.syntax.method_call, rgb(0x654321).into());
    }

    #[test]
    fn a_role_can_fade_a_name() {
        let theme = theme("[colors]\nselection = \"accent_solid 50%\"");
        let colors = &theme.colors;
        // Roles resolve to 8-bit hex, so a worked-out color rounds to the nearest step.
        let close = |a: Hsla, b: Hsla| {
            let (a, b) = (gpui::Rgba::from(a), gpui::Rgba::from(b));
            [a.r - b.r, a.g - b.g, a.b - b.b, a.a - b.a]
                .iter()
                .all(|channel| channel.abs() <= 1. / 255.)
        };
        assert!(close(colors.selection, colors.accent_solid.opacity(0.5)));
    }

    #[test]
    fn a_value_that_isnt_a_color_or_name_is_reported() {
        let (_, problems) =
            ThemeFile::from_toml("[colors]\nselection = \"accent_solid lots\"").unwrap();
        assert_eq!(problems.len(), 1);
        assert!(problems[0].starts_with("`colors.selection` is ignored because"));
    }

    #[test]
    fn a_loop_of_roles_naming_each_other_is_reported() {
        let (themes, _) = themes(&[(
            "loop",
            "[syntax]\ncall = \"method_call\"\nmethod_call = \"call\"",
        )]);
        let (theme, problems) = Theme::named("loop", &themes);
        assert_eq!(
            theme.colors.syntax.call,
            Theme::pensive_dark().colors.syntax.call
        );
        assert!(
            problems.contains(&"`syntax.call` names roles that lead back to it".to_string()),
            "{problems:?}"
        );
    }

    #[test]
    fn each_project_finds_its_own_themes_by_the_same_name() {
        let mut themes = UserThemes::default();
        let mut share = |project: usize, text: &str| {
            let files = [
                ("base", format!("[colors]\ntext = \"{text}\"")),
                ("dusk", "extends = \"project/base\"".into()),
            ]
            .map(|(name, text)| (name.to_string(), text));
            let folder = PathBuf::from(format!("/{project}/.pensive/themes"));
            let problems = themes.load_project(project, "app".into(), files, folder);
            assert!(problems.is_empty(), "{problems:?}");
        };
        share(3, "#111111");
        share(4, "#222222");
        for (project, text) in [(3, 0x111111), (4, 0x222222)] {
            let scope = Scope::Project(project);
            let (theme, problems) = Theme::named_in(scope, "project/dusk", &themes);
            assert!(problems.is_empty(), "{problems:?}");
            assert_eq!(theme.colors.text, rgb(text).into());
            let file = format!("/{project}/.pensive/themes/dusk.toml");
            let folder = themes.folders(scope).last().unwrap();
            assert_eq!(folder.path("project/dusk"), Some(file.into()));
        }
        let (_, problems) = Theme::named("project/dusk", &themes);
        assert_eq!(problems, ["There's no theme named `project/dusk`"]);
    }

    #[test]
    fn a_projects_theme_can_extend_the_built_in_theme_its_named_like() {
        let mut themes = UserThemes::default();
        let text = "extends = \"pensive-light\"\n[colors]\ntext = \"#111111\"";
        let files = [("pensive-light".to_string(), text.to_string())];
        themes.load_project(3, "app".into(), files, "/app".into());
        let scope = Scope::Project(3);
        let (theme, problems) = Theme::named_in(scope, "project/pensive-light", &themes);
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(theme.colors.text, rgb(0x111111).into());
        assert!(theme.colors.is_light());
    }

    #[test]
    fn a_projects_theme_keeps_its_last_good_version_too() {
        let mut themes = UserThemes::default();
        for text in ["[colors]\ntext = \"#111111\"", "[colors"] {
            let files = [("dusk".to_string(), text.to_string())];
            themes.load_project(3, "app".into(), files, "/app".into());
        }
        let (theme, problems) = Theme::named_in(Scope::Project(3), "project/dusk", &themes);
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(theme.colors.text, rgb(0x111111).into());
    }

    #[test]
    fn a_file_named_like_a_built_in_theme_is_skipped() {
        for name in ["pensive-light", "blank"] {
            let (themes, problems) = themes(&[(name, "[colors]\ntext = \"#111111\"")]);
            assert_eq!(problems.len(), 1);
            let (theme, _) = Theme::named("pensive-light", &themes);
            assert_eq!(theme.colors.text, Theme::pensive_light().colors.text);
        }
    }

    #[test]
    fn a_loop_of_themes_stops_with_a_problem() {
        let (themes, _) = themes(&[("a", "extends = \"b\""), ("b", "extends = \"a\"")]);
        let (_, problems) = Theme::named("a", &themes);
        assert_eq!(problems.len(), 1);
    }

    #[test]
    fn a_missing_theme_falls_back_to_the_default() {
        let (theme, problems) = Theme::named("nord", &UserThemes::default());
        assert_eq!(theme.name, Theme::pensive_dark().name);
        assert_eq!(problems, ["There's no theme named `nord`"]);
    }

    #[test]
    fn typos_and_bad_colors_are_reported_and_left_out() {
        let (file, problems) = ThemeFile::from_toml(
            r##"
            [palette]
            gray_1 = "dark"

            [colors]
            text_mute = "#9a9a9a"
            text = "#zzz"
            border = "#353535"

            [syntax]
            keywrd = "purple"
            "##,
        )
        .unwrap();
        assert_eq!(problems.len(), 4, "{problems:?}");
        assert!(problems[0].starts_with("`palette.gray_1` is ignored because"));
        assert_eq!(problems[1], "`colors.text_mute` isn't a theme key");
        assert!(problems[2].starts_with("`colors.text` is ignored because"));
        assert_eq!(problems[3], "`syntax.keywrd` isn't a theme key");
        assert!(file.palette.is_empty());
        assert!(!file.colors.contains_key("text"));
        assert!(file.colors.contains_key("border"));
    }

    #[test]
    fn a_bad_top_level_value_is_left_out_and_the_rest_applies() {
        let (file, problems) = ThemeFile::from_toml(
            "extends = 5
[colors]
text = \"#111111\"",
        )
        .unwrap();
        assert_eq!(problems.len(), 1);
        assert!(problems[0].starts_with("`extends` is ignored because"));
        assert!(file.extends.is_none());
        assert!(file.colors.contains_key("text"));
    }

    #[test]
    fn a_theme_file_that_isnt_valid_toml_keeps_its_last_good_version() {
        let (mut themes, _) = themes(&[("nord", "[colors]\ntext = \"#111111\"")]);
        let problems = load(&mut themes, &[("nord", "[colors")]);
        assert_eq!(problems.len(), 1);
        let (theme, _) = Theme::named("nord", &themes);
        assert_eq!(theme.colors.text, rgb(0x111111).into());
    }
}

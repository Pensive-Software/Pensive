//! Keeps the settings and theme globals in step with the config files, and saves the settings
//! changed in the app.

use std::{rc::Rc, sync::Arc};

use gpui::{App, AppContext, Entity};
use model::{
    ConfigBackend, ConfigEvent, ConfigFiles, Notice, Notices, Origin, PROJECT_THEMES, ProjectId,
    Projects, ProjectsEvent, Severity,
};
use settings::{Scope, SelectAction, Settings};
use theme::{ThemeCopy, UserThemes};

/// Loads the config files through `backend` and keeps them loaded. Call it after every crate has
/// declared its settings.
pub fn init(backend: Arc<dyn ConfigBackend>, projects: Entity<Projects>, cx: &mut App) {
    let files = cx.new(|_| ConfigFiles::new(backend));
    ConfigFiles::set_global(files.clone(), cx);
    cx.subscribe(&files, |files, event, cx| match event {
        ConfigEvent::SettingsRead => {
            let source = files.read(cx).settings.clone();
            // The settings observer builds the theme.
            let problems = Settings::load(&source, cx);
            warn("Setting ignored", problems, cx);
        }
        // Project files load once the projects they belong to are open, and `trust_sync`
        // loads the trusted repositories.
        ConfigEvent::ProjectsRead | ConfigEvent::TrustedRead => {}
        ConfigEvent::ThemesRead => {
            let files = files.read(cx);
            let themes: Vec<_> = files
                .themes
                .iter()
                .map(|theme| (theme.name.clone(), theme.text.clone()))
                .collect();
            let folder = files.themes_folder.clone();
            let problems = cx.default_global::<UserThemes>().load(themes, folder);
            warn("Theme problem", problems, cx);
            apply_theme(cx);
        }
    })
    .detach();
    cx.observe_global::<Settings>({
        let files = files.clone();
        move |cx| {
            let source = cx.global::<Settings>().source().to_string();
            files.update(cx, |files, cx| files.save_settings(source, cx));
            apply_theme(cx);
        }
    })
    .detach();
    let duplicate = SelectAction {
        icon: "copy",
        label: |scope, cx| format!("Duplicate {}", theme::theme_name(scope, cx)).into(),
        run: Rc::new({
            let (files, projects) = (files.clone(), projects.clone());
            move |scope, cx| duplicate_theme(scope, &files, &projects, cx)
        }),
    };
    Settings::add_action(theme::THEME.key, duplicate, cx);
    crate::project_files::init(files.clone(), projects.clone(), cx);
    crate::trust_sync::init(files.clone(), projects.clone(), cx);
    cx.subscribe(&projects, |projects, event, cx| match *event {
        ProjectsEvent::ThemesRead(project) => load_project_themes(project, &projects, cx),
        ProjectsEvent::TrustChanged => {}
    })
    .detach();
    files.update(cx, |files, cx| files.load(cx));
}

/// Saves a theme file that extends the theme `shown` uses, then uses it: where edits go, or in the
/// project whose theme it extends.
fn duplicate_theme(
    shown: Scope,
    files: &Entity<ConfigFiles>,
    projects: &Entity<Projects>,
    cx: &mut App,
) {
    let ThemeCopy {
        key,
        file,
        text,
        project,
    } = theme::copy_of_theme(shown, cx);
    let (scope, added) = match project {
        Some(project) => {
            let added = projects.update(cx, |projects, cx| {
                projects.add_theme(ProjectId(project), file, text, cx)
            });
            (Scope::Project(project), added)
        }
        None => {
            let added = files.update(cx, |files, cx| files.add_theme(file, text, cx));
            (cx.global::<Settings>().editing(), added)
        }
    };
    cx.spawn(async move |cx| {
        if added.await.is_ok() {
            cx.update(|cx| Settings::edit_in(scope, cx, |cx| theme::use_theme(&key, cx)));
        }
    })
    .detach();
}

/// Loads the themes `project` shares in its repository into the user's, for that project alone.
fn load_project_themes(id: ProjectId, projects: &Entity<Projects>, cx: &mut App) {
    let projects = projects.read(cx);
    let (Some(project), Some(themes)) = (projects.project(id), projects.themes(id)) else {
        return;
    };
    let name = project.name.clone();
    let themes: Vec<_> = themes
        .iter()
        .map(|theme| (theme.name.clone(), theme.text.clone()))
        .collect();
    let folder = project.repository.root.join(PROJECT_THEMES);
    let problems = cx
        .default_global::<UserThemes>()
        .load_project(id.0, name, themes, folder);
    warn("Theme problem", problems, cx);
    apply_theme(cx);
}

/// Installs the theme and density the settings ask for, and reports what went wrong.
fn apply_theme(cx: &mut App) {
    let problems = theme::apply(cx);
    warn("Theme problem", problems, cx);
    cx.refresh_windows();
}

/// One warning per problem, each with `title`. The same problem on a later load counts as a
/// repeat.
pub(crate) fn warn(title: &'static str, problems: impl IntoIterator<Item = String>, cx: &mut App) {
    for problem in problems {
        let notice = Notice {
            severity: Severity::Warning,
            origin: Origin::Config,
            title: title.into(),
            detail: Some(problem.into()),
        };
        Notices::post(notice, cx);
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use model::{
        TomlFile,
        fixtures::{FakeConfig, PENSIVE},
    };
    use theme::ActiveTheme;

    use super::*;

    /// The app's globals, kept in step with `config` as the app keeps them, with the sample
    /// projects open.
    fn synced(config: &Arc<FakeConfig>, cx: &mut TestAppContext) -> Entity<Projects> {
        let projects = cx.new(|_| model::fixtures::projects());
        cx.update(|cx| {
            theme::init(cx);
            ui::init(cx);
            init(config.clone(), projects.clone(), cx);
        });
        cx.run_until_parked();
        projects
    }

    #[gpui::test]
    fn a_project_file_applies_in_its_project_and_records_the_repository(cx: &mut TestAppContext) {
        let config = Arc::new(FakeConfig::new("", &[]));
        let text = "theme = \"pensive-paper\"\n\n[project]\npath = \"~/Projects/pensive\"\n";
        config.edit_project("mine", text);
        let projects = synced(&config, cx);
        cx.update(|cx| {
            assert_eq!(
                theme::THEME.get_in(Scope::Project(PENSIVE.0), cx),
                "pensive-paper"
            );
            assert_eq!(theme::THEME.get_in(Scope::Everywhere, cx), "pensive-dark");
        });
        let id = projects.read_with(cx, |projects, _| {
            let project = projects.project(PENSIVE).unwrap();
            project.repository.identity.id.clone().unwrap()
        });
        let saved = config.read_projects().unwrap();
        let saved = &saved.iter().find(|file| file.name == "mine").unwrap().text;
        assert!(saved.contains(&format!("id = \"{id}\"")), "{saved}");
        assert!(saved.contains("first_commit = "), "{saved}");
    }

    #[gpui::test]
    fn picking_a_theme_a_project_shares_sets_it_only_in_that_project(cx: &mut TestAppContext) {
        let config = Arc::new(FakeConfig::new("", &[]));
        let projects = synced(&config, cx);
        projects.update(cx, |projects, cx| {
            projects.read_themes(PENSIVE, cx).detach()
        });
        cx.run_until_parked();
        cx.update(|cx| {
            let project = Scope::Project(PENSIVE.0);
            theme::install(project, cx);
            let theme = cx.global::<Settings>().find("theme").unwrap();
            let settings::ControlState::Select { options, .. } = theme.state(project, cx) else {
                panic!("the theme is a select");
            };
            let dusk = options
                .iter()
                .position(|option| *option == "team-dusk")
                .unwrap();
            theme.choose(dusk, project, cx);
        });
        cx.run_until_parked();
        cx.update(|cx| assert_eq!(cx.theme().name, "project/team-dusk"));
        assert_eq!(config.settings(), "");
        let saved = config.read_projects().unwrap();
        assert!(
            saved[0].text.contains("theme = \"project/team-dusk\""),
            "{saved:?}"
        );
    }

    #[gpui::test]
    fn the_first_edit_in_a_project_starts_its_file(cx: &mut TestAppContext) {
        let config = Arc::new(FakeConfig::new("", &[]));
        synced(&config, cx);
        cx.update(|cx| {
            let density = cx.global::<Settings>().find("density").unwrap();
            let project = Scope::Project(PENSIVE.0);
            Settings::edit_in(project, cx, |cx| density.step(1, project, cx));
        });
        cx.run_until_parked();
        let saved = config.read_projects().unwrap();
        assert_eq!(saved.len(), 1, "{saved:?}");
        let TomlFile { name, text } = &saved[0];
        assert_eq!(name, "pensive");
        assert!(
            text.contains("[project]") && text.contains("density = "),
            "{text}"
        );
        assert_eq!(config.settings(), "");
    }

    #[gpui::test]
    fn a_setting_changed_in_the_app_is_saved_to_the_file(cx: &mut TestAppContext) {
        let config = Arc::new(FakeConfig::new("# my settings\n", &[]));
        synced(&config, cx);
        cx.update(|cx| {
            let density = cx.global::<Settings>().find("density").unwrap();
            density.step(1, Scope::Everywhere, cx);
        });
        cx.run_until_parked();
        let saved = config.settings();
        assert!(saved.contains("# my settings\n"), "{saved}");
        assert!(saved.contains("density = "), "{saved}");
    }

    #[gpui::test]
    fn duplicating_the_theme_saves_a_copy_and_uses_it(cx: &mut TestAppContext) {
        let config = Arc::new(FakeConfig::new("", &[]));
        synced(&config, cx);
        cx.update(|cx| {
            let theme = cx.global::<Settings>().find("theme").unwrap();
            theme.run_action(0, Scope::Everywhere, cx);
        });
        cx.run_until_parked();
        let themes = config.read_themes().unwrap();
        assert_eq!(themes.len(), 1);
        assert_eq!(themes[0].name, "pensive-dark-copy");
        assert!(config.settings().contains("theme = \"pensive-dark-copy\""));
        cx.update(|cx| assert_eq!(cx.theme().name, "pensive-dark-copy"));
    }

    #[gpui::test]
    fn duplicating_everywheres_theme_leaves_the_projects_alone(cx: &mut TestAppContext) {
        let config = Arc::new(FakeConfig::new("", &[]));
        synced(&config, cx);
        cx.update(|cx| {
            let project = Scope::Project(PENSIVE.0);
            let theme = cx.global::<Settings>().find("theme").unwrap();
            Settings::load_project(PENSIVE.0, "theme = \"pensive-paper\"\n", cx);
            theme::install(project, cx);
            theme.run_action(0, Scope::Everywhere, cx);
        });
        cx.run_until_parked();
        let TomlFile { name, text } = config.read_themes().unwrap().remove(0);
        assert_eq!(name, "pensive-dark-copy");
        assert!(text.contains("# A copy of Pensive Dark."), "{text}");
        assert!(config.settings().contains("theme = \"pensive-dark-copy\""));
        cx.update(|cx| {
            let theme = theme::THEME.get_in(Scope::Project(PENSIVE.0), cx);
            assert_eq!(theme, "pensive-paper");
        });
    }

    #[gpui::test]
    fn duplicating_a_projects_theme_uses_the_copy_in_the_project(cx: &mut TestAppContext) {
        let config = Arc::new(FakeConfig::new("", &[]));
        synced(&config, cx);
        cx.update(|cx| {
            let project = Scope::Project(PENSIVE.0);
            let theme = cx.global::<Settings>().find("theme").unwrap();
            Settings::load_project(PENSIVE.0, "theme = \"pensive-paper\"\n", cx);
            Settings::edit_in(project, cx, |cx| theme.run_action(0, project, cx));
        });
        cx.run_until_parked();
        assert_eq!(config.settings(), "");
        cx.update(|cx| {
            assert_eq!(
                theme::THEME.get_in(Scope::Project(PENSIVE.0), cx),
                "pensive-paper-copy"
            );
        });
    }

    #[gpui::test]
    fn duplicating_a_shared_theme_keeps_the_copy_in_its_project(cx: &mut TestAppContext) {
        let config = Arc::new(FakeConfig::new("", &[]));
        let projects = synced(&config, cx);
        let read = |cx: &mut TestAppContext| {
            projects.update(cx, |projects, cx| {
                projects.read_themes(PENSIVE, cx).detach()
            });
            cx.run_until_parked();
        };
        read(cx);
        for _ in 0..2 {
            cx.update(|cx| {
                let theme = cx.global::<Settings>().find("theme").unwrap();
                Settings::load_project(PENSIVE.0, "theme = \"project/team-dusk\"\n", cx);
                theme.run_action(0, Scope::Project(PENSIVE.0), cx);
            });
            cx.run_until_parked();
        }
        let themes =
            projects.read_with(cx, |projects, _| projects.themes(PENSIVE).unwrap().to_vec());
        let names: Vec<_> = themes.iter().map(|theme| theme.name.as_str()).collect();
        assert_eq!(names, ["team-dusk", "team-dusk-copy", "team-dusk-copy-2"]);
        let copy = &themes[1].text;
        assert!(copy.contains("extends = \"project/team-dusk\""), "{copy}");
        assert_eq!(config.read_themes().unwrap(), []);
        assert_eq!(config.settings(), "");
        cx.update(|cx| {
            assert_eq!(
                theme::THEME.get_in(Scope::Project(PENSIVE.0), cx),
                "project/team-dusk-copy-2"
            );
            assert_eq!(theme::apply(cx), Vec::<String>::new());
        });
    }

    #[gpui::test]
    fn a_shared_theme_is_reported_missing_only_once_its_projects_are_read(cx: &mut TestAppContext) {
        let config = Arc::new(FakeConfig::new("theme = \"pensive-light\"\n", &[]));
        let projects = synced(&config, cx);
        cx.update(|cx| {
            Settings::load_project(PENSIVE.0, "theme = \"project/gone\"\n", cx);
            theme::install(Scope::Project(PENSIVE.0), cx);
            assert_eq!(theme::apply(cx), Vec::<String>::new());
            assert_eq!(cx.theme().name, "Pensive Light");
        });
        projects.update(cx, |projects, cx| {
            projects.read_themes(PENSIVE, cx).detach()
        });
        cx.run_until_parked();
        let problems = cx.update(theme::apply);
        assert_eq!(problems, ["There's no theme named `project/gone`"]);
    }

    #[gpui::test]
    fn a_setting_the_file_gets_wrong_is_ignored_with_a_warning(cx: &mut TestAppContext) {
        let config = Arc::new(FakeConfig::new("density = 3\n", &[]));
        synced(&config, cx);
        let notices = cx.update(Notices::global);
        notices.read_with(cx, |notices, _| {
            let held = notices.held();
            assert_eq!(held.len(), 1);
            assert_eq!(held[0].notice.severity, Severity::Warning);
        });
        assert_eq!(config.settings(), "density = 3\n");
    }
}

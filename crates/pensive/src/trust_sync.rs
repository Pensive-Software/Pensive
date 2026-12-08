//! Keeps the repositories the projects trust in step with `trusted.toml`: read when the file
//! changes, and saved when the user trusts a repository or stops trusting one.

use gpui::{App, Entity};
use model::{ConfigEvent, ConfigFiles, Projects, ProjectsEvent, TrustedRepositories};

use crate::config_sync::warn;

pub fn init(files: Entity<ConfigFiles>, projects: Entity<Projects>, cx: &mut App) {
    cx.subscribe(&files, {
        let projects = projects.clone();
        move |files, event, cx| {
            if let ConfigEvent::TrustedRead = event {
                load(&files, &projects, cx);
            }
        }
    })
    .detach();
    cx.subscribe(&projects, move |projects, event, cx| {
        if let ProjectsEvent::TrustChanged = event {
            let Some(text) = projects
                .read(cx)
                .trusted_repositories()
                .map(TrustedRepositories::to_text)
            else {
                return;
            };
            files.update(cx, |files, cx| files.save_trusted(text, cx));
        }
    })
    .detach();
}

/// A file that doesn't parse trusts nothing, so a typo can't leave a server running.
fn load(files: &Entity<ConfigFiles>, projects: &Entity<Projects>, cx: &mut App) {
    let text = files.read(cx).trusted.clone().unwrap_or_default();
    let trusted = TrustedRepositories::parse(&text).unwrap_or_else(|error| {
        warn("Couldn't read trusted.toml", [error.to_string()], cx);
        TrustedRepositories::default()
    });
    projects.update(cx, |projects, cx| {
        projects.set_trusted_repositories(trusted, cx)
    });
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui::{AppContext as _, TestAppContext};
    use model::fixtures::{FakeConfig, PENSIVE, PENSIVE_ROOT};

    use super::*;

    /// The sample projects and the config files, kept in step as the app keeps them.
    fn synced(
        config: &Arc<FakeConfig>,
        cx: &mut TestAppContext,
    ) -> (Entity<Projects>, Entity<ConfigFiles>) {
        let projects = cx.new(|_| model::fixtures::projects());
        let files = cx.new(|_| ConfigFiles::new(config.clone()));
        cx.update(|cx| init(files.clone(), projects.clone(), cx));
        files.update(cx, |files, cx| files.load(cx));
        cx.run_until_parked();
        (projects, files)
    }

    fn pensive_trusted() -> TrustedRepositories {
        TrustedRepositories::new([(PENSIVE_ROOT, model::fixtures::trust_key(PENSIVE_ROOT))])
    }

    fn trusts_pensive(projects: &Entity<Projects>, cx: &TestAppContext) -> Option<bool> {
        projects.read_with(cx, |projects, _| projects.trusts(PENSIVE))
    }

    #[gpui::test]
    fn only_what_the_file_lists_is_trusted(cx: &mut TestAppContext) {
        let config = Arc::new(FakeConfig::default());
        let (projects, files) = synced(&config, cx);
        assert_eq!(trusts_pensive(&projects, cx), Some(false));

        config.edit_trusted(&pensive_trusted().to_text());
        files.update(cx, |files, cx| files.reload(cx));
        cx.run_until_parked();
        assert_eq!(trusts_pensive(&projects, cx), Some(true));
    }

    #[gpui::test]
    async fn trusting_a_repository_saves_the_file(cx: &mut TestAppContext) {
        let config = Arc::new(FakeConfig::default());
        let (projects, _files) = synced(&config, cx);
        let trust = projects.update(cx, |projects, cx| projects.set_trust(PENSIVE, true, cx));
        trust.await.unwrap();
        cx.run_until_parked();
        let saved = TrustedRepositories::parse(&config.trusted()).unwrap();
        assert_eq!(saved, pensive_trusted());
    }

    #[gpui::test]
    fn a_file_that_doesnt_parse_trusts_nothing(cx: &mut TestAppContext) {
        let config = Arc::new(FakeConfig::default());
        config.edit_trusted("repositories = [");
        let (projects, _files) = synced(&config, cx);
        assert_eq!(trusts_pensive(&projects, cx), Some(false));
    }
}

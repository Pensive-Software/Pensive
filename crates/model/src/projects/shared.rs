//! What a repository shares in its `.pensive` folder for everyone who opens it: themes and run
//! configurations.

use std::path::Path;

use anyhow::{Result, anyhow, bail};
use gpui::{Context, Task};

use super::{ProjectId, Projects, ProjectsEvent};
use crate::{Notice, Notices, Origin, PROJECT_FILE, ProjectFile, RunConfig, TomlFile, Version};

/// Where a repository shares its themes, which only apply in that project.
pub const PROJECT_THEMES: &str = ".pensive/themes";

impl Projects {
    /// The themes `project` shares, once they're read.
    pub fn themes(&self, project: ProjectId) -> Option<&[TomlFile]> {
        self.project_state(project)?.themes.as_deref()
    }

    /// Reads the themes in `project`'s `PROJECT_THEMES` again, off the UI thread.
    pub fn read_themes(&mut self, project: ProjectId, cx: &mut Context<Self>) -> Task<Result<()>> {
        let Some(root) = self.project(project).map(|it| it.repository.root.clone()) else {
            return Task::ready(Ok(()));
        };
        let read = self.git.call(
            format!("Couldn't read {PROJECT_THEMES}"),
            move |git| git.toml_files(&root, Path::new(PROJECT_THEMES)),
            cx,
        );
        cx.spawn(async move |this, cx| {
            let themes = read.await?;
            this.update(cx, |this, cx| {
                if this.themes(project) != Some(themes.as_slice()) {
                    this.project_state_mut(project).themes = Some(themes);
                    cx.emit(ProjectsEvent::ThemesRead(project));
                }
            })
        })
    }

    /// Adds a theme file called `name` to the ones `project` shares, off the UI thread, then reads
    /// them again. Fails, leaving the file alone, when one by that name exists.
    pub fn add_theme(
        &mut self,
        project: ProjectId,
        name: String,
        text: String,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        let Some(root) = self.project(project).map(|it| it.repository.root.clone()) else {
            return Task::ready(Err(anyhow!("the project isn't open")));
        };
        let path = Path::new(PROJECT_THEMES).join(format!("{name}.toml"));
        let worktree = root.clone();
        let written = self.git.call(
            "Couldn't save the theme",
            move |git| {
                if git.read_file(&worktree, &path)? != Version::Missing {
                    bail!("{} already exists", path.display());
                }
                git.write_file(&worktree, &path, &text)
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            written.await?;
            let themes = this.update(cx, |this, cx| {
                this.read_changes(root, cx).detach();
                this.read_themes(project, cx)
            })?;
            themes.await
        })
    }

    /// The run configurations `project` saves, once read. None until then.
    pub fn run_configs(&self, project: ProjectId) -> &[RunConfig] {
        self.project_state(project)
            .map_or(&[], |state| state.run_configs.as_slice())
    }

    /// Reads the run configurations in the project's `.pensive/project.toml` off the UI thread.
    /// A project without the file has none, and a file that doesn't parse posts a notice.
    pub fn read_run_configs(
        &mut self,
        project: ProjectId,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        let Some(root) = self.project(project).map(|it| it.repository.root.clone()) else {
            return Task::ready(Ok(()));
        };
        let title = format!("Couldn't read {PROJECT_FILE}");
        let read = self.git.call(
            title.clone(),
            move |git| git.read_file(&root, Path::new(PROJECT_FILE)),
            cx,
        );
        cx.spawn(async move |this, cx| {
            let configs = match read.await? {
                Version::Text(text) => ProjectFile::parse(&text).inspect_err(|error| {
                    let notice = Notice::failed(title, Origin::Config, error);
                    cx.update(|cx| Notices::post(notice, cx));
                })?,
                Version::Missing | Version::Binary => ProjectFile::default(),
            }
            .run;
            this.update(cx, |this, cx| {
                this.insert_run_configs(project, configs);
                cx.notify();
            })
        })
    }

    pub(crate) fn insert_run_configs(&mut self, project: ProjectId, configs: Vec<RunConfig>) {
        self.project_state_mut(project).run_configs = configs;
    }
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext as _, TestAppContext};

    use crate::fixtures;

    #[gpui::test]
    async fn adding_a_theme_never_replaces_one(cx: &mut TestAppContext) {
        let projects = cx.new(|_| fixtures::projects());
        let mut add = |name: &str| {
            projects.update(cx, |projects, cx| {
                projects.add_theme(fixtures::PENSIVE, name.into(), "# new".into(), cx)
            })
        };
        assert!(add("new").await.is_ok());
        assert!(add("new").await.is_err());
        assert!(add("team-dusk").await.is_err());
    }
}

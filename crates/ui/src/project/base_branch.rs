//! The base branch each project's changes are read against, picked for the project in Settings
//! over the one its project file names.

use gpui::{App, Entity, Global, SharedString};
use model::{PROJECT_FILE, Project, ProjectId, Projects};
use settings::{AnySetting, Category, Choice, Control, Page, Scope, Setting, Settings};

pub(crate) static CATEGORY: Category = Category::new("Git", "Branches");

static BASE_BRANCH: Setting<Option<SharedString>> = Setting {
    key: "base_branch",
    name: "Base branch",
    description: "The branch this project's work starts from. Changes lists the commits since it",
    default: None,
    control: Control::Select(choices),
};

/// The projects whose branches the setting lists.
struct OpenProjects(Entity<Projects>);

impl Global for OpenProjects {}

pub(crate) fn declare_settings(cx: &mut App) {
    let page = Page::new(&CATEGORY, "Branches");
    Settings::declare_per_project(page, [&BASE_BRANCH as &dyn AnySetting], cx);
}

/// Lists `projects`' branches in the setting, and reads each project's changes against the base
/// branch picked for it, from now on.
pub fn follow_base_branches(projects: Entity<Projects>, cx: &mut App) {
    list_branches_of(projects.clone(), cx);
    let apply = move |cx: &mut App| {
        let open: Vec<ProjectId> = projects.read(cx).projects.iter().map(|it| it.id).collect();
        for project in open {
            let base = BASE_BRANCH.get_in(Scope::Project(project.0), cx);
            projects.update(cx, |projects, cx| {
                projects.set_base_branch(project, base, cx)
            });
        }
    };
    apply(cx);
    cx.observe_global::<Settings>(apply).detach();
}

/// Lists `projects`' branches in the setting.
fn list_branches_of(projects: Entity<Projects>, cx: &mut App) {
    cx.set_global(OpenProjects(projects));
}

/// Lists `projects`' branches in the setting, unless the app's projects are listed already, as a
/// mock opened in the running app finds them.
#[cfg(feature = "mocks")]
pub(crate) fn list_branches_unless_listed(projects: Entity<Projects>, cx: &mut App) {
    if !cx.has_global::<OpenProjects>() {
        list_branches_of(projects, cx);
    }
}

/// The projects open, and the one whose settings are being read, if any.
pub(super) fn reading_project(cx: &App) -> (Option<&Projects>, Option<&Project>) {
    let projects = cx.try_global::<OpenProjects>().map(|open| open.0.read(cx));
    let project = match Scope::reading(cx) {
        Scope::Project(id) => projects.and_then(|projects| projects.project(ProjectId(id))),
        Scope::Everywhere => None,
    };
    (projects, project)
}

/// Automatic, then each of the project's branches, each set in the project.
fn choices(cx: &App) -> Vec<Choice<Option<SharedString>>> {
    let scope = Scope::reading(cx);
    let (projects, project) = reading_project(cx);
    let automatic = Choice::new(None, "Automatic");
    let note = projects
        .zip(project)
        .and_then(|(projects, project)| automatic_base(projects, project));
    let automatic = match note {
        Some(note) => automatic.note(note),
        None => automatic,
    };
    let branches = project.into_iter().flat_map(|project| {
        let branches = project.repository.branches.iter();
        branches.map(|branch| Choice::new(Some(branch.name.clone()), branch.name.clone()))
    });
    std::iter::once(automatic)
        .chain(branches)
        .map(|choice| choice.only_in(scope))
        .collect()
}

/// The base Automatic reads `project`'s changes against, and where it came from, once a worktree's
/// changes are read with one.
fn automatic_base(projects: &Projects, project: &Project) -> Option<String> {
    let base = project
        .repository
        .worktrees
        .iter()
        .find_map(|worktree| projects.changes(&worktree.path)?.base.clone())?;
    Some(match base.named {
        true => format!("{}, from {PROJECT_FILE}", base.branch),
        false => format!("{}, guessed", base.branch),
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use gpui::{AppContext as _, TestAppContext};
    use model::fixtures::{self, PENSIVE, PENSIVE_ROOT};

    use super::*;

    #[gpui::test]
    fn picking_a_branch_reads_the_projects_changes_against_it(cx: &mut TestAppContext) {
        let projects = cx.new(|_| fixtures::projects());
        cx.update(|cx| {
            crate::declare_settings(cx);
            follow_base_branches(projects.clone(), cx);
        });
        let base = |cx: &mut TestAppContext| {
            cx.run_until_parked();
            projects.read_with(cx, |projects, _| {
                let changes = projects.changes(Path::new(PENSIVE_ROOT)).unwrap();
                changes.base.as_ref().map(|base| base.branch.to_string())
            })
        };
        assert_eq!(base(cx).as_deref(), Some("master"));
        let project = Scope::Project(PENSIVE.0);
        let pick = |branch: Option<&str>, cx: &mut TestAppContext| {
            cx.update(|cx| {
                project.while_reading(cx, |cx| {
                    let choices = choices(cx);
                    let wanted = branch.map(SharedString::from);
                    let index = choices.iter().position(|it| it.value == wanted).unwrap();
                    BASE_BRANCH.choose(index, cx);
                })
            });
        };
        // Checked out in the root, so it has no base of its own.
        pick(Some("feat/command-palette"), cx);
        assert_eq!(base(cx), None);
        cx.update(|cx| {
            let source = cx.global::<Settings>().project_source(PENSIVE.0).unwrap();
            assert!(source.contains("base_branch"), "{source}");
        });
        pick(None, cx);
        assert_eq!(base(cx).as_deref(), Some("master"));
    }
}

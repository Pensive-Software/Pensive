//! What the palette lists for a query: the sections, their rows, and what each row does.

use std::{
    path::{Component, Path, PathBuf},
    time::Duration,
};

use components::{IconName, KeyHint, PaletteEntry};
use gpui::{Keymap, SharedString};
use model::{Changes, Checkout, Desktop, Document, ProjectId, Projects, Work};
use settings::{AnySetting, ControlState};

use super::{
    Action, Confirm, ConfirmSecondary, CreateBranch, Keyword, NewRepository, Tab,
    commands::{Command, Listed, commands},
    items::{Candidate, project_item, rank},
    lines, merges,
    options::days_label,
    worktrees,
};
use crate::projects_folder::ProjectsFolder;

const BEST_MATCHES: usize = 6;
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// Everything the results depend on.
pub(crate) struct Query<'a> {
    pub projects: &'a Projects,
    /// The project open in this window, and the worktree of it shown.
    pub shown: Option<(ProjectId, &'a Path)>,
    /// The uncommitted file the window shows.
    pub open_file: Option<&'a Path>,
    /// The file this window's editor shows.
    pub file: Option<&'a Document>,
    /// The folder the current project's new worktrees go in, when one is picked.
    pub worktree_parent: Option<&'a Path>,
    /// For paths, written from the home folder.
    pub desktop: &'a Desktop,
    pub tab: Tab,
    pub keyword: Option<&'a Keyword>,
    pub text: &'a str,
    pub settings: &'a [SettingRow],
    /// How far back the Active tab looks.
    pub active_days: u32,
    /// The bindings, for the keys a row names.
    pub keymap: &'a Keymap,
    /// Where a clone goes unless another folder is picked.
    pub projects_folder: Option<&'a ProjectsFolder>,
}

impl Query<'_> {
    /// The project open in this window, if any.
    pub fn current(&self) -> Option<ProjectId> {
        self.shown.map(|(project, _)| project)
    }

    /// The keys bound to `action`, or none when nothing binds it.
    pub fn keys(&self, action: &dyn gpui::Action) -> Option<SharedString> {
        crate::shortcut::shortcut_in(self.keymap, action)
    }

    /// The worktree this window shows, if any.
    pub fn shown_worktree(&self) -> Option<&Path> {
        self.shown.map(|(_, worktree)| worktree)
    }

    /// The branch checked out in the worktree this window shows.
    pub fn branch(&self) -> Option<&SharedString> {
        let (project, worktree) = self.shown?;
        self.projects.branch(project, worktree)
    }

    /// The changes in the worktree this window shows, once they're read.
    fn changes(&self) -> Option<&Changes> {
        let changes = self
            .shown_worktree()
            .and_then(|it| self.projects.changes(it));
        changes.map(|changes| &**changes)
    }

    /// A hint that the keys bound to `action` do `label`, unless nothing binds them.
    pub fn hint(
        &self,
        action: &dyn gpui::Action,
        label: impl Into<SharedString>,
    ) -> Option<KeyHint> {
        Some(KeyHint::new(self.keys(action)?, label))
    }
}

/// A setting, the category it's listed under, and what its control shows now.
pub(crate) struct SettingRow {
    pub section: &'static str,
    pub setting: &'static dyn AnySetting,
    pub state: ControlState,
}

pub(crate) struct Item {
    pub entry: PaletteEntry,
    pub action: Action,
    /// What Ctrl Enter does.
    pub secondary: Action,
    /// The keyword → applies.
    pub narrow: Option<Keyword>,
}

pub(crate) struct Section {
    pub label: SharedString,
    pub aside: Option<SharedString>,
    pub items: Vec<Item>,
}

#[derive(Default)]
pub(crate) struct Results {
    pub empty: Option<(SharedString, SharedString)>,
    pub sections: Vec<Section>,
}

impl Results {
    pub fn into_items(self) -> impl Iterator<Item = Item> {
        self.sections.into_iter().flat_map(|section| section.items)
    }
}

pub(crate) fn results(query: &Query) -> Results {
    match (query.keyword, query.tab) {
        (Some(Keyword::Project(Some(id))), _) => in_project(query, *id),
        (Some(Keyword::Project(None)), _) => one_section(
            "Projects",
            rank(
                query,
                query.projects.recent().into_iter().map(Candidate::Project),
            ),
        ),
        (Some(Keyword::Setting), _) => setting_results(query),
        (Some(Keyword::Worktree), _) => worktrees::results(query),
        (Some(Keyword::Merge), _) => merges::results(query),
        (Some(Keyword::Stash), _) => stash_results(query),
        (Some(Keyword::Clone), _) => match clone_url(query.text) {
            Some(repo) => clone(query, repo),
            None => Results {
                empty: Some((
                    "Paste a repository's URL".into(),
                    "HTTPS or SSH, such as git@github.com:owner/name.git".into(),
                )),
                sections: Vec::new(),
            },
        },
        (Some(Keyword::New), _) => new_repository(query),
        (Some(Keyword::Line), _) => lines::results(query),
        (Some(Keyword::Branch), _) => Results {
            empty: None,
            sections: [
                section(
                    "Branches and worktrees",
                    rank(
                        query,
                        query
                            .projects
                            .work()
                            .into_iter()
                            .map(Candidate::WorkInProject),
                    ),
                ),
                section(
                    "Commands",
                    query
                        .current()
                        .and_then(|id| create_branch_row(query, id))
                        .into_iter()
                        .collect(),
                ),
            ]
            .into_iter()
            .flatten()
            .collect(),
        },
        (None, Tab::All) if query.text.is_empty() => all_empty(query),
        (None, Tab::All) => match clone_url(query.text) {
            Some(repo) => clone(query, repo),
            None => all_search(query),
        },
        (None, Tab::Active) => active(query),
        (None, Tab::Commands) => commands_tab(query),
    }
}

/// No rows, and what to say in their place.
pub(super) fn empty(title: &str, detail: impl Into<SharedString>) -> Results {
    Results {
        empty: Some((title.to_string().into(), detail.into())),
        sections: Vec::new(),
    }
}

pub(super) fn one_section(label: &str, items: Vec<Item>) -> Results {
    Results {
        empty: None,
        sections: section(label, items).into_iter().collect(),
    }
}

/// A section, or nothing when it has no rows.
pub(super) fn section(label: &str, items: Vec<Item>) -> Option<Section> {
    (!items.is_empty()).then(|| Section {
        label: label.to_string().into(),
        aside: None,
        items,
    })
}

fn all_empty(query: &Query) -> Results {
    let listed = |wanted| {
        available_commands(query)
            .into_iter()
            .filter(move |(listed, _)| *listed == wanted)
            .map(|(_, command)| Candidate::Command(command))
    };
    let sections = match query.current() {
        None => vec![
            section(
                "Recent",
                rank(
                    query,
                    query.projects.recent().into_iter().map(Candidate::Project),
                ),
            ),
            section("Start", rank(query, listed(Listed::Start))),
        ],
        Some(current) => {
            let mut projects = query.projects.recent();
            projects.sort_by_key(|project| project.id == current);
            vec![
                section(
                    "Projects",
                    rank(query, projects.into_iter().map(Candidate::Project)),
                ),
                section("Commands", rank(query, listed(Listed::Project))),
            ]
        }
    };
    Results {
        empty: None,
        sections: sections.into_iter().flatten().collect(),
    }
}

fn all_search(query: &Query) -> Results {
    let candidates = query
        .projects
        .recent()
        .into_iter()
        .map(Candidate::Project)
        .chain(
            query
                .projects
                .work()
                .into_iter()
                .map(Candidate::WorkInProject),
        )
        .chain(
            available_commands(query)
                .into_iter()
                .map(|(_, command)| Candidate::Command(command)),
        )
        .chain(query.settings.iter().map(Candidate::Setting));
    let mut best = rank(query, candidates);
    best.truncate(BEST_MATCHES);
    let narrow = |keyword: Keyword, detail: &str| Item {
        entry: PaletteEntry::new(format!("{} {}", keyword.prefix(), query.text))
            .icon(IconName::Search)
            .code()
            .detail(detail.to_string()),
        action: Action::Narrow(keyword),
        secondary: Action::None,
        narrow: None,
    };
    let mut narrow_to = vec![
        narrow(Keyword::Branch, "Branches and worktrees"),
        narrow(Keyword::Project(None), "Projects"),
        narrow(Keyword::Setting, "Settings"),
    ];
    // Stashes are the shown project's.
    if query.shown.is_some() {
        narrow_to.push(narrow(Keyword::Stash, "Stashes"));
    }
    Results {
        empty: best.is_empty().then(|| {
            (
                format!("Nothing matches \"{}\"", query.text).into(),
                "Searched projects, branches, worktrees, commands and settings".into(),
            )
        }),
        sections: [
            section("Best matches", best),
            section("Narrow to", narrow_to),
        ]
        .into_iter()
        .flatten()
        .collect(),
    }
}

fn in_project(query: &Query, id: ProjectId) -> Results {
    let name = query
        .projects
        .project(id)
        .map(|project| project.name.clone())
        .unwrap_or_default();
    let work = query
        .projects
        .work()
        .into_iter()
        .filter(|work| work.project == id)
        .map(Candidate::WorkAtPath);
    let matches = rank(query, work);
    let create = create_branch_row(query, id);

    if matches.is_empty() && !query.text.is_empty() {
        let search_everywhere = Item {
            entry: PaletteEntry::new(format!("Search every project for \"{}\"", query.text))
                .icon(IconName::Search)
                .hints(query.hint(&Confirm, "Search")),
            action: Action::ClearKeyword,
            secondary: Action::None,
            narrow: None,
        };
        return Results {
            empty: Some((
                format!("Nothing in {name} matches \"{}\"", query.text).into(),
                "Searched branches and worktrees".into(),
            )),
            sections: section(
                "Try",
                [search_everywhere].into_iter().chain(create).collect(),
            )
            .into_iter()
            .collect(),
        };
    }
    Results {
        empty: None,
        sections: [
            section(&format!("Branches and worktrees in {name}"), matches),
            section("Commands", create.into_iter().collect()),
        ]
        .into_iter()
        .flatten()
        .collect(),
    }
}

/// The row that starts a branch named after the query in project `id`, once there's a query.
fn create_branch_row(query: &Query, id: ProjectId) -> Option<Item> {
    let project = query.projects.project(id)?;
    (!query.text.is_empty()).then(|| Item {
        entry: kbd(
            PaletteEntry::new(format!("Create branch {} in {}", query.text, project.name))
                .icon(IconName::Plus),
            query.keys(&CreateBranch),
        ),
        action: Action::CheckOut {
            project: id,
            checkout: Checkout::New(query.text.to_owned().into()),
        },
        secondary: Action::None,
        narrow: None,
    })
}

fn setting_results(query: &Query) -> Results {
    let mut sections: Vec<(&str, Vec<Candidate>)> = Vec::new();
    for row in query.settings {
        let section = row.section;
        match sections.iter_mut().find(|(label, _)| *label == section) {
            Some((_, rows)) => rows.push(Candidate::Setting(row)),
            None => sections.push((section, vec![Candidate::Setting(row)])),
        }
    }
    let sections: Vec<Section> = sections
        .into_iter()
        .filter_map(|(label, rows)| section(label, rank(query, rows)))
        .collect();
    Results {
        empty: sections.is_empty().then(|| {
            (
                format!("No setting matches \"{}\"", query.text).into(),
                "Searched every setting".into(),
            )
        }),
        sections,
    }
}

/// The stashes made on the branch this window shows, then the other branches', each newest first.
fn stash_results(query: &Query) -> Results {
    let projects = query.projects;
    let stashes = query
        .shown_worktree()
        .and_then(|worktree| projects.changes(worktree));
    let stashes = stashes.map_or(&[][..], |changes| &changes.stashes);
    let branch = query.branch();
    let (here, elsewhere): (Vec<_>, Vec<_>) = stashes
        .iter()
        .partition(|stash| branch.is_some() && stash.branch.as_ref() == branch);
    let here_count = here.len();
    let here = rank(query, here.into_iter().map(Candidate::StashHere));
    let elsewhere = rank(query, elsewhere.into_iter().map(Candidate::StashElsewhere));
    let mut sections: Vec<Section> = [
        section(&format!("On {}", branch.cloned().unwrap_or_default()), here),
        section("Other branches", elsewhere),
    ]
    .into_iter()
    .flatten()
    .collect();
    if let Some(first) = sections.first_mut().filter(|_| query.text.is_empty()) {
        first.aside = (here_count > 0).then(|| here_count.to_string().into());
    }
    Results {
        empty: sections.is_empty().then(|| {
            if query.text.is_empty() {
                (
                    "No stashes".into(),
                    "Stash changes saves your uncommitted work here".into(),
                )
            } else {
                (
                    format!("No stash matches \"{}\"", query.text).into(),
                    "Searched every stash".into(),
                )
            }
        }),
        sections,
    }
}

/// "this week" for the default of 7 days.
fn within(days: u32) -> String {
    match days {
        1 => "today".into(),
        7 => "this week".into(),
        days => format!("in the last {}", days_label(days)),
    }
}

fn active(query: &Query) -> Results {
    let days = query.active_days;
    let work = query.projects.active(DAY * days);
    let total = work.len();
    let projects = {
        let mut ids: Vec<_> = work.iter().map(|work| work.project).collect();
        ids.sort_by_key(|id| id.0);
        ids.dedup();
        ids.len()
    };
    let age = |work: &Work| {
        query
            .projects
            .now()
            .duration_since(work.last_change)
            .ok()
            .unwrap_or_default()
    };
    // Active keeps work up to `days` old, so Earlier only shows when that's longer than a week.
    let group = |work: &Work| match age(work) {
        age if age < Duration::from_secs(60 * 60) => 0,
        age if age < DAY => 1,
        age if age < DAY * 7 || days <= 7 => 2,
        _ => 3,
    };
    let mut sections: Vec<Section> = ["Last hour", "Today", "This week", "Earlier"]
        .into_iter()
        .enumerate()
        .filter_map(|(index, label)| {
            let work = work
                .iter()
                .filter(|work| group(work) == index)
                .cloned()
                .map(Candidate::WorkInProject);
            section(label, rank(query, work))
        })
        .collect();
    if let Some(first) = sections.first_mut().filter(|_| query.text.is_empty()) {
        first.aside = Some(format!("{total} across {projects} projects").into());
    }
    Results {
        empty: sections.is_empty().then(|| {
            if query.text.is_empty() {
                (
                    format!("Nothing changed {}", within(days)).into(),
                    "Worktrees and branches show here when they change".into(),
                )
            } else {
                (
                    format!("No recent work matches \"{}\"", query.text).into(),
                    format!("Searched work from the last {}", days_label(days)).into(),
                )
            }
        }),
        sections,
    }
}

fn commands_tab(query: &Query) -> Results {
    let mut groups: Vec<(&str, Vec<Candidate>)> = Vec::new();
    for (listed, command) in available_commands(query) {
        if listed == Listed::Searched && query.text.is_empty() {
            continue;
        }
        match groups.iter_mut().find(|(group, _)| *group == command.group) {
            Some((_, commands)) => commands.push(Candidate::Command(command)),
            None => groups.push((command.group, vec![Candidate::Command(command)])),
        }
    }
    Results {
        empty: None,
        sections: groups
            .into_iter()
            .filter_map(|(group, commands)| section(group, rank(query, commands)))
            .collect(),
    }
}

/// A row that makes a repository named for the query, or why the query can't name one.
fn new_repository(query: &Query) -> Results {
    let name = query.text.trim();
    let into = |name: &str| match query.projects_folder {
        Some(folder) => format!("in {}/{name}", folder.shown),
        None => "in a folder you pick".into(),
    };
    if name.is_empty() {
        let detail = match query.projects_folder {
            Some(folder) => format!("Tarkka makes a folder with that name in {}", folder.shown),
            None => "Tarkka makes a folder with that name in one you pick".into(),
        };
        return empty("Name the new repository", detail);
    }
    // One plain folder name, which rules out . and .., and a drive such as C: on Windows. A \\
    // separates folders on Windows, so it's refused everywhere for the same name to work there.
    let mut parts = Path::new(name).components();
    let plain = matches!(
        (parts.next(), parts.next()),
        (Some(Component::Normal(_)), None)
    );
    if !plain || name.contains(['/', '\\', ':']) {
        return empty(
            "That can't be a folder's name",
            "A name can't be . or .., or have /, \\ or : in it",
        );
    }
    let request = |into: Option<PathBuf>| {
        Action::MakeRepository(NewRepository {
            url: None,
            name: name.to_string(),
            into,
        })
    };
    let create = Item {
        entry: PaletteEntry::new(format!("Create {name}"))
            .icon(IconName::Plus)
            .detail(into(name))
            .hints(
                [
                    query.hint(&Confirm, "Create"),
                    query.hint(&ConfirmSecondary, "Create in…"),
                ]
                .into_iter()
                .flatten(),
            ),
        action: request(query.projects_folder.map(|folder| folder.path.clone())),
        secondary: request(None),
        narrow: None,
    };
    one_section("New repository", vec![create])
}

fn clone(query: &Query, repo: Repo) -> Results {
    let detail = match query.projects_folder {
        Some(folder) => format!("into {}/{}", folder.shown, repo.name),
        None => "into a folder you pick".into(),
    };
    let request = |into: Option<PathBuf>| {
        Action::MakeRepository(NewRepository {
            url: Some(repo.url.clone()),
            name: repo.name.clone(),
            into,
        })
    };
    let clone = Item {
        entry: PaletteEntry::new(format!("Clone {}", repo.path))
            .icon(IconName::Download)
            .detail(detail)
            .hints(
                [
                    query.hint(&Confirm, "Clone"),
                    query.hint(&ConfirmSecondary, "Clone into…"),
                ]
                .into_iter()
                .flatten(),
            ),
        action: request(query.projects_folder.map(|folder| folder.path.clone())),
        secondary: request(None),
        narrow: None,
    };
    let on_disk = query
        .projects
        .recent()
        .into_iter()
        .filter(|project| project.name == repo.name)
        .map(|project| project_item(query, project, Vec::new()))
        .collect();
    Results {
        empty: None,
        sections: [
            section("Clone", vec![clone]),
            section("Already on disk", on_disk),
        ]
        .into_iter()
        .flatten()
        .collect(),
    }
}

fn available_commands(query: &Query) -> Vec<(Listed, Command)> {
    commands(
        query.branch(),
        query.changes(),
        query.open_file,
        query.keymap,
    )
}

/// `entry` showing `keys` at its end, when there are some.
pub(super) fn kbd(entry: PaletteEntry, keys: Option<SharedString>) -> PaletteEntry {
    match keys {
        Some(keys) => entry.kbd(keys),
        None => entry,
    }
}

/// A repository named by a pasted clone URL.
struct Repo {
    /// The URL to clone, without a query or fragment a browser added.
    url: String,
    /// `owner/name`
    path: String,
    name: String,
}

/// The repository `text` clones, unless it's a page about one, such as a branch or a pull
/// request, which would name the wrong folder.
fn clone_url(text: &str) -> Option<Repo> {
    let text = text.trim();
    let text = text.split(['?', '#']).next().unwrap_or_default();
    let rest = ["https://", "http://", "ssh://"]
        .iter()
        .find_map(|scheme| text.strip_prefix(scheme))
        .and_then(|rest| rest.split_once('/').map(|(_, path)| path))
        .or_else(|| {
            text.strip_prefix("git@")
                .and_then(|rest| rest.split_once(':').map(|(_, path)| path))
        })?;
    let path = rest.trim_end_matches('/').trim_end_matches(".git");
    let page = ["tree", "blob", "pull", "commit", "issues", "-"];
    if path.split('/').any(|segment| page.contains(&segment)) {
        return None;
    }
    let mut segments = path.rsplit('/');
    let name = segments.next().filter(|name| !name.is_empty())?;
    let owner = segments.next().filter(|owner| !owner.is_empty())?;
    Some(Repo {
        url: text.to_string(),
        path: format!("{owner}/{name}"),
        name: name.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use model::fixtures::{self, HARBOR, TARKKA};

    use super::*;
    use crate::{
        palette::options::{ACTIVE_DAYS, SCRIM, SHOW_TABS},
        project::StashVerb,
    };

    fn labels(results: Results) -> Vec<String> {
        results
            .sections
            .into_iter()
            .map(|section| format!("{} ({})", section.label, section.items.len()))
            .collect()
    }

    fn query<'a>(
        projects: &'a Projects,
        tab: Tab,
        keyword: Option<&'a Keyword>,
        text: &'a str,
    ) -> Query<'a> {
        Query {
            open_file: None,
            projects,
            shown: Some((TARKKA, Path::new(fixtures::TARKKA_ROOT))),
            file: None,
            worktree_parent: None,
            desktop: Box::leak(Box::default()),
            tab,
            keyword,
            text,
            settings: &[],
            active_days: 7,
            // Nothing bound, so rows name no keys.
            keymap: Box::leak(Box::default()),
            projects_folder: None,
        }
    }

    #[test]
    fn line_lists_nothing_while_no_file_is_open() {
        let projects = fixtures::projects();
        let results = results(&query(&projects, Tab::All, Some(&Keyword::Line), "12"));
        assert!(results.sections.is_empty());
        let (title, _) = results.empty.unwrap();
        assert_eq!(title, "No file is open");
    }

    #[test]
    fn a_clone_goes_in_the_projects_folder_or_one_picked() {
        let projects = fixtures::projects();
        let folder = ProjectsFolder {
            path: "/home/you/Projects".into(),
            shown: "~/Projects".into(),
        };
        let url = "git@github.com:zed-industries/zed.git";
        let query = Query {
            open_file: None,
            projects_folder: Some(&folder),
            ..query(&projects, Tab::All, None, url)
        };
        let clone = results(&query).into_items().next().unwrap();
        let request = |into: Option<&str>| {
            Action::MakeRepository(NewRepository {
                url: Some(url.into()),
                name: "zed".into(),
                into: into.map(PathBuf::from),
            })
        };
        assert_eq!(clone.action, request(Some("/home/you/Projects")));
        assert_eq!(clone.secondary, request(None));
    }

    #[test]
    fn the_new_keyword_makes_a_repository_named_for_the_query() {
        let projects = fixtures::projects();
        let keyword = Keyword::New;
        let folder = ProjectsFolder {
            path: "/home/you/Projects".into(),
            shown: "~/Projects".into(),
        };
        let typed = |text| {
            let query = Query {
                open_file: None,
                projects_folder: Some(&folder),
                ..query(&projects, Tab::All, Some(&keyword), text)
            };
            results(&query)
        };
        assert!(typed("").empty.is_some());
        assert!(typed("docs/site").empty.is_some());
        assert!(typed("..").empty.is_some());
        assert!(typed("C:docs").empty.is_some());
        let create = typed(" lantern-docs ").into_items().next().unwrap();
        let request = |into: Option<&str>| {
            Action::MakeRepository(NewRepository {
                url: None,
                name: "lantern-docs".into(),
                into: into.map(PathBuf::from),
            })
        };
        assert_eq!(create.action, request(Some("/home/you/Projects")));
        assert_eq!(create.secondary, request(None));
    }

    #[test]
    fn the_clone_keyword_asks_for_a_url_until_one_is_typed() {
        let projects = fixtures::projects();
        let keyword = Keyword::Clone;
        let typing = results(&query(&projects, Tab::All, Some(&keyword), "zed"));
        assert!(typing.sections.is_empty());
        assert!(typing.empty.is_some());
        let url = "https://github.com/zed-industries/zed";
        let pasted = results(&query(&projects, Tab::All, Some(&keyword), url));
        assert_eq!(labels(pasted)[0], "Clone (1)");
    }

    #[test]
    fn active_groups_recent_work_by_age() {
        let projects = fixtures::projects();
        let results = results(&query(&projects, Tab::Active, None, ""));
        assert_eq!(
            results.sections[0].aside.as_deref(),
            Some("14 across 4 projects")
        );
        assert_eq!(
            labels(results),
            ["Last hour (5)", "Today (4)", "This week (5)"]
        );
    }

    #[test]
    fn the_setting_keyword_lists_settings_under_their_sections() {
        let projects = fixtures::projects();
        let rows: Vec<SettingRow> = [&SHOW_TABS as &dyn AnySetting, &SCRIM, &ACTIVE_DAYS]
            .into_iter()
            .map(|setting| SettingRow {
                section: "Command palette",
                setting,
                state: ControlState::Toggle(true),
            })
            .collect();
        let keyword = Keyword::Setting;
        let search = |text| Query {
            open_file: None,
            settings: &rows,
            ..query(&projects, Tab::All, Some(&keyword), text)
        };
        assert_eq!(labels(results(&search(""))), ["Command palette (3)"]);
        assert_eq!(labels(results(&search("scrim"))), ["Command palette (1)"]);
        let first = results(&search("scrim")).into_items().next().unwrap();
        assert_eq!(first.action, Action::Step("palette.scrim"));
    }

    #[test]
    fn a_stash_is_found_by_the_branch_it_shows() {
        let projects = fixtures::stashed_projects(|_| {});
        let keyword = Keyword::Stash;
        let found = results(&query(&projects, Tab::All, Some(&keyword), "gutter-icons"));
        let actions: Vec<_> = found.into_items().map(|item| item.action).collect();
        let stash = &fixtures::stashes()[2];
        assert_eq!(
            actions,
            [Action::Stashed(StashVerb::Pop, stash.sha.clone())]
        );
    }

    #[test]
    fn active_only_looks_back_as_far_as_the_setting_says() {
        let projects = fixtures::projects();
        let three_days = Query {
            open_file: None,
            active_days: 3,
            ..query(&projects, Tab::Active, None, "")
        };
        assert_eq!(
            labels(results(&three_days)),
            ["Last hour (5)", "Today (4)", "This week (4)"]
        );
    }

    #[test]
    fn settings_only_shows_when_searched_for() {
        let projects = fixtures::projects();
        let commands = |text| labels(results(&query(&projects, Tab::Commands, None, text)));
        assert!(!commands("").contains(&"Tarkka (1)".to_string()));
        assert_eq!(commands("sett"), ["Tarkka (1)"]);
    }

    #[test]
    fn a_project_keyword_lists_only_that_projects_work() {
        let projects = fixtures::projects();
        let keyword = Keyword::Project(Some(HARBOR));
        let results = results(&query(&projects, Tab::All, Some(&keyword), "fix"));
        assert_eq!(
            labels(results),
            ["Branches and worktrees in harbor (4)", "Commands (1)"]
        );
    }

    #[test]
    fn the_branch_keyword_offers_to_create_the_query_in_this_project() {
        let projects = fixtures::projects();
        let results = results(&query(&projects, Tab::All, Some(&Keyword::Branch), "fix"));
        let create = results.into_items().find_map(|item| match item.action {
            Action::CheckOut {
                project,
                checkout: Checkout::New(name),
            } => Some((project, name)),
            _ => None,
        });
        assert_eq!(create, Some((TARKKA, "fix".into())));
    }

    /// What each row that adds a worktree does under the `worktree:` keyword, with `text` typed.
    fn worktree_actions(text: &str) -> Vec<Action> {
        let projects = fixtures::projects();
        let keyword = Keyword::Worktree;
        let results = results(&query(&projects, Tab::All, Some(&keyword), text));
        let actions = results.into_items().map(|item| item.action);
        actions
            .filter(|action| matches!(action, Action::AddWorktree { .. }))
            .collect()
    }

    fn add_worktree(folder: &str, checkout: Checkout) -> Action {
        Action::AddWorktree {
            project: TARKKA,
            folder: folder.into(),
            checkout,
            new_window: false,
        }
    }

    #[test]
    fn the_worktree_keyword_lists_branches_no_worktree_has_beside_the_project() {
        // feat/command-palette is checked out, and origin's master has a local branch.
        assert_eq!(
            worktree_actions(""),
            [
                add_worktree(
                    "~/Projects/tarkka-worktrees/master",
                    Checkout::Existing("master".into())
                ),
                add_worktree(
                    "~/Projects/tarkka-worktrees/morgan-devtools-panel",
                    Checkout::Track {
                        branch: "morgan/devtools-panel".into(),
                        upstream: "origin/morgan/devtools-panel".into(),
                    }
                ),
            ]
        );
    }

    #[test]
    fn a_new_worktree_branch_starts_here_or_from_the_newest_base() {
        let folder = "~/Projects/tarkka-worktrees/fix-tooltip";
        assert_eq!(
            worktree_actions("fix/tooltip"),
            [
                add_worktree(folder, Checkout::New("fix/tooltip".into())),
                add_worktree(
                    folder,
                    Checkout::NewFrom {
                        branch: "fix/tooltip".into(),
                        start: "origin/master".into(),
                    }
                ),
            ]
        );
        assert!(
            !worktree_actions("master").iter().any(|action| matches!(
                action,
                Action::AddWorktree {
                    checkout: Checkout::New(_),
                    ..
                }
            )),
            "offered to create a branch that exists"
        );
    }

    fn on_detached_head<'a>(query: Query<'a>) -> Query<'a> {
        let detached = Path::new(fixtures::TARKKA_DETACHED);
        Query {
            open_file: None,
            shown: Some((TARKKA, detached)),
            ..query
        }
    }

    #[test]
    fn a_detached_head_starts_a_new_worktree_branch_only_from_the_base() {
        let projects = fixtures::detached_projects(false);
        let keyword = Keyword::Worktree;
        let typed = query(&projects, Tab::All, Some(&keyword), "fix/tooltip");
        let actions: Vec<_> = results(&on_detached_head(typed))
            .into_items()
            .map(|item| item.action)
            .collect();
        assert_eq!(
            actions,
            [add_worktree(
                "~/Projects/tarkka-worktrees/fix-tooltip",
                Checkout::NewFrom {
                    branch: "fix/tooltip".into(),
                    start: "origin/master".into(),
                }
            )]
        );
    }

    #[test]
    fn the_merge_keyword_lists_every_other_local_branch_then_the_remote_ones() {
        let projects = fixtures::projects();
        let keyword = Keyword::Merge;
        let results = results(&query(&projects, Tab::All, Some(&keyword), ""));
        assert_eq!(
            results.sections[0].aside.as_deref(),
            Some("Into feat/command-palette")
        );
        let merged: Vec<_> = results
            .into_items()
            .map(|item| match item.action {
                Action::Merge { project, branch } => (project, branch.to_string()),
                action => panic!("{action:?} isn't a merge"),
            })
            .collect();
        let from = |branch: &str| (TARKKA, branch.to_string());
        assert_eq!(
            merged,
            [
                from("master"),
                from("origin/master"),
                from("origin/feat/command-palette"),
                from("origin/morgan/devtools-panel"),
            ]
        );
    }

    #[test]
    fn abort_merge_takes_merges_place_while_a_merge_is_left_to_finish() {
        let projects = fixtures::projects();
        let actions = |(project, root): (ProjectId, &str)| -> Vec<Action> {
            let query = Query {
                open_file: None,
                shown: Some((project, Path::new(root))),
                ..query(&projects, Tab::Commands, None, "")
            };
            results(&query)
                .into_items()
                .map(|item| item.action)
                .collect()
        };
        let merge = Action::Narrow(Keyword::Merge);
        let tarkka = (TARKKA, fixtures::TARKKA_ROOT);
        let harbor = (HARBOR, "~/code/harbor");
        assert!(actions(tarkka).contains(&merge));
        assert!(!actions(tarkka).contains(&Action::AbortMerge));
        assert!(actions(harbor).contains(&Action::AbortMerge));
        assert!(!actions(harbor).contains(&merge));
    }

    #[test]
    fn abort_merge_shows_on_a_detached_head() {
        let projects = fixtures::detached_projects(true);
        let typed = query(&projects, Tab::Commands, None, "");
        let mut items = results(&on_detached_head(typed)).into_items();
        assert!(items.any(|item| item.action == Action::AbortMerge));
    }

    #[test]
    fn a_branch_two_remotes_have_is_offered_once_from_the_newest() {
        let projects = fixtures::projects();
        let keyword = Keyword::Worktree;
        let harbor = Query {
            open_file: None,
            shown: Some((HARBOR, Path::new("~/code/harbor"))),
            ..query(&projects, Tab::All, Some(&keyword), "release")
        };
        let starts: Vec<_> = results(&harbor)
            .into_items()
            .filter_map(|item| match item.action {
                Action::AddWorktree {
                    checkout: Checkout::Track { branch, upstream },
                    ..
                } if branch == "release/1.9" => Some(upstream),
                _ => None,
            })
            .collect();
        assert_eq!(starts, ["origin/release/1.9"]);
    }

    #[test]
    fn a_remote_with_a_slash_in_its_name_is_split_off_whole() {
        let projects = fixtures::projects();
        let keyword = Keyword::Worktree;
        let harbor = Query {
            open_file: None,
            shown: Some((HARBOR, Path::new("~/code/harbor"))),
            ..query(&projects, Tab::All, Some(&keyword), "")
        };
        let started: Vec<_> = results(&harbor)
            .into_items()
            .filter_map(|item| match item.action {
                Action::AddWorktree {
                    folder,
                    checkout: Checkout::Track { branch, upstream },
                    ..
                } => Some((folder, branch, upstream)),
                _ => None,
            })
            .collect();
        let from = |folder: &str, branch: &str, upstream: &str| {
            (PathBuf::from(folder), branch.into(), upstream.into())
        };
        assert_eq!(
            started,
            [
                from(
                    "~/code/harbor-worktrees/release-1.9",
                    "release/1.9",
                    "origin/release/1.9"
                ),
                from(
                    "~/code/harbor-worktrees/feat-offline-sync",
                    "feat/offline-sync",
                    "team/mirror/feat/offline-sync"
                ),
            ]
        );
    }

    #[test]
    fn a_remote_with_a_slash_in_its_name_is_matched_and_merged_by_its_full_name() {
        let projects = fixtures::projects();
        let keyword = Keyword::Merge;
        let harbor = Query {
            open_file: None,
            shown: Some((HARBOR, Path::new("~/code/harbor"))),
            ..query(&projects, Tab::All, Some(&keyword), "mirror")
        };
        let mut merged: Vec<_> = results(&harbor)
            .into_items()
            .map(|item| match item.action {
                Action::Merge { branch, .. } => branch.to_string(),
                action => panic!("{action:?} isn't a merge"),
            })
            .collect();
        merged.sort();
        assert_eq!(
            merged,
            ["team/mirror/feat/offline-sync", "team/mirror/release/1.9"]
        );
    }

    #[test]
    fn a_branch_checked_out_elsewhere_lists_its_worktree() {
        let projects = fixtures::projects();
        let keyword = Keyword::Worktree;
        let typed = query(&projects, Tab::All, Some(&keyword), "feat/palette-scopes");
        let actions: Vec<_> = results(&typed)
            .into_items()
            .map(|item| item.action)
            .collect();
        let worktree = Action::Open {
            project: TARKKA,
            worktree: Some("~/Projects/tarkka-wt/palette-scopes".into()),
            new_window: false,
        };
        assert_eq!(actions, [worktree]);
    }

    #[test]
    fn the_worktree_list_starts_with_the_one_shown_then_the_newest_change() {
        let projects = fixtures::leftover_projects();
        let keyword = Keyword::Worktree;
        let harbor = Query {
            shown: Some((HARBOR, Path::new("~/code/harbor-wt/retry-backoff"))),
            ..query(&projects, Tab::All, Some(&keyword), "")
        };
        let results = results(&harbor);
        assert_eq!(
            results.sections[0].aside.as_deref(),
            Some("Compared with master")
        );
        let folders: Vec<_> = results
            .into_items()
            .filter_map(|item| match item.action {
                Action::Open { worktree, .. } => Some(worktree),
                _ => None,
            })
            .collect();
        let linked = |folder: &str| Some(PathBuf::from("~/code/harbor-wt").join(folder));
        assert_eq!(
            folders,
            [
                linked("retry-backoff"),
                // The main worktree, changed 26 minutes ago.
                None,
                linked("settings-search"),
                linked("tooltip-clip"),
                linked("keymap-export"),
                linked("bisect-1.8"),
            ]
        );
    }

    #[test]
    fn only_worktrees_open_in_a_new_window() {
        let projects = fixtures::projects();
        let items: Vec<Item> = results(&query(&projects, Tab::Active, None, ""))
            .into_items()
            .collect();
        let branch = items
            .iter()
            .find(|item| matches!(item.action, Action::CheckOut { .. }))
            .expect("a branch that isn't checked out anywhere");
        assert_eq!(branch.secondary, Action::None);
        let worktree = items
            .iter()
            .find(|item| matches!(item.action, Action::Open { .. }))
            .expect("a worktree");
        assert!(matches!(
            worktree.secondary,
            Action::Open {
                new_window: true,
                ..
            }
        ));
    }

    #[test]
    fn nothing_matching_in_a_project_offers_to_search_everywhere() {
        let projects = fixtures::projects();
        let keyword = Keyword::Project(Some(HARBOR));
        let results = results(&query(&projects, Tab::All, Some(&keyword), "qwerty"));
        assert!(results.empty.is_some());
        let first = results.into_items().next().unwrap();
        assert_eq!(first.action, Action::ClearKeyword);
    }

    #[test]
    fn clone_urls_name_their_repository() {
        for url in [
            "https://github.com/zed-industries/zed.git",
            "https://github.com/zed-industries/zed",
            "git@github.com:zed-industries/zed.git",
            "https://github.com/zed-industries/zed?tab=readme-ov-file#zed",
        ] {
            let repo = clone_url(url).unwrap();
            assert_eq!(repo.path, "zed-industries/zed");
            assert_eq!(repo.name, "zed");
        }
        assert!(clone_url("zed").is_none());
        assert_eq!(
            clone_url("https://github.com/zed-industries/zed?tab=readme")
                .unwrap()
                .url,
            "https://github.com/zed-industries/zed"
        );
        for page in [
            "https://github.com/zed-industries/zed/tree/main",
            "https://github.com/zed-industries/zed/blob/main/README.md",
            "https://github.com/zed-industries/zed/pull/42",
            "https://gitlab.com/group/project/-/tree/main",
        ] {
            assert!(clone_url(page).is_none(), "{page}");
        }
    }
}

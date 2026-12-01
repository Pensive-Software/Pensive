//! Finds the settings file in the config folder that belongs to each open project, loads it over
//! the user's settings, and keeps its `[project]` table naming the repository, so the file
//! follows the repository wherever it's moved or cloned. The table comes last, after the
//! settings, since TOML puts every key after a table's header in that table.

use std::{
    collections::HashMap,
    hash::{BuildHasher, RandomState},
};

use gpui::{App, Entity, Global};
use model::{ConfigEvent, ConfigFiles, ProjectId, Projects, Repository};
use settings::{PROJECT_TABLE, Settings};
use toml_edit::DocumentMut;

/// Which file each open project's settings came from, by project.
#[derive(Default)]
struct Loaded(HashMap<ProjectId, String>);

impl Global for Loaded {}

/// How a file named a repository, strongest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Match {
    /// The id Pensive keeps in the repository's Git config.
    Id,
    /// A clone of it, or the same repository moved before it had an id.
    FirstCommit,
    Remote,
    /// Where it was last seen, for a repository with no commits or remotes yet.
    Path,
}

/// Keeps each open project's settings loaded from its file, and saves the changes made in a
/// project's settings back to it.
pub fn init(files: Entity<ConfigFiles>, projects: Entity<Projects>, cx: &mut App) {
    cx.default_global::<Loaded>();
    cx.subscribe(&files, {
        let projects = projects.clone();
        move |files, event, cx| {
            if let ConfigEvent::ProjectsRead = event {
                load(&files, &projects, cx);
            }
        }
    })
    .detach();
    cx.observe(&projects, {
        let files = files.clone();
        move |projects, cx| load(&files, &projects, cx)
    })
    .detach();
    cx.observe_global::<Settings>(move |cx| save(&files, &projects, cx))
        .detach();
}

/// Loads the file that belongs to each open project, bringing its `[project]` table and the
/// repository's id up to date when it was found by something weaker than the id.
fn load(files: &Entity<ConfigFiles>, projects: &Entity<Projects>, cx: &mut App) {
    let texts = files.read(cx).projects.clone();
    let open: Vec<_> = projects
        .read(cx)
        .projects
        .iter()
        .map(|project| (project.id, project.repository.clone()))
        .collect();
    for (project, repository) in open {
        let Some((name, text, found)) = find(&texts, &repository) else {
            continue;
        };
        let (id, text) = recorded(text, &repository);
        if found != Match::Id || repository.identity.id.as_deref() != Some(id.as_str()) {
            projects.update(cx, |projects, cx| projects.set_project_id(project, id, cx));
        }
        files.update(cx, |files, cx| {
            files.save_project(name.clone(), text.clone(), cx)
        });
        cx.global_mut::<Loaded>().0.insert(project, name.clone());
        if cx.global::<Settings>().project_source(project.0) != Some(text.as_str()) {
            let problems = Settings::load_project(project.0, &text, cx)
                .into_iter()
                .map(|problem| format!("{name}.toml: {problem}"));
            crate::config_sync::warn("Setting ignored", problems, cx);
        }
    }
}

/// Saves each project's settings that changed to its file, starting a file for a project whose
/// first setting was just made.
fn save(files: &Entity<ConfigFiles>, projects: &Entity<Projects>, cx: &mut App) {
    let changed: Vec<_> = cx
        .global::<Settings>()
        .projects()
        .filter_map(|project| {
            let source = cx.global::<Settings>().project_source(project)?.to_string();
            Some((ProjectId(project), source))
        })
        .collect();
    for (project, source) in changed {
        let name = match cx.global::<Loaded>().0.get(&project) {
            Some(name) => name.clone(),
            None => {
                let Some(repository) = projects
                    .read(cx)
                    .project(project)
                    .map(|project| project.repository.clone())
                else {
                    continue;
                };
                let name = free_name(&repository, &files.read(cx).projects);
                let (id, text) = recorded(&source, &repository);
                projects.update(cx, |projects, cx| projects.set_project_id(project, id, cx));
                cx.global_mut::<Loaded>().0.insert(project, name.clone());
                Settings::load_project(project.0, &text, cx);
                files.update(cx, |files, cx| files.save_project(name, text, cx));
                continue;
            }
        };
        files.update(cx, |files, cx| files.save_project(name, source, cx));
    }
}

/// The file among `texts` that names `repository`, by the strongest match any file has. Files
/// that tie go by name.
fn find<'a>(
    texts: &'a [(String, String)],
    repository: &Repository,
) -> Option<(String, &'a str, Match)> {
    texts
        .iter()
        .filter_map(|(name, text)| {
            let found = matched(text, repository)?;
            Some((found, name, text))
        })
        .min_by_key(|(found, name, _)| (*found, *name))
        .map(|(found, name, text)| (name.clone(), text.as_str(), found))
}

/// How strongly the `[project]` table in `text` names `repository`, if it does.
fn matched(text: &str, repository: &Repository) -> Option<Match> {
    let table: toml::Table = text.parse().ok()?;
    let recorded = table.get(PROJECT_TABLE)?.as_table()?;
    let field = |key: &str| recorded.get(key).and_then(toml::Value::as_str);
    let identity = &repository.identity;
    if field("id").is_some_and(|id| identity.id.as_deref() == Some(id)) {
        return Some(Match::Id);
    }
    if field("first_commit")
        .is_some_and(|commit| identity.first_commits.iter().any(|c| c == commit))
    {
        return Some(Match::FirstCommit);
    }
    if field("remote").is_some_and(|remote| identity.remotes.iter().any(|r| r == remote)) {
        return Some(Match::Remote);
    }
    let root = repository.root.to_string_lossy();
    field("path")
        .is_some_and(|path| path == root)
        .then_some(Match::Path)
}

/// The id `text` names `repository` by, and `text` with its `[project]` table naming it as it is
/// now. The id is the file's, else the repository's, else a new one. A part the repository can't
/// give, such as a remote, keeps what the file had.
fn recorded(text: &str, repository: &Repository) -> (String, String) {
    let mut document: DocumentMut = text.parse().unwrap_or_default();
    let table = document
        .entry(PROJECT_TABLE)
        .or_insert_with(toml_edit::table)
        .as_table_mut()
        .expect("a project file's project table is a table");
    let identity = &repository.identity;
    let id = table
        .get("id")
        .and_then(|id| id.as_str())
        .map(String::from)
        .or_else(|| identity.id.clone())
        .unwrap_or_else(|| new_id(repository));
    table["id"] = toml_edit::value(id.as_str());
    if let Some(commit) = identity.first_commits.first() {
        table["first_commit"] = toml_edit::value(commit.as_str());
    }
    if let Some(remote) = identity.remotes.first() {
        table["remote"] = toml_edit::value(remote.as_str());
    }
    table["path"] = toml_edit::value(repository.root.to_string_lossy().as_ref());
    (id, document.to_string())
}

/// A name for a new project's file: its folder's name, then with `-2`, `-3` and on when taken.
fn free_name(repository: &Repository, texts: &[(String, String)]) -> String {
    let folder = repository
        .root
        .file_name()
        .map_or("project".into(), |name| name.to_string_lossy().into_owned());
    (1..)
        .map(|count| match count {
            1 => folder.clone(),
            count => format!("{folder}-{count}"),
        })
        .find(|name| texts.iter().all(|(taken, _)| taken != name))
        .expect("some count is free")
}

/// Sixteen hex digits no other project has: a hash of `repository`'s root with keys new to this
/// call.
fn new_id(repository: &Repository) -> String {
    format!("{:016x}", RandomState::new().hash_one(&repository.root))
}

#[cfg(test)]
mod tests {
    use model::Identity;

    use super::*;

    fn repository(root: &str, identity: Identity) -> Repository {
        Repository {
            root: root.into(),
            worktrees: Vec::new(),
            branches: Vec::new(),
            identity,
        }
    }

    fn file(name: &str, project: &str) -> (String, String) {
        let text = format!("theme = \"pensive-paper\"\n\n[project]\n{project}\n");
        (name.into(), text)
    }

    #[test]
    fn the_strongest_signal_wins_and_ties_go_by_name() {
        let identity = Identity {
            id: Some("7f3a".into()),
            first_commits: vec!["826ac3b".into()],
            remotes: vec!["github.com/pensive/pensive".into()],
        };
        let moved = repository("/home/you/code/pensive", identity);
        let texts = [
            file("by-path", "path = \"/home/you/code/pensive\""),
            file("by-remote", "remote = \"github.com/pensive/pensive\""),
            file("by-commit-b", "first_commit = \"826ac3b\""),
            file("by-commit-a", "first_commit = \"826ac3b\""),
        ];
        let found = |texts: &[(String, String)]| find(texts, &moved).map(|(name, _, m)| (name, m));
        assert_eq!(
            found(&texts),
            Some(("by-commit-a".into(), Match::FirstCommit))
        );
        let with_id = [texts[0].clone(), file("by-id", "id = \"7f3a\"")];
        assert_eq!(found(&with_id), Some(("by-id".into(), Match::Id)));
        assert_eq!(found(&texts[..1]), Some(("by-path".into(), Match::Path)));
    }

    #[test]
    fn a_repository_with_no_commits_is_found_by_its_path() {
        let fresh = repository("/home/you/code/new", Identity::default());
        let texts = [file("new", "path = \"/home/you/code/new\"")];
        assert_eq!(find(&texts, &fresh).map(|(_, _, m)| m), Some(Match::Path));
        let elsewhere = repository("/home/you/code/moved", Identity::default());
        assert!(find(&texts, &elsewhere).is_none());
    }

    #[test]
    fn recording_keeps_the_settings_and_the_files_id() {
        let identity = Identity {
            id: None,
            first_commits: vec!["826ac3b".into()],
            remotes: Vec::new(),
        };
        let clone = repository("/home/you/clone", identity);
        let (id, text) = recorded(
            "# Mine\ntheme = \"pensive-paper\"\n\n[project]\nid = \"7f3a\"\nremote = \"github.com/pensive/pensive\"\n",
            &clone,
        );
        assert_eq!(id, "7f3a");
        let table: toml::Table = text.parse().unwrap();
        let project = table["project"].as_table().unwrap();
        assert_eq!(project["first_commit"].as_str(), Some("826ac3b"));
        assert_eq!(
            project["remote"].as_str(),
            Some("github.com/pensive/pensive")
        );
        assert_eq!(project["path"].as_str(), Some("/home/you/clone"));
        assert!(text.contains("# Mine\ntheme = \"pensive-paper\""), "{text}");
    }

    #[test]
    fn a_new_file_takes_the_folders_name_unless_its_taken() {
        let repository = repository("/home/you/code/pensive", Identity::default());
        assert_eq!(free_name(&repository, &[]), "pensive");
        let taken = [file("pensive", ""), file("pensive-2", "")];
        assert_eq!(free_name(&repository, &taken), "pensive-3");
    }
}

//! What each of the title bar's menus lists: a few recent rows until something is typed, then
//! everything that matches, and under a rule the command that goes on from there.

use components::{IconName, PaletteEntry};
use gpui::SharedString;
use model::{Checkout, Project, WorkKind};
use theme::{Dp, dp};

use super::{
    Action, CreateBranch, Keyword,
    items::{Candidate, rank, remote_only},
    results::{Item, Query, Results, Section, kbd, section},
    worktrees,
};
use crate::{age::age, root::OpenFolder};

/// How many local branches, and how many remote ones, show before anything is typed.
const RECENT_BRANCHES: usize = 4;
/// How many projects show before anything is typed.
const RECENT_PROJECTS: usize = 8;

/// A menu the palette shows under a part of the title bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitleMenu {
    /// The projects, to show one here.
    Project,
    /// The branches of the window's project, to check one out here.
    Branch,
    /// The worktrees of the window's project, to show one here or delete it.
    Worktrees,
}

impl TitleMenu {
    pub(super) fn placeholder(self) -> &'static str {
        match self {
            Self::Project => "Search projects",
            Self::Branch => "Search branches",
            Self::Worktrees => "Search worktrees",
        }
    }

    /// Each is as wide as its rows need. A worktree's has its folder and the most marks, so
    /// its menu is as wide as the palette, whose list it is.
    pub(super) fn width(self) -> Dp {
        match self {
            Self::Project => dp(470.),
            Self::Branch => dp(460.),
            Self::Worktrees => dp(576.),
        }
    }
}

pub(super) fn results(query: &Query, menu: TitleMenu) -> Results {
    let project = query.current().and_then(|id| query.projects.project(id));
    match (menu, project) {
        (TitleMenu::Project, _) => projects(query),
        (TitleMenu::Branch, Some(project)) => branches(query, project),
        (TitleMenu::Worktrees, Some(project)) => {
            let new = Action::Narrow(Keyword::Worktree);
            listed(
                query,
                [worktrees::listed(query, project)],
                Some(command(query, "New worktree…", None, new)),
                ("worktree", "Searched branch names and folders"),
            )
        }
        (TitleMenu::Branch | TitleMenu::Worktrees, None) => Results::default(),
    }
}

/// The window's project, then the ones opened last.
fn projects(query: &Query) -> Results {
    let mut projects = query.projects.recent();
    projects.sort_by_key(|project| Some(project.id) != query.current());
    if query.text.is_empty() {
        projects.truncate(RECENT_PROJECTS);
    }
    let rows = rank(query, projects.into_iter().map(Candidate::Project));
    let open = command(query, "Open folder…", Some(&OpenFolder), Action::OpenFolder);
    listed(
        query,
        [section("Projects", rows)],
        Some(open),
        ("project", "Searched every project"),
    )
}

/// Before anything is typed: the newest few local branches no worktree has and then the base,
/// since that's the one most switched to, and the newest few remote branches with no local one.
/// Typing searches every branch and worktree of the project. A branch another worktree has shows
/// as that worktree, since Git won't check it out twice.
fn branches(query: &Query, project: &Project) -> Results {
    let work = query.projects.work().into_iter();
    let mut work: Vec<_> = work.filter(|work| work.project == project.id).collect();
    let mut remote = remote_only(&project.repository);
    remote.sort_by_key(|branch| std::cmp::Reverse(branch.last_commit));
    let name = query.text.trim();
    let typed = !name.is_empty();
    if !typed {
        let base = query.changes().and_then(|changes| changes.base.as_ref());
        let base = base.and_then(|base| work.iter().position(|work| work.name == base.branch));
        let base = base.map(|at| work.remove(at));
        let base = base.filter(|base| Some(&base.name) != query.branch());
        work.retain(|work| work.kind == WorkKind::Branch);
        work.truncate(RECENT_BRANCHES);
        work.extend(base);
        remote.truncate(RECENT_BRANCHES);
    }
    let local = rank(query, work.into_iter().map(Candidate::WorkAtPath));
    let remote = remote.into_iter();
    let remote = remote.map(|branch| Candidate::RemoteBranch(project.id, branch));
    let mut remote = section("Remote", rank(query, remote));
    let fetched = query.projects.fetched(project.id).filter(|_| !typed);
    if let (Some(remote), Some(fetched)) = (&mut remote, fetched) {
        let ago = age(query.projects.now(), fetched);
        remote.aside = Some(format!("Fetched {ago} ago").into());
    }
    let repository = &project.repository;
    let taken = repository.branches.iter().any(|it| it.name == name)
        || repository.checked_out(name).is_some();
    let command = match typed {
        false => Some(command(
            query,
            "New branch…",
            None,
            Action::Narrow(Keyword::Branch),
        )),
        true => (!taken).then(|| {
            let create = Action::CheckOut {
                project: project.id,
                checkout: Checkout::New(name.to_owned().into()),
            };
            let label = format!("Create branch {name}");
            command(query, label, Some(&CreateBranch), create)
        }),
    };
    let local = match typed {
        false => section("Local", local),
        true => section(
            &format!("Branches and worktrees in {}", project.name),
            local,
        ),
    };
    listed(
        query,
        [local, remote],
        command,
        ("branch", "Searched local and remote branches"),
    )
}

/// The sections that have rows, then `command` under a rule. With something typed that no row
/// matches, it says that no `what` does and where it `searched`.
fn listed(
    query: &Query,
    sections: impl IntoIterator<Item = Option<Section>>,
    command: Option<Item>,
    (what, searched): (&str, &str),
) -> Results {
    let mut sections: Vec<Section> = sections.into_iter().flatten().collect();
    let name = query.text.trim();
    let empty = (sections.is_empty() && !name.is_empty()).then(|| {
        (
            format!("No {what} matches \"{name}\"").into(),
            searched.into(),
        )
    });
    sections.extend(command.map(|command| Section {
        label: None,
        aside: None,
        items: vec![command],
    }));
    Results { empty, sections }
}

/// A row under the rule, naming the keys bound to `keys`.
fn command(
    query: &Query,
    name: impl Into<SharedString>,
    keys: Option<&dyn gpui::Action>,
    action: Action,
) -> Item {
    let entry = PaletteEntry::new(name).icon(IconName::Plus);
    Item {
        entry: kbd(entry, keys.and_then(|keys| query.keys(keys))),
        action,
        secondary: Action::None,
        narrow: None,
    }
}

#[cfg(test)]
mod tests {
    use std::{path::Path, sync::Arc};

    use gpui::AppContext as _;
    use model::{
        GitBackend as _, Projects, Trust,
        fixtures::{self, FakeGit, HARBOR},
    };

    use super::*;
    use crate::palette::Tab;

    const ROOT: &str = "~/code/harbor";

    /// What `menu` lists in harbor's window with `text` typed: each section's name, or none for
    /// the rule, and its rows' labels.
    fn listed(
        projects: &Projects,
        menu: TitleMenu,
        text: &str,
    ) -> Vec<(Option<String>, Vec<Action>)> {
        let results = results(&query(projects, menu, text), menu);
        let sections = results.sections.into_iter();
        let rows = |section: Section| section.items.into_iter().map(|item| item.action).collect();
        sections
            .map(|section| {
                (
                    section.label.as_ref().map(|it| it.to_string()),
                    rows(section),
                )
            })
            .collect()
    }

    fn query<'a>(projects: &'a Projects, menu: TitleMenu, text: &'a str) -> Query<'a> {
        Query {
            projects,
            shown: Some((HARBOR, Path::new(ROOT))),
            file: None,
            worktree_parent: None,
            desktop: Box::leak(Box::default()),
            tab: Tab::All,
            keyword: None,
            menu: Some(menu),
            text,
            settings: &[],
            active_days: 7,
            keymap: Box::leak(Box::default()),
            projects_folder: None,
        }
    }

    fn switch(branch: &str) -> Action {
        Action::CheckOut {
            project: HARBOR,
            checkout: Checkout::Existing(branch.to_owned().into()),
        }
    }

    fn track(remote: &str, branch: &str) -> Action {
        Action::CheckOut {
            project: HARBOR,
            checkout: Checkout::Track {
                branch: branch.to_owned().into(),
                upstream: format!("{remote}/{branch}").into(),
            },
        }
    }

    fn show(worktree: Option<&str>) -> Action {
        Action::Open {
            project: HARBOR,
            worktree: worktree.map(Into::into),
            new_window: false,
        }
    }

    #[gpui::test]
    fn the_branch_menu_opens_on_the_newest_few_local_branches_the_base_and_remote_ones(
        cx: &mut gpui::TestAppContext,
    ) {
        // Two branches started in harbor's root leave the one it was on free, with five more.
        // The sample is left merging, which Git starts no branch in.
        let git = FakeGit::with_leftovers();
        git.abort_merge(Path::new(ROOT), Trust::Trusted).unwrap();
        for branch in ["spike/one", "spike/two"] {
            let new = Checkout::New(branch.into());
            git.check_out(Path::new(ROOT), Trust::Trusted, &new)
                .unwrap();
        }
        // The base is the one the changes read in the window's worktree name.
        let projects = cx.new(|_| fixtures::trusting(Arc::new(git)));
        let read = projects.update(cx, |projects, cx| projects.read_changes(ROOT.into(), cx));
        cx.run_until_parked();
        drop(read);
        let listed = projects.read_with(cx, |projects, _| listed(projects, TitleMenu::Branch, ""));
        let (local, remote, rule) = (&listed[0], &listed[1], &listed[2]);
        assert_eq!(local.0.as_deref(), Some("Local"));
        assert_eq!(local.1.len(), RECENT_BRANCHES + 1, "{:?}", local.1);
        assert_eq!(
            local.1.last(),
            Some(&switch("master")),
            "the base isn't last"
        );
        assert!(!local.1[..RECENT_BRANCHES].contains(&switch("master")));
        assert!(
            !local.1.contains(&switch("spike/two")),
            "listed where it is"
        );
        assert_eq!(remote.0.as_deref(), Some("Remote"));
        let newest_remote = [
            track("origin", "release/1.9"),
            track("team/mirror", "feat/offline-sync"),
        ];
        assert_eq!(remote.1, newest_remote);
        assert_eq!(*rule, (None, vec![Action::Narrow(Keyword::Branch)]));
    }

    #[test]
    fn the_remote_branches_say_when_they_were_last_fetched_until_something_is_typed() {
        let projects = fixtures::leftover_projects();
        let aside = |text| {
            let results = results(
                &query(&projects, TitleMenu::Branch, text),
                TitleMenu::Branch,
            );
            let mut sections = results.sections.into_iter();
            let remote = sections.find(|it| it.label.as_deref() == Some("Remote"));
            remote.expect("a remote section").aside
        };
        assert_eq!(aside("").as_deref(), Some("Fetched 4m ago"));
        assert_eq!(aside("release"), None);
    }

    #[test]
    fn typing_in_the_branch_menu_searches_every_branch_and_shows_a_worktrees_branch_as_it() {
        let projects = fixtures::leftover_projects();
        let found = listed(&projects, TitleMenu::Branch, "fix");
        let create = Action::CheckOut {
            project: HARBOR,
            checkout: Checkout::New("fix".into()),
        };
        let matches = [
            show(Some("~/code/harbor-wt/tooltip-clip")),
            switch("fix/crash-on-resize"),
            switch("morgan/fix-locale-fallback"),
            switch("hotfix/1.8.2"),
        ];
        let heading = Some("Branches and worktrees in harbor".to_owned());
        assert_eq!(found, [(heading, matches.into()), (None, vec![create])]);
        let found = listed(&projects, TitleMenu::Branch, "release");
        let remote = (
            Some("Remote".to_owned()),
            vec![track("origin", "release/1.9")],
        );
        assert_eq!(found[0], remote);
    }

    #[test]
    fn a_name_a_branch_has_offers_no_new_branch() {
        let projects = fixtures::leftover_projects();
        for taken in ["master", "morgan/ui-scaling", "fix/tooltip-clip"] {
            let listed = listed(&projects, TitleMenu::Branch, taken);
            let rules = listed.iter().filter(|(label, _)| label.is_none()).count();
            assert_eq!(rules, 0, "offered to create {taken}");
        }
    }

    #[test]
    fn a_menu_says_when_nothing_matches_and_keeps_its_command() {
        let projects = fixtures::leftover_projects();
        let expected = [
            (
                TitleMenu::Project,
                "No project matches \"zzz\"",
                Action::OpenFolder,
            ),
            (
                TitleMenu::Worktrees,
                "No worktree matches \"zzz\"",
                Action::Narrow(Keyword::Worktree),
            ),
        ];
        for (menu, title, command) in expected {
            let results = results(&query(&projects, menu, "zzz"), menu);
            let empty = results.empty.as_ref().map(|(title, _)| title.to_string());
            assert_eq!(empty.as_deref(), Some(title));
            let actions: Vec<_> = results.into_items().map(|item| item.action).collect();
            assert_eq!(actions, [command]);
        }
    }

    #[test]
    fn the_project_menu_lists_this_windows_project_first_and_the_worktree_menu_only_worktrees() {
        let projects = fixtures::leftover_projects();
        let listed_projects = listed(&projects, TitleMenu::Project, "");
        assert_eq!(listed_projects[0].1[0], show(None));
        assert_eq!(listed_projects[1], (None, vec![Action::OpenFolder]));
        let worktrees = listed(&projects, TitleMenu::Worktrees, "");
        let names: Vec<_> = worktrees
            .iter()
            .map(|(label, _)| label.as_deref())
            .collect();
        assert_eq!(names, [Some("Worktrees in harbor"), None]);
        assert_eq!(worktrees[0].1.len(), 6);
    }
}

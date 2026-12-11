//! What the `worktree:` keyword lists: the project's worktrees, the branches a new worktree can
//! check out, and where a new branch named after the query can start.

use std::{ops::Range, path::PathBuf};

use components::{IconName, KeyHint, PaletteEntry, TrailingText};
use gpui::SharedString;
use model::{Checkout, Operation, Project, ProjectId, Worktree};

use super::{
    Action, Confirm, ConfirmSecondary, CreateBranch, DeleteRow,
    deletion::Deletion,
    items::{Candidate, ListedBranch, branch_entry, open_hints, rank, upstream_marks},
    results::{Item, Query, Results, Section, kbd, section},
};
use crate::age::age;

/// A worktree of the window's project, with its path as the row shows it.
pub(super) struct ListedWorktree<'a> {
    project: &'a Project,
    worktree: &'a Worktree,
    path: SharedString,
}

impl ListedWorktree<'_> {
    pub fn label(&self) -> &str {
        self.worktree.branch.as_deref().unwrap_or("detached")
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    /// Enter shows the worktree, as it does in every list. Its marks say what deleting it would
    /// cost: its uncommitted files, the commits only its detached head has, what its upstream
    /// lacks, and whether the base has it all.
    pub fn item(self, query: &Query, matches: Vec<Range<usize>>) -> Item {
        let (project, worktree) = (self.project.id, self.worktree);
        let main = worktree.path == self.project.repository.root;
        let icon = match main {
            true => IconName::GitBranch,
            false => IconName::FolderGit2,
        };
        let open = |new_window| Action::Open {
            project,
            worktree: (!main).then(|| worktree.path.clone()),
            new_window,
        };
        let marks = match query.shown_worktree() == Some(&worktree.path) {
            true => vec![TrailingText::new("This window")],
            false => self.marks(query),
        };
        let entry = PaletteEntry::new(self.label().to_owned())
            .icon(icon)
            .code()
            .matches(matches)
            .detail(self.path);
        let deletable = Deletion::of(query.projects, query.shown, &open(false)).is_some();
        let delete = query.hint(&DeleteRow, "Delete").filter(|_| deletable);
        let entry = marks
            .into_iter()
            .fold(entry, PaletteEntry::trailing)
            .when(age(query.projects.now(), worktree.last_change))
            .hints(open_hints(query, "Switch").into_iter().chain(delete));
        Item {
            entry,
            action: open(false),
            secondary: open(true),
            narrow: None,
        }
    }

    fn marks(&self, query: &Query) -> Vec<TrailingText> {
        let uncommitted = (self.worktree.uncommitted > 0).then(|| {
            TrailingText::new(format!("{} uncommitted", self.worktree.uncommitted))
                .color(|colors| colors.diff_modified)
        });
        let only_here = match self.worktree.commits_only_here {
            0 => None,
            1 => Some("1 commit only here".to_owned()),
            commits => Some(format!("{commits} commits only here")),
        };
        let only_here = only_here
            .map(|only_here| TrailingText::new(only_here).color(|colors| colors.diff_modified));
        let name = self.worktree.branch.as_ref();
        let mut branches = self.project.repository.branches.iter();
        let branch = name.and_then(|name| branches.find(|it| &it.name == name));
        let upstream = branch.map(|branch| upstream_marks(query, self.project.id, branch));
        let merged = name.and_then(|name| merged_mark(query, self.project.id, name));
        uncommitted
            .into_iter()
            .chain(only_here)
            .chain(upstream.into_iter().flatten())
            .chain(merged)
            .collect()
    }
}

/// A branch with no worktree, local or on a remote, and the folder its worktree would get.
pub(super) struct FreeBranch<'a> {
    project: ProjectId,
    branch: ListedBranch<'a>,
    folder: PathBuf,
}

impl FreeBranch<'_> {
    pub fn label(&self) -> &str {
        self.branch.label()
    }

    pub fn item(self, query: &Query, matches: Vec<Range<usize>>) -> Item {
        let checkout = match self.branch {
            ListedBranch::Local(branch) => Checkout::Existing(branch.name.clone()),
            ListedBranch::Remote(branch) => Checkout::Track {
                branch: branch.name().to_owned().into(),
                upstream: branch.full_name().clone(),
            },
        };
        let merged = match self.branch {
            ListedBranch::Local(branch) => merged_mark(query, self.project, &branch.name),
            ListedBranch::Remote(_) => None,
        };
        let entry = branch_entry(query, self.project, self.branch, matches)
            .detail(query.desktop.shown(&self.folder));
        let entry = merged.into_iter().fold(entry, PaletteEntry::trailing);
        add(entry, query, self.project, self.folder, checkout)
    }
}

/// A check and "Merged" once the base is known to have every commit of `branch`.
fn merged_mark(query: &Query, project: ProjectId, branch: &str) -> Option<TrailingText> {
    let unmerged = query.projects.unmerged(project)?;
    let merged = unmerged.is_merged(branch) && !unmerged.is_base(branch);
    merged.then(|| {
        TrailingText::new("Merged")
            .icon(IconName::Check)
            .color(|colors| colors.diff_added)
    })
}

pub(super) fn results(query: &Query) -> Results {
    let Some(project) = query.current().and_then(|id| query.projects.project(id)) else {
        return Results {
            empty: Some((
                "No project is open".into(),
                "Open one to see its worktrees".into(),
            )),
            sections: Vec::new(),
        };
    };
    let (local, remote) = free_branches(query, project);
    let worktrees = worktrees(query, project);
    let mut worktrees = section(
        &format!("Worktrees in {}", project.name),
        rank(query, worktrees.into_iter().map(Candidate::Worktree)),
    );
    let base = query.projects.unmerged(project.id);
    let base = base.and_then(|unmerged| unmerged.base.as_ref());
    if let Some(worktrees) = &mut worktrees {
        worktrees.aside = base.map(|base| format!("Compared with {base}").into());
    }
    let sections: Vec<Section> = [
        worktrees,
        section(
            "Branches without a worktree",
            rank(query, local.into_iter().map(Candidate::FreeBranch)),
        ),
        section(
            "Remote branches",
            rank(query, remote.into_iter().map(Candidate::FreeBranch)),
        ),
        section(
            &format!("Create worktree {}", query.text),
            create_rows(query, project),
        ),
    ]
    .into_iter()
    .flatten()
    .collect();
    Results {
        empty: sections.is_empty().then(|| nothing_listed(query)),
        sections,
    }
}

/// Why there's nothing to list: nothing matches, or the repository is bare and empty.
fn nothing_listed(query: &Query) -> (SharedString, SharedString) {
    match query.text.trim() {
        "" => (
            "No worktrees yet".into(),
            "Type a name to start a new branch in its own worktree".into(),
        ),
        name => (
            format!("No worktree or branch matches \"{name}\"").into(),
            "Searched worktrees, and local and remote branches".into(),
        ),
    }
}

/// The project's worktrees, the one this window shows first and then the newest change first. One
/// that's being deleted is left out.
fn worktrees<'a>(query: &Query, project: &'a Project) -> Vec<ListedWorktree<'a>> {
    let deleting = |worktree: &Worktree| {
        let folder = worktree.path.clone();
        (query.projects).running(&Operation::RemoveWorktree { folder })
    };
    let worktrees = project.repository.worktrees.iter();
    let mut worktrees: Vec<_> = worktrees.filter(|it| !deleting(it)).collect();
    worktrees.sort_by_key(|worktree| {
        let shown = query.shown_worktree() == Some(&worktree.path);
        (!shown, std::cmp::Reverse(worktree.last_change))
    });
    let listed = worktrees.into_iter().map(|worktree| ListedWorktree {
        project,
        worktree,
        path: query.desktop.shown(&worktree.path),
    });
    listed.collect()
}

/// The local branches no worktree has checked out, then the remote branches with no local branch
/// of their name. Of several remotes' copies of one branch, the newest is listed. A branch that's
/// being deleted is left out.
fn free_branches<'a>(
    query: &Query,
    project: &'a Project,
) -> (Vec<FreeBranch<'a>>, Vec<FreeBranch<'a>>) {
    let repository = &project.repository;
    let local_exists = |name: &str| repository.branches.iter().any(|it| it.name == name);
    let deleting = |branch: &SharedString| {
        let (root, branch) = (repository.root.clone(), branch.clone());
        (query.projects).running(&Operation::DeleteBranch { root, branch })
    };
    let free = |branch: ListedBranch<'a>| FreeBranch {
        project: project.id,
        branch,
        folder: repository.worktree_folder(branch.local_name(), query.worktree_parent),
    };
    let local = repository.branches.iter();
    let local = local
        .filter(|branch| repository.checked_out(&branch.name).is_none() && !deleting(&branch.name))
        .map(|branch| free(ListedBranch::Local(branch)));
    let mut remote: Vec<FreeBranch> = Vec::new();
    for branch in &repository.remote_branches {
        if local_exists(branch.name()) {
            continue;
        }
        let copy = remote
            .iter_mut()
            .find(|it| it.branch.local_name() == branch.name());
        match copy {
            Some(listed) if listed.branch.last_commit() < branch.last_commit => {
                *listed = free(ListedBranch::Remote(branch));
            }
            Some(_) => {}
            None => remote.push(free(ListedBranch::Remote(branch))),
        }
    }
    (local.collect(), remote)
}

/// Once the query names a branch the project doesn't have: one row starting it on the branch this
/// window shows, unless its head is detached, and one starting it from the base branch.
fn create_rows(query: &Query, project: &Project) -> Vec<Item> {
    let name = query.text.trim();
    let repository = &project.repository;
    let taken = repository.branches.iter().any(|it| it.name == name);
    if name.is_empty() || taken || repository.checked_out(name).is_some() {
        return Vec::new();
    }
    let folder = project
        .repository
        .worktree_folder(name, query.worktree_parent);
    let mut rows = Vec::new();
    if let Some(here) = query.branch() {
        let from_here = PaletteEntry::new("From this branch")
            .icon(IconName::Plus)
            .detail(here.clone());
        rows.push(add(
            kbd(from_here, query.keys(&CreateBranch)),
            query,
            project.id,
            folder.clone(),
            Checkout::New(name.to_owned().into()),
        ));
    }
    let changes = query
        .shown_worktree()
        .and_then(|it| query.projects.changes(it));
    let base = changes.and_then(|changes| {
        let remote = changes.upstream.as_ref().map(|it| it.remote.as_ref());
        let base = changes.base.as_ref()?;
        project.repository.base_start(&base.branch, remote)
    });
    if let Some(start) = base {
        let from_base = PaletteEntry::new("From the base branch")
            .icon(IconName::Plus)
            .detail(start.clone());
        let checkout = Checkout::NewFrom {
            branch: name.to_owned().into(),
            start,
        };
        rows.push(add(from_base, query, project.id, folder, checkout));
    }
    rows
}

/// A row adding a worktree at `folder` that checks out `checkout`, here or in a new window. A
/// local branch's row also names the keys that delete the branch.
fn add(
    entry: PaletteEntry,
    query: &Query,
    project: ProjectId,
    folder: PathBuf,
    checkout: Checkout,
) -> Item {
    let action = |new_window| Action::AddWorktree {
        project,
        folder: folder.clone(),
        checkout: checkout.clone(),
        new_window,
    };
    let deletable = Deletion::of(query.projects, query.shown, &action(false)).is_some();
    let hints: [Option<KeyHint>; 3] = [
        query.hint(&Confirm, "Create"),
        query.hint(&ConfirmSecondary, "New window"),
        query.hint(&DeleteRow, "Delete").filter(|_| deletable),
    ];
    Item {
        entry: entry.hints(hints.into_iter().flatten()),
        action: action(false),
        secondary: action(true),
        narrow: None,
    }
}

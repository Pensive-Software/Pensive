//! What the `worktree:` keyword lists: the branches a new worktree can check out, and where a new
//! branch named after the query can start.

use std::{ops::Range, path::PathBuf};

use components::{IconName, KeyHint, PaletteEntry};
use gpui::SharedString;
use model::{Branch, Checkout, Project, ProjectId};

use super::{
    Action, Confirm, ConfirmSecondary, CreateBranch,
    items::{Candidate, rank},
    results::{Item, Query, Results, Section, kbd, section},
};
use crate::age::age;

/// A branch with no worktree, local or on a remote, and the folder its worktree would get.
pub(super) struct FreeBranch<'a> {
    project: ProjectId,
    branch: &'a Branch,
    /// The local branch it checks out, which a remote branch makes.
    local: &'a str,
    remote: bool,
    folder: PathBuf,
}

impl FreeBranch<'_> {
    pub fn label(&self) -> &str {
        &self.branch.name
    }

    pub fn item(self, query: &Query, matches: Vec<Range<usize>>) -> Item {
        let checkout = match self.remote {
            true => Checkout::NewFrom {
                branch: self.local.to_owned().into(),
                start: self.branch.name.clone(),
            },
            false => Checkout::Existing(self.branch.name.clone()),
        };
        let icon = match self.remote {
            true => IconName::Cloud,
            false => IconName::GitBranch,
        };
        let entry = PaletteEntry::new(self.branch.name.clone())
            .icon(icon)
            .code()
            .matches(matches)
            .detail(query.desktop.shown(&self.folder))
            .when(age(query.projects.now(), self.branch.last_commit))
            .hints(create_hints(query));
        add(entry, self.project, self.folder, checkout)
    }
}

pub(super) fn results(query: &Query) -> Results {
    let Some(project) = query.current().and_then(|id| query.projects.project(id)) else {
        return Results {
            empty: Some((
                "No project is open".into(),
                "Open one to add a worktree to it".into(),
            )),
            sections: Vec::new(),
        };
    };
    let (local, remote) = free_branches(query, project);
    let sections: Vec<Section> = [
        section(
            &format!("Branches without a worktree in {}", project.name),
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
        empty: sections.is_empty().then(|| nothing_to_add(query, project)),
        sections,
    }
}

/// Why there's nothing to list: every branch has a worktree, or the one typed has one already.
fn nothing_to_add(query: &Query, project: &Project) -> (SharedString, SharedString) {
    let name = query.text.trim();
    match project.repository.checked_out(name) {
        _ if name.is_empty() => (
            "Every branch has a worktree".into(),
            "Type a name to start a new branch in its own worktree".into(),
        ),
        Some(worktree) => (
            format!("{name} is checked out at {}", query.desktop.shown(worktree)).into(),
            "A branch can only be checked out in one worktree".into(),
        ),
        None => (
            format!("No branch matches \"{name}\"").into(),
            "Searched local and remote branches".into(),
        ),
    }
}

/// The local branches no worktree has checked out, then the remote branches with no local branch
/// of their name. Of several remotes' copies of one branch, the newest is listed.
fn free_branches<'a>(
    query: &Query,
    project: &'a Project,
) -> (Vec<FreeBranch<'a>>, Vec<FreeBranch<'a>>) {
    let repository = &project.repository;
    let local_exists = |name: &str| repository.branches.iter().any(|it| it.name == name);
    let free = |branch: &'a Branch, local: &'a str, remote| FreeBranch {
        project: project.id,
        branch,
        local,
        remote,
        folder: repository.worktree_folder(local, query.worktree_parent),
    };
    let local = repository.branches.iter();
    let local = local
        .filter(|branch| repository.checked_out(&branch.name).is_none())
        .map(|branch| free(branch, &branch.name, false));
    let mut remote: Vec<FreeBranch> = Vec::new();
    for branch in &repository.remote_branches {
        let Some(local) = repository.local_name(&branch.name) else {
            continue;
        };
        if local_exists(local) {
            continue;
        }
        match remote.iter_mut().find(|listed| listed.local == local) {
            Some(listed) if listed.branch.last_commit < branch.last_commit => {
                *listed = free(branch, local, true);
            }
            Some(_) => {}
            None => remote.push(free(branch, local, true)),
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
            .detail(here.clone())
            .hints(create_hints(query));
        rows.push(add(
            kbd(from_here, query.keys(&CreateBranch)),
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
            .detail(start.clone())
            .hints(create_hints(query));
        let checkout = Checkout::NewFrom {
            branch: name.to_owned().into(),
            start,
        };
        rows.push(add(from_base, project.id, folder, checkout));
    }
    rows
}

/// A row adding a worktree at `folder` that checks out `checkout`, here or in a new window.
fn add(entry: PaletteEntry, project: ProjectId, folder: PathBuf, checkout: Checkout) -> Item {
    let action = |new_window| Action::AddWorktree {
        project,
        folder: folder.clone(),
        checkout: checkout.clone(),
        new_window,
    };
    Item {
        entry,
        action: action(false),
        secondary: action(true),
        narrow: None,
    }
}

fn create_hints(query: &Query) -> Vec<KeyHint> {
    [
        query.hint(&Confirm, "Create and open"),
        query.hint(&ConfirmSecondary, "In a new window"),
    ]
    .into_iter()
    .flatten()
    .collect()
}

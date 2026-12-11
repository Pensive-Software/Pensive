//! Turns projects, settings and work into palette rows, and ranks them against the query.

use std::{ops::Range, path::PathBuf, time::SystemTime};

use components::{IconName, KeyHint, Leading, PaletteEntry, TrailingText};
use gpui::SharedString;
use model::{
    Branch, Checkout, Project, ProjectId, RemoteBranch, Repository, Stash, Tracking, Work, WorkKind,
};
use settings::ControlState;

use crate::{age::age, fuzzy::Fuzzy, project::StashVerb};

use super::{
    Action, Confirm, ConfirmSecondary, Keyword,
    commands::Command,
    merges::MergeFrom,
    results::{Item, Query, SettingRow, kbd},
    worktrees::{FreeBranch, ListedWorktree},
};

/// Something the query can match, turned into a row once its matches are known.
pub(super) enum Candidate<'a> {
    Project(&'a Project),
    /// Work, with its project name as the detail.
    WorkInProject(Work),
    /// Work, with its worktree path as the detail.
    WorkAtPath(Work),
    Command(Command),
    Setting(&'a SettingRow),
    /// A worktree of the window's project, with its path as the detail.
    Worktree(ListedWorktree<'a>),
    /// A branch a new worktree can check out.
    FreeBranch(FreeBranch<'a>),
    /// A remote branch of the project, to check out in the worktree the window shows.
    RemoteBranch(ProjectId, &'a RemoteBranch),
    /// A branch to merge into the window's.
    MergeFrom(MergeFrom<'a>),
    /// A stash made on the branch the window shows.
    StashHere(&'a Stash),
    /// A stash made on another branch, which shows as its detail.
    StashElsewhere(&'a Stash),
}

impl Candidate<'_> {
    fn label(&self) -> &str {
        match self {
            Self::Project(project) => &project.name,
            Self::WorkInProject(work) | Self::WorkAtPath(work) => &work.name,
            Self::Command(command) => &command.name,
            Self::Setting(row) => row.setting.name(),
            Self::Worktree(worktree) => worktree.label(),
            Self::FreeBranch(branch) => branch.label(),
            Self::RemoteBranch(_, branch) => branch.full_name(),
            Self::MergeFrom(branch) => branch.label(),
            Self::StashHere(stash) | Self::StashElsewhere(stash) => &stash.message,
        }
    }

    /// What the row shows beside its label that a search finds too, though only the label's
    /// matches are highlighted.
    fn detail(&self) -> Option<&str> {
        match self {
            Self::StashElsewhere(stash) => stash.branch.as_deref(),
            Self::Worktree(worktree) => Some(worktree.path()),
            _ => None,
        }
    }

    fn item(self, query: &Query, matches: Vec<Range<usize>>) -> Item {
        match self {
            Self::Project(project) => project_item(query, project, matches),
            Self::WorkInProject(work) => {
                let project = query
                    .projects
                    .project(work.project)
                    .map(|project| project.name.clone());
                work_item(query, work, project, matches)
            }
            Self::WorkAtPath(work) => {
                let path = match &work.kind {
                    WorkKind::Linked(path) => Some(path.display().to_string().into()),
                    WorkKind::Main | WorkKind::Branch => None,
                };
                work_item(query, work, path, matches)
            }
            Self::Command(command) => {
                let entry = PaletteEntry::new(command.name)
                    .icon(command.icon)
                    .matches(matches);
                let entry = kbd(entry, command.kbd);
                Item {
                    entry,
                    action: command.action,
                    secondary: Action::None,
                    narrow: None,
                }
            }
            Self::Setting(row) => setting_item(query, row, matches),
            Self::Worktree(worktree) => worktree.item(query, matches),
            Self::FreeBranch(branch) => branch.item(query, matches),
            Self::RemoteBranch(project, branch) => {
                let branch = ListedBranch::Remote(branch);
                Item {
                    entry: branch_entry(query, project, branch, matches),
                    action: Action::CheckOut {
                        project,
                        checkout: branch.checkout(),
                    },
                    secondary: Action::None,
                    narrow: None,
                }
            }
            Self::MergeFrom(branch) => branch.item(query, matches),
            Self::StashHere(stash) => stash_item(query, stash, None, matches),
            Self::StashElsewhere(stash) => {
                let branch = stash.branch.clone().unwrap_or("no branch".into());
                stash_item(query, stash, Some(branch), matches)
            }
        }
    }
}

/// Every candidate in order when the query is empty, otherwise the matches, best first.
pub(super) fn rank<'a>(
    query: &Query,
    candidates: impl IntoIterator<Item = Candidate<'a>>,
) -> Vec<Item> {
    if query.text.is_empty() {
        return candidates
            .into_iter()
            .map(|candidate| candidate.item(query, Vec::new()))
            .collect();
    }
    let mut fuzzy = Fuzzy::new(query.text);
    let mut matched: Vec<_> = candidates
        .into_iter()
        .filter_map(|candidate| {
            let (score, ranges) = fuzzy.score(candidate.label()).or_else(|| {
                let (score, _) = fuzzy.score(candidate.detail()?)?;
                Some((score, Vec::new()))
            })?;
            Some((score, candidate, ranges))
        })
        .collect();
    matched.sort_by_key(|(score, _, _)| std::cmp::Reverse(*score));
    matched
        .into_iter()
        .map(|(_, candidate, ranges)| candidate.item(query, ranges))
        .collect()
}

/// A local or remote branch a row offers.
#[derive(Clone, Copy)]
pub(super) enum ListedBranch<'a> {
    Local(&'a Branch),
    Remote(&'a RemoteBranch),
}

impl<'a> ListedBranch<'a> {
    /// What the row shows and the query matches: a remote branch's full name.
    pub fn label(self) -> &'a SharedString {
        match self {
            Self::Local(branch) => &branch.name,
            Self::Remote(branch) => branch.full_name(),
        }
    }

    /// The name a local branch of it has.
    pub fn local_name(self) -> &'a str {
        match self {
            Self::Local(branch) => &branch.name,
            Self::Remote(branch) => branch.name(),
        }
    }

    pub fn last_commit(self) -> SystemTime {
        match self {
            Self::Local(branch) => branch.last_commit,
            Self::Remote(branch) => branch.last_commit,
        }
    }

    /// How it's checked out: a remote branch as a new local one that tracks it.
    pub fn checkout(self) -> Checkout {
        match self {
            Self::Local(branch) => Checkout::Existing(branch.name.clone()),
            Self::Remote(branch) => Checkout::Track {
                branch: branch.name().to_owned().into(),
                upstream: branch.full_name().clone(),
            },
        }
    }
}

/// The remote branches with no local branch of their name. Of several remotes' copies of one
/// branch, the newest is listed.
pub(super) fn remote_only(repository: &Repository) -> Vec<&RemoteBranch> {
    let local_exists = |name: &str| repository.branches.iter().any(|it| it.name == name);
    let mut remote: Vec<&RemoteBranch> = Vec::new();
    for branch in &repository.remote_branches {
        if local_exists(branch.name()) {
            continue;
        }
        match remote.iter_mut().find(|it| it.name() == branch.name()) {
            Some(listed) if listed.last_commit < branch.last_commit => *listed = branch,
            Some(_) => {}
            None => remote.push(branch),
        }
    }
    remote
}

/// A local or remote branch of `project`, with its last commit's age. A local one also says how
/// it compares with its upstream.
pub(super) fn branch_entry(
    query: &Query,
    project: ProjectId,
    branch: ListedBranch,
    matches: Vec<Range<usize>>,
) -> PaletteEntry {
    let (icon, marks) = match branch {
        ListedBranch::Local(local) => (IconName::GitBranch, upstream_marks(query, project, local)),
        ListedBranch::Remote(_) => (IconName::Cloud, Vec::new()),
    };
    let entry = PaletteEntry::new(branch.label().clone())
        .icon(icon)
        .code()
        .matches(matches);
    marks
        .into_iter()
        .fold(entry, PaletteEntry::trailing)
        .when(age(query.projects.now(), branch.last_commit()))
}

/// What a local branch's row says beside its age: the commits its upstream lacks and the ones it
/// lacks, with the Push and Pull buttons' arrows, or why there's nothing to compare. A branch with
/// no upstream is only called unpushed when no remote has a branch of its name, and a repository
/// with no remote branches says nothing at all.
pub(super) fn upstream_marks(
    query: &Query,
    project: ProjectId,
    branch: &Branch,
) -> Vec<TrailingText> {
    match branch.upstream {
        Some(Tracking::Counts { ahead, behind }) => {
            let behind = (behind > 0).then(|| {
                TrailingText::new(behind.to_string())
                    .icon(IconName::ArrowDownToLine)
                    .color(|colors| colors.accent_fg)
            });
            let ahead = (ahead > 0).then(|| {
                TrailingText::new(ahead.to_string())
                    .icon(IconName::ArrowUpFromLine)
                    .color(|colors| colors.diff_added)
            });
            behind.into_iter().chain(ahead).collect()
        }
        Some(Tracking::Gone) => vec![TrailingText::new("Remote deleted")],
        None => {
            let Some(project) = query.projects.project(project) else {
                return Vec::new();
            };
            let remote = &project.repository.remote_branches;
            let published = remote.iter().any(|it| it.name() == branch.name.as_ref());
            match published || remote.is_empty() {
                true => Vec::new(),
                false => vec![TrailingText::new("Not pushed")],
            }
        }
    }
}

pub(super) fn open_hints(query: &Query, verb: &str) -> Vec<KeyHint> {
    [
        query.hint(&Confirm, verb.to_string()),
        query.hint(&ConfirmSecondary, "New window"),
    ]
    .into_iter()
    .flatten()
    .collect()
}

pub(super) fn project_item(query: &Query, project: &Project, matches: Vec<Range<usize>>) -> Item {
    let when = if query.current() == Some(project.id) {
        "This window".into()
    } else {
        age(query.projects.now(), project.last_opened)
    };
    let mut entry = PaletteEntry::new(project.name.clone())
        .leading(Leading::Tile(project.initial()))
        .matches(matches)
        .detail(project.repository.root.display().to_string())
        .when(when)
        .hints(open_hints(query, "Open"));
    if let Some(branch) = query.projects.current_branch(project.id) {
        entry = entry.trailing(
            TrailingText::new(branch.clone())
                .code()
                .color(|colors| colors.text_muted),
        );
    }
    Item {
        entry,
        action: Action::Open {
            project: project.id,
            worktree: None,
            new_window: false,
        },
        secondary: Action::Open {
            project: project.id,
            worktree: None,
            new_window: true,
        },
        narrow: Some(Keyword::Project(Some(project.id))),
    }
}

/// Enter pops the stash, Ctrl Enter applies it, and Ctrl Backspace drops it.
fn stash_item(
    query: &Query,
    stash: &Stash,
    branch: Option<SharedString>,
    matches: Vec<Range<usize>>,
) -> Item {
    let hints = [
        query.hint(&Confirm, "Pop"),
        query.hint(&ConfirmSecondary, "Apply"),
    ];
    let mut entry = PaletteEntry::new(stash.message.clone())
        .icon(IconName::Archive)
        .matches(matches)
        .when(age(query.projects.now(), stash.made))
        .hints(hints.into_iter().flatten());
    if let Some(branch) = branch {
        entry = entry.detail(branch);
    }
    Item {
        entry,
        action: Action::Stashed(StashVerb::Pop, stash.sha.clone()),
        secondary: Action::Stashed(StashVerb::Apply, stash.sha.clone()),
        narrow: None,
    }
}

/// A setting. The palette adds its control as it draws the row, since it keeps the control's
/// menu.
fn setting_item(query: &Query, row: &SettingRow, matches: Vec<Range<usize>>) -> Item {
    let setting = row.setting;
    let id = setting.key();
    let hint = match &row.state {
        ControlState::Toggle(_) => query.hint(&Confirm, "Toggle"),
        ControlState::Folder { .. } => query.hint(&Confirm, "Choose"),
        // The arrows name a pair of bindings, so they stay as drawn.
        _ => Some(KeyHint::new("←→", "Change")),
    };
    let show = query.hint(&ConfirmSecondary, "Show in Settings");
    Item {
        entry: PaletteEntry::new(setting.name())
            .description(setting.description())
            .matches(matches)
            .hints(hint.into_iter().chain(show)),
        action: Action::Step(id),
        secondary: Action::ShowSetting(id),
        narrow: None,
    }
}

/// Switching to a branch checks it out, and switching to a worktree shows it. Only a worktree
/// opens in a new window, since a branch isn't checked out anywhere to show.
fn work_item(
    query: &Query,
    work: Work,
    detail: Option<SharedString>,
    matches: Vec<Range<usize>>,
) -> Item {
    let open = |worktree: Option<PathBuf>, new_window| Action::Open {
        project: work.project,
        worktree,
        new_window,
    };
    let (icon, action, secondary, hints) = match &work.kind {
        WorkKind::Branch => (
            IconName::GitBranch,
            Action::CheckOut {
                project: work.project,
                checkout: Checkout::Existing(work.name.clone()),
            },
            Action::None,
            query.hint(&Confirm, "Switch").into_iter().collect(),
        ),
        WorkKind::Main => (
            IconName::GitBranch,
            open(None, false),
            open(None, true),
            open_hints(query, "Switch"),
        ),
        WorkKind::Linked(path) => (
            IconName::FolderGit2,
            open(Some(path.clone()), false),
            open(Some(path.clone()), true),
            open_hints(query, "Switch"),
        ),
    };
    let project = query.projects.project(work.project);
    let branches = project.into_iter().flat_map(|it| &it.repository.branches);
    let branch = branches.into_iter().find(|it| it.name == work.name);
    let marks = branch.map(|branch| upstream_marks(query, work.project, branch));
    let entry = PaletteEntry::new(work.name)
        .icon(icon)
        .code()
        .matches(matches);
    let mut entry = marks
        .into_iter()
        .flatten()
        .fold(entry, PaletteEntry::trailing)
        .when(age(query.projects.now(), work.last_change))
        .hints(hints);
    if let Some(detail) = detail {
        entry = entry.detail(detail);
    }
    Item {
        entry,
        action,
        secondary,
        narrow: None,
    }
}

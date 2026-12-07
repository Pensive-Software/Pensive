//! Turns projects, settings and work into palette rows, and ranks them against the query.

use std::ops::Range;

use components::{IconName, KeyHint, Leading, PaletteEntry, TrailingText};
use gpui::SharedString;
use model::{Branch, Checkout, Project, Work, WorkKind};
use settings::ControlState;

use crate::{age::age, fuzzy::Fuzzy, setting_control::setting_control};

use super::{
    Action, Confirm, ConfirmSecondary, Keyword,
    commands::Command,
    merges::MergeFrom,
    results::{Item, Query, SettingRow, kbd},
    worktrees::FreeBranch,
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
    /// A branch a new worktree can check out.
    FreeBranch(FreeBranch<'a>),
    /// A branch to merge into the window's.
    MergeFrom(MergeFrom<'a>),
}

impl Candidate<'_> {
    fn label(&self) -> &str {
        match self {
            Self::Project(project) => &project.name,
            Self::WorkInProject(work) | Self::WorkAtPath(work) => &work.name,
            Self::Command(command) => &command.name,
            Self::Setting(row) => row.setting.name(),
            Self::FreeBranch(branch) => branch.label(),
            Self::MergeFrom(branch) => branch.label(),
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
            Self::FreeBranch(branch) => branch.item(query, matches),
            Self::MergeFrom(branch) => branch.item(query, matches),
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
            let (score, ranges) = fuzzy.score(candidate.label())?;
            Some((score, candidate, ranges))
        })
        .collect();
    matched.sort_by_key(|(score, _, _)| std::cmp::Reverse(*score));
    matched
        .into_iter()
        .map(|(_, candidate, ranges)| candidate.item(query, ranges))
        .collect()
}

/// A local or remote branch, with its last commit's age.
pub(super) fn branch_entry(
    query: &Query,
    branch: &Branch,
    remote: bool,
    matches: Vec<Range<usize>>,
) -> PaletteEntry {
    let icon = match remote {
        true => IconName::Cloud,
        false => IconName::GitBranch,
    };
    PaletteEntry::new(branch.name.clone())
        .icon(icon)
        .code()
        .matches(matches)
        .when(age(query.projects.now(), branch.last_commit))
}

fn open_hints(query: &Query, verb: &str) -> Vec<KeyHint> {
    [
        query.hint(&Confirm, verb.to_string()),
        query.hint(&ConfirmSecondary, "New window"),
    ]
    .into_iter()
    .flatten()
    .collect()
}

pub(super) fn project_item(query: &Query, project: &Project, matches: Vec<Range<usize>>) -> Item {
    let when = if query.current == Some(project.id) {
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

/// A setting with its control. Clicking the control changes the setting too.
fn setting_item(query: &Query, row: &SettingRow, matches: Vec<Range<usize>>) -> Item {
    let setting = row.setting;
    let id = setting.key();
    let control = setting_control(setting, &row.state, row.shown, row.scope);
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
            .control(control)
            .hints(hint.into_iter().chain(show)),
        action: Action::Step(id),
        secondary: Action::ShowSetting(id),
        narrow: None,
    }
}

/// Switching to a branch checks it out, and switching to a worktree shows it.
fn work_item(
    query: &Query,
    work: Work,
    detail: Option<SharedString>,
    matches: Vec<Range<usize>>,
) -> Item {
    let icon = match work.kind {
        WorkKind::Linked(_) => IconName::FolderGit2,
        WorkKind::Main | WorkKind::Branch => IconName::GitBranch,
    };
    let mut entry = PaletteEntry::new(work.name.clone())
        .icon(icon)
        .code()
        .matches(matches)
        .when(age(query.projects.now(), work.last_change))
        .hints(open_hints(query, "Switch"));
    if let Some(detail) = detail {
        entry = entry.detail(detail);
    }
    let worktree = match &work.kind {
        WorkKind::Linked(path) => Some(path.clone()),
        WorkKind::Main | WorkKind::Branch => None,
    };
    let action = match work.kind {
        WorkKind::Branch => Action::CheckOut {
            project: work.project,
            checkout: Checkout::Existing(work.name),
        },
        WorkKind::Main | WorkKind::Linked(_) => Action::Open {
            project: work.project,
            worktree: worktree.clone(),
            new_window: false,
        },
    };
    Item {
        entry,
        action,
        secondary: Action::Open {
            project: work.project,
            worktree,
            new_window: true,
        },
        narrow: None,
    }
}

//! What the `merge:` keyword lists: the local and remote branches to merge into the branch
//! this window shows.

use std::ops::Range;

use gpui::SharedString;
use model::{Project, ProjectId};

use super::{
    Action, Confirm,
    items::{Candidate, ListedBranch, branch_entry, rank},
    results::{Item, Query, Results, Section, section},
};

/// A branch to merge in.
pub(super) struct MergeFrom<'a> {
    project: ProjectId,
    branch: ListedBranch<'a>,
}

impl MergeFrom<'_> {
    pub fn label(&self) -> &str {
        self.branch.label()
    }

    pub fn item(self, query: &Query, matches: Vec<Range<usize>>) -> Item {
        let entry = branch_entry(query, self.project, self.branch, matches)
            .hints(query.hint(&Confirm, "Merge"));
        Item {
            entry,
            action: Action::Merge {
                project: self.project,
                branch: self.branch.label().clone(),
            },
            secondary: Action::None,
            narrow: None,
        }
    }
}

pub(super) fn results<'a>(query: &Query<'a>) -> Results {
    let Some(project) = query.current().and_then(|id| query.projects.project(id)) else {
        return Results::default();
    };
    let into = query.branch();
    let from = |branches: Vec<ListedBranch<'a>>| {
        let candidates = branches.into_iter().map(|branch| {
            Candidate::MergeFrom(MergeFrom {
                project: project.id,
                branch,
            })
        });
        rank(query, candidates)
    };
    let repository = &project.repository;
    let local = repository.branches.iter();
    let local = local.filter(|branch| Some(&branch.name) != into);
    let remote = repository.remote_branches.iter();
    let mut sections: Vec<Section> = [
        section("Branches", from(local.map(ListedBranch::Local).collect())),
        section(
            "Remote branches",
            from(remote.map(ListedBranch::Remote).collect()),
        ),
    ]
    .into_iter()
    .flatten()
    .collect();
    if let (Some(first), Some(into)) = (sections.first_mut(), into) {
        first.aside = Some(format!("Into {into}").into());
    }
    Results {
        empty: sections.is_empty().then(|| no_branches(query, project)),
        sections,
    }
}

fn no_branches(query: &Query, project: &Project) -> (SharedString, SharedString) {
    match query.text.is_empty() {
        true => (
            format!("{} has no other branch", project.name).into(),
            "Merge needs a branch to bring in".into(),
        ),
        false => (
            format!("No branch matches \"{}\"", query.text).into(),
            "Searched local and remote branches".into(),
        ),
    }
}

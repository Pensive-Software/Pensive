//! What the `merge:` keyword lists: the local and remote branches to merge into the branch
//! this window shows.

use std::ops::Range;

use gpui::SharedString;
use model::{Branch, Project, ProjectId};

use super::{
    Action, Confirm,
    items::{Candidate, branch_entry, rank},
    results::{Item, Query, Results, Section, section},
};

/// A branch to merge in.
pub(super) struct MergeFrom<'a> {
    project: ProjectId,
    branch: &'a Branch,
    remote: bool,
}

impl MergeFrom<'_> {
    pub fn label(&self) -> &str {
        &self.branch.name
    }

    pub fn item(self, query: &Query, matches: Vec<Range<usize>>) -> Item {
        let entry = branch_entry(query, self.branch, self.remote, matches)
            .hints(query.hint(&Confirm, "Merge"));
        Item {
            entry,
            action: Action::Merge {
                project: self.project,
                branch: self.branch.name.clone(),
            },
            secondary: Action::None,
            narrow: None,
        }
    }
}

pub(super) fn results(query: &Query) -> Results {
    let Some(project) = query.current().and_then(|id| query.projects.project(id)) else {
        return Results::default();
    };
    let into = query.branch();
    let from = |branches: &[Branch], remote| {
        let branches = branches.iter().filter(|branch| Some(&branch.name) != into);
        let candidates = branches.map(|branch| {
            Candidate::MergeFrom(MergeFrom {
                project: project.id,
                branch,
                remote,
            })
        });
        rank(query, candidates)
    };
    let mut sections: Vec<Section> = [
        section("Branches", from(&project.repository.branches, false)),
        section(
            "Remote branches",
            from(&project.repository.remote_branches, true),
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

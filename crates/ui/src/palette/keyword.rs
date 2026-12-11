//! The palette's keywords, and the prefix, chip and placeholder each one shows.

use components::PaletteChip;
use model::{ProjectId, Projects};
use strum::EnumCount;

/// A keyword narrowing the results. While one is set, no tab is selected.
#[derive(Clone, Debug, PartialEq, Eq, EnumCount)]
pub enum Keyword {
    /// One project's branches and worktrees, or the project list until one is picked.
    Project(Option<ProjectId>),
    /// Branches and worktrees in every project.
    Branch,
    /// Every setting, each with its control.
    Setting,
    /// The worktrees of this window's project, and the branches to check out in a new one.
    Worktree,
    /// Local and remote branches to merge into the branch this window shows.
    Merge,
    /// The repository's stashes, this branch's first.
    Stash,
    /// A repository to clone, from the URL typed after it.
    Clone,
    /// A new repository, named by what's typed after it.
    New,
    /// The line of the editor's file whose number is typed after it.
    Line,
}

struct Definition {
    /// Typed at the start of the query to set the keyword, and its chip's label.
    prefix: &'static str,
    placeholder: &'static str,
    /// Whether a row that narrows to the keyword keeps what's typed, to search with it.
    keeps_query: bool,
}

impl Keyword {
    /// Each keyword as its prefix sets it, one per variant.
    pub(super) const TYPED: [Keyword; Keyword::COUNT] = [
        Keyword::Project(None),
        Keyword::Branch,
        Keyword::Setting,
        Keyword::Worktree,
        Keyword::Merge,
        Keyword::Stash,
        Keyword::Clone,
        Keyword::New,
        Keyword::Line,
    ];

    fn definition(&self) -> Definition {
        match self {
            Keyword::Project(project) => Definition {
                prefix: "project:",
                placeholder: match project {
                    Some(_) => "Filter branches and worktrees",
                    None => "Search projects",
                },
                keeps_query: true,
            },
            Keyword::Branch => Definition {
                prefix: "branch:",
                placeholder: "Search branches and worktrees",
                keeps_query: true,
            },
            Keyword::Setting => Definition {
                prefix: "setting:",
                placeholder: "Search settings",
                keeps_query: false,
            },
            Keyword::Worktree => Definition {
                prefix: "worktree:",
                placeholder: "Branch name",
                keeps_query: false,
            },
            Keyword::Merge => Definition {
                prefix: "merge:",
                placeholder: "Search branches to merge in",
                keeps_query: false,
            },
            Keyword::Stash => Definition {
                prefix: "stash:",
                placeholder: "Search stashes",
                keeps_query: false,
            },
            Keyword::Clone => Definition {
                prefix: "clone:",
                placeholder: "Paste a clone URL",
                keeps_query: false,
            },
            Keyword::New => Definition {
                prefix: "new:",
                placeholder: "Name the repository",
                keeps_query: false,
            },
            Keyword::Line => Definition {
                prefix: "line:",
                placeholder: "Line number",
                keeps_query: false,
            },
        }
    }

    pub(super) fn prefix(&self) -> &'static str {
        self.definition().prefix
    }

    pub(super) fn placeholder(&self) -> &'static str {
        self.definition().placeholder
    }

    pub(super) fn keeps_query(&self) -> bool {
        self.definition().keeps_query
    }

    /// The chip in the query field, which names the picked project after `project:`.
    pub(super) fn chip(&self, projects: &Projects) -> PaletteChip {
        let chip = PaletteChip::new(self.prefix()).removable();
        match self {
            Keyword::Project(Some(id)) => {
                let name = projects.project(*id).map(|project| project.name.clone());
                chip.value(name.unwrap_or_default())
            }
            _ => chip,
        }
    }
}

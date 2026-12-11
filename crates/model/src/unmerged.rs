//! What a repository's base branch lacks of each local branch, and whether a delete may lose work.

use std::collections::HashMap;

use gpui::SharedString;

/// The commits each local branch has that the base branch lacks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Unmerged {
    /// The base branch, or `None` when the repository has none to compare with.
    pub base: Option<SharedString>,
    /// How many commits each branch has that the base lacks. A merged branch isn't listed.
    pub commits: HashMap<SharedString, usize>,
}

impl Unmerged {
    /// Whether the base has every commit of `branch`, so deleting the branch loses none. Never
    /// true without a base to compare with.
    pub fn is_merged(&self, branch: &str) -> bool {
        self.base.is_some() && !self.commits.contains_key(branch)
    }

    pub fn is_base(&self, branch: &str) -> bool {
        self.base.as_deref() == Some(branch)
    }
}

/// Whether a delete may lose work Git keeps no other copy of: a worktree's uncommitted files, or
/// a branch's commits the base lacks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Loss {
    Refuse,
    Accept,
}

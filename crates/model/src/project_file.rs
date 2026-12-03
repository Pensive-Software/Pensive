//! What a project shares in `.pensive/project.toml`: its run configurations, as `[[run]]` tables,
//! and the branch its work starts from.

use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use crate::{GitBackend, Version};

/// Where a project keeps its own settings, relative to its root.
pub const PROJECT_FILE: &str = ".pensive/project.toml";

/// A command the Run button can start, under the name its picker shows.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct RunConfig {
    pub name: String,
    pub command: String,
}

/// The parts of a project file this crate reads. Other tables are left for their readers.
#[derive(Debug, Default, Deserialize)]
pub struct ProjectFile {
    /// In the order the file lists them.
    #[serde(default)]
    pub run: Vec<RunConfig>,
    /// The branch the project's work starts from, so a branch's own commits are the ones since
    /// it. It's a branch's name, without its remote. Unset, Pensive guesses.
    pub base_branch: Option<String>,
}

impl ProjectFile {
    pub fn parse(text: &str) -> Result<Self> {
        Ok(toml::from_str(text)?)
    }

    /// The base branch the project file in the worktree at `worktree` names, if it has one.
    pub(crate) fn base_branch_in(git: &dyn GitBackend, worktree: &Path) -> Result<Option<String>> {
        Ok(match git.read_file(worktree, Path::new(PROJECT_FILE))? {
            Version::Text(text) => Self::parse(&text)?
                .base_branch
                .filter(|name| !name.is_empty()),
            Version::Missing | Version::Binary => None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_each_run_table_in_order_and_ignores_other_tables() {
        let text = r#"
            icon = "logo.svg"

            [[run]]
            name = "pensive"
            command = "cargo run"

            [[run]]
            name = "mocks"
            command = "cargo mocks"
        "#;
        let names: Vec<String> = ProjectFile::parse(text)
            .unwrap()
            .run
            .into_iter()
            .map(|config| config.name)
            .collect();
        assert_eq!(names, ["pensive", "mocks"]);
    }

    #[test]
    fn a_file_without_run_tables_has_none() {
        let file = ProjectFile::parse("icon = \"logo.svg\"\n").unwrap();
        assert!(file.run.is_empty());
    }

    #[test]
    fn a_run_table_without_a_command_is_an_error() {
        assert!(ProjectFile::parse("[[run]]\nname = \"pensive\"\n").is_err());
    }
}

//! A `RecentBackend` that keeps the projects in memory instead of in a file.

use std::sync::Mutex;

use anyhow::Result;

use crate::{RecentBackend, RecentProject};

/// It has no folders to check, so it never leaves out a project whose root is gone.
#[derive(Debug, Default)]
pub struct FakeRecent {
    projects: Mutex<Vec<RecentProject>>,
}

impl FakeRecent {
    /// Remembering `projects`, as a launch before wrote them.
    pub fn new(projects: Vec<RecentProject>) -> Self {
        let fake = Self::default();
        fake.write(&projects).unwrap();
        fake
    }
}

impl RecentBackend for FakeRecent {
    fn read(&self) -> Result<Vec<RecentProject>> {
        Ok(self.projects.lock().unwrap().clone())
    }

    fn write(&self, projects: &[RecentProject]) -> Result<()> {
        let mut sorted = projects.to_vec();
        sorted.sort_by_key(|project| std::cmp::Reverse(project.opened));
        *self.projects.lock().unwrap() = sorted;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::contract;

    #[test]
    fn keeps_the_recent_contract() {
        contract::recent(&FakeRecent::default(), ["/a".as_ref(), "/b".as_ref()]);
    }
}

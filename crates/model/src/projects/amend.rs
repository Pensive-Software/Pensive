//! Changing the branch's newest commit: amending it, with a while to undo that, and taking it
//! back off the branch.

use std::path::Path;

use anyhow::Result;
use gpui::{Context, SharedString, Task};

use super::{GitWork, Operation, Projects, UNDO_FOR};
use crate::{Changes, Failure};

/// An amend that can still be undone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Amended {
    /// The commit the amend made.
    pub commit: SharedString,
    /// The one it replaced, which Undo puts back.
    pub replaced: SharedString,
}

/// An amend and the timer that ends it, which is none while something holds it.
pub(super) struct Pending {
    amended: Amended,
    _expiry: Option<Task<()>>,
}

impl Projects {
    /// The amend in `worktree` that can still be undone, if any.
    pub fn amended(&self, worktree: &Path) -> Option<&Amended> {
        let pending = self.worktree_state(worktree)?.amended.as_ref()?;
        Some(&pending.amended)
    }

    /// Ends the offer to undo an amend in `worktree` once `changes` no longer start with the
    /// commit it made, since undoing it then would take other commits with it.
    pub(super) fn forget_stale_amend(&mut self, worktree: &Path, changes: &Changes) {
        let Some(state) = self.worktrees.get_mut(worktree) else {
            return;
        };
        let newest = changes.commits.first().map(|commit| &commit.sha);
        let made = state.amended.as_ref().map(|it| &it.amended.commit);
        if made.is_some() && made != newest {
            state.amended = None;
        }
    }

    /// Replaces the newest commit in `worktree` with one that also takes what's staged, under
    /// `message`, and offers the old one back for [`UNDO_FOR`]. It runs as a commit, so a
    /// second one is refused meanwhile and the Commit button says how it went.
    pub fn amend(
        &mut self,
        worktree: &Path,
        message: String,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        let amend = self.run(
            Operation::git(worktree, GitWork::Commit),
            |this, failure, cx| {
                this.write(worktree, failure, cx, move |git, worktree, trust| {
                    git.amend(worktree, trust, &message)
                })
            },
            |_| None,
            cx,
        );
        let worktree = worktree.to_path_buf();
        cx.spawn(async move |this, cx| {
            let replaced: SharedString = amend.await?.into();
            this.update(cx, |this, cx| {
                let newest = this.changes(&worktree).and_then(|it| it.commits.first());
                let Some(commit) = newest.map(|commit| commit.sha.clone()) else {
                    return;
                };
                let expiry = this.expire_amended(&worktree, cx);
                this.worktree_state_mut(&worktree).amended = Some(Pending {
                    amended: Amended { commit, replaced },
                    _expiry: Some(expiry),
                });
                cx.notify();
            })
        })
    }

    /// Puts back the commit the amend in `worktree` replaced, with what the amend took staged
    /// again. Does nothing once the amend can't be undone.
    pub fn undo_amend(&mut self, worktree: &Path, cx: &mut Context<Self>) -> Task<Result<()>> {
        let pending = self.worktrees.get_mut(worktree);
        let Some(pending) = pending.and_then(|state| state.amended.take()) else {
            return Task::ready(Ok(()));
        };
        cx.notify();
        let replaced = pending.amended.replaced;
        let failure = Failure::from("Couldn't undo the amend");
        self.write(worktree, failure, cx, move |git, worktree, trust| {
            git.undo_amend(worktree, trust, &replaced)
        })
    }

    /// Keeps the amend in `worktree` from ending while `held`, as while the pointer is on its
    /// Undo, and starts its time over once it's let go.
    pub fn hold_amended(&mut self, worktree: &Path, held: bool, cx: &mut Context<Self>) {
        let expiry = (!held).then(|| self.expire_amended(worktree, cx));
        let pending = self.worktrees.get_mut(worktree);
        if let Some(pending) = pending.and_then(|state| state.amended.as_mut()) {
            pending._expiry = expiry;
        }
    }

    /// Ends the offer to undo the amend in `worktree` once [`UNDO_FOR`] passes. Dropping the
    /// task keeps it.
    fn expire_amended(&mut self, worktree: &Path, cx: &mut Context<Self>) -> Task<()> {
        let worktree = worktree.to_path_buf();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(UNDO_FOR).await;
            this.update(cx, |this, cx| {
                if let Some(state) = this.worktrees.get_mut(&worktree) {
                    state.amended = None;
                    cx.notify();
                }
            })
            .ok();
        })
    }

    /// Takes the newest commit in `worktree` off its branch and leaves its changes staged. A
    /// failure toasts, since no control shows it.
    pub fn undo_commit(&mut self, worktree: &Path, cx: &mut Context<Self>) -> Task<Result<()>> {
        let failure = Failure::from("Couldn't undo the commit");
        self.write(worktree, failure, cx, |git, worktree, trust| {
            git.undo_commit(worktree, trust)
        })
    }

    /// Shows the newest commit in `worktree` as just amended, in place of the commit `replaced`,
    /// with no end to it, for a mock.
    #[cfg(any(test, feature = "fixtures"))]
    pub fn show_amended(&mut self, worktree: &Path, replaced: &str) {
        let changes = self.changes(worktree).expect("the changes are read");
        let commit = changes.commits[0].sha.clone();
        self.worktree_state_mut(worktree).amended = Some(Pending {
            amended: Amended {
                commit,
                replaced: replaced.to_owned().into(),
            },
            _expiry: None,
        });
    }
}

#[cfg(test)]
mod tests {
    use std::{path::PathBuf, sync::Arc, time::Duration};

    use gpui::{AppContext as _, Entity, TestAppContext};

    use super::*;
    use crate::{
        Commit, Staging,
        fixtures::{self, FakeGit},
    };

    async fn read(cx: &mut TestAppContext) -> (Entity<Projects>, PathBuf) {
        let projects = cx.new(|_| fixtures::trusting(Arc::new(FakeGit::default())));
        let root = PathBuf::from(fixtures::TARKKA_ROOT);
        projects
            .update(cx, |projects, cx| projects.read_changes(root.clone(), cx))
            .await
            .unwrap();
        (projects, root)
    }

    fn newest(projects: &Entity<Projects>, root: &Path, cx: &mut TestAppContext) -> Commit {
        projects.read_with(cx, |projects, _| {
            projects.changes(root).unwrap().commits[0].clone()
        })
    }

    fn staged(projects: &Entity<Projects>, root: &Path, cx: &mut TestAppContext) -> Vec<PathBuf> {
        projects.read_with(cx, |projects, _| {
            let files = projects.changes(root).unwrap().uncommitted.iter();
            let staged = files.filter(|file| file.staging() != Staging::Unstaged);
            staged.map(|file| file.path.clone()).collect()
        })
    }

    #[gpui::test]
    async fn an_amend_takes_whats_staged_and_undo_puts_the_old_commit_back(
        cx: &mut TestAppContext,
    ) {
        let (projects, root) = read(cx).await;
        let (old, was_staged) = (newest(&projects, &root, cx), staged(&projects, &root, cx));
        assert!(!was_staged.is_empty(), "the sample has nothing staged");

        let amend = projects.update(cx, |projects, cx| {
            projects.amend(&root, "A better title".into(), cx)
        });
        amend.await.unwrap();
        let amended = newest(&projects, &root, cx);
        assert_eq!(amended.title, "A better title");
        assert_ne!(amended.sha, old.sha);
        let offered = projects.read_with(cx, |projects, _| projects.amended(&root).cloned());
        let offered = offered.expect("the amend can't be undone");
        assert_eq!(
            (offered.commit, offered.replaced),
            (amended.sha, old.sha.clone())
        );

        let undo = projects.update(cx, |projects, cx| projects.undo_amend(&root, cx));
        undo.await.unwrap();
        let back = newest(&projects, &root, cx);
        assert_eq!((back.sha, back.title), (old.sha, old.title));
        assert_eq!(staged(&projects, &root, cx), was_staged);
        projects.read_with(cx, |projects, _| assert_eq!(projects.amended(&root), None));
    }

    #[gpui::test]
    async fn an_amend_cant_be_undone_after_eight_seconds_or_another_commit(
        cx: &mut TestAppContext,
    ) {
        let (projects, root) = read(cx).await;
        let offered = |cx: &mut TestAppContext| {
            projects.read_with(cx, |projects, _| projects.amended(&root).is_some())
        };
        let amend = |cx: &mut TestAppContext| {
            projects.update(cx, |projects, cx| {
                projects.amend(&root, "Amended".into(), cx)
            })
        };
        let wait = |seconds: u64, cx: &mut TestAppContext| {
            cx.executor().advance_clock(Duration::from_secs(seconds));
            cx.run_until_parked();
        };

        amend(cx).await.unwrap();
        wait(7, cx);
        projects.update(cx, |projects, cx| projects.hold_amended(&root, true, cx));
        wait(60, cx);
        assert!(offered(cx), "it ended while held");
        projects.update(cx, |projects, cx| projects.hold_amended(&root, false, cx));
        wait(8, cx);
        assert!(!offered(cx));

        // A commit on top of the amended one would go too if the amend were undone.
        amend(cx).await.unwrap();
        assert!(offered(cx));
        let unstaged = projects.read_with(cx, |projects, _| {
            let files = &projects.changes(&root).unwrap().uncommitted;
            files[0].path.clone()
        });
        projects.update(cx, |projects, cx| {
            projects.set_staged(&root, &unstaged, true, cx)
        });
        let commit = projects.update(cx, |projects, cx| projects.commit(&root, "Next".into(), cx));
        commit.await.unwrap();
        assert!(!offered(cx));
    }

    #[gpui::test]
    async fn undoing_a_commit_leaves_its_files_staged(cx: &mut TestAppContext) {
        let (projects, root) = read(cx).await;
        let (old, was_staged) = (newest(&projects, &root, cx), staged(&projects, &root, cx));
        let undo = projects.update(cx, |projects, cx| projects.undo_commit(&root, cx));
        undo.await.unwrap();
        assert_ne!(newest(&projects, &root, cx).sha, old.sha);
        let now_staged = staged(&projects, &root, cx);
        for file in old.files.iter() {
            assert!(now_staged.contains(&file.path), "{}", file.path.display());
        }
        assert!(was_staged.iter().all(|path| now_staged.contains(path)));
    }
}

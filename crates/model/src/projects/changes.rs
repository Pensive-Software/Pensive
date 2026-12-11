//! Reading each worktree's changes against its project's base branch. Only the newest read is kept.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::Result;
use gpui::{Context, SharedString, Task};

use super::{ProjectId, Projects, WorktreeState};
use crate::{
    Changes, Load, Notice, Notices, Origin, PROJECT_FILE, ProjectFile, Severity, Source, Ticket,
};

/// One read of a worktree's changes. Only the latest one's result is kept.
pub(super) enum ChangesRead {}

impl WorktreeState {
    fn finish_read(&mut self, ticket: Ticket<ChangesRead>, read: Load<Changes>) -> bool {
        let replaced = self.reads.current() != ticket;
        let failed_again =
            matches!(read, Load::Failed(_)) && matches!(self.changes, Some(Load::Ready(_)));
        if replaced || failed_again {
            return false;
        }
        self.changes = Some(read.map(Arc::new));
        true
    }
}

impl Projects {
    /// The changes in the worktree at `worktree`, once read. They're shared, so a view can keep
    /// them without copying every file and commit.
    pub fn changes(&self, worktree: &Path) -> Option<&Arc<Changes>> {
        self.changes_load(worktree).and_then(Load::ready)
    }

    /// How reading the changes in the worktree at `worktree` went, or none before a read starts.
    pub fn changes_load(&self, worktree: &Path) -> Option<&Load<Arc<Changes>>> {
        self.worktree_state(worktree)?.changes.as_ref()
    }

    /// Reads `project`'s changes against `base` from now on, over the base branch its project
    /// file names, or against that again for `None`. Changes already read, or being read, are
    /// read again.
    pub fn set_base_branch(
        &mut self,
        project: ProjectId,
        base: Option<SharedString>,
        cx: &mut Context<Self>,
    ) {
        let base = base.filter(|base| !base.is_empty());
        let chosen = &mut self.project_state_mut(project).chosen_base;
        if *chosen == base {
            return;
        }
        *chosen = base;
        self.reread_unmerged(project, cx);
        let worktrees = self.project(project).into_iter().flat_map(|project| {
            let worktrees = project.repository.worktrees.iter();
            worktrees.map(|worktree| worktree.path.clone())
        });
        // A read still running would finish against the old base.
        let read: Vec<_> = worktrees
            .filter(|path| {
                self.worktree_state(path)
                    .is_some_and(|state| state.changes.is_some())
            })
            .collect();
        for worktree in read {
            self.read_changes(worktree, cx).detach();
        }
    }

    /// The project with a worktree at `worktree`.
    pub(super) fn project_at(&self, worktree: &Path) -> Option<ProjectId> {
        let project = self.projects.iter().find(|project| {
            let worktrees = &project.repository.worktrees;
            worktrees.iter().any(|it| it.path == worktree)
        });
        project.map(|project| project.id)
    }

    /// Reads the changes in the worktree at `worktree` off the UI thread, replacing what's
    /// cached, against the base branch picked for its project, else the one its project file
    /// names. Until the first read succeeds they're loading, and a failure keeps why. After that,
    /// the last changes read stay while another read runs, and when it fails, since its notice
    /// says so. Open uncommitted files are read again too, since they may have changed. A commit's
    /// files never change. Reads can finish in any order, so one that finishes after a newer one
    /// started is dropped.
    pub fn read_changes(&mut self, worktree: PathBuf, cx: &mut Context<Self>) -> Task<Result<()>> {
        let ticket = self.start_read(&worktree);
        if self.changes(&worktree).is_none() {
            self.worktree_state_mut(&worktree).changes = Some(Load::Loading);
            cx.notify();
        }
        let earlier = self
            .worktree_state(&worktree)
            .map_or(0, |state| state.earlier);
        let chosen = self
            .project_at(&worktree)
            .and_then(|project| self.project_state(project)?.chosen_base.clone());
        let read = self.call_git(
            &worktree,
            "Couldn't read changes",
            move |git, path, trust| {
                let named = match chosen {
                    Some(chosen) => Ok(Some(chosen.to_string())),
                    None => ProjectFile::base_branch_in(git, path),
                };
                let base = named.as_ref().ok().cloned().flatten();
                let changes = git.changes(path, trust, earlier, base.as_deref())?;
                Ok((changes, named.err()))
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            let (read, result) = match read.await {
                Ok((changes, unread)) => {
                    if let Some(error) = unread {
                        let title = format!("Couldn't read the base branch in {PROJECT_FILE}");
                        let mut notice = Notice::failed(title, Origin::Config, &error);
                        // The changes were still read, against a guess.
                        notice.severity = Severity::Warning;
                        cx.update(|cx| Notices::post(notice, cx));
                    }
                    (Load::Ready(changes), Ok(()))
                }
                Err(error) => (Load::failed(&error), Err(error)),
            };
            this.update(cx, |this, cx| {
                // Every read finds it again, so only a change warns.
                let notice = read.ready().and_then(|changes| {
                    let before = this.changes(&worktree).map(|it| it.unknown_base.clone());
                    unknown_base_notice(changes)
                        .filter(|_| before.as_ref() != Some(&changes.unknown_base))
                });
                if this.finish_read(&worktree, ticket, read) {
                    if let Some(notice) = notice {
                        Notices::post(notice, cx);
                    }
                    if result.is_ok() {
                        let uncommitted = |source: &Source| *source == Source::Uncommitted;
                        this.refresh_documents(&worktree, uncommitted, cx);
                    }
                    cx.notify();
                }
            })?;
            result
        })
    }

    /// Reads the changes in the worktree at `worktree` with `count` of the base's commits from
    /// where the branch started, from now on. They're read again only when that's more than
    /// before: with fewer, the extra ones stay until the next read.
    pub fn set_earlier(&mut self, worktree: PathBuf, count: usize, cx: &mut Context<Self>) {
        if self.want_earlier(worktree.clone(), count) && self.changes(&worktree).is_some() {
            // A failure leaves the earlier commits as they were, and is reported.
            self.read_changes(worktree, cx).detach();
        }
    }

    /// Notes that reads of `worktree` want `count` earlier commits, and returns whether that's
    /// more than before.
    pub(crate) fn want_earlier(&mut self, worktree: PathBuf, count: usize) -> bool {
        let before = std::mem::replace(&mut self.worktree_state_mut(&worktree).earlier, count);
        count > before
    }

    fn start_read(&mut self, worktree: &Path) -> Ticket<ChangesRead> {
        self.worktree_state_mut(worktree).reads.advance()
    }

    /// Caches what read `ticket` found, unless a newer read started since, or it failed after
    /// changes were read. Returns whether it did.
    fn finish_read(
        &mut self,
        worktree: &Path,
        ticket: Ticket<ChangesRead>,
        mut read: Load<Changes>,
    ) -> bool {
        if let Load::Ready(changes) = &mut read {
            self.hide_discarded(changes);
            self.forget_stale_amend(worktree, changes);
        }
        self.worktrees
            .get_mut(worktree)
            .is_some_and(|state| state.finish_read(ticket, read))
    }

    #[cfg(any(test, feature = "fixtures"))]
    pub(crate) fn insert_changes(&mut self, worktree: PathBuf, changes: Load<Changes>) {
        self.worktree_state_mut(&worktree).changes = Some(changes.map(Arc::new));
    }
}

/// A warning that the base branch the project names isn't in the repository, so `changes` were
/// read against a guess.
fn unknown_base_notice(changes: &Changes) -> Option<Notice> {
    let name = changes.unknown_base.as_ref()?;
    Some(Notice {
        severity: Severity::Warning,
        origin: Origin::Config,
        title: format!("Base branch {name} isn't in this repository").into(),
        detail: changes
            .base
            .as_ref()
            .map(|base| format!("Changes are compared with {} instead", base.branch).into()),
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use gpui::{AppContext as _, TestAppContext};

    use super::*;
    use crate::{
        GitBackend as _, Staging,
        fixtures::{self, FailingRead, FakeGit},
    };

    #[test]
    fn a_read_that_finishes_after_a_newer_one_started_is_dropped() {
        let mut projects = Projects::new(Arc::new(FakeGit::default()));
        let root = Path::new(fixtures::TARKKA_ROOT);
        let oldest = projects.start_read(root);
        let older = projects.start_read(root);
        let newer = projects.start_read(root);
        let mut staged = fixtures::changes();
        staged.set_all_staged(true);

        let failed = Load::Failed("fatal: unable to read tree".into());
        assert!(!projects.finish_read(root, oldest, failed));
        assert!(projects.changes_load(root).is_none());
        assert!(projects.finish_read(root, newer, Load::Ready(staged)));
        let unstaged = Load::Ready(fixtures::changes());
        assert!(!projects.finish_read(root, older, unstaged));
        let cached = projects.changes(root).unwrap();
        assert_eq!(cached.staging(), Staging::Staged);
    }

    #[test]
    fn a_read_that_fails_after_changes_were_read_keeps_them() {
        let mut projects = Projects::new(Arc::new(FakeGit::default()));
        let root = Path::new(fixtures::TARKKA_ROOT);
        let first = projects.start_read(root);
        assert!(projects.finish_read(root, first, Load::Ready(fixtures::changes())));

        let again = projects.start_read(root);
        let failed = Load::Failed("fatal: index file corrupt".into());
        assert!(!projects.finish_read(root, again, failed));
        assert!(matches!(projects.changes_load(root), Some(Load::Ready(_))));
    }

    #[gpui::test]
    async fn a_failed_read_says_why_and_reading_again_loads(cx: &mut TestAppContext) {
        let git = Arc::new(FakeGit::failing(FailingRead::Changes));
        let projects = cx.new(|_| Projects::new(git.clone()));
        let root = PathBuf::from(fixtures::TARKKA_ROOT);
        let read = |cx: &mut TestAppContext| {
            projects.update(cx, |projects, cx| projects.read_changes(root.clone(), cx))
        };
        let load = |cx: &mut TestAppContext| {
            projects.read_with(cx, |projects, _| projects.changes_load(&root).cloned())
        };

        let first = read(cx);
        assert!(matches!(load(cx), Some(Load::Loading)));
        assert!(first.await.is_err());
        let Some(Load::Failed(why)) = load(cx) else {
            panic!("the failed read isn't kept");
        };
        assert!(why.contains("unable to read tree"), "{why}");

        git.fail(None);
        let again = read(cx);
        assert!(matches!(load(cx), Some(Load::Loading)));
        again.await.unwrap();
        assert!(matches!(load(cx), Some(Load::Ready(_))));
    }

    #[gpui::test]
    async fn asking_for_more_earlier_commits_reads_again_but_fewer_doesnt(cx: &mut TestAppContext) {
        let projects = cx.new(|_| Projects::new(Arc::new(FakeGit::default())));
        let root = PathBuf::from(fixtures::TARKKA_ROOT);
        let earlier = |count, cx: &mut TestAppContext| {
            projects.update(cx, |projects, cx| {
                projects.set_earlier(root.clone(), count, cx)
            });
            cx.run_until_parked();
            projects.read_with(cx, |projects, _| {
                projects.changes(&root).map(|changes| changes.earlier.len())
            })
        };
        assert_eq!(earlier(2, cx), None, "nothing reads before the changes do");
        let read = projects.update(cx, |projects, cx| projects.read_changes(root.clone(), cx));
        read.await.unwrap();
        assert_eq!(earlier(2, cx), Some(2));
        let all = earlier(usize::MAX, cx).unwrap();
        assert!(all > 2);
        assert_eq!(earlier(2, cx), Some(all));
    }

    #[gpui::test]
    async fn changes_are_read_against_the_base_the_project_file_names_and_warns_once_when_it_lacks_it(
        cx: &mut TestAppContext,
    ) {
        let git = Arc::new(FakeGit::default());
        let projects = cx.new(|_| Projects::new(git.clone()));
        let root = PathBuf::from(fixtures::TARKKA_ROOT);
        let open = projects.update(cx, |projects, cx| projects.open(root.clone(), cx));
        open.await.unwrap();
        let read = |base: &str, cx: &mut TestAppContext| {
            let file = format!("base_branch = \"{base}\"\n");
            git.write_file(&root, Path::new(PROJECT_FILE), &file)
                .unwrap();
            projects.update(cx, |projects, cx| {
                projects.read_changes(root.clone(), cx).detach();
            });
            cx.run_until_parked();
            projects.read_with(cx, |projects, _| {
                let base = projects.changes(&root).unwrap().base.clone();
                base.map(|base| base.branch.to_string())
            })
        };
        let warnings = |cx: &mut TestAppContext| {
            cx.update(|cx| {
                let notices = Notices::global(cx);
                let held = notices.read(cx).held();
                held.iter().map(|held| held.count).collect::<Vec<_>>()
            })
        };
        assert_eq!(
            read("feat/command-palette", cx),
            None,
            "checked out, so it's the base"
        );
        assert!(warnings(cx).is_empty());
        assert_eq!(read("no-such-branch", cx).as_deref(), Some("master"));
        read("no-such-branch", cx);
        assert_eq!(
            warnings(cx),
            [1],
            "a read that finds it again doesn't warn again"
        );
    }

    #[gpui::test]
    async fn a_project_file_that_doesnt_parse_warns_and_changes_still_read(
        cx: &mut TestAppContext,
    ) {
        let git = Arc::new(FakeGit::default());
        let projects = cx.new(|_| Projects::new(git.clone()));
        let root = PathBuf::from(fixtures::TARKKA_ROOT);
        git.write_file(&root, Path::new(PROJECT_FILE), "base_branch = dev\n")
            .unwrap();
        let read = projects.update(cx, |projects, cx| projects.read_changes(root.clone(), cx));
        read.await.unwrap();
        projects.read_with(cx, |projects, _| {
            let base = projects.changes(&root).unwrap().base.as_ref().unwrap();
            assert_eq!(base.branch, "master");
        });
        cx.update(|cx| {
            let notices = Notices::global(cx);
            let held = notices.read(cx).held();
            let held: Vec<_> = held
                .iter()
                .map(|held| (held.notice.severity, held.notice.origin))
                .collect();
            assert_eq!(held, [(Severity::Warning, Origin::Config)]);
        });
    }

    #[gpui::test]
    async fn a_base_picked_while_the_first_read_runs_is_read_against(cx: &mut TestAppContext) {
        let projects = cx.new(|_| Projects::new(Arc::new(FakeGit::default())));
        let root = PathBuf::from(fixtures::TARKKA_ROOT);
        let open = projects.update(cx, |projects, cx| projects.open(root.clone(), cx));
        let project = open.await.unwrap();
        projects.update(cx, |projects, cx| {
            projects.read_changes(root.clone(), cx).detach();
            // Checked out in the root, so it has no base of its own.
            projects.set_base_branch(project, Some("feat/command-palette".into()), cx);
        });
        cx.run_until_parked();
        projects.read_with(cx, |projects, _| {
            assert!(projects.changes(&root).unwrap().base.is_none());
        });
    }
}

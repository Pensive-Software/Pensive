//! How `Projects` remembers the worktrees shown, and opens those projects again at launch.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::Result;
use futures::channel::oneshot;
use gpui::{Context, Task};

use super::{ProjectId, Projects};
use crate::{Backend, Origin, RecentBackend, RecentProject, queue::Queue};

/// How many projects are remembered.
const KEPT: usize = 20;

/// The projects remembered, most recent first, and where they're kept.
pub(super) struct Recent {
    backend: Backend<dyn RecentBackend>,
    projects: Vec<RecentProject>,
    /// Saves of the list, one at a time, so an older list never lands last.
    writes: Queue,
}

impl Recent {
    /// Puts `project` first, in place of the one at its root, and saves the list.
    fn remember(&mut self, project: RecentProject, cx: &mut Context<Projects>) {
        self.projects.retain(|known| known.root != project.root);
        self.projects.insert(0, project);
        self.projects.truncate(KEPT);
        self.save(cx);
    }

    fn forget(&mut self, root: &Path, cx: &mut Context<Projects>) {
        self.projects.retain(|known| known.root != root);
        self.save(cx);
    }

    /// Adds the projects read at launch after those remembered since.
    fn restore(&mut self, read: Vec<RecentProject>) {
        for project in read {
            if self.projects.iter().all(|known| known.root != project.root) {
                self.projects.push(project);
            }
        }
        self.projects.truncate(KEPT);
    }

    fn save(&mut self, cx: &mut Context<Projects>) {
        let (backend, projects) = (self.backend.clone(), self.projects.clone());
        self.writes.push(
            async move |_, cx| {
                let write = cx.update(|cx| {
                    backend.call(
                        "Couldn't remember the projects opened",
                        move |backend| backend.write(&projects),
                        cx,
                    )
                });
                // The backend reports a failure.
                write.await.ok();
            },
            cx,
        );
    }
}

/// What launch opens: a path from the command line, or a project remembered.
enum Reopen {
    Path(PathBuf),
    Remembered(RecentProject),
}

impl Projects {
    /// Remembers each worktree shown from now on through `backend`, when there is one, and opens
    /// each of `paths` and then each project remembered, one at a time. Resolves to the worktree
    /// the first window shows as soon as one opens: the first path's, or else the one last shown.
    /// `None` when nothing opens.
    pub fn launch(
        &mut self,
        backend: Option<Arc<dyn RecentBackend>>,
        paths: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) -> Task<Option<(ProjectId, PathBuf)>> {
        let read = backend.map(|backend| {
            let backend = Backend::new(backend, Origin::Config);
            let read = backend.call(
                "Couldn't read the projects opened before",
                |backend| backend.read(),
                cx,
            );
            self.recent = Some(Recent {
                backend,
                projects: Vec::new(),
                writes: Queue::default(),
            });
            read
        });
        let (shown, first) = oneshot::channel();
        cx.spawn(async move |this, cx| {
            let remembered = match read {
                Some(read) => read.await.unwrap_or_default(),
                None => Vec::new(),
            };
            let restored = this.update(cx, |this, _| {
                if let Some(recent) = &mut this.recent {
                    recent.restore(remembered.clone());
                }
            });
            if restored.is_err() {
                return;
            }
            let mut shown = Some(shown);
            let reopens = paths
                .into_iter()
                .map(Reopen::Path)
                .chain(remembered.into_iter().map(Reopen::Remembered));
            for reopen in reopens {
                let Ok(opening) = this.update(cx, |this, cx| this.reopen(reopen, cx)) else {
                    return;
                };
                if let Ok(opened) = opening.await
                    && let Some(shown) = shown.take()
                {
                    shown.send(Some(opened)).ok();
                }
            }
            if let Some(shown) = shown {
                shown.send(None).ok();
            }
        })
        .detach();
        cx.background_executor()
            .spawn(async move { first.await.ok().flatten() })
    }

    /// Notes that a window now shows `project`'s `worktree`, so it's the most recently opened and
    /// the next launch shows it.
    pub fn shown(&mut self, project: ProjectId, worktree: PathBuf, cx: &mut Context<Self>) {
        let now = self.now();
        let Some(known) = self.projects.iter_mut().find(|known| known.id == project) else {
            return;
        };
        known.last_opened = now;
        let root = known.repository.root.clone();
        self.remember(
            RecentProject {
                root,
                worktree,
                opened: now,
            },
            cx,
        );
        cx.notify();
    }

    pub(super) fn remember(&mut self, project: RecentProject, cx: &mut Context<Self>) {
        if let Some(recent) = &mut self.recent {
            recent.remember(project, cx);
        }
    }

    /// Opens `reopen`, resolving to its project and the worktree to show.
    fn reopen(
        &mut self,
        reopen: Reopen,
        cx: &mut Context<Self>,
    ) -> Task<Result<(ProjectId, PathBuf)>> {
        match reopen {
            Reopen::Path(path) => {
                let open = self.open(path.clone(), cx);
                cx.spawn(async move |this, cx| {
                    let project = open.await?;
                    this.read_with(cx, |this, _| (project, this.worktree_for(project, &path)))
                })
            }
            Reopen::Remembered(remembered) => self.reopen_remembered(remembered, cx),
        }
    }

    /// Reads the repository at `remembered`'s root and adds it as opened when it last was. Its
    /// worktree shows, or the root when that worktree is gone. One that won't read is forgotten.
    fn reopen_remembered(
        &mut self,
        remembered: RecentProject,
        cx: &mut Context<Self>,
    ) -> Task<Result<(ProjectId, PathBuf)>> {
        let RecentProject {
            root,
            worktree,
            opened,
        } = remembered;
        if let Some(known) = self
            .projects
            .iter()
            .find(|known| known.repository.root == root)
        {
            return Task::ready(Ok((known.id, self.worktree_for(known.id, &worktree))));
        }
        let title = format!("Couldn't open {}", root.display());
        let trust = self.trust(&root);
        let read = self.git.call(
            title,
            {
                let root = root.clone();
                move |git| git.repository(&root, trust)
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            let repository = match read.await {
                Ok(repository) => repository,
                Err(error) => {
                    this.update(cx, |this, cx| {
                        if let Some(recent) = &mut this.recent {
                            recent.forget(&root, cx);
                        }
                    })?;
                    return Err(error);
                }
            };
            this.update(cx, |this, cx| {
                let project = this.add(repository, opened);
                cx.notify();
                (project, this.worktree_for(project, &worktree))
            })
        })
    }

    /// `project`'s worktree that holds `path`, or its root when none does.
    pub(super) fn worktree_for(&self, project: ProjectId, path: &Path) -> PathBuf {
        self.project(project).map_or_else(
            || path.to_path_buf(),
            |known| known.repository.worktree_containing(path).to_path_buf(),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use gpui::{AppContext as _, Entity, TestAppContext};

    use super::*;
    use crate::fixtures::{FakeGit, FakeRecent};

    fn remembered(root: &str, worktree: &str, seconds: u64) -> RecentProject {
        RecentProject {
            root: root.into(),
            worktree: worktree.into(),
            opened: SystemTime::UNIX_EPOCH + Duration::from_secs(seconds),
        }
    }

    /// Launches with `paths` and `recent`, resolving to the projects and what the window shows,
    /// once every project has opened.
    async fn launch(
        recent: &Arc<FakeRecent>,
        paths: &[&str],
        cx: &mut TestAppContext,
    ) -> (Entity<Projects>, Option<(ProjectId, PathBuf)>) {
        let projects = cx.new(|_| Projects::new(Arc::new(FakeGit::default())));
        let paths = paths.iter().map(PathBuf::from).collect();
        let shown = projects
            .update(cx, |projects, cx| {
                projects.launch(Some(recent.clone()), paths, cx)
            })
            .await;
        cx.run_until_parked();
        (projects, shown)
    }

    fn id(projects: &Entity<Projects>, root: &str, cx: &mut TestAppContext) -> ProjectId {
        projects.read_with(cx, |projects, _| {
            let root = Path::new(root);
            projects
                .projects
                .iter()
                .find(|project| project.repository.root == root)
                .unwrap()
                .id
        })
    }

    fn roots(recent: &FakeRecent) -> Vec<PathBuf> {
        recent
            .read()
            .unwrap()
            .into_iter()
            .map(|project| project.root)
            .collect()
    }

    #[gpui::test]
    async fn a_path_shows_first_and_the_projects_remembered_open_after_it(cx: &mut TestAppContext) {
        let worktree = "~/code/harbor-wt/tooltip-clip";
        let recent = Arc::new(FakeRecent::new(vec![remembered(
            "~/code/harbor",
            worktree,
            200,
        )]));
        let path = "~/code/lantern-wt/thumbnail-manifest";
        let (projects, shown) = launch(&recent, &[path], cx).await;
        let lantern = id(&projects, "~/code/lantern", cx);
        assert_eq!(shown, Some((lantern, path.into())));
        let harbor = id(&projects, "~/code/harbor", cx);
        projects.read_with(cx, |projects, _| {
            let opened = projects.project(harbor).unwrap().last_opened;
            assert_eq!(opened, SystemTime::UNIX_EPOCH + Duration::from_secs(200));
        });
        assert_eq!(
            roots(&recent),
            [PathBuf::from("~/code/lantern"), "~/code/harbor".into()]
        );
    }

    #[gpui::test]
    async fn without_paths_the_worktree_last_shown_shows(cx: &mut TestAppContext) {
        let worktree = "~/code/harbor-wt/tooltip-clip";
        let recent = Arc::new(FakeRecent::new(vec![
            remembered("~/Projects/pensive", "~/Projects/pensive", 100),
            remembered("~/code/harbor", worktree, 200),
        ]));
        let (projects, shown) = launch(&recent, &[], cx).await;
        let harbor = id(&projects, "~/code/harbor", cx);
        assert_eq!(shown, Some((harbor, worktree.into())));
        projects.read_with(cx, |projects, _| assert_eq!(projects.projects.len(), 2));
    }

    #[gpui::test]
    async fn a_worktree_that_is_gone_shows_its_root(cx: &mut TestAppContext) {
        let recent = Arc::new(FakeRecent::new(vec![remembered(
            "~/code/harbor",
            "~/code/harbor-wt/deleted",
            100,
        )]));
        let (projects, shown) = launch(&recent, &[], cx).await;
        let harbor = id(&projects, "~/code/harbor", cx);
        assert_eq!(shown, Some((harbor, "~/code/harbor".into())));
    }

    #[gpui::test]
    async fn a_project_that_wont_open_is_forgotten_and_the_next_shows(cx: &mut TestAppContext) {
        let recent = Arc::new(FakeRecent::new(vec![
            remembered("~/nowhere", "~/nowhere", 300),
            remembered("~/code/harbor", "~/code/harbor", 200),
        ]));
        let (projects, shown) = launch(&recent, &[], cx).await;
        let harbor = id(&projects, "~/code/harbor", cx);
        assert_eq!(shown, Some((harbor, "~/code/harbor".into())));
        assert_eq!(roots(&recent), [PathBuf::from("~/code/harbor")]);
    }

    #[gpui::test]
    async fn nothing_to_open_shows_nothing(cx: &mut TestAppContext) {
        let recent = Arc::new(FakeRecent::default());
        let (_, shown) = launch(&recent, &["~/nowhere"], cx).await;
        assert_eq!(shown, None);
    }

    #[gpui::test]
    async fn the_worktree_shown_is_remembered_first(cx: &mut TestAppContext) {
        let recent = Arc::new(FakeRecent::new(vec![
            remembered("~/Projects/pensive", "~/Projects/pensive", 100),
            remembered("~/code/harbor", "~/code/harbor", 200),
        ]));
        let (projects, _) = launch(&recent, &[], cx).await;
        let pensive = id(&projects, "~/Projects/pensive", cx);
        let worktree = PathBuf::from("~/Projects/pensive-wt/palette-scopes");
        projects.update(cx, |projects, cx| {
            projects.shown(pensive, worktree.clone(), cx)
        });
        cx.run_until_parked();
        let first = recent.read().unwrap().remove(0);
        assert_eq!(
            (first.root, first.worktree),
            ("~/Projects/pensive".into(), worktree)
        );
        let recent_first = projects.read_with(cx, |projects, _| projects.recent()[0].id);
        assert_eq!(recent_first, pensive);
    }
}

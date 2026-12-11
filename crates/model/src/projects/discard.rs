//! Discarding files' uncommitted changes with a way back: Git sets them aside as a stash, Undo
//! pops it for a while, and then the stash is dropped.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Result, anyhow, bail};
use futures::channel::oneshot;
use gpui::{Context, SharedString, Task, WeakEntity};

use super::{Projects, writes::stash_message};
use crate::{
    Changes, Failure, FileChange, FileKey, FileStatus, Notice, Notices, Origin, Restore, Restored,
    Source, stash_conflicted,
};

/// How long a discard can be undone once nothing holds it.
pub const UNDO_DISCARD_FOR: Duration = Duration::from_secs(8);

/// Changes that were discarded and can still come back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Discarded {
    /// The stash that holds them.
    pub sha: SharedString,
    /// Where the files were, in the order the changes listed them.
    pub paths: Vec<PathBuf>,
    /// The file the changes listed after them, which says where in the list they were.
    pub before: Option<PathBuf>,
    /// Whether no commit has any of them, so discarding them deleted them.
    pub deleted: bool,
    /// Deletions that were staged, which Git's stash sets aside unstaged.
    restage: Vec<PathBuf>,
}

impl Discarded {
    /// The files of `changes` at `paths`, which the stash at `sha` holds.
    fn of(changes: &Changes, paths: &[PathBuf], sha: &str) -> Self {
        let discarded = |file: &&FileChange| paths.contains(&file.path);
        let files: Vec<_> = changes.uncommitted.iter().filter(discarded).collect();
        let mut after = changes
            .uncommitted
            .iter()
            .skip_while(|file| !discarded(file));
        let before = after.find(|file| !discarded(file));
        Self {
            sha: sha.to_owned().into(),
            paths: files.iter().map(|file| file.path.clone()).collect(),
            before: before.map(|file| file.path.clone()),
            deleted: files.iter().all(|file| file.is_new()),
            restage: staged_deletions(&files),
        }
    }
}

/// A discard and the timer that ends it, which is none while something holds it.
pub(super) struct Pending {
    discarded: Discarded,
    _expiry: Option<Task<()>>,
}

/// The paths of `files` that the index deletes: a deleted file's own, and the one a rename came
/// from.
fn staged_deletions(files: &[&FileChange]) -> Vec<PathBuf> {
    let staged =
        |file: &&&FileChange| matches!(file.index, Some(FileStatus::Deleted | FileStatus::Renamed));
    let path = |file: &&FileChange| match &file.renamed_from {
        Some(from) => from.clone(),
        None => file.path.clone(),
    };
    files.iter().filter(staged).map(path).collect()
}

impl Projects {
    /// What was discarded in `worktree` and can still be undone, oldest first.
    pub fn discarded(&self, worktree: &Path) -> impl Iterator<Item = &Discarded> {
        let state = self.worktree_state(worktree);
        let pending = state.map_or(&[][..], |state| &state.discarded);
        pending.iter().map(|pending| &pending.discarded)
    }

    /// Takes the stashes that hold a discard out of `changes`, so a discard never shows as a
    /// stash while it can be undone. Stashes are the repository's, so every worktree's count.
    pub(super) fn hide_discarded(&self, changes: &mut Changes) {
        let pending = self.worktrees.values().flat_map(|state| &state.discarded);
        let held: Vec<_> = pending.map(|pending| &pending.discarded.sha).collect();
        changes.stashes.retain(|stash| !held.contains(&&stash.sha));
    }

    /// Discards the uncommitted changes to the files at `paths` in `worktree`, leaving each as
    /// the last commit has it, and offers them back for [`UNDO_DISCARD_FOR`]. Open files with
    /// edits that aren't saved are saved first, so what's set aside is what the editor showed,
    /// and the discard stops if one can't be. A failure toasts, since the rows are gone.
    pub fn discard(
        &mut self,
        worktree: &Path,
        paths: &[PathBuf],
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        let Some(changes) = self.changes(worktree) else {
            return Task::ready(Err(anyhow!("the changes aren't read yet")));
        };
        let files = (changes.uncommitted.iter()).filter(|file| paths.contains(&file.path));
        let files = stash_message(files);
        let title = format!("Couldn't discard {files}");
        let message = format!("Discarded {files}");
        let offered = changes.offers_stash();
        let pathspecs = changes.staging_pathspecs(paths, false);
        let discarded = Discarded::of(changes, paths, "");
        let unstage = discarded.restage.clone();
        let saves: Vec<_> = (discarded.paths.iter())
            .filter_map(|path| {
                let key = FileKey {
                    source: Source::Uncommitted,
                    path: path.clone(),
                };
                let document = self.document(worktree, &key)?.clone();
                let dirty = document.read(cx).is_dirty();
                dirty.then(|| (path.clone(), document.update(cx, |it, cx| it.saved(cx))))
            })
            .collect();

        let (done, finished) = oneshot::channel();
        let worktree = worktree.to_path_buf();
        self.writes.push(
            async move |this: WeakEntity<Self>, cx| {
                let result = async {
                    for (path, saved) in saves {
                        if !saved.await {
                            let unsaved =
                                anyhow!("{} has edits that couldn't be saved", path.display());
                            let notice = Notice::failed(title.clone(), Origin::Git, &unsaved);
                            cx.update(|cx| Notices::post(notice, cx));
                            return Err(unsaved);
                        }
                    }
                    let write = this.update(cx, |this, cx| {
                        this.call_git(
                            &worktree,
                            title.clone(),
                            move |git, worktree, trust| {
                                // Git would leave a merge half undone.
                                if !offered {
                                    bail!("Finish or abort the merge first");
                                }
                                git.set_staged(worktree, trust, &unstage, false)?;
                                let set_aside = git.discard(worktree, trust, &pathspecs, &message);
                                if set_aside.is_err() {
                                    git.set_staged(worktree, trust, &unstage, true).ok();
                                }
                                set_aside
                            },
                            cx,
                        )
                    })?;
                    let sha: SharedString = write.await?.into();
                    this.update(cx, |this, cx| {
                        let expiry = this.expire_discarded(&worktree, sha.clone(), cx);
                        let discarded = Discarded { sha, ..discarded };
                        this.worktree_state_mut(&worktree).discarded.push(Pending {
                            discarded,
                            _expiry: Some(expiry),
                        });
                    })?;
                    Ok(())
                }
                .await;
                // The read shows what Git has, whether or not it set the files aside.
                if let Ok(read) = this.update(cx, |this, cx| this.read_changes(worktree, cx)) {
                    read.await.ok();
                }
                done.send(result).ok();
            },
            cx,
        );
        cx.background_executor()
            .spawn(async move { finished.await? })
    }

    /// Brings back what the stash at `sha` holds of a discard in `worktree`, with its staged
    /// deletions staged again. Does nothing once the discard can't be undone. A conflict leaves
    /// its files to resolve and keeps the stash, which then shows with the other stashes, as it
    /// does when Git refuses.
    pub fn undo_discard(
        &mut self,
        worktree: &Path,
        sha: &str,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        let Some(Discarded { sha, restage, .. }) = self.take_discarded(worktree, sha) else {
            return Task::ready(Ok(()));
        };
        cx.notify();
        let failure = Failure::from("Couldn't undo the discard");
        let restored = self.write(worktree, failure, cx, move |git, worktree, trust| {
            let restored = git.restore_stash(worktree, trust, &sha, Restore::Pop)?;
            if restored == Restored::Clean {
                git.set_staged(worktree, trust, &restage, true)?;
            }
            Ok(restored)
        });
        cx.spawn(async move |_, cx| {
            if restored.await? == Restored::Conflicted {
                cx.update(|cx| Notices::post(stash_conflicted(Restore::Pop), cx));
            }
            Ok(())
        })
    }

    /// Keeps the discard whose stash is at `sha` from ending while `held`, as while the pointer
    /// is on its Undo, and starts its time over once it's let go.
    pub fn hold_discarded(
        &mut self,
        worktree: &Path,
        sha: &str,
        held: bool,
        cx: &mut Context<Self>,
    ) {
        let expiry = (!held).then(|| self.expire_discarded(worktree, sha.to_owned().into(), cx));
        let pending = self.worktrees.get_mut(worktree);
        let pending = pending.and_then(|state| {
            let mut pending = state.discarded.iter_mut();
            pending.find(|pending| pending.discarded.sha == sha)
        });
        if let Some(pending) = pending {
            pending._expiry = expiry;
        }
    }

    /// Ends the discard whose stash is at `sha` once [`UNDO_DISCARD_FOR`] passes, by dropping the
    /// stash. Dropping the task keeps it.
    fn expire_discarded(
        &mut self,
        worktree: &Path,
        sha: SharedString,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let worktree = worktree.to_path_buf();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(UNDO_DISCARD_FOR).await;
            this.update(cx, |this, cx| {
                if this.take_discarded(&worktree, &sha).is_none() {
                    return;
                }
                cx.notify();
                let failure = Failure::quiet("Couldn't drop a discarded file's stash");
                this.write(&worktree, failure, cx, move |git, worktree, trust| {
                    git.drop_stash(worktree, trust, &sha)
                })
                .detach();
            })
            .ok();
        })
    }

    /// Shows the uncommitted files at `paths` in `worktree` as discarded, with no end to it, for
    /// a mock.
    #[cfg(any(test, feature = "fixtures"))]
    pub fn show_discarded(&mut self, worktree: &Path, paths: &[PathBuf]) {
        let mut changes = Changes::clone(self.changes(worktree).expect("the changes are read"));
        let discarded = Discarded::of(&changes, paths, "d15ca4d");
        changes
            .uncommitted
            .retain(|file| !paths.contains(&file.path));
        self.insert_changes(worktree.to_path_buf(), crate::Load::Ready(changes));
        self.worktree_state_mut(worktree).discarded.push(Pending {
            discarded,
            _expiry: None,
        });
    }

    fn take_discarded(&mut self, worktree: &Path, sha: &str) -> Option<Discarded> {
        let pending = &mut self.worktrees.get_mut(worktree)?.discarded;
        let index = pending.iter().position(|it| it.discarded.sha == sha)?;
        Some(pending.remove(index).discarded)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui::{AppContext as _, Entity, TestAppContext};

    use super::*;
    use crate::{
        GitBackend as _, Trust, Version,
        fixtures::{self, FakeGit},
    };

    const COLORS: &str = "crates/theme/src/colors.rs";

    struct Sample {
        git: Arc<FakeGit>,
        projects: Entity<Projects>,
        root: PathBuf,
    }

    impl Sample {
        async fn read(cx: &mut TestAppContext) -> Self {
            let git = Arc::new(FakeGit::default());
            let projects = cx.new(|_| fixtures::trusting(git.clone()));
            let root = PathBuf::from(fixtures::TARKKA_ROOT);
            projects
                .update(cx, |projects, cx| projects.read_changes(root.clone(), cx))
                .await
                .unwrap();
            Self {
                git,
                projects,
                root,
            }
        }

        async fn discard(&self, path: &str, cx: &mut TestAppContext) -> SharedString {
            let discard = self.projects.update(cx, |projects, cx| {
                projects.discard(&self.root, &[path.into()], cx)
            });
            discard.await.unwrap();
            self.projects.read_with(cx, |projects, _| {
                projects.discarded(&self.root).last().unwrap().sha.clone()
            })
        }

        /// What the changes say of the file at `path`, or none when it has no change.
        fn file(
            &self,
            path: &str,
            cx: &mut TestAppContext,
        ) -> Option<(Option<FileStatus>, Option<FileStatus>, usize, usize)> {
            self.projects.read_with(cx, |projects, _| {
                let changes = projects.changes(&self.root).unwrap();
                let file = changes.file(Path::new(path))?;
                Some((file.index, file.worktree, file.added, file.removed))
            })
        }

        fn on_disk(&self, path: &str) -> Version {
            self.git.read_file(&self.root, Path::new(path)).unwrap()
        }

        /// The stashes Git has, and those the changes list.
        fn stashes(&self, cx: &mut TestAppContext) -> (usize, usize) {
            let git = self.git.changes(&self.root, Trust::Trusted, 0, None);
            let listed = self.projects.read_with(cx, |projects, _| {
                projects.changes(&self.root).unwrap().stashes.len()
            });
            (git.unwrap().stashes.len(), listed)
        }

        fn pending(&self, cx: &mut TestAppContext) -> usize {
            self.projects
                .read_with(cx, |projects, _| projects.discarded(&self.root).count())
        }
    }

    #[gpui::test]
    async fn a_discarded_file_is_as_committed_and_undo_brings_it_back(cx: &mut TestAppContext) {
        let sample = Sample::read(cx).await;
        let before = sample.file(COLORS, cx).unwrap();
        let (changed, stashes) = (sample.on_disk(COLORS), sample.stashes(cx));

        let sha = sample.discard(COLORS, cx).await;
        assert_eq!(sample.file(COLORS, cx), None);
        assert_ne!(sample.on_disk(COLORS), changed);
        let discarded = sample.projects.read_with(cx, |projects, _| {
            projects.discarded(&sample.root).next().cloned().unwrap()
        });
        assert_eq!(discarded.paths, [PathBuf::from(COLORS)]);
        assert!(!discarded.deleted);
        // Git keeps it in a stash, which the changes leave out while Undo is offered.
        assert_eq!(sample.stashes(cx), (stashes.0 + 1, stashes.1));

        let undo = sample.projects.update(cx, |projects, cx| {
            projects.undo_discard(&sample.root, &sha, cx)
        });
        undo.await.unwrap();
        assert_eq!(sample.file(COLORS, cx), Some(before));
        assert_eq!(sample.on_disk(COLORS), changed);
        assert_eq!(sample.stashes(cx), stashes);
        assert_eq!(sample.pending(cx), 0);
    }

    #[gpui::test]
    async fn a_discard_ends_after_eight_seconds_unless_its_held(cx: &mut TestAppContext) {
        let sample = Sample::read(cx).await;
        let stashes = sample.stashes(cx);
        let sha = sample.discard(COLORS, cx).await;
        let hold = |held: bool, cx: &mut TestAppContext| {
            sample.projects.update(cx, |projects, cx| {
                projects.hold_discarded(&sample.root, &sha, held, cx)
            })
        };
        let wait = |seconds: u64, cx: &mut TestAppContext| {
            cx.executor().advance_clock(Duration::from_secs(seconds));
            cx.run_until_parked();
        };

        wait(7, cx);
        assert_eq!(sample.pending(cx), 1);
        hold(true, cx);
        wait(60, cx);
        assert_eq!(sample.pending(cx), 1, "it ended while held");
        hold(false, cx);
        wait(7, cx);
        assert_eq!(
            sample.pending(cx),
            1,
            "letting go didn't start its time over"
        );
        wait(1, cx);
        assert_eq!(sample.pending(cx), 0);
        assert_eq!(sample.stashes(cx), stashes, "its stash wasn't dropped");
        assert_eq!(sample.file(COLORS, cx), None);
    }

    #[gpui::test]
    async fn a_file_no_commit_has_is_deleted_and_comes_back_staged(cx: &mut TestAppContext) {
        let sample = Sample::read(cx).await;
        let path = "crates/components/src/palette/row.rs";
        let before = sample.file(path, cx).unwrap();
        assert_eq!(before.0, Some(FileStatus::Added), "it isn't staged");

        let sha = sample.discard(path, cx).await;
        assert_eq!(sample.on_disk(path), Version::Missing);
        let deleted = sample.projects.read_with(cx, |projects, _| {
            projects.discarded(&sample.root).next().unwrap().deleted
        });
        assert!(deleted);

        let undo = sample.projects.update(cx, |projects, cx| {
            projects.undo_discard(&sample.root, &sha, cx)
        });
        undo.await.unwrap();
        assert_eq!(sample.file(path, cx), Some(before));
    }

    #[gpui::test]
    async fn a_staged_deletion_is_discarded_and_comes_back_staged(cx: &mut TestAppContext) {
        let sample = Sample::read(cx).await;
        let deleted = sample.projects.read_with(cx, |projects, _| {
            let changes = projects.changes(&sample.root).unwrap();
            let mut files = changes.uncommitted.iter();
            let deleted = files.find(|file| file.status() == FileStatus::Deleted);
            deleted.unwrap().path.clone()
        });
        let path = deleted.to_str().unwrap();
        sample.projects.update(cx, |projects, cx| {
            projects.set_staged(&sample.root, &deleted, true, cx)
        });
        cx.run_until_parked();
        let before = sample.file(path, cx).unwrap();
        assert_eq!(before.0, Some(FileStatus::Deleted));

        let sha = sample.discard(path, cx).await;
        assert_eq!(sample.file(path, cx), None);
        assert_ne!(sample.on_disk(path), Version::Missing);

        let undo = sample.projects.update(cx, |projects, cx| {
            projects.undo_discard(&sample.root, &sha, cx)
        });
        undo.await.unwrap();
        assert_eq!(sample.file(path, cx), Some(before));
    }

    #[gpui::test]
    async fn edits_that_arent_saved_are_saved_first_and_come_back(cx: &mut TestAppContext) {
        let sample = Sample::read(cx).await;
        let key = FileKey {
            source: Source::Uncommitted,
            path: COLORS.into(),
        };
        let open = sample.projects.update(cx, |projects, cx| {
            projects.open_document(sample.root.clone(), key.clone(), cx)
        });
        open.await.unwrap();
        let document = sample.projects.read_with(cx, |projects, _| {
            projects.document(&sample.root, &key).unwrap().clone()
        });
        document.update(cx, |document, cx| document.edit(0..0, "// typed\n", cx));
        let typed = document.read_with(cx, |document, _| document.text().to_string());

        let sha = sample.discard(COLORS, cx).await;
        cx.run_until_parked();
        document.read_with(cx, |document, _| {
            assert!(!document.is_dirty());
            assert_ne!(
                document.text().to_string(),
                typed,
                "it still shows the edits"
            );
        });

        let undo = sample.projects.update(cx, |projects, cx| {
            projects.undo_discard(&sample.root, &sha, cx)
        });
        undo.await.unwrap();
        cx.run_until_parked();
        assert_eq!(sample.on_disk(COLORS), Version::Text(typed.clone()));
        document.read_with(cx, |document, _| {
            assert_eq!(document.text().to_string(), typed)
        });
    }

    #[gpui::test]
    async fn a_file_that_cant_be_saved_stops_the_discard(cx: &mut TestAppContext) {
        let sample = Sample::read(cx).await;
        let key = FileKey {
            source: Source::Uncommitted,
            path: COLORS.into(),
        };
        let open = sample.projects.update(cx, |projects, cx| {
            projects.open_document(sample.root.clone(), key.clone(), cx)
        });
        open.await.unwrap();
        let document = sample.projects.read_with(cx, |projects, _| {
            projects.document(&sample.root, &key).unwrap().clone()
        });
        document.update(cx, |document, cx| document.edit(0..0, "// typed\n", cx));
        let elsewhere = "changed by another program\n";
        (sample.git)
            .write_file(&sample.root, Path::new(COLORS), elsewhere)
            .unwrap();

        let discard = sample.projects.update(cx, |projects, cx| {
            projects.discard(&sample.root, &[COLORS.into()], cx)
        });
        assert!(discard.await.is_err());
        assert_eq!(sample.pending(cx), 0);
        assert_eq!(sample.on_disk(COLORS), Version::Text(elsewhere.into()));
        assert!(document.read_with(cx, |document, _| document.is_dirty()));
    }
}

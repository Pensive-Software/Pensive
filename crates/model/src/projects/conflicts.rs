//! Reads the two sides of a conflicted file, for showing each whole beside the merged text.

use std::path::Path;

use anyhow::Result;
use gpui::{AppContext as _, Context, Entity, Task};

use super::Projects;
use crate::{Document, FileKey, FileOrigin, FileSource, FileVersions, Source, document::Contents};

/// What the document of a conflict's sides is from, in place of a commit.
const SIDES: &str = "index";

impl Projects {
    /// Reads the conflicted file at `path` as each branch has it, off the UI thread, as one
    /// read-only document: ours is its base and theirs its text, so each side has its lines and
    /// its syntax colors. None when a side is binary.
    pub fn open_conflict_sides(
        &self,
        worktree: &Path,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> Task<Result<Option<Entity<Document>>>> {
        let title = format!("Couldn't read both sides of {}", path.display());
        let read = {
            let path = path.to_path_buf();
            self.call_git(
                worktree,
                title,
                move |git, worktree, trust| git.conflict_sides(worktree, trust, &path),
                cx,
            )
        };
        let key = FileKey {
            source: Source::Commit(SIDES.into()),
            path: path.to_path_buf(),
        };
        let worktree = worktree.to_path_buf();
        cx.spawn(async move |this, cx| {
            let sides = read.await?;
            let source = FileSource {
                path: key.path.clone(),
                origin: FileOrigin::Commit(None),
            };
            let versions = FileVersions {
                old: sides.ours,
                new: sides.theirs,
                old_source: source.clone(),
                new_source: source,
            };
            let contents = cx
                .background_executor()
                .spawn(async move { Contents::new(versions) })
                .await;
            this.update(cx, |this, cx| {
                contents.map(|contents| {
                    cx.new(|cx| {
                        let mut document = Document::new(worktree, key, contents, this.git.clone());
                        document.set_languages(this.languages.clone(), cx);
                        document
                    })
                })
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui::TestAppContext;

    use super::*;
    use crate::fixtures::{self, CONFLICTED_SAMPLE, FakeGit, HARBOR_ROOT};

    #[gpui::test]
    async fn a_conflicts_sides_open_as_one_read_only_document(cx: &mut TestAppContext) {
        let projects = cx.new(|_| fixtures::trusting(Arc::new(FakeGit::default())));
        let (root, path) = (Path::new(HARBOR_ROOT), Path::new(CONFLICTED_SAMPLE));
        let open = projects.update(cx, |projects, cx| {
            projects.open_conflict_sides(root, path, cx)
        });
        let sides = open.await.unwrap().unwrap();
        sides.read_with(cx, |sides, _| {
            assert!(!sides.is_editable());
            let ours = sides.base_snapshot().rope().to_string();
            let theirs = sides.text().to_string();
            // Only their branch added the constant, and each has its own side of the conflicts.
            assert!(!ours.contains("MIN_FONT") && theirs.contains("pub const MIN_FONT"));
            assert!(ours.contains("* settings.ui_scale") && theirs.contains(".max(settings"));
            assert!(!ours.contains("<<<<<<<") && !theirs.contains("======="));
        });
        let clean = Path::new("src/gui/tooltip.rs");
        let open = projects.update(cx, |projects, cx| {
            projects.open_conflict_sides(root, clean, cx)
        });
        assert!(open.await.is_err());
    }
}

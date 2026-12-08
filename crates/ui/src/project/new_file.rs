//! Naming a new file in a row of the Files panel's tree, from Ctrl N or the palette, then creating
//! it and opening it in the editor.

use std::path::{Component, Path, PathBuf};

use components::{FileIcon, ListRow, Tone};
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, Focusable, Subscription, Window, actions,
    div, prelude::*,
};
use model::{Claims, Notice, Origin, WorktreeFiles};

use super::{
    Control, Panel, ProjectView,
    files_options::{FileIcons, ICONS},
};
use crate::{
    key_binding, notices,
    text_input::{Changed, TextInput},
};

actions!(project, [NewFile, CreateFile, CancelNewFile]);

const CONTEXT: &str = "NewFileRow";
const FAILED: &str = "Couldn't create file";

pub(super) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        key_binding("secondary-n", NewFile, Some(super::CONTEXT), cx),
        key_binding("enter", CreateFile, Some(CONTEXT), cx),
        key_binding("escape", CancelNewFile, Some(CONTEXT), cx),
    ]);
}

/// The row a new file is named in, at the top of the folder it goes in.
pub(super) struct NewFileRow {
    /// Relative to the worktree's root, and empty for the root.
    pub folder: PathBuf,
    input: Entity<TextInput>,
    /// How the name went when it was refused, until it's edited.
    refused: Tone,
    _subscriptions: [Subscription; 2],
}

impl ProjectView {
    /// Starts naming a new file in the open file's folder, or at the root when no file is open.
    pub(crate) fn new_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let folder = self
            .selected_uncommitted()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .unwrap_or_default();
        self.new_file_in(folder, window, cx);
    }

    /// Shows the Files panel with a row to name a new file in `folder`, relative to the root, or
    /// at the root when the tree doesn't show `folder` or the files aren't listed yet.
    pub(super) fn new_file_in(
        &mut self,
        folder: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A row already open would otherwise cancel the new one as its field loses focus.
        self.files_panel.new_file = None;
        self.show_panel(Panel::Files, cx);
        let files = self.files(cx);
        let scope = self.scope();
        let folder = self
            .files_panel
            .reveal_folder(folder, files.as_deref(), scope, cx);
        let input = cx.new(TextInput::new);
        let focus = input.focus_handle(cx);
        window.focus(&focus, cx);
        let edited = cx.subscribe(&input, |this, _, _: &Changed, cx| {
            if let Some(row) = &mut this.files_panel.new_file {
                row.refused = Tone::Neutral;
            }
            this.clear_notice(Control::NewFile);
            cx.notify();
        });
        let left = cx.on_blur(&focus, window, |this, _, cx| this.cancel_new_file(cx));
        self.files_panel.new_file = Some(NewFileRow {
            folder,
            input,
            refused: Tone::Neutral,
            _subscriptions: [edited, left],
        });
        cx.notify();
    }

    pub(super) fn on_new_file(&mut self, _: &NewFile, window: &mut Window, cx: &mut Context<Self>) {
        self.new_file(window, cx);
    }

    /// Creates the file named in the row, then opens it with the editor focused. A name that
    /// can't be used, or a file that couldn't be created, keeps the row open and says why.
    fn create_file(&mut self, _: &CreateFile, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = &self.files_panel.new_file else {
            return;
        };
        if self.creating_file.is_some() {
            return;
        }
        let path = match new_path(&row.folder, row.input.read(cx).text()) {
            Ok(path) => path,
            Err(hint) => return self.refuse_new_file(Notice::hint(hint), cx),
        };
        if self.files(cx).is_some_and(|files| taken(&files, &path)) {
            let error = anyhow::anyhow!("{} already exists", path.display());
            return self.refuse_new_file(Notice::failed(FAILED, Origin::Ui, &error), cx);
        }
        let worktree = self.worktree.clone();
        // The row says why it failed while this view is here to show it.
        let claims = Claims::default();
        let claim = claims.claim(());
        let create = self.projects.update(cx, |projects, cx| {
            projects.create_file(worktree, path.clone(), &claims, cx)
        });
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = create.await;
            drop(claim);
            this.update_in(cx, |this, window, cx| {
                this.creating_file = None;
                match result {
                    Ok(()) => this.created(path, window, cx),
                    Err(error) => {
                        this.refuse_new_file(Notice::failed(FAILED, Origin::Git, &error), cx)
                    }
                }
            })
            .ok();
        });
        self.creating_file = Some(task);
    }

    /// Opens the file just created at `path`, shows it in the tree and puts the caret in it.
    fn created(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.files_panel.new_file = None;
        self.open_file(path, cx);
        self.locate_open_file(cx);
        window.focus(&self.editor.focus_handle(cx), cx);
    }

    /// Outlines the row and shows `notice` on it.
    fn refuse_new_file(&mut self, notice: Notice, cx: &mut Context<Self>) {
        if let Some(row) = &mut self.files_panel.new_file {
            row.refused = notices::tone(notice.severity);
        }
        self.show_notice(Control::NewFile, notice, cx);
    }

    fn cancel_new_file(&mut self, cx: &mut Context<Self>) {
        if self.files_panel.new_file.take().is_some() {
            self.clear_notice(Control::NewFile);
            cx.notify();
        }
    }

    fn on_cancel_new_file(&mut self, _: &CancelNewFile, _: &mut Window, cx: &mut Context<Self>) {
        self.cancel_new_file(cx);
    }

    /// The row's field, `depth` levels in, with the icon of the name typed so far.
    pub(super) fn new_file_row(
        &self,
        index: usize,
        depth: usize,
        guides: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let Some(row) = &self.files_panel.new_file else {
            return div().into_any_element();
        };
        let icons = ICONS.get_in(self.scope(), cx);
        let name = row.input.read(cx).text().to_string();
        let field = ListRow::new(index, "")
            .depth(depth)
            .guides(guides)
            .field(row.input.clone(), row.refused)
            .when(icons != FileIcons::Off, |field| {
                field
                    .disclosure_space()
                    .leading(FileIcon::file(&name).mono(icons == FileIcons::Mono))
            })
            // Not the menu for the space under the rows, which a right click would otherwise reach.
            .on_secondary_click(|_, _, _| {})
            .when_some(self.notice_on(Control::NewFile), |field, notice| {
                field.below(notices::tooltip(notice))
            });
        div()
            .key_context(CONTEXT)
            .on_action(cx.listener(Self::create_file))
            .on_action(cx.listener(Self::on_cancel_new_file))
            .child(field)
            .into_any_element()
    }

    /// Starts naming a new file and types `name`, as if it had just been typed.
    #[cfg(feature = "mocks")]
    pub fn name_new_file(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.new_file(window, cx);
        if let Some(row) = &self.files_panel.new_file {
            row.input
                .update(cx, |input, cx| input.set_text(name.to_string(), cx));
        }
    }

    /// Names a new file `name` and presses Enter once the name has been typed, as a person would.
    #[cfg(feature = "mocks")]
    pub fn create_new_file(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.name_new_file(name, window, cx);
        cx.defer_in(window, |this, window, cx| {
            this.create_file(&CreateFile, window, cx)
        });
    }
}

/// Where a file named `name` in `folder` goes, or a hint at why the name can't be used. A name
/// with `/` in it makes folders on the way.
fn new_path(folder: &Path, name: &str) -> Result<PathBuf, &'static str> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Type a name for the file");
    }
    if name.ends_with(['/', std::path::MAIN_SEPARATOR]) {
        return Err("Name a file, not a folder");
    }
    let path = Path::new(name);
    if !path
        .components()
        .all(|part| matches!(part, Component::Normal(_)))
    {
        return Err("Name a file inside the worktree");
    }
    Ok(folder.join(path))
}

/// Whether a file or folder is listed at `path`.
fn taken(files: &WorktreeFiles, path: &Path) -> bool {
    files
        .files
        .iter()
        .chain(&files.ignored_files)
        .chain(&files.ignored_folders)
        .any(|listed| listed.starts_with(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_a_path_inside_the_folder() {
        let folder = Path::new("crates/ui/src");
        assert_eq!(
            new_path(folder, " rows/mod.rs "),
            Ok(PathBuf::from("crates/ui/src/rows/mod.rs"))
        );
        assert_eq!(new_path(Path::new(""), "a.rs"), Ok(PathBuf::from("a.rs")));
        for refused in [
            "",
            "  ",
            "rows/",
            "../outside.rs",
            "a/../b.rs",
            "/etc/passwd",
            "./a.rs",
        ] {
            assert!(new_path(folder, refused).is_err(), "{refused:?} was taken");
        }
    }

    #[test]
    fn a_listed_file_or_folder_is_taken() {
        let files = WorktreeFiles {
            files: vec!["src/lib.rs".into()],
            ignored_files: vec![".env".into()],
            ignored_folders: vec!["target".into()],
        };
        for path in ["src/lib.rs", "src", ".env", "target"] {
            assert!(taken(&files, Path::new(path)), "{path} is free");
        }
        assert!(!taken(&files, Path::new("src/lib")));
        assert!(
            !taken(&files, Path::new("target/debug/new.rs")),
            "an ignored folder's contents aren't listed"
        );
    }
}

//! Moving through the Changes and Files panels from the keyboard: Up and Down pick the file
//! before or after, Space stages it, Enter goes to the editor and Escape comes back.

use gpui::{App, Context, Focusable as _, Window, actions};
use model::{FileKey, Source};

use super::{Panel, ProjectView};
use crate::key_binding;

actions!(
    project,
    [PreviousFile, NextFile, ToggleStaged, EditFile, BackToFiles]
);

/// The panels' keys work wherever focus is in the project, except while typing.
const IN_PANELS: &str = "ProjectView && !TextInput && !Editor";

pub(super) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        key_binding("up", PreviousFile, Some(IN_PANELS), cx),
        key_binding("down", NextFile, Some(IN_PANELS), cx),
        key_binding("space", ToggleStaged, Some(IN_PANELS), cx),
        key_binding("enter", EditFile, Some(IN_PANELS), cx),
        key_binding("escape", BackToFiles, Some("ProjectView > Editor"), cx),
    ]);
}

impl ProjectView {
    pub(super) fn previous_file(
        &mut self,
        _: &PreviousFile,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step_file(-1, cx);
    }

    pub(super) fn next_file(&mut self, _: &NextFile, _: &mut Window, cx: &mut Context<Self>) {
        self.step_file(1, cx);
    }

    /// Selects the row `step` away from the selected one in the panel shown, stopping at either
    /// end, and scrolls it into view. With nothing selected, it starts from the first.
    fn step_file(&mut self, step: isize, cx: &mut Context<Self>) {
        let rows = match self.panel {
            Panel::Changes => self.timeline_files(cx),
            Panel::Files => self
                .tree_files()
                .into_iter()
                .map(|(index, path)| {
                    let key = FileKey {
                        source: Source::Uncommitted,
                        path,
                    };
                    (index, key, None)
                })
                .collect(),
            Panel::PullRequests => return,
        };
        let current = rows.iter().position(|(_, key, symbol)| {
            self.selected.as_ref() == Some(key) && self.selected_symbol == *symbol
        });
        let next = match current {
            Some(current) => current
                .saturating_add_signed(step)
                .min(rows.len().saturating_sub(1)),
            None => 0,
        };
        let Some((index, key, symbol)) = rows.into_iter().nth(next) else {
            return;
        };
        match self.panel {
            Panel::Files => self.reveal_tree_row(index),
            _ => self.reveal_timeline_row(index),
        }
        self.select(key, symbol, cx);
    }

    /// Stages the selected uncommitted file, or unstages it once it's fully staged.
    pub(super) fn toggle_selected_staged(
        &mut self,
        _: &ToggleStaged,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = self
            .selected
            .as_ref()
            .filter(|key| key.source == Source::Uncommitted)
            .map(|key| key.path.clone());
        if let Some(path) = path {
            self.toggle_staged(&path, cx);
        }
    }

    pub(super) fn edit_file(&mut self, _: &EditFile, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected.is_some() {
            window.focus(&self.editor.focus_handle(cx), cx);
        }
    }

    pub(super) fn back_to_files(
        &mut self,
        _: &BackToFiles,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle, cx);
    }
}

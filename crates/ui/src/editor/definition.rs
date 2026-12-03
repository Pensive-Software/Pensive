//! Going to where a symbol is defined. Holding Ctrl (Cmd on macOS) underlines the word under the
//! pointer, and clicking it moves the cursor to the definition, in this file or another.

use gpui::{App, Context, EventEmitter, Modifiers, ModifiersChangedEvent, Pixels, Point, Window};
use model::{Definition, FileKey, Source};

use super::{Editor, hover::word_at};
use crate::text_editing::{Selection, TextEditing as _};

/// Asks for another file to be shown, where a definition is. The editor puts the cursor on it
/// once it's given that file.
pub struct OpenDefinition(pub FileKey);

impl EventEmitter<OpenDefinition> for Editor {}

/// A definition in a file the editor is waiting to be given.
pub(super) struct PendingDefinition {
    key: FileKey,
    offset: usize,
}

impl Editor {
    /// Underlines the word under `position` while `modifiers` hold Ctrl, when a language server
    /// can say where it's defined.
    pub(super) fn update_link(
        &mut self,
        position: Point<Pixels>,
        modifiers: &Modifiers,
        cx: &mut Context<Self>,
    ) {
        let link = self
            .document
            .as_ref()
            .filter(|document| document.read(cx).language_server().is_some())
            .filter(|_| modifiers.secondary(cx) && !self.selecting)
            .and_then(|_| self.source_under(position))
            .and_then(|offset| {
                let text = self.text(cx)?;
                let under = text.char(text.byte_to_char(offset));
                (under.is_alphanumeric() || under == '_').then(|| word_at(text, offset))
            });
        if self.link != link {
            self.link = link;
            cx.notify();
        }
    }

    /// Underlines the word at `offset`, as holding Ctrl with the pointer on it does.
    #[cfg(feature = "mocks")]
    pub fn show_link(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.link = self.text(cx).map(|text| word_at(text, offset));
        cx.notify();
    }

    pub(super) fn on_modifiers_changed(
        &mut self,
        event: &ModifiersChangedEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.update_link(window.mouse_position(), &event.modifiers, cx);
    }

    /// Moves the cursor to where the symbol at `offset` is defined, once the server says.
    pub(super) fn go_to_definition(
        &mut self,
        offset: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(document) = self.document.clone() else {
            return;
        };
        let answer = document.update(cx, |document, cx| document.definition(offset, cx));
        self.definition = Some(cx.spawn_in(window, async move |this, cx| {
            if let Some(definition) = answer.await {
                this.update_in(cx, |this, window, cx| {
                    this.show_definition(definition, window, cx)
                })
                .ok();
            }
        }));
    }

    /// Puts the cursor on `definition`, or asks for its file first.
    pub(crate) fn show_definition(
        &mut self,
        definition: Definition,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = FileKey {
            source: Source::Uncommitted,
            path: definition.path,
        };
        if self
            .document
            .as_ref()
            .is_some_and(|document| *document.read(cx).key() == key)
        {
            let offset = self.clamped(definition.offset, cx);
            self.move_cursor(offset, false, window, cx);
        } else {
            self.pending_definition = Some(PendingDefinition {
                key: key.clone(),
                offset: definition.offset,
            });
            cx.emit(OpenDefinition(key));
        }
    }

    /// Where the cursor starts in `key`'s file: on the definition it was opened for, if any.
    pub(super) fn take_pending_definition(&mut self, key: &FileKey, cx: &App) -> Option<usize> {
        let pending = self.pending_definition.take()?;
        (pending.key == *key).then(|| self.clamped(pending.offset, cx))
    }

    /// `offset` moved into the text and onto a character boundary, since the server's copy of
    /// the file can differ from the one shown.
    fn clamped(&self, offset: usize, cx: &App) -> usize {
        let mut selection = Selection::at(offset);
        if let Some(text) = self.text(cx) {
            selection.clamp(text);
        }
        selection.cursor()
    }
}

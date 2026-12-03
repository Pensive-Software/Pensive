use std::{path::Path, sync::Arc};

use gpui::{
    AnyView, App, AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, Window,
    div,
};
use mock::Mock;
use model::{
    FileKey, Projects, Source,
    fixtures::{self, FakeGit, FakeLanguageServers, LANGUAGE_SAMPLE, PENSIVE_ROOT, SYNTAX_SAMPLE},
};
use theme::{ActiveTheme, Theme, dp};

use super::{Editor, Mode};

pub(crate) fn mocks() -> Vec<Mock> {
    vec![
        Mock::new("editor", "syntax_changes", |window, cx| {
            editor(Mode::Changes, Source::Uncommitted, window, cx)
        })
        .size(760., 390.),
        Mock::new("editor", "syntax_changes_light", |window, cx| {
            cx.set_global(Theme::pensive_light());
            editor(Mode::Changes, Source::Uncommitted, window, cx)
        })
        .size(760., 390.),
        Mock::new("editor", "syntax_changes_paper", |window, cx| {
            cx.set_global(Theme::pensive_paper());
            editor(Mode::Changes, Source::Uncommitted, window, cx)
        })
        .size(760., 390.),
        Mock::new("editor", "syntax_commit", |window, cx| {
            editor(Mode::File, Source::Commit("5e35ea9".into()), window, cx)
        })
        .size(760., 290.),
        Mock::new("editor", "syntax_plain", |window, cx| {
            editor(Mode::Plain, Source::Uncommitted, window, cx)
        })
        .size(760., 290.),
        // Inferred types and parameter names, an error and a warning, from a language server.
        Mock::new("editor", "language_server", |window, cx| {
            language(Mode::File, None, window, cx)
        })
        .size(760., 620.),
        // The server's colors over tree-sitter's, in a theme that gives parameters their own.
        Mock::new("editor", "language_colors_paper", |window, cx| {
            cx.set_global(Theme::pensive_paper());
            language(Mode::File, None, window, cx)
        })
        .size(760., 620.),
        Mock::new("editor", "language_hover", |window, cx| {
            language(
                Mode::File,
                Some(Pointer::Rests("shorten(&greeting)")),
                window,
                cx,
            )
        })
        .size(760., 620.),
        Mock::new("editor", "language_problem_hover", |window, cx| {
            language(Mode::File, Some(Pointer::Rests("nme)")), window, cx)
        })
        .size(760., 620.),
        // Ctrl held with the pointer on a call, which a click goes to the definition of.
        Mock::new("editor", "language_link", |window, cx| {
            language(
                Mode::File,
                Some(Pointer::HoldsCtrl("shorten(&greeting)")),
                window,
                cx,
            )
        })
        .size(760., 620.),
    ]
}

fn editor(mode: Mode, source: Source, window: &mut Window, cx: &mut App) -> AnyView {
    open(SYNTAX_SAMPLE, mode, source, None, window, cx)
}

/// Where the pointer is, on the first occurrence of some text.
#[derive(Clone, Copy)]
enum Pointer {
    Rests(&'static str),
    HoldsCtrl(&'static str),
}

/// The Rust sample, analyzed by the fake language server, with the pointer on it when there's
/// a `pointer`.
fn language(mode: Mode, pointer: Option<Pointer>, window: &mut Window, cx: &mut App) -> AnyView {
    open(
        LANGUAGE_SAMPLE,
        mode,
        Source::Uncommitted,
        pointer,
        window,
        cx,
    )
}

fn open(
    path: &str,
    mode: Mode,
    source: Source,
    pointer: Option<Pointer>,
    window: &mut Window,
    cx: &mut App,
) -> AnyView {
    crate::declare_settings(cx);
    let projects = cx.new(|cx| {
        let mut projects = Projects::new(Arc::new(FakeGit::default()));
        projects.set_trusted_repositories(fixtures::trusted(), cx);
        projects.set_language_servers(Arc::new(FakeLanguageServers), cx);
        projects
    });
    let key = FileKey {
        source,
        path: path.into(),
    };
    let open = projects.update(cx, |projects, cx| {
        projects.open_document(PENSIVE_ROOT.into(), key.clone(), cx)
    });
    let editor = cx.new(|cx| {
        cx.spawn_in(window, async move |editor, cx| {
            open.await.expect("the sample opens");
            editor
                .update_in(cx, |editor: &mut Editor, window, cx| {
                    let document = projects
                        .read(cx)
                        .document(Path::new(PENSIVE_ROOT), &key)
                        .cloned();
                    editor.set_mode(mode, cx);
                    editor.set_document(document.clone(), cx);
                    if let (Some(pointer), Some(document)) = (pointer, document) {
                        let (Pointer::Rests(on) | Pointer::HoldsCtrl(on)) = pointer;
                        let text = document.read(cx).text().to_string();
                        let offset = text.find(on).expect("the sample has the text");
                        match pointer {
                            Pointer::Rests(_) => {
                                // About where the text is, past the line numbers.
                                let x = dp(300.).to_pixels(window.rem_size());
                                editor.hover(offset, x, cx);
                            }
                            Pointer::HoldsCtrl(_) => editor.show_link(offset, cx),
                        }
                    }
                })
                .ok();
        })
        .detach();
        Editor::new(window, cx)
    });
    cx.new(|_| Frame(editor)).into()
}

struct Frame(Entity<Editor>);

impl Render for Frame {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(cx.theme().colors.surface_app)
            .child(self.0.clone())
    }
}

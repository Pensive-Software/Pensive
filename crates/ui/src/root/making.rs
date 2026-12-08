//! Making a repository from the palette, a clone or a new one: asks where to when the row says
//! to, shows a clone running in the title bar's activity and then how it went, and opens what it
//! made. A new repository is made at once, so its activity only shows if Git refuses.

use std::path::{Path, PathBuf};

use components::Activity;
use gpui::{Context, SharedString, Task, Window, prelude::*};
use model::{Notice, Origin, Severity};

use super::Pensive;
use crate::{control_notice::NOTICE_FOR, palette::NewRepository};

/// A clone Git is making.
pub(super) struct Cloning {
    /// The repository's name, such as zed.
    name: SharedString,
    _task: Task<()>,
}

/// What the title bar's activity is about, as the control its notice is on.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Made {
    Clone,
    New,
}

impl Made {
    /// What the activity says when Git refused.
    fn failed(self) -> &'static str {
        match self {
            Made::Clone => "Couldn't clone",
            Made::New => "Couldn't create",
        }
    }

    /// The folder picker's button.
    fn prompt(self) -> &'static str {
        match self {
            Made::Clone => "Clone Here",
            Made::New => "Create Here",
        }
    }
}

impl Pensive {
    /// Makes what `request` names in the folder it names, or one the user picks.
    pub(super) fn make_repository(
        &mut self,
        request: NewRepository,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_palette(window, cx);
        let made = match request.url {
            Some(_) => Made::Clone,
            None => Made::New,
        };
        let Some(into) = request.into.clone() else {
            let picked = self.ask_for_folder(made.prompt(), cx);
            cx.spawn_in(window, async move |this, cx| {
                let Some(folder) = picked.await else {
                    return;
                };
                this.update_in(cx, |this, window, cx| {
                    this.make_in(request, folder, window, cx)
                })
                .ok();
            })
            .detach();
            return;
        };
        self.make_in(request, into, window, cx);
    }

    /// Makes what `request` names in `folder`.
    fn make_in(
        &mut self,
        request: NewRepository,
        folder: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let NewRepository { url, name, .. } = request;
        let path = folder.join(&name);
        match url {
            Some(url) => self.start_clone(url, path, name, window, cx),
            None => self.create(path, window, cx),
        }
    }

    /// Clones `url` into `path`, then shows the clone, unless the window moved on to another
    /// project meanwhile. One clone runs at a time, and the activity says so to a second.
    fn start_clone(
        &mut self,
        url: String,
        path: PathBuf,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(cloning) = &self.cloning {
            let notice = Notice::hint(format!("Already cloning {}", cloning.name));
            return self.show_made(Made::Clone, notice, cx);
        }
        let started_on = self.project_id();
        let clone = self.projects.update(cx, |projects, cx| {
            projects.clone_repository(url.clone(), path, cx)
        });
        let name: SharedString = name.into();
        let task = cx.spawn_in(window, {
            let name = name.clone();
            async move |this, cx| {
                let cloned = clone.await;
                this.update_in(cx, |this, window, cx| {
                    this.cloning = None;
                    let notice = match cloned {
                        Ok(project) => {
                            if this.project_id() == started_on {
                                this.show_project(project, window, cx);
                            }
                            cloned_notice(&name)
                        }
                        Err(error) => clone_failed_notice(&url, &error),
                    };
                    this.show_made(Made::Clone, notice, cx);
                })
                .ok();
            }
        });
        self.cloning = Some(Cloning { name, _task: task });
        cx.notify();
    }

    /// Makes an empty repository at `path` and shows it, or says on the activity why Git
    /// refused.
    fn create(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let create = self
            .projects
            .update(cx, |projects, cx| projects.create(path.clone(), cx));
        cx.spawn_in(window, async move |this, cx| {
            let created = create.await;
            this.update_in(cx, |this, window, cx| match created {
                Ok(project) => this.show_project(project, window, cx),
                Err(error) => this.show_made(Made::New, create_failed_notice(&path, &error), cx),
            })
            .ok();
        })
        .detach();
    }

    fn show_made(&mut self, made: Made, notice: Notice, cx: &mut Context<Self>) {
        let clear = |this: &mut Self| this.made_notice.clear();
        self.made_notice.show(made, notice, clear, cx);
        cx.notify();
    }

    /// The clone running, with a hint when another was asked for, or how the last repository made
    /// went, for the title bar. A refused create shows over a clone still running, as the newer
    /// news.
    pub(super) fn made_activity(&self) -> Option<Activity> {
        let activity = Activity::unknown("made");
        let shown = self.made_notice.shown();
        if let Some(cloning) = &self.cloning
            && !matches!(shown, Some((Made::New, _)))
        {
            let tooltip = self.made_notice.tooltip(Made::Clone);
            return Some(
                activity
                    .label(format!("Cloning {}", cloning.name))
                    .outcome(self.made_notice.tone(Made::Clone))
                    .notice(tooltip.map(IntoElement::into_any_element)),
            );
        }
        let (made, notice) = shown?;
        let label: SharedString = match notice.severity {
            Severity::Error => made.failed().into(),
            _ => notice.title.clone(),
        };
        let tooltip = self.made_notice.tooltip(made);
        Some(
            activity
                .label(label)
                .outcome(self.made_notice.tone(made))
                .notice(tooltip.map(IntoElement::into_any_element))
                .leaves_after(NOTICE_FOR),
        )
    }

    /// Shows `name` cloning, as if a clone had just started.
    #[cfg(feature = "mocks")]
    pub(super) fn show_cloning(&mut self, name: &str) {
        self.cloning = Some(Cloning {
            name: name.to_string().into(),
            _task: Task::ready(()),
        });
    }

    /// Shows `name` cloning when another clone was just asked for.
    #[cfg(feature = "mocks")]
    pub(super) fn show_cloning_asked_again(&mut self, name: &str) {
        self.show_cloning(name);
        let notice = Notice::hint(format!("Already cloning {name}"));
        self.made_notice = crate::control_notice::ControlNotice::lasting(Made::Clone, notice);
    }

    /// Shows `name` cloned, as if the clone had just finished.
    #[cfg(feature = "mocks")]
    pub(super) fn show_cloned(&mut self, name: &str) {
        let notice = cloned_notice(name);
        self.made_notice = crate::control_notice::ControlNotice::lasting(Made::Clone, notice);
    }

    /// Shows Git refusing to clone `url` with `error`, as if it just had.
    #[cfg(feature = "mocks")]
    pub(super) fn show_clone_failed(&mut self, url: &str, error: &str) {
        let notice = clone_failed_notice(url, &anyhow::anyhow!(error.to_owned()));
        self.made_notice = crate::control_notice::ControlNotice::lasting(Made::Clone, notice);
    }

    /// Shows Git refusing to make a repository at `path` with `error`, as if it just had.
    #[cfg(feature = "mocks")]
    pub(super) fn show_create_failed(&mut self, path: &Path, error: &str) {
        let notice = create_failed_notice(path, &anyhow::anyhow!(error.to_owned()));
        self.made_notice = crate::control_notice::ControlNotice::lasting(Made::New, notice);
    }
}

fn cloned_notice(name: &str) -> Notice {
    Notice::done(format!("Cloned {name}"), Origin::Git)
}

/// Titled as `Projects` holds the failure, so the badge's row and the activity's tooltip match.
fn clone_failed_notice(url: &str, error: &anyhow::Error) -> Notice {
    Notice::failed(format!("Couldn't clone {url}"), Origin::Git, error)
}

/// Titled as `Projects` holds the failure, as a clone's is.
fn create_failed_notice(path: &Path, error: &anyhow::Error) -> Notice {
    let title = format!("Couldn't create {}", path.display());
    Notice::failed(title, Origin::Git, error)
}

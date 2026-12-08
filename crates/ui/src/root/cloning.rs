//! Cloning from the palette: asks where to when the row says to, shows the clone running in the
//! title bar's activity and then how it went, and opens the clone.

use std::path::PathBuf;

use components::Activity;
use gpui::{Context, SharedString, Task, Window, prelude::*};
use model::{Notice, Origin, Severity};

use super::Pensive;
use crate::{control_notice::NOTICE_FOR, palette::CloneRequest};

/// A clone Git is making.
pub(super) struct Cloning {
    /// The repository's name, such as zed.
    name: SharedString,
    _task: Task<()>,
}

/// The title bar's activity, as the control a clone's notice is about.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct CloneActivity;

impl Pensive {
    /// Clones what `request` names into the folder it names, or one the user picks.
    pub(super) fn clone_repository(
        &mut self,
        request: CloneRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_palette(window, cx);
        let CloneRequest { url, name, into } = request;
        let Some(into) = into else {
            let picked = self.ask_for_folder("Clone Here", cx);
            cx.spawn_in(window, async move |this, cx| {
                let Some(folder) = picked.await else {
                    return;
                };
                this.update_in(cx, |this, window, cx| {
                    this.start_clone(url, folder.join(&name), name, window, cx)
                })
                .ok();
            })
            .detach();
            return;
        };
        self.start_clone(url, into.join(&name), name, window, cx);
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
            return self.show_clone_notice(notice, cx);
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
                    this.show_clone_notice(notice, cx);
                })
                .ok();
            }
        });
        self.cloning = Some(Cloning { name, _task: task });
        cx.notify();
    }

    fn show_clone_notice(&mut self, notice: Notice, cx: &mut Context<Self>) {
        let clear = |this: &mut Self| this.clone_notice.clear();
        self.clone_notice.show(CloneActivity, notice, clear, cx);
        cx.notify();
    }

    /// The clone running, with a hint when another was asked for, or how the last one went, for
    /// the title bar.
    pub(super) fn clone_activity(&self) -> Option<Activity> {
        let activity = Activity::unknown("clone");
        let tooltip = self.clone_notice.tooltip(CloneActivity);
        if let Some(cloning) = &self.cloning {
            return Some(
                activity
                    .label(format!("Cloning {}", cloning.name))
                    .outcome(self.clone_notice.tone(CloneActivity))
                    .notice(tooltip.map(IntoElement::into_any_element)),
            );
        }
        let notice = self.clone_notice.on(CloneActivity)?;
        let label: SharedString = match notice.severity {
            Severity::Error => "Couldn't clone".into(),
            _ => notice.title.clone(),
        };
        Some(
            activity
                .label(label)
                .outcome(self.clone_notice.tone(CloneActivity))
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
        self.clone_notice = crate::control_notice::ControlNotice::lasting(CloneActivity, notice);
    }

    /// Shows `name` cloned, as if the clone had just finished.
    #[cfg(feature = "mocks")]
    pub(super) fn show_cloned(&mut self, name: &str) {
        let notice = cloned_notice(name);
        self.clone_notice = crate::control_notice::ControlNotice::lasting(CloneActivity, notice);
    }

    /// Shows Git refusing to clone `url` with `error`, as if it just had.
    #[cfg(feature = "mocks")]
    pub(super) fn show_clone_failed(&mut self, url: &str, error: &str) {
        let notice = clone_failed_notice(url, &anyhow::anyhow!(error.to_owned()));
        self.clone_notice = crate::control_notice::ControlNotice::lasting(CloneActivity, notice);
    }
}

fn cloned_notice(name: &str) -> Notice {
    Notice::done(format!("Cloned {name}"), Origin::Git)
}

/// Titled as `Projects` holds the failure, so the badge's row and the activity's tooltip match.
fn clone_failed_notice(url: &str, error: &anyhow::Error) -> Notice {
    Notice::failed(format!("Couldn't clone {url}"), Origin::Git, error)
}

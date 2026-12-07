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
    /// project meanwhile. One clone runs at a time.
    fn start_clone(
        &mut self,
        url: String,
        path: PathBuf,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.cloning.is_some() {
            return;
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
                            Notice::done(format!("Cloned {name}"), Origin::Git)
                        }
                        Err(error) => {
                            Notice::failed(format!("Couldn't clone {url}"), Origin::Git, &error)
                        }
                    };
                    let clear = |this: &mut Self| this.clone_notice.clear();
                    this.clone_notice.show(CloneActivity, notice, clear, cx);
                    cx.notify();
                })
                .ok();
            }
        });
        self.cloning = Some(Cloning { name, _task: task });
        cx.notify();
    }

    /// The clone running, or how the last one went, for the title bar.
    pub(super) fn clone_activity(&self) -> Option<Activity> {
        let activity = Activity::unknown("clone");
        if let Some(cloning) = &self.cloning {
            return Some(activity.label(format!("Cloning {}", cloning.name)));
        }
        let notice = self.clone_notice.on(CloneActivity)?;
        let label: SharedString = match notice.severity {
            Severity::Error => "Couldn't clone".into(),
            _ => notice.title.clone(),
        };
        let tooltip = self.clone_notice.tooltip(CloneActivity);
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

    /// Shows how a clone of `name` went: cloned, or refused with Git's `error`.
    #[cfg(feature = "mocks")]
    pub(super) fn show_cloned(&mut self, name: &str, error: Option<&str>) {
        use crate::control_notice::ControlNotice;

        let notice = match error {
            Some(error) => Notice::failed(
                format!("Couldn't clone {name}"),
                Origin::Git,
                &anyhow::anyhow!(error.to_owned()),
            ),
            None => Notice::done(format!("Cloned {name}"), Origin::Git),
        };
        self.clone_notice = ControlNotice::lasting(CloneActivity, notice);
    }
}

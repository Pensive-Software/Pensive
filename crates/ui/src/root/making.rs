//! Making a repository from the palette, a clone or a new one: asks where to when the row says
//! to, shows a clone running in every window's title bar activity and then how it went, and opens
//! what it made in the window that asked. A new repository is made at once, so its activity only
//! shows if Git refuses.

use std::path::PathBuf;

use anyhow::Result;
use components::Activity;
use gpui::{App, Context, Entity, SharedString, Task, Window, prelude::*};
use model::{Finished, Notice, Operation, ProjectId, Projects, Severity};

use super::Pensive;
use crate::{control_notice::NOTICE_FOR, palette::NewRepository};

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
            Some(url) => self.start_clone(url, path, window, cx),
            None => self.create(path, window, cx),
        }
    }

    /// Clones `url` into `path`, then shows the clone, unless the window moved on to another
    /// project meanwhile. One clone runs at a time, and the activity says so to a second.
    fn start_clone(
        &mut self,
        url: String,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(name) = self.projects.read(cx).cloning() {
            let notice = Notice::hint(format!("Already cloning {name}"));
            return self.show_made(Made::Clone, notice, cx);
        }
        let clone = self
            .projects
            .update(cx, |projects, cx| projects.clone_repository(url, path, cx));
        self.show_when_made(clone, None, window, cx);
    }

    /// Makes an empty repository at `path` and shows it, or says on this window's activity why
    /// Git refused. Other windows don't show it, since it's done before the user looks away.
    fn create(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.creating.push(path.clone());
        // Claimed now, as Git may answer before the next frame claims it.
        if window.is_window_active() {
            let claim = self.projects.read(cx).claim_create(&path);
            self.made_claims.push(claim);
        }
        let create = self
            .projects
            .update(cx, |projects, cx| projects.create(path.clone(), cx));
        self.show_when_made(create, Some(path), window, cx);
    }

    /// Shows the project `made` makes, unless the window moved on to another project meanwhile.
    /// A new repository's failure at `created_at` shows here.
    fn show_when_made(
        &mut self,
        made: Task<Result<ProjectId>>,
        created_at: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let started_on = self.project_id();
        cx.spawn_in(window, async move |this, cx| {
            let made = made.await;
            this.update_in(cx, |this, window, cx| {
                if let Some(path) = &created_at {
                    this.creating.retain(|creating| creating != path);
                }
                match made {
                    Ok(project) if this.project_id() == started_on => {
                        this.show_project(project, window, cx)
                    }
                    Ok(_) => {}
                    Err(error) => {
                        if let Some(path) = created_at {
                            let failed = Operation::Create { path }.failed(&error);
                            this.show_made(Made::New, failed, cx);
                        }
                    }
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Shows how a clone went, whichever window asked for it.
    pub(super) fn made(
        &mut self,
        _: Entity<Projects>,
        finished: &Finished,
        cx: &mut Context<Self>,
    ) {
        if let Operation::Clone { .. } = finished.operation {
            self.show_made(Made::Clone, finished.notice.clone(), cx);
        }
    }

    fn show_made(&mut self, made: Made, notice: Notice, cx: &mut Context<Self>) {
        self.made_notice
            .show(made, notice, |this| &mut this.made_notice, cx);
        cx.notify();
    }

    /// The title bar's claims while the window is active: on every clone, and on each new
    /// repository this window asked for.
    pub(super) fn claim_made(&mut self, window: &Window, cx: &App) {
        self.made_claims.clear();
        if !window.is_window_active() {
            return;
        }
        let projects = self.projects.read(cx);
        self.made_claims.push(projects.claim_clones());
        let creating = self.creating.iter();
        self.made_claims
            .extend(creating.map(|path| projects.claim_create(path)));
    }

    /// The clone running, with a hint when another was asked for, or how the last repository made
    /// went, for the title bar. A refused create shows over a clone still running, as the newer
    /// news.
    pub(super) fn made_activity(&self, cx: &App) -> Option<Activity> {
        let activity = Activity::unknown("made");
        let shown = self.made_notice.shown();
        if let Some(cloning) = self.projects.read(cx).cloning()
            && !matches!(shown, Some((Made::New, _)))
        {
            let tooltip = self.made_notice.tooltip(Made::Clone);
            return Some(
                activity
                    .label(format!("Cloning {cloning}"))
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
    pub(super) fn show_cloning(&mut self, name: &str, cx: &mut App) {
        let operation = clone_of(name);
        self.projects
            .update(cx, |projects, _| projects.show_running(operation));
    }

    /// Shows `name` cloning when another clone was just asked for.
    #[cfg(feature = "mocks")]
    pub(super) fn show_cloning_asked_again(&mut self, name: &str, cx: &mut App) {
        self.show_cloning(name, cx);
        let notice = Notice::hint(format!("Already cloning {name}"));
        self.made_notice.show_lasting(Made::Clone, notice);
    }

    /// Shows `name` cloned, as if the clone had just finished.
    #[cfg(feature = "mocks")]
    pub(super) fn show_cloned(&mut self, name: &str) {
        let notice = clone_of(name).done();
        self.made_notice.show_lasting(Made::Clone, notice);
    }

    /// Shows Git refusing to clone `url` with `error`, as if it just had.
    #[cfg(feature = "mocks")]
    pub(super) fn show_clone_failed(&mut self, url: &str, error: &str) {
        // Only the URL shows in the notice.
        let operation = Operation::Clone {
            url: url.into(),
            path: PathBuf::new(),
        };
        let notice = operation.failed(&anyhow::anyhow!(error.to_owned()));
        self.made_notice.show_lasting(Made::Clone, notice);
    }

    /// Shows Git refusing to make a repository at `path` with `error`, as if it just had.
    #[cfg(feature = "mocks")]
    pub(super) fn show_create_failed(&mut self, path: &std::path::Path, error: &str) {
        let operation = Operation::Create { path: path.into() };
        let notice = operation.failed(&anyhow::anyhow!(error.to_owned()));
        self.made_notice.show_lasting(Made::New, notice);
    }
}

/// A clone of zed-industries' `name` into ~/Projects.
#[cfg(feature = "mocks")]
fn clone_of(name: &str) -> Operation {
    Operation::Clone {
        url: format!("https://github.com/zed-industries/{name}.git"),
        path: PathBuf::from("~/Projects").join(name),
    }
}

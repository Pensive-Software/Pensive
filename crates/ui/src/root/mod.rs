//! The view that fills each window: the title bar over the landing screen with no project open,
//! otherwise over the project, or over Settings in place of either, with the command palette over
//! them when Ctrl K opens it.

#[cfg(feature = "mocks")]
mod mocks;
mod screen;

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use components::{
    RunAction, RunButton, RunChoice, Spinner, TitleBar, TitleBarProject, TrustDialog,
};
use gpui::{
    Animation, AnimationExt, AnyElement, App, Bounds, Context, DisplayId, Entity, FocusHandle,
    Focusable, MouseButton, PathPromptOptions, Pixels, SharedString, Size, Subscription, Task,
    TitlebarOptions, Window, WindowBounds, WindowDecorations, WindowOptions, actions, div,
    prelude::*, px, size, svg,
};
#[cfg(feature = "mocks")]
pub(crate) use mocks::mocks;
use model::{Checkout, Desktop, Notice, Notices, Origin, ProjectId, Projects};
use screen::{Launch, Screen, ShownProject, ShownSettings};
use settings::Scope;
use theme::{ActiveTheme, Dp, Typeset, dp};

#[cfg(feature = "mocks")]
use crate::mock_browser::{MockBrowser, MockBrowserEvent, MockMode, ViewMocks};
use crate::{
    NOTICE_FOR, clear_after, key_binding,
    notices::{self, NoticeOverlay},
    palette::{Keyword, OPEN_ON, PaletteEvent, PaletteView, Tab, scrim},
    project::{ProjectView, TrustWanted},
    rail_gear::GearClicked,
    settings::{SettingsEvent, SettingsView},
    shortcut::shortcut,
    view_callback, view_callback_with,
    window_frame::{draws_window_controls, window_frame},
};

actions!(
    pensive,
    [
        OpenPalette,
        OpenActive,
        ClosePalette,
        OpenSettings,
        OpenFolder,
        SwitchBranch,
        ZoomIn,
        ZoomOut,
        ResetZoom,
        NotNow
    ]
);

/// Set on the window while the palette is open over a project, so Escape closes it wherever
/// focus is.
const PALETTE_OVERLAY: &str = "PaletteOverlay";

/// Set on the dialog that asks whether to trust the project's repository, so Escape answers Not
/// now.
const TRUST_PROMPT: &str = "TrustPrompt";

pub(crate) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        key_binding("secondary-k", OpenPalette, None, cx),
        key_binding("secondary-shift-k", OpenActive, None, cx),
        key_binding("secondary-,", OpenSettings, None, cx),
        key_binding("secondary-o", OpenFolder, None, cx),
        key_binding("secondary-b", SwitchBranch, None, cx),
        key_binding("secondary-=", ZoomIn, None, cx),
        key_binding("secondary--", ZoomOut, None, cx),
        key_binding("secondary-0", ResetZoom, None, cx),
        key_binding("escape", ClosePalette, Some(PALETTE_OVERLAY), cx),
        key_binding("escape", NotNow, Some(TRUST_PROMPT), cx),
    ]);
}

pub struct Pensive {
    projects: Entity<Projects>,
    screen: Screen,
    palette: Entity<PaletteView>,
    /// Shown in place of the project or the landing screen while open.
    settings: Option<ShownSettings>,
    notices: Entity<NoticeOverlay>,
    /// What the Run button had to say when last clicked, until the task clears it.
    run_notice: Option<(Notice, Task<()>)>,
    /// The trust dialog's, so Escape reaches it and typing doesn't reach the project behind.
    trust_focus: FocusHandle,
    /// Set while the window shows the mock browser, or a mock opened from it.
    #[cfg(feature = "mocks")]
    mocks: Option<MockMode>,
    /// Set once the first window stops launching, so what it shows then fades in.
    fades_in: bool,
    focus_handle: FocusHandle,
    _subscription: Subscription,
}

/// How long the first window waits before it shows a spinner.
const SLOW_LAUNCH: Duration = Duration::from_millis(300);
/// Half the landing screen's logo.
const LAUNCH_SPINNER: Dp = dp(32.);
/// How long the first window's content and spinner take to fade in.
const FADE_IN: Duration = Duration::from_millis(150);

impl Pensive {
    /// A window on `project`, or the landing screen when it's `None`.
    pub fn new(
        projects: Entity<Projects>,
        project: Option<ProjectId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut pensive = Self::blank(projects, window, cx);
        match project {
            None => pensive.open_palette(None, window, cx),
            Some(project) => pensive.show_project(project, window, cx),
        }
        pensive
    }

    /// The first window, blank until `opening` resolves and then on the worktree it names, or on
    /// the landing screen when it names none.
    pub fn launching(
        projects: Entity<Projects>,
        opening: Task<Option<(ProjectId, PathBuf)>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut pensive = Self::blank(projects, window, cx);
        pensive.screen = Screen::Launching(Launch::Waiting);
        window.focus(&pensive.focus_handle, cx);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SLOW_LAUNCH).await;
            this.update(cx, |this, cx| {
                if let Screen::Launching(launch @ Launch::Waiting) = &mut this.screen {
                    *launch = Launch::Slow;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.spawn_in(window, async move |this, cx| {
            let opened = opening.await;
            this.update_in(cx, |this, window, cx| {
                if !matches!(this.screen, Screen::Launching(_)) {
                    return;
                }
                match opened {
                    Some((project, worktree)) => this.show_worktree(project, worktree, window, cx),
                    None => this.open_palette(None, window, cx),
                }
            })
            .ok();
        })
        .detach();
        pensive
    }

    /// A window that shows nothing yet.
    fn blank(projects: Entity<Projects>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let palette = cx.new(|cx| PaletteView::new(projects.clone(), cx));
        let notices = cx.new(NoticeOverlay::new);
        cx.observe(&notices, |_, _, cx| cx.notify()).detach();
        let subscription = cx.subscribe_in(&palette, window, Self::on_palette_event);
        // The list of trusted repositories can arrive after the project shows.
        cx.observe_in(&projects, window, |pensive, _, window, cx| {
            pensive.focus_trust_dialog(window, cx)
        })
        .detach();
        Self {
            projects,
            screen: Screen::Landing,
            palette,
            settings: None,
            notices,
            run_notice: None,
            trust_focus: cx.focus_handle(),
            #[cfg(feature = "mocks")]
            mocks: None,
            fades_in: false,
            focus_handle: cx.focus_handle(),
            _subscription: subscription,
        }
    }

    /// Ends the wait at launch, so what it opens no longer replaces what the window shows.
    fn land(&mut self) {
        if let Screen::Launching(_) = self.screen {
            self.screen = Screen::Landing;
            self.fades_in = true;
        }
    }

    /// Shows Settings in place of the project or the landing screen.
    pub(crate) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(feature = "mocks")]
        self.leave_mocks(cx);
        self.land();
        let view = match &self.settings {
            Some(settings) => settings.view.clone(),
            None => {
                let project = self.project_id().and_then(|id| {
                    let project = self.projects.read(cx).project(id)?;
                    Some((id.0, project.name.clone()))
                });
                let view = cx.new(|cx| SettingsView::new(project, cx));
                let closed =
                    cx.subscribe_in(&view, window, |pensive, _, event, window, cx| match event {
                        SettingsEvent::Close => pensive.close_settings(window, cx),
                    });
                let gear = cx.subscribe_in(&view, window, Self::use_gear);
                self.settings = Some(ShownSettings {
                    view: view.clone(),
                    _subscriptions: [closed, gear],
                });
                view
            }
        };
        self.screen.close_palette();
        window.focus(&view.focus_handle(cx), cx);
        cx.notify();
    }

    /// Opens Settings, or closes it when it's open. `new_window` opens it in a window of its own.
    fn use_gear<V>(
        &mut self,
        _: &Entity<V>,
        gear: &GearClicked,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if gear.new_window {
            let worktree = self
                .shown_worktree(cx)
                .map(|(_, worktree)| worktree.to_path_buf());
            let projects = self.projects.clone();
            open_beside(window, projects, self.project_id(), worktree, true, cx);
        } else if self.settings.is_some() {
            self.close_settings(window, cx);
        } else {
            self.open_settings(window, cx);
        }
    }

    /// Back to the project, or to the landing screen and its palette.
    fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings = None;
        self.focus_content(window, cx);
        cx.notify();
    }

    #[cfg(any(test, feature = "mocks"))]
    pub(crate) fn settings_view(&self) -> Option<Entity<SettingsView>> {
        Some(self.settings.as_ref()?.view.clone())
    }

    pub(crate) fn project_view(&self) -> Option<Entity<ProjectView>> {
        Some(self.screen.project()?.view.clone())
    }

    fn project_id(&self) -> Option<ProjectId> {
        self.screen.project().map(|shown| shown.id)
    }

    /// Whether the palette is open over a project. The landing screen shows it in place of one.
    fn palette_open(&self) -> bool {
        self.screen
            .project()
            .is_some_and(|shown| shown.palette_open)
    }

    /// Opens the palette on `tab`, or on the tab the `palette.open_on` setting names. On the
    /// landing screen it's already open, so this starts over, and Settings closes to show it.
    /// While the trust dialog asks, it waits for an answer.
    pub fn open_palette(&mut self, tab: Option<Tab>, window: &mut Window, cx: &mut Context<Self>) {
        if self.asking_trust(cx).is_some() {
            return;
        }
        self.land();
        let overlay = match self.screen.project_mut() {
            Some(shown) => {
                shown.palette_open = true;
                true
            }
            None => {
                self.settings = None;
                false
            }
        };
        let tab = tab.unwrap_or_else(|| OPEN_ON.get(cx));
        let project = self.project_id();
        self.palette
            .update(cx, |palette, cx| palette.reset(project, tab, overlay, cx));
        window.focus(&self.palette.focus_handle(cx), cx);
        cx.notify();
    }

    /// Opens the palette narrowed to `keyword`, as the title bar's crumbs do.
    fn open_palette_scoped(
        &mut self,
        keyword: Keyword,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_palette(None, window, cx);
        self.palette
            .update(cx, |palette, cx| palette.set_keyword(Some(keyword), cx));
    }

    /// Shows `project`'s main worktree.
    fn show_project(&mut self, project: ProjectId, window: &mut Window, cx: &mut Context<Self>) {
        let projects = self.projects.read(cx);
        let Some(root) = projects
            .project(project)
            .map(|it| it.repository.root.clone())
        else {
            return;
        };
        self.show_worktree(project, root, window, cx);
    }

    /// Shows `project`'s worktree at `worktree`, with a fresh view unless it's the one already
    /// shown.
    fn show_worktree(
        &mut self,
        project: ProjectId,
        worktree: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        #[cfg(feature = "mocks")]
        self.leave_mocks(cx);
        self.land();
        self.settings = None;
        if self.shown_worktree(cx) != Some((project, &worktree)) {
            let projects = self.projects.clone();
            let width = self
                .screen
                .project()
                .map(|shown| shown.view.read(cx).panel_width());
            let view = cx.new(|cx| {
                let mut view = ProjectView::new(projects, project, worktree.clone(), window, cx);
                if let Some(width) = width {
                    view.set_panel_width(width);
                }
                view
            });
            let gear = cx.subscribe_in(&view, window, Self::use_gear);
            let trust = cx.subscribe_in(&view, window, |this, _, _: &TrustWanted, window, cx| {
                this.ask_trust(window, cx)
            });
            let new_project = self.project_id() != Some(project);
            self.projects.update(cx, |projects, cx| {
                if new_project {
                    projects.read_run_configs(project, cx).detach();
                    projects.read_themes(project, cx).detach();
                }
                projects.shown(project, worktree, cx);
            });
            self.screen.show(project, view, [gear, trust]);
        }
        if let Some(shown) = self.screen.project() {
            window.focus(&shown.view.focus_handle(cx), cx);
        }
        self.focus_trust_dialog(window, cx);
        cx.notify();
    }

    /// The project the trust dialog asks about: the one shown, when its repository isn't
    /// trusted and the dialog wasn't answered Not now. It waits while Settings or a mock covers
    /// the project.
    fn asking_trust(&self, cx: &App) -> Option<ProjectId> {
        #[cfg(feature = "mocks")]
        if self.mocks.is_some() {
            return None;
        }
        let shown = self.screen.project().filter(|_| self.settings.is_none())?;
        let untrusted = self.projects.read(cx).trusts(shown.id) == Some(false);
        (untrusted && !shown.not_now).then_some(shown.id)
    }

    /// Moves focus to the trust dialog while it asks, so nothing typed reaches the project.
    fn focus_trust_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.asking_trust(cx).is_some() && !self.trust_focus.contains_focused(window, cx) {
            window.focus(&self.trust_focus, cx);
            cx.notify();
        }
    }

    /// Opens the trust dialog again after Not now, as the Restricted crumb and Run do, closing
    /// Settings to show it.
    fn ask_trust(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings = None;
        if let Some(shown) = self.screen.project_mut() {
            shown.not_now = false;
        }
        self.focus_trust_dialog(window, cx);
        cx.notify();
    }

    /// Trusts the shown project's repository, or leaves it restricted until the window next
    /// opens it.
    fn answer_trust(&mut self, trusted: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.asking_trust(cx) else {
            return;
        };
        if trusted {
            self.projects
                .update(cx, |projects, cx| projects.set_trust(project, true, cx));
        } else if let Some(shown) = self.screen.project_mut() {
            shown.not_now = true;
        }
        self.focus_content(window, cx);
        cx.notify();
    }

    /// The trust dialog over the project, on the palette's scrim. A click on the scrim doesn't
    /// answer it.
    fn trust_dialog(&self, project: ProjectId, cx: &Context<Self>) -> AnyElement {
        let path = self
            .projects
            .read(cx)
            .project(project)
            .map(|project| Desktop::global(cx).shown(&project.repository.root))
            .unwrap_or_default();
        div()
            .id("trust-scrim")
            .occlude()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(scrim(cx))
            .key_context(TRUST_PROMPT)
            .track_focus(&self.trust_focus)
            .on_action(cx.listener(|pensive, _: &NotNow, window, cx| {
                pensive.answer_trust(false, window, cx)
            }))
            .child(
                TrustDialog::new("trust-dialog", path)
                    .not_now_keys(shortcut(&NotNow, cx))
                    .on_trust(view_callback(cx, |this: &mut Self, window, cx| {
                        this.answer_trust(true, window, cx)
                    }))
                    .on_not_now(view_callback(cx, |this: &mut Self, window, cx| {
                        this.answer_trust(false, window, cx)
                    })),
            )
            .into_any_element()
    }

    /// Asks for a folder, then shows the worktree it's in. A folder outside any repository leaves
    /// the window as it was, and Projects reports why.
    fn open_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let path = match picked.await {
                Ok(Ok(paths)) => paths.and_then(|paths| paths.into_iter().next()),
                Ok(Err(error)) => {
                    let notice = Notice::failed("Couldn't ask for a folder", Origin::Ui, &error);
                    cx.update(|_, cx| Notices::post(notice, cx)).ok();
                    None
                }
                // The dialog went away without an answer.
                Err(_) => None,
            };
            let Some(path) = path else {
                return;
            };
            let Ok(opened) = this.update(cx, |this, cx| {
                this.projects
                    .update(cx, |projects, cx| projects.open(path.clone(), cx))
            }) else {
                return;
            };
            if let Ok(project) = opened.await {
                this.update_in(cx, |this, window, cx| {
                    let worktree = this
                        .projects
                        .read(cx)
                        .project(project)
                        .map(|it| it.repository.worktree_containing(&path).to_path_buf());
                    if let Some(worktree) = worktree {
                        this.show_worktree(project, worktree, window, cx);
                    }
                    this.close_palette(window, cx);
                })
                .ok();
            }
        })
        .detach();
    }

    fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.screen.project().is_none() {
            return;
        }
        self.screen.close_palette();
        self.focus_content(window, cx);
        cx.notify();
    }

    /// Focuses what the window shows: Settings, the project, or the landing screen's palette.
    fn focus_content(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.asking_trust(cx).is_some() {
            return self.focus_trust_dialog(window, cx);
        }
        match (&self.settings, &self.screen) {
            (Some(settings), _) => window.focus(&settings.view.focus_handle(cx), cx),
            (None, Screen::Project(shown)) => window.focus(&shown.view.focus_handle(cx), cx),
            (None, Screen::Launching(_) | Screen::Landing) => self.open_palette(None, window, cx),
        }
    }

    fn on_palette_event(
        &mut self,
        _: &Entity<PaletteView>,
        event: &PaletteEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match *event {
            PaletteEvent::Open {
                project,
                ref worktree,
                new_window: true,
            } => {
                let worktree = worktree.clone();
                open_beside(
                    window,
                    self.projects.clone(),
                    Some(project),
                    worktree,
                    false,
                    cx,
                );
                self.close_palette(window, cx);
            }
            PaletteEvent::Open {
                project,
                ref worktree,
                ..
            } => {
                match worktree {
                    Some(worktree) => self.show_worktree(project, worktree.clone(), window, cx),
                    None => self.show_project(project, window, cx),
                }
                self.close_palette(window, cx);
            }
            PaletteEvent::OpenSettings { at } => {
                self.open_settings(window, cx);
                if let (Some(place), Some(settings)) = (at, &self.settings) {
                    settings
                        .view
                        .update(cx, |view, cx| view.jump_to_place(place, cx));
                }
            }
            PaletteEvent::OpenFolder => {
                self.close_palette(window, cx);
                self.open_folder(window, cx);
            }
            PaletteEvent::CheckOut {
                project,
                ref checkout,
            } => self.check_out(project, checkout.clone(), window, cx),
            PaletteEvent::Commit => {
                self.close_palette(window, cx);
                if let Some(view) = self.project_view() {
                    view.update(cx, |view, cx| view.focus_commit_message(window, cx));
                }
            }
            PaletteEvent::Sync(control) => {
                self.close_palette(window, cx);
                if let Some(view) = self.project_view() {
                    view.update(cx, |view, cx| view.sync(control, cx));
                }
            }
            PaletteEvent::Dismiss => self.close_palette(window, cx),
        }
    }

    /// Checks out a branch in the worktree shown, or in `project`'s main worktree, which it shows,
    /// when another project is shown.
    fn check_out(
        &mut self,
        project: ProjectId,
        checkout: Checkout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.shown_worktree(cx) {
            Some((shown, worktree)) if shown == project => {
                let worktree = worktree.to_path_buf();
                self.show_worktree(project, worktree, window, cx);
            }
            _ => self.show_project(project, window, cx),
        }
        self.close_palette(window, cx);
        if let Some(view) = self.project_view() {
            view.update(cx, |view, cx| view.check_out(checkout, cx));
        }
    }

    /// Whether this is the window's own view rather than one inside a mock.
    fn is_window_root(&self, window: &Window, cx: &Context<Self>) -> bool {
        window.root::<Self>().flatten() == Some(cx.entity())
    }

    /// Ctrl Shift M: the browser from anywhere, closing the palette, back to it from a mock, or
    /// out of it.
    #[cfg(feature = "mocks")]
    pub(crate) fn view_mocks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &mut self.mocks {
            None => {
                let browser = cx.new(MockBrowser::new);
                let subscription = cx.subscribe_in(&browser, window, Self::on_mock_browser_event);
                self.mocks = Some(MockMode::new(browser, subscription, cx));
                self.screen.close_palette();
            }
            Some(mode) if mode.shown.is_some() => mode.restore(cx),
            Some(_) => return self.back_from_mocks(window, cx),
        }
        if let Some(mode) = &self.mocks {
            window.focus(&mode.browser.focus_handle(cx), cx);
        }
        cx.notify();
    }

    #[cfg(feature = "mocks")]
    fn on_mock_browser_event(
        &mut self,
        _: &Entity<MockBrowser>,
        event: &MockBrowserEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            MockBrowserEvent::Open { mock, component } => {
                self.open_mock(mock.clone(), *component, window, cx)
            }
            MockBrowserEvent::Back => self.back_from_mocks(window, cx),
        }
    }

    #[cfg(feature = "mocks")]
    pub(crate) fn open_mock(
        &mut self,
        mock: mock::Mock,
        component: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(mode) = &mut self.mocks {
            window.focus(&self.focus_handle, cx);
            mode.show(mock, component, window, cx);
            cx.notify();
        }
    }

    #[cfg(feature = "mocks")]
    pub(crate) fn notices(&self) -> Entity<NoticeOverlay> {
        self.notices.clone()
    }

    #[cfg(feature = "mocks")]
    pub(crate) fn mock_browser(&self) -> Option<Entity<MockBrowser>> {
        Some(self.mocks.as_ref()?.browser.clone())
    }

    /// Out of the mocks, to the project or landing screen as it was.
    #[cfg(feature = "mocks")]
    fn back_from_mocks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_mocks(cx);
        self.focus_content(window, cx);
    }

    #[cfg(feature = "mocks")]
    fn leave_mocks(&mut self, cx: &mut Context<Self>) {
        if let Some(mut mode) = self.mocks.take() {
            mode.restore(cx);
            cx.notify();
        }
    }

    fn shown_worktree<'a>(&self, cx: &'a App) -> Option<(ProjectId, &'a Path)> {
        let shown = self.screen.project()?;
        Some((shown.id, shown.view.read(cx).worktree()))
    }

    /// The branch checked out in the worktree shown, which the title bar names.
    fn shown_branch(&self, cx: &App) -> Option<SharedString> {
        let (project, worktree) = self.shown_worktree(cx)?;
        self.projects.read(cx).branch(project, worktree).cloned()
    }

    fn title_bar(&self, window: &Window, cx: &mut Context<Self>) -> TitleBar {
        let projects = self.projects.read(cx);
        let project = self.project_id().and_then(|id| {
            let project = projects.project(id)?;
            Some(TitleBarProject {
                initial: project.initial(),
                name: project.name.clone(),
                branch: self.shown_branch(cx),
            })
        });
        let has_project = project.is_some();
        let open = |keyword: Option<Keyword>| {
            view_callback(cx, move |this: &mut Self, window, cx| {
                match keyword.clone() {
                    Some(keyword) => this.open_palette_scoped(keyword, window, cx),
                    None => this.open_palette(None, window, cx),
                }
            })
        };
        let (errors, warnings, list_open) = self.notices.read(cx).badge(cx);
        let settings_open = self.settings.is_some();
        let title_bar = TitleBar::new(project)
            .controls(draws_window_controls(window))
            .notices(errors, warnings, list_open)
            .on_notices(view_callback(cx, |this: &mut Self, _, cx| {
                this.notices.update(cx, NoticeOverlay::toggle_list)
            }))
            .settings_open(settings_open);
        let Some(shown) = self.screen.project().filter(|_| has_project) else {
            return title_bar;
        };
        let restricted = self.projects.read(cx).trusts(shown.id) == Some(false)
            && self.asking_trust(cx).is_none();
        let title_bar = title_bar
            .run(self.run_button(shown, cx))
            .restricted(restricted)
            .on_restricted(view_callback(cx, |this: &mut Self, window, cx| {
                this.ask_trust(window, cx)
            }));
        if settings_open {
            let back = view_callback(cx, |this: &mut Self, window, cx| {
                this.close_settings(window, cx)
            });
            return title_bar.on_project(back);
        }
        title_bar
            .on_project(open(Some(Keyword::Project(None))))
            .on_branch(open(Some(Keyword::Branch)))
    }

    /// The Run button for the `shown` project's saved configurations. In a repository that isn't trusted,
    /// running asks for trust. Nothing runs them yet, so otherwise running answers with a
    /// notice.
    fn run_button(&self, shown: &ShownProject, cx: &Context<Self>) -> RunButton {
        let project = shown.id;
        let choices: Vec<RunChoice> = self
            .projects
            .read(cx)
            .run_configs(project)
            .iter()
            .map(|config| RunChoice {
                name: config.name.clone().into(),
                command: config.command.clone().into(),
            })
            .collect();
        let selected = (shown.run_choice < choices.len()).then_some(shown.run_choice);
        RunButton::new(choices, selected)
            .notice(
                self.run_notice
                    .as_ref()
                    .map(|(notice, _)| notices::tooltip(notice).into_any_element()),
            )
            .on_action(view_callback_with(
                cx,
                move |this: &mut Self, action: RunAction, window, cx| {
                    let runs = matches!(action, RunAction::Run | RunAction::Restart);
                    if runs && this.projects.read(cx).trusts(project) == Some(false) {
                        return this.ask_trust(window, cx);
                    }
                    let notice = match action {
                        RunAction::Choose(index) => {
                            if let Some(shown) = this.screen.project_mut() {
                                shown.run_choice = index;
                            }
                            cx.notify();
                            return;
                        }
                        RunAction::EditConfigs => Notice::not_wired("Editing run configurations"),
                        RunAction::OpenLog => Notice::not_wired("The run log"),
                        RunAction::Run | RunAction::Stop | RunAction::Restart => {
                            Notice::not_wired("Run")
                        }
                    };
                    let clear =
                        clear_after(NOTICE_FOR, |this: &mut Self| this.run_notice = None, cx);
                    this.run_notice = Some((notice, clear));
                    cx.notify();
                },
            ))
    }

    /// The palette at a fixed height, so centering it keeps the search field still as results
    /// change.
    fn palette_slot(&self) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .min_h_0()
            .h(PALETTE_HEIGHT)
            .debug_selector(|| "palette".into())
            .child(self.palette.clone())
    }

    fn launch_spinner(&self) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(fade_in(
                div().child(Spinner::new("launch-spinner").exact_size(LAUNCH_SPINNER)),
                "launch-spinner-fade",
            ))
    }

    fn landing(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let density = cx.density();
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_4()
            .py_8()
            .child(
                svg()
                    .path("logo.svg")
                    .size(dp(64.))
                    .flex_none()
                    .mb_2()
                    .text_color(theme.colors.text_strong),
            )
            .child(self.palette_slot())
            .child(
                div()
                    .flex_none()
                    .typeset(density.small)
                    .text_color(theme.colors.text_faint)
                    .children(shortcut(&OpenPalette, cx).map(|keys| {
                        format!("{keys} brings this palette back from anywhere in Pensive")
                    })),
            )
    }
}

/// `element` fading in from clear the first time it draws.
fn fade_in<E: Styled + IntoElement + 'static>(element: E, id: &'static str) -> impl IntoElement {
    element.with_animation(id, Animation::new(FADE_IN), |element, delta| {
        element.opacity(delta)
    })
}

/// The palette's height. A shorter window shrinks it.
const PALETTE_HEIGHT: Dp = dp(480.);

/// The share of a display's usable area that a windowed window takes.
const WINDOWED_SHARE: f32 = 0.75;
/// The windowed size when GPUI reports no display.
#[expect(
    clippy::disallowed_methods,
    reason = "window sizes are in window pixels"
)]
const FALLBACK_SIZE: Size<Pixels> = size(px(1280.), px(800.));
/// The smallest a window can be resized to.
#[expect(
    clippy::disallowed_methods,
    reason = "window sizes are in window pixels"
)]
const MIN_SIZE: Size<Pixels> = size(px(720.), px(480.));

/// Opens the app's first window, on what `opening` resolves to, as [`Pensive::launching`] does.
pub fn open_window(
    projects: Entity<Projects>,
    opening: Task<Option<(ProjectId, PathBuf)>>,
    cx: &mut App,
) {
    cx.open_window(window_options(first_window_bounds(cx)), |window, cx| {
        cx.new(|cx| Pensive::launching(projects, opening, window, cx))
    })
    .expect("failed to open a window");
}

/// Opens a window on `project`, with Settings open in it if `settings`. It opens windowed on
/// `window`'s display, so it doesn't hide the window it was opened from.
fn open_beside(
    window: &Window,
    projects: Entity<Projects>,
    project: Option<ProjectId>,
    worktree: Option<PathBuf>,
    settings: bool,
    cx: &mut App,
) {
    let bounds = WindowBounds::Windowed(windowed_bounds(window.display(cx).map(|d| d.id()), cx));
    open_with(projects, project, worktree, settings, bounds, cx);
}

/// The first window fills the screen, and un-maximizing it gives the windowed size.
pub(crate) fn first_window_bounds(cx: &App) -> WindowBounds {
    WindowBounds::Maximized(windowed_bounds(None, cx))
}

/// A window centered on `display`, sized as a share of it. With no display given it uses the
/// primary one, or the first GPUI knows, since Wayland reports no primary display.
fn windowed_bounds(display: Option<DisplayId>, cx: &App) -> Bounds<Pixels> {
    let display = display
        .and_then(|id| cx.find_display(id))
        .or_else(|| cx.primary_display())
        .or_else(|| cx.displays().into_iter().next());
    let size = display
        .as_ref()
        .map_or(FALLBACK_SIZE, |display| {
            display
                .visible_bounds()
                .size
                .map(|side| side * WINDOWED_SHARE)
        })
        .max(&MIN_SIZE);
    Bounds::centered(display.map(|display| display.id()), size, cx)
}

/// A Pensive window that opens at `bounds`.
pub(crate) fn window_options(bounds: WindowBounds) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(bounds),
        window_min_size: Some(MIN_SIZE),
        titlebar: Some(TitlebarOptions {
            title: Some("Pensive".into()),
            appears_transparent: true,
            traffic_light_position: Some(TitleBar::TRAFFIC_LIGHTS),
        }),
        window_decorations: Some(WindowDecorations::Client),
        app_id: Some("pensive".into()),
        icon: Some(assets::app_icon()),
        ..Default::default()
    }
}

/// Opens a window at `bounds` on `project` or the landing screen, with Settings open in it if
/// `settings`.
fn open_with(
    projects: Entity<Projects>,
    project: Option<ProjectId>,
    worktree: Option<PathBuf>,
    settings: bool,
    bounds: WindowBounds,
    cx: &mut App,
) {
    cx.open_window(window_options(bounds), |window, cx| {
        cx.new(|cx| {
            let mut pensive = Pensive::new(projects, project, window, cx);
            if let (Some(project), Some(worktree)) = (project, worktree) {
                pensive.show_worktree(project, worktree, window, cx);
            }
            if settings {
                pensive.open_settings(window, cx);
            }
            pensive
        })
    })
    .expect("failed to open a window");
}

impl Render for Pensive {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Settings and the theme follow this window's project for as long as it draws.
        self.project_id()
            .map_or(Scope::Everywhere, |id| Scope::Project(id.0))
            .read(cx);
        theme::install(cx);
        window.set_rem_size(theme::rem_size(cx));
        #[cfg(feature = "mocks")]
        let mocks = self.mocks.as_ref().map(|mode| mode.render(window, cx));
        #[cfg(not(feature = "mocks"))]
        let mocks: Option<gpui::AnyElement> = None;
        let screen = match mocks {
            Some(mocks) => mocks,
            None => {
                let title_bar = self.title_bar(window, cx);
                let content = match (&self.settings, &self.screen) {
                    (Some(settings), _) => settings.view.clone().into_any_element(),
                    (None, Screen::Launching(Launch::Waiting)) => div().into_any_element(),
                    (None, Screen::Launching(Launch::Slow)) => {
                        self.launch_spinner().into_any_element()
                    }
                    (None, Screen::Landing) => self.landing(cx).into_any_element(),
                    (None, Screen::Project(shown)) => shown.view.clone().into_any_element(),
                };
                let content = div().flex().flex_col().flex_1().min_h_0().child(content);
                let content = if self.fades_in {
                    fade_in(content, "launched").into_any_element()
                } else {
                    content.into_any_element()
                };
                div()
                    .flex()
                    .flex_col()
                    .size_full()
                    .child(title_bar)
                    .child(content)
                    .into_any_element()
            }
        };
        let trust_dialog = self
            .asking_trust(cx)
            .map(|project| self.trust_dialog(project, cx));
        let theme = cx.theme();
        let root = div()
            .id("pensive")
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .track_focus(&self.focus_handle)
            .bg(theme.colors.surface_app)
            .text_color(theme.colors.text)
            .font_family(theme.fonts.ui.clone())
            .on_action(cx.listener(|pensive, _: &OpenPalette, window, cx| {
                pensive.open_palette(None, window, cx)
            }))
            .on_action(cx.listener(|pensive, _: &OpenActive, window, cx| {
                pensive.open_palette(Some(Tab::Active), window, cx)
            }))
            .on_action(cx.listener(|pensive, _: &ClosePalette, window, cx| {
                pensive.close_palette(window, cx)
            }))
            .on_action(cx.listener(|pensive, _: &OpenSettings, window, cx| {
                pensive.open_settings(window, cx)
            }))
            .on_action(
                cx.listener(|pensive, _: &OpenFolder, window, cx| pensive.open_folder(window, cx)),
            )
            .on_action(cx.listener(|pensive, _: &SwitchBranch, window, cx| {
                pensive.open_palette_scoped(Keyword::Branch, window, cx)
            }))
            .on_action(|_: &ZoomIn, _, cx| theme::step_zoom(1, cx))
            .on_action(|_: &ZoomOut, _, cx| theme::step_zoom(-1, cx))
            .on_action(|_: &ResetZoom, _, cx| theme::reset_zoom(cx))
            .child(screen)
            .child(self.notices.clone())
            .when(self.palette_open(), |root| {
                root.key_context(PALETTE_OVERLAY).child(
                    div()
                        .id("scrim")
                        .occlude()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|pensive, _, window, cx| pensive.close_palette(window, cx)),
                        )
                        .absolute()
                        .inset_0()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .py_16()
                        .bg(scrim(cx))
                        .child(self.palette_slot()),
                )
            });
        let root = root.children(trust_dialog);
        #[cfg(feature = "mocks")]
        let root = root.on_action(cx.listener(|pensive, _: &ViewMocks, window, cx| {
            if pensive.is_window_root(window, cx) {
                pensive.view_mocks(window, cx)
            } else {
                cx.propagate()
            }
        }));
        // A window shown inside a mock leaves the frame to the real one.
        if self.is_window_root(window, cx) {
            window_frame(root.into_any_element(), window, cx)
        } else {
            root.into_any_element()
        }
    }
}

#[cfg(test)]
#[expect(
    clippy::disallowed_methods,
    reason = "tests click and scroll at window pixels"
)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext, point};
    use model::fixtures::HARBOR;

    use super::*;
    use crate::test_support::{click, pensive_window, secondary};

    fn palette_open(view: &Entity<Pensive>, cx: &mut VisualTestContext) -> bool {
        view.read_with(cx, |pensive, _| pensive.palette_open())
    }

    fn input_focused(view: &Entity<Pensive>, cx: &mut VisualTestContext) -> bool {
        cx.update(|window, cx| view.read(cx).palette.focus_handle(cx).is_focused(window))
    }

    /// The first window, on a launch that opens harbor's root once `takes` has passed.
    fn launching_window(
        takes: Duration,
        cx: &mut TestAppContext,
    ) -> (Entity<Pensive>, &mut VisualTestContext) {
        crate::test_support::init(cx);
        let projects = cx.new(|_| model::fixtures::projects());
        let executor = cx.executor();
        let opening = cx.executor().spawn(async move {
            executor.timer(takes).await;
            Some((HARBOR, PathBuf::from("~/code/harbor")))
        });
        let (view, cx) =
            cx.add_window_view(|window, cx| Pensive::launching(projects, opening, window, cx));
        cx.run_until_parked();
        (view, cx)
    }

    #[gpui::test]
    fn launch_shows_a_spinner_once_slow_then_the_worktree_it_opened(cx: &mut TestAppContext) {
        let (view, cx) = launching_window(Duration::from_secs(1), cx);
        let state = |cx: &mut VisualTestContext| {
            view.read_with(cx, |pensive, _| {
                let launch = match pensive.screen {
                    Screen::Launching(launch) => Some(launch),
                    Screen::Landing | Screen::Project(_) => None,
                };
                (launch, pensive.fades_in, pensive.project_id())
            })
        };
        assert_eq!(state(cx), (Some(Launch::Waiting), false, None));
        cx.executor().advance_clock(SLOW_LAUNCH);
        cx.run_until_parked();
        assert_eq!(state(cx), (Some(Launch::Slow), false, None));
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        assert_eq!(state(cx), (None, true, Some(HARBOR)));
    }

    #[gpui::test]
    fn what_is_picked_while_launching_stays_shown(cx: &mut TestAppContext) {
        let (view, cx) = launching_window(Duration::from_secs(1), cx);
        cx.dispatch_action(OpenSettings);
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        view.read_with(cx, |pensive, _| {
            assert!(pensive.settings.is_some());
            assert_eq!(pensive.project_id(), None);
        });
    }

    #[gpui::test]
    fn each_window_draws_with_its_own_projects_theme(cx: &mut TestAppContext) {
        crate::test_support::init(cx);
        cx.update(|cx| {
            settings::Settings::load_project(HARBOR.0, "theme = \"pensive-paper\"\n", cx);
            theme::apply(cx);
        });
        let projects = cx.new(|_| model::fixtures::projects());
        let mut window_on = |project| {
            let projects = projects.clone();
            let window =
                cx.add_window(move |window, cx| Pensive::new(projects, Some(project), window, cx));
            VisualTestContext::from_window(window.into(), cx)
        };
        let (mut harbor, mut pensive) = (window_on(HARBOR), window_on(model::fixtures::PENSIVE));
        cx.run_until_parked();
        let drawn_name = |window: &mut VisualTestContext| {
            window.update(|window, _| window.refresh());
            window.run_until_parked();
            window.update(|_, cx| cx.theme().name.clone())
        };
        assert_eq!(drawn_name(&mut harbor), "Pensive Paper");
        assert_eq!(drawn_name(&mut pensive), "Pensive Dark");
        assert_eq!(drawn_name(&mut harbor), "Pensive Paper");
    }

    fn asking_trust(view: &Entity<Pensive>, cx: &mut VisualTestContext) -> bool {
        view.read_with(cx, |pensive, cx| pensive.asking_trust(cx).is_some())
    }

    /// The sample project shown, with the list of trusted repositories emptied after it opened,
    /// as when the list arrives late.
    fn untrusted_window(cx: &mut TestAppContext) -> (Entity<Pensive>, &mut VisualTestContext) {
        let (view, cx) = pensive_window(cx);
        assert!(!asking_trust(&view, cx), "the samples are trusted");
        view.update(cx, |pensive, cx| {
            pensive.projects.update(cx, |projects, cx| {
                projects.set_trusted_repositories(model::TrustedRepositories::default(), cx)
            })
        });
        cx.run_until_parked();
        (view, cx)
    }

    #[gpui::test]
    fn an_untrusted_project_asks_with_the_keyboard_and_the_crumb_asks_again(
        cx: &mut TestAppContext,
    ) {
        let (view, cx) = untrusted_window(cx);
        assert!(asking_trust(&view, cx));
        let focused =
            cx.update(|window, cx| view.read(cx).trust_focus.contains_focused(window, cx));
        assert!(focused, "typing would reach the project behind the dialog");

        cx.simulate_keystrokes("escape");
        assert!(!asking_trust(&view, cx));
        let restricted = cx.debug_bounds("restricted").unwrap();
        click(cx, restricted.center());
        assert!(asking_trust(&view, cx));
    }

    #[gpui::test]
    fn the_palette_waits_while_the_trust_dialog_asks(cx: &mut TestAppContext) {
        let (view, cx) = untrusted_window(cx);
        cx.dispatch_action(OpenPalette);
        assert!(!palette_open(&view, cx));
        let focused =
            cx.update(|window, cx| view.read(cx).trust_focus.contains_focused(window, cx));
        assert!(focused);
    }

    #[gpui::test]
    fn trust_repository_trusts_it_and_the_dialog_closes(cx: &mut TestAppContext) {
        let (view, cx) = untrusted_window(cx);
        let trust = cx.debug_bounds("trust-repository").unwrap();
        click(cx, trust.center());
        assert!(!asking_trust(&view, cx));
        let trusted = view.read_with(cx, |pensive, cx| {
            pensive.projects.read(cx).trusts(model::fixtures::PENSIVE)
        });
        assert_eq!(trusted, Some(true));
        assert!(cx.debug_bounds("restricted").is_none());
    }

    #[gpui::test]
    fn run_asks_for_trust_after_not_now(cx: &mut TestAppContext) {
        let (view, cx) = untrusted_window(cx);
        cx.simulate_keystrokes("escape");
        let run = cx.debug_bounds("run").unwrap();
        click(cx, run.center());
        assert!(asking_trust(&view, cx));
        view.read_with(cx, |pensive, _| assert!(pensive.run_notice.is_none()));
    }

    #[gpui::test]
    fn changing_the_repository_asks_for_trust_after_not_now(cx: &mut TestAppContext) {
        let (view, cx) = untrusted_window(cx);
        let changes: [fn(&mut ProjectView, &mut Context<ProjectView>); 3] = [
            |project, cx| project.set_all_staged(true, cx),
            |project, cx| project.sync(crate::project::Control::Push, cx),
            |project, cx| project.check_out(Checkout::New("restricted".into()), cx),
        ];
        for change in changes {
            cx.simulate_keystrokes("escape");
            assert!(!asking_trust(&view, cx));
            let project = view.read_with(cx, |pensive, _| pensive.project_view().unwrap());
            project.update(cx, change);
            assert!(asking_trust(&view, cx));
        }
    }

    #[gpui::test]
    fn not_now_lasts_across_worktrees_until_another_project_shows(cx: &mut TestAppContext) {
        let (view, cx) = untrusted_window(cx);
        cx.simulate_keystrokes("escape");
        search_pensive(&view, "palette-scopes", cx);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert!(!asking_trust(&view, cx));

        cx.dispatch_action(OpenPalette);
        cx.simulate_input("harbor");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        let project = view.read_with(cx, |pensive, _| pensive.project_id());
        assert_eq!(project, Some(HARBOR));
        assert!(asking_trust(&view, cx));
    }

    #[gpui::test]
    fn a_crumb_opens_the_palette_scoped_with_its_input_focused(cx: &mut TestAppContext) {
        let (view, cx) = pensive_window(cx);
        for (crumb, scope) in [
            ("project", Keyword::Project(None)),
            ("branch", Keyword::Branch),
        ] {
            let bounds = cx.debug_bounds(crumb).unwrap();
            click(cx, bounds.center());
            assert!(palette_open(&view, cx));
            let keyword = view.read_with(cx, |pensive, cx| {
                pensive.palette.read(cx).keyword().cloned()
            });
            assert_eq!(keyword, Some(scope));
            assert!(input_focused(&view, cx));
            cx.simulate_keystrokes("escape");
            assert!(!palette_open(&view, cx));
        }
    }

    #[gpui::test]
    fn typing_a_project_and_pressing_enter_opens_it(cx: &mut TestAppContext) {
        let (view, cx) = pensive_window(cx);
        cx.dispatch_action(OpenPalette);
        cx.simulate_input("harbor");
        cx.simulate_keystrokes("enter");
        assert!(!palette_open(&view, cx));
        let project = view.read_with(cx, |pensive, _| pensive.project_id());
        assert_eq!(project, Some(HARBOR));
    }

    #[gpui::test]
    fn the_palettes_gear_opens_settings(cx: &mut TestAppContext) {
        let (view, cx) = pensive_window(cx);
        cx.dispatch_action(OpenPalette);
        cx.run_until_parked();
        let gear = cx.debug_bounds("palette-settings").unwrap();
        click(cx, gear.center());
        view.read_with(cx, |pensive, _| {
            assert!(pensive.settings.is_some());
            assert!(!pensive.palette_open());
        });
    }

    #[gpui::test]
    fn open_folder_shows_the_repository_picked(cx: &mut TestAppContext) {
        let (view, cx) = pensive_window(cx);
        let harbor = view.read_with(cx, |pensive, cx| {
            let projects = pensive.projects.read(cx);
            projects.project(HARBOR).unwrap().repository.root.clone()
        });
        cx.simulate_keystrokes(&secondary("o"));
        assert!(cx.did_prompt_for_paths());
        cx.simulate_path_prompt_response(|_| Some(vec![harbor]));
        cx.run_until_parked();
        let project = view.read_with(cx, |pensive, _| pensive.project_id());
        assert_eq!(project, Some(HARBOR));
    }

    #[gpui::test]
    fn open_folder_on_a_linked_worktree_shows_that_worktree(cx: &mut TestAppContext) {
        let (view, cx) = pensive_window(cx);
        let linked = PathBuf::from("~/code/harbor-wt/tooltip-clip");
        cx.simulate_keystrokes(&secondary("o"));
        cx.simulate_path_prompt_response({
            let linked = linked.clone();
            |_| Some(vec![linked])
        });
        cx.run_until_parked();
        let shown = view.read_with(cx, |pensive, cx| {
            let (project, worktree) = pensive.shown_worktree(cx).unwrap();
            (project, worktree.to_path_buf())
        });
        assert_eq!(shown, (HARBOR, linked));
    }

    #[gpui::test]
    fn the_palettes_open_folder_asks_for_a_folder(cx: &mut TestAppContext) {
        let (view, cx) = pensive_window(cx);
        cx.dispatch_action(OpenPalette);
        cx.simulate_input("open folder");
        cx.simulate_keystrokes("enter");
        assert!(cx.did_prompt_for_paths());
        assert!(!palette_open(&view, cx));
    }

    #[gpui::test]
    fn switch_branch_opens_the_palette_on_branches(cx: &mut TestAppContext) {
        let (view, cx) = pensive_window(cx);
        cx.simulate_keystrokes(&secondary("b"));
        assert!(palette_open(&view, cx));
        let keyword = view.read_with(cx, |pensive, cx| {
            pensive.palette.read(cx).keyword().cloned()
        });
        assert_eq!(keyword, Some(Keyword::Branch));
    }

    fn current_branch(view: &Entity<Pensive>, cx: &mut VisualTestContext) -> Option<String> {
        view.read_with(cx, |pensive, cx| {
            let projects = pensive.projects.read(cx);
            let branch = projects.current_branch(pensive.project_id()?)?;
            Some(branch.to_string())
        })
    }

    /// The palette on the pensive sample's branches and worktrees, with `query` typed.
    fn search_pensive(view: &Entity<Pensive>, query: &str, cx: &mut VisualTestContext) {
        let pensive = Keyword::Project(Some(model::fixtures::PENSIVE));
        view.update_in(cx, |view, window, cx| {
            view.open_palette_scoped(pensive, window, cx)
        });
        cx.simulate_input(query);
    }

    #[gpui::test]
    fn picking_a_branch_checks_it_out(cx: &mut TestAppContext) {
        let (view, cx) = pensive_window(cx);
        assert_eq!(
            current_branch(&view, cx).as_deref(),
            Some("feat/command-palette")
        );
        search_pensive(&view, "master", cx);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert!(!palette_open(&view, cx));
        assert_eq!(current_branch(&view, cx).as_deref(), Some("master"));
    }

    #[gpui::test]
    fn picking_a_linked_worktree_shows_it_with_its_branch(cx: &mut TestAppContext) {
        let (view, cx) = pensive_window(cx);
        search_pensive(&view, "palette-scopes", cx);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        let worktree = view.read_with(cx, |pensive, cx| {
            let (_, worktree) = pensive.shown_worktree(cx).unwrap();
            worktree.to_path_buf()
        });
        assert_eq!(
            worktree,
            PathBuf::from("~/Projects/pensive-wt/palette-scopes")
        );
        let branch = view.read_with(cx, |pensive, cx| pensive.shown_branch(cx));
        assert_eq!(branch.as_deref(), Some("feat/palette-scopes"));
    }

    #[gpui::test]
    fn a_branch_is_created_in_the_linked_worktree_shown(cx: &mut TestAppContext) {
        let (view, cx) = pensive_window(cx);
        let main = current_branch(&view, cx);
        search_pensive(&view, "palette-scopes", cx);
        cx.simulate_keystrokes("enter");
        search_pensive(&view, "feat/brand-new", cx);
        cx.simulate_keystrokes(&secondary("n"));
        cx.run_until_parked();
        let branch = view.read_with(cx, |pensive, cx| pensive.shown_branch(cx));
        assert_eq!(branch.as_deref(), Some("feat/brand-new"));
        assert_eq!(
            current_branch(&view, cx),
            main,
            "the main worktree changed branch"
        );
    }

    #[gpui::test]
    fn ctrl_n_creates_a_branch_named_after_the_query(cx: &mut TestAppContext) {
        let (view, cx) = pensive_window(cx);
        search_pensive(&view, "feat/brand-new", cx);
        cx.simulate_keystrokes(&secondary("n"));
        cx.run_until_parked();
        assert!(!palette_open(&view, cx));
        assert_eq!(current_branch(&view, cx).as_deref(), Some("feat/brand-new"));
    }

    #[gpui::test]
    fn a_click_outside_the_palette_closes_it(cx: &mut TestAppContext) {
        let (view, cx) = pensive_window(cx);
        cx.dispatch_action(OpenPalette);
        cx.run_until_parked();
        let palette = cx.debug_bounds("palette").unwrap();

        click(cx, palette.origin + point(palette.size.width / 2., px(24.)));
        assert!(palette_open(&view, cx));
        assert!(input_focused(&view, cx));

        click(cx, point(px(20.), px(300.)));
        assert!(!palette_open(&view, cx));
    }

    #[gpui::test]
    fn escape_closes_the_palette_wherever_focus_is(cx: &mut TestAppContext) {
        let (view, cx) = pensive_window(cx);
        cx.dispatch_action(OpenPalette);
        view.update_in(cx, |pensive, window, cx| {
            window.focus(&pensive.focus_handle, cx)
        });
        assert!(!input_focused(&view, cx));

        cx.simulate_keystrokes("escape");
        assert!(!palette_open(&view, cx));
    }

    #[gpui::test]
    fn equals_zooms_in_and_zero_resets(cx: &mut TestAppContext) {
        let (_, cx) = pensive_window(cx);
        let rem = |cx: &mut VisualTestContext| cx.update(|window, _| window.rem_size());
        let at_100 = rem(cx);
        cx.simulate_keystrokes(&format!("{} {}", secondary("="), secondary("=")));
        cx.run_until_parked();
        let zoomed_in = rem(cx);
        assert!(zoomed_in > at_100);
        cx.simulate_keystrokes(&secondary("-"));
        cx.run_until_parked();
        assert!(rem(cx) < zoomed_in);
        cx.simulate_keystrokes(&secondary("0"));
        cx.run_until_parked();
        assert_eq!(rem(cx), at_100);
    }

    #[gpui::test]
    fn the_gear_opens_settings_and_escape_goes_back(cx: &mut TestAppContext) {
        let (view, cx) = pensive_window(cx);
        let settings_open = |cx: &mut VisualTestContext| {
            view.read_with(cx, |pensive, _| pensive.settings.is_some())
        };
        let gear = cx.debug_bounds("settings").unwrap();
        click(cx, gear.center());
        assert!(settings_open(cx));

        cx.simulate_keystrokes("escape");
        assert!(!settings_open(cx));
        let project_focused = cx.update(|window, cx| {
            let project = view.read(cx).project_view().unwrap();
            project.focus_handle(cx).is_focused(window)
        });
        assert!(project_focused);

        cx.dispatch_action(OpenSettings);
        assert!(settings_open(cx));

        // The palette over Settings gives focus back to Settings, not the hidden project.
        cx.dispatch_action(OpenPalette);
        cx.simulate_keystrokes("escape");
        assert!(settings_open(cx));
        let settings_focused = cx.update(|window, cx| {
            let settings = &view.read(cx).settings.as_ref().unwrap().view;
            settings.focus_handle(cx).contains_focused(window, cx)
        });
        assert!(settings_focused);
    }

    #[gpui::test]
    fn the_gear_in_settings_goes_back_to_the_project(cx: &mut TestAppContext) {
        let (view, cx) = pensive_window(cx);
        cx.dispatch_action(OpenSettings);
        let gear = cx.debug_bounds("settings").unwrap();
        click(cx, gear.center());
        view.read_with(cx, |pensive, _| assert!(pensive.settings.is_none()));
    }

    #[cfg(feature = "mocks")]
    #[gpui::test]
    fn leaving_a_mock_puts_back_the_settings_it_changed(cx: &mut TestAppContext) {
        use settings::Settings;

        use crate::mock_browser::ViewMocks;

        let (view, cx) = pensive_window(cx);
        let source =
            |cx: &mut VisualTestContext| cx.update(|_, cx| cx.global::<Settings>().source().into());
        let before: String = source(cx);
        cx.dispatch_action(ViewMocks);
        for mock in crate::mocks() {
            let id = mock.id();
            view.update_in(cx, |pensive, window, cx| {
                pensive.open_mock(mock, false, window, cx)
            });
            cx.run_until_parked();
            cx.dispatch_action(ViewMocks);
            assert_eq!(source(cx), before, "{id} left its settings behind");
        }
    }

    #[cfg(feature = "mocks")]
    #[gpui::test]
    fn opening_settings_over_a_component_mock_leaves_the_mocks(cx: &mut TestAppContext) {
        use crate::mock_browser::ViewMocks;

        let (view, cx) = pensive_window(cx);
        cx.dispatch_action(ViewMocks);
        let tooltips = components::mocks()
            .into_iter()
            .find(|mock| mock.id() == "tooltip/gallery")
            .unwrap();
        view.update_in(cx, |pensive, window, cx| {
            pensive.open_mock(tooltips, true, window, cx)
        });
        cx.run_until_parked();

        cx.dispatch_action(OpenSettings);
        view.read_with(cx, |pensive, _| {
            assert!(pensive.mocks.is_none());
            assert!(pensive.settings.is_some());
        });
    }

    #[cfg(feature = "mocks")]
    #[gpui::test]
    fn the_mock_browser_closes_the_palette(cx: &mut TestAppContext) {
        use crate::mock_browser::ViewMocks;

        let (view, cx) = pensive_window(cx);
        cx.dispatch_action(OpenPalette);
        cx.dispatch_action(ViewMocks);
        assert!(!palette_open(&view, cx));
    }

    #[cfg(feature = "mocks")]
    #[gpui::test]
    fn a_demo_starts_on_the_mock_it_names(cx: &mut TestAppContext) {
        cx.update(|cx| {
            theme::init(cx);
            crate::init(cx);
        });
        let projects = cx.new(|_| model::fixtures::projects());
        // GPUI's test windows can't maximize, so the demo opens windowed.
        let size = Some(size(px(960.), px(640.)));
        let opened = cx.update(|cx| {
            crate::open_demo_window(projects.clone(), Some("project/unsaved"), size, cx)
        });
        assert_eq!(opened, Ok(()));
        cx.run_until_parked();
        let window = cx.update(|cx| cx.windows()[0]);
        let shown = window
            .update(cx, |root, _, cx| {
                let pensive = root.downcast::<Pensive>().unwrap();
                pensive.read(cx).mocks.as_ref().and_then(MockMode::shown_id)
            })
            .unwrap();
        assert_eq!(shown.as_deref(), Some("project/unsaved"));

        let missing =
            cx.update(|cx| crate::open_demo_window(projects, Some("project/nope"), size, cx));
        assert!(missing.unwrap_err().contains("`project/nope`"));
    }

    #[cfg(feature = "mocks")]
    #[gpui::test]
    fn the_mock_browser_opens_a_mock_and_puts_the_app_back(cx: &mut TestAppContext) {
        use crate::mock_browser::ViewMocks;

        let (view, cx) = pensive_window(cx);
        let mocks = |cx: &mut VisualTestContext| {
            view.read_with(cx, |pensive, _| {
                pensive.mocks.as_ref().map(|mode| mode.shown.is_some())
            })
        };
        let row_height = |cx: &mut VisualTestContext| cx.update(|_, cx| cx.density().row_height);
        let calm = row_height(cx);

        cx.dispatch_action(ViewMocks);
        assert_eq!(mocks(cx), Some(false));

        let browser = view.read_with(cx, |pensive, _| pensive.mock_browser().unwrap());
        browser.update(cx, |browser, cx| browser.select_subject("project", cx));
        // The last project mock is the Dense one, which changes the density for the whole app.
        // Right stops at the last mock, however many there are.
        cx.simulate_keystrokes(&["right"; 40].join(" "));
        cx.simulate_keystrokes("enter");
        assert_eq!(mocks(cx), Some(true));
        assert_ne!(row_height(cx), calm);

        cx.dispatch_action(ViewMocks);
        assert_eq!(mocks(cx), Some(false));
        assert_eq!(row_height(cx), calm);

        cx.simulate_keystrokes("escape");
        assert_eq!(mocks(cx), None);
        let project_focused = cx.update(|window, cx| {
            let project = view.read(cx).project_view().unwrap();
            project.focus_handle(cx).is_focused(window)
        });
        assert!(project_focused);
    }
}

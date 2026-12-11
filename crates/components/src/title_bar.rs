//! The title bar Tarkka draws: project › branch and the worktree count on the left, each opening
//! a menu under it, and background work, the notice badge, the Run button and the window
//! controls, with the empty space dragging the window.

use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, App, Div, ElementId, Entity, MouseButton, Pixels, Point,
    SharedString, Stateful, Window, WindowControlArea, anchored, deferred, div, ease_out_quint,
    point, prelude::*, px,
};
use theme::{ActiveTheme, Dp, HAIRLINE, IconSize, Typeset, dp, faded};

use crate::{
    Breadcrumb, Callback, Icon, IconButton, IconName, Tone, callback,
    tooltip::text_tooltip,
    transition::{mix, transition},
};

/// How long the badge's pulse at a new error takes to fade.
const PULSE: Duration = Duration::from_millis(400);
/// How strong the pulse starts, as the error hue's opacity.
const PULSE_STRENGTH: f32 = 0.35;

/// Room left of the crumbs for the macOS window buttons.
const TRAFFIC_LIGHTS_WIDTH: Dp = dp(76.);
/// The project's tile, which lines up with the rail's icons below it.
const TILE: Dp = dp(20.);
/// Inside a crumb, either side of what it holds.
const CRUMB_PADDING: Dp = dp(6.);
/// Kept between a crumb's menu and the window's edges.
const MENU_MARGIN: Dp = dp(8.);

/// The project shown in the title bar.
pub struct TitleBarProject {
    /// The letter on its tile.
    pub initial: SharedString,
    pub name: SharedString,
    pub branch: Option<SharedString>,
    /// How many worktrees it has. Past its main one, a button after the branch says so.
    pub worktrees: usize,
}

/// A part of the title bar that opens a menu under it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitleBarCrumb {
    Project,
    Branch,
    Worktrees,
}

#[derive(IntoElement)]
pub struct TitleBar {
    project: Option<TitleBarProject>,
    location: Option<AnyElement>,
    notices: (usize, usize),
    notices_open: bool,
    errors_reported: usize,
    on_notices: Option<Callback<()>>,
    controls: bool,
    on_project: Option<Callback<()>>,
    on_branch: Option<Callback<()>>,
    on_worktrees: Option<Callback<()>>,
    menu: Option<(TitleBarCrumb, AnyElement)>,
    restricted: bool,
    on_restricted: Option<Callback<()>>,
    activity: Option<AnyElement>,
    run: Option<AnyElement>,
    settings_open: bool,
}

impl TitleBar {
    /// Where the macOS window buttons sit, inside the title bar's left end.
    #[expect(
        clippy::disallowed_methods,
        reason = "macOS places its buttons in window pixels"
    )]
    pub const TRAFFIC_LIGHTS: Point<Pixels> = point(px(14.), px(13.));

    /// With no project, the bar is empty apart from the window controls, as on the
    /// landing screen, where the palette is the page.
    pub fn new(project: Option<TitleBarProject>) -> Self {
        Self {
            project,
            location: None,
            notices: (0, 0),
            notices_open: false,
            errors_reported: 0,
            on_notices: None,
            controls: false,
            on_project: None,
            on_branch: None,
            on_worktrees: None,
            menu: None,
            restricted: false,
            on_restricted: None,
            activity: None,
            run: None,
            settings_open: false,
        }
    }

    /// Shown in place of project › branch, on screens that aren't a project.
    pub fn location(mut self, location: impl IntoElement) -> Self {
        self.location = Some(location.into_any_element());
        self
    }

    /// The badge at the right end: an icon and a count for the errors and for the warnings held,
    /// outlined in the worse one. It's gone while both are zero.
    pub fn notices(mut self, errors: usize, warnings: usize, open: bool) -> Self {
        self.notices = (errors, warnings);
        self.notices_open = open;
        self
    }

    /// How many errors have arrived, repeats included. Each new one pulses the badge, so a failure
    /// that lands there is seen arriving.
    pub fn errors_reported(mut self, reported: usize) -> Self {
        self.errors_reported = reported;
        self
    }

    pub fn on_notices(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_notices = Some(callback(handler));
        self
    }

    /// Draws minimize, maximize and close, for platforms that leave them to the app.
    pub fn controls(mut self, controls: bool) -> Self {
        self.controls = controls;
        self
    }

    pub fn on_project(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_project = Some(callback(handler));
        self
    }

    pub fn on_branch(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_branch = Some(callback(handler));
        self
    }

    pub fn on_worktrees(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_worktrees = Some(callback(handler));
        self
    }

    /// The menu open under `crumb`, which draws pressed and takes no click while it is: a click
    /// there is outside the menu, which closes it.
    pub fn menu(mut self, crumb: TitleBarCrumb, menu: impl IntoElement) -> Self {
        self.menu = Some((crumb, menu.into_any_element()));
        self
    }

    /// Says after the crumbs that the project's repository isn't trusted, so its language
    /// servers and Run are off.
    pub fn restricted(mut self, restricted: bool) -> Self {
        self.restricted = restricted;
        self
    }

    pub fn on_restricted(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_restricted = Some(callback(handler));
        self
    }

    /// Names Settings after the project in place of the branch, or alone with no project.
    pub fn settings_open(mut self, open: bool) -> Self {
        self.settings_open = open;
        self
    }

    /// Background work, left of the badge. Nothing shows there while idle.
    pub fn activity(mut self, activity: impl IntoElement) -> Self {
        self.activity = Some(activity.into_any_element());
        self
    }

    /// The Run button, between the badge and the window controls.
    pub fn run(mut self, run: impl IntoElement) -> Self {
        self.run = Some(run.into_any_element());
        self
    }
}

impl RenderOnce for TitleBar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = ElementId::Name("notices".into());
        let reported = transition(&id, self.errors_reported, window, cx);
        let theme = cx.theme();
        let colors = &theme.colors;
        let density = cx.density();
        let crumb = |id: &'static str| {
            div()
                .id(id)
                .debug_selector(|| id.into())
                .occlude()
                .relative()
                .flex()
                .items_center()
                .gap_2()
                .h(dp(28.))
                .px(CRUMB_PADDING)
                .rounded(density.radius_md)
        };
        let bar_height = density.row_height + dp(12.);
        let mut menu = self.menu;
        let open = menu.as_ref().map(|(crumb, _)| *crumb);
        // `crumb` with its menu under it while that's open, or else taking a click, which
        // `on_click` answers by opening it.
        let mut opening = |crumb: Stateful<Div>, opens, on_click: Option<Callback<()>>| {
            let menu = menu.take_if(|(open, _)| *open == opens);
            match menu {
                Some((_, menu)) => crumb
                    .bg(colors.surface_selected)
                    .child(menu_under(menu, bar_height, window)),
                None => clicked(crumb, on_click, colors),
            }
        };

        let mut settings = self.settings_open.then(|| {
            let settings = crumb("settings-crumb").child(
                div()
                    .typeset(density.body)
                    .text_color(colors.text_strong)
                    .child("Settings"),
            );
            clicked(settings, None, colors).into_any_element()
        });
        let location = self.project.map(|project| {
            let name = crumb("project")
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(TILE)
                        .rounded(density.radius_sm)
                        .bg(colors.surface_selected)
                        .text_color(colors.text_strong)
                        .typeset(density.label)
                        .child(project.initial),
                )
                .child(
                    div()
                        .typeset(density.body)
                        .text_color(colors.text_strong)
                        .child(project.name),
                );
            let name = match self.settings_open {
                // There the project's crumb goes back to the project.
                true => clicked(name, self.on_project, colors),
                false => opening(name, TitleBarCrumb::Project, self.on_project),
            };
            let branch = project
                .branch
                .filter(|_| !self.settings_open)
                .map(|branch| {
                    let branch = crumb("branch")
                        .gap_1p5()
                        .child(
                            Icon::new(IconName::GitBranch)
                                .size(IconSize::Medium)
                                .color(colors.text_muted),
                        )
                        .child(
                            div()
                                .font_family(theme.fonts.code.clone())
                                .typeset(density.small)
                                .text_color(colors.text)
                                .child(branch),
                        );
                    opening(branch, TitleBarCrumb::Branch, self.on_branch)
                });
            let worktrees = (project.worktrees > 1 && !self.settings_open).then(|| {
                let worktrees = crumb("worktrees")
                    .gap_1p5()
                    .ml_0p5()
                    .child(
                        Icon::new(IconName::FolderGit2)
                            .size(IconSize::Medium)
                            .color(colors.text_muted),
                    )
                    .child(
                        div()
                            .typeset(density.small)
                            .text_color(colors.text)
                            .child(project.worktrees.to_string()),
                    )
                    .when(open != Some(TitleBarCrumb::Worktrees), |worktrees| {
                        worktrees.tooltip(text_tooltip("Worktrees".into()))
                    });
                opening(worktrees, TitleBarCrumb::Worktrees, self.on_worktrees)
            });
            let restricted = self.restricted.then(|| {
                div()
                    .id("restricted")
                    .debug_selector(|| "restricted".into())
                    .occlude()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .h(dp(26.))
                    .px_2()
                    .ml_1p5()
                    .rounded(density.radius_md)
                    .bg(colors.surface_raised)
                    .hover(|pill| pill.bg(colors.surface_selected))
                    .typeset(density.small)
                    .text_color(colors.text_muted)
                    .child(
                        Icon::new(IconName::ShieldOff)
                            .size(IconSize::Small)
                            .color(colors.text_muted),
                    )
                    .child("Restricted")
                    .when_some(self.on_restricted, |pill, handler| {
                        pill.on_click(move |_, window, cx| handler((), window, cx))
                    })
            });
            div()
                .flex()
                .items_center()
                .min_w_0()
                // The crumbs keep their width, so what follows them never draws over the branch.
                .child(
                    div().flex_none().child(
                        Breadcrumb::new(
                            std::iter::once(name.into_any_element())
                                .chain(branch.map(IntoElement::into_any_element))
                                .chain(settings.take()),
                        )
                        .chevron_size(IconSize::Medium),
                    ),
                )
                .children(worktrees)
                .children(restricted)
                .into_any_element()
        });
        // With no project, Settings stands alone.
        let location = self.location.or(location).or(settings);

        let (errors, warnings) = self.notices;
        let badge = (errors + warnings > 0).then(|| {
            let worst = if errors > 0 {
                Tone::Error
            } else {
                Tone::Warning
            };
            let part = |tone: Tone, count: usize| {
                (count > 0).then(|| {
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .children(tone.icon(IconSize::Medium, colors))
                        .child(count.to_string())
                })
            };
            let badge = div()
                .id(id.clone())
                .occlude()
                .flex()
                .items_center()
                .gap_1p5()
                .h(dp(26.))
                .px_2()
                .rounded(density.radius_md)
                .border_1()
                .border_color(worst.outline(colors))
                .when(self.notices_open, |badge| badge.bg(colors.surface_raised))
                .hover(|badge| badge.bg(colors.surface_raised))
                .typeset(density.small)
                .text_color(colors.text_strong)
                .children(part(Tone::Error, errors))
                .children(part(Tone::Warning, warnings))
                .when_some(self.on_notices, |badge, handler| {
                    badge.on_click(move |_, window, cx| handler((), window, cx))
                });
            let flash = faded(Tone::Error.outline(colors), PULSE_STRENGTH);
            let rest = match self.notices_open {
                true => colors.surface_raised,
                false => faded(flash, 0.),
            };
            match reported.moved() && reported.to > reported.from {
                true => badge
                    .with_animation(
                        reported.animation_id(&id, "pulse"),
                        Animation::new(PULSE).with_easing(ease_out_quint()),
                        move |badge, delta| badge.bg(mix(flash, rest, delta)),
                    )
                    .into_any_element(),
                false => badge.into_any_element(),
            }
        });

        let controls = self.controls.then(|| {
            div()
                .flex()
                .items_center()
                .gap_0p5()
                .child(
                    div()
                        .w(HAIRLINE)
                        .h(dp(16.))
                        .mx_1p5()
                        .bg(colors.border_subtle),
                )
                .child(window_control(
                    "minimize",
                    IconName::WindowMinimize,
                    WindowControlArea::Min,
                ))
                .child(window_control(
                    "maximize",
                    IconName::WindowMaximize,
                    WindowControlArea::Max,
                ))
                .child(window_control(
                    "close",
                    IconName::WindowClose,
                    WindowControlArea::Close,
                ))
        });

        div()
            .flex()
            .flex_none()
            .items_center()
            .h(bar_height)
            .pl(crate::rail::icon_center(cx) - TILE / 2. - CRUMB_PADDING)
            .pr_1()
            .when(cfg!(target_os = "macos"), |bar| {
                bar.pl(TRAFFIC_LIGHTS_WIDTH)
            })
            .border_b_1()
            .border_color(colors.border_subtle)
            .bg(colors.surface_panel)
            .font_family(theme.fonts.ui.clone())
            .child(
                drag_area("drag-left", window, cx)
                    .flex()
                    .items_center()
                    .flex_1()
                    .min_w_0()
                    .children(location),
            )
            .child(
                drag_area("drag-right", window, cx)
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_1p5()
                    .flex_1()
                    .min_w_0()
                    .children(self.activity)
                    .children(badge)
                    .children(self.run)
                    .children(controls),
            )
    }
}

/// `crumb` lit under the pointer, and calling `on_click` when clicked.
fn clicked(
    crumb: Stateful<Div>,
    on_click: Option<Callback<()>>,
    colors: &theme::ThemeColors,
) -> Stateful<Div> {
    let hovered = colors.surface_raised;
    crumb
        .hover(move |crumb| crumb.bg(hovered))
        .when_some(on_click, |crumb, on_click| {
            crumb.on_click(move |_, window, cx| on_click((), window, cx))
        })
}

/// `menu` under the crumb it's a child of, no wider or taller than the window has room for.
fn menu_under(menu: AnyElement, bar_height: Dp, window: &Window) -> impl IntoElement + use<> {
    let rem = window.rem_size();
    let margin = MENU_MARGIN.to_pixels(rem);
    let room = window.viewport_size();
    let fitted = div()
        .flex()
        .flex_col()
        .max_w(room.width - margin * 2.)
        .max_h(room.height - bar_height.to_pixels(rem) - margin)
        .whitespace_normal()
        .child(menu);
    div()
        .absolute()
        .top_full()
        .left_0()
        .mt_1()
        .child(deferred(anchored().snap_to_window_with_margin(margin).child(fitted)).priority(1))
}

/// Space that moves the window when dragged and maximizes it when double-clicked. The move
/// starts on the first mouse move after a press, so a double-click still arrives. Windows moves
/// the window itself, through the control area.
fn drag_area(id: &'static str, window: &mut Window, cx: &mut App) -> Stateful<Div> {
    let pressed: Entity<bool> = window.use_keyed_state(
        ElementId::Name(format!("{id}-pressed").into()),
        cx,
        |_, _| false,
    );
    div()
        .id(id)
        .h_full()
        .window_control_area(WindowControlArea::Drag)
        .on_mouse_down(MouseButton::Left, {
            let pressed = pressed.clone();
            move |_, _, cx| {
                if !cfg!(target_os = "windows") {
                    pressed.write(cx, true);
                }
            }
        })
        .on_mouse_up(MouseButton::Left, {
            let pressed = pressed.clone();
            move |_, _, cx| pressed.write(cx, false)
        })
        .on_mouse_move(move |event, window, cx| {
            if *pressed.read(cx) {
                pressed.write(cx, false);
                if event.pressed_button == Some(MouseButton::Left) {
                    window.start_window_move();
                }
            }
        })
        .on_click(|event, window, _| {
            if event.click_count() == 2 {
                if cfg!(target_os = "macos") {
                    window.titlebar_double_click();
                } else {
                    window.zoom_window();
                }
            }
        })
}

/// Windows answers these itself through the control area, for snap layouts. It does so only
/// when the mouse up isn't handled first, and a button's click stops it, so there the button
/// takes no click. Elsewhere the click does it.
fn window_control(id: &'static str, icon: IconName, area: WindowControlArea) -> impl IntoElement {
    let button = IconButton::new(id, icon)
        .size(dp(28.))
        .color(|colors| colors.text_faint);
    let button = if cfg!(target_os = "windows") {
        button
    } else {
        button.on_click(move |window, _| match area {
            WindowControlArea::Min => window.minimize_window(),
            WindowControlArea::Max => window.zoom_window(),
            WindowControlArea::Close => window.remove_window(),
            WindowControlArea::Drag => {}
        })
    };
    div().occlude().window_control_area(area).child(button)
}

#[cfg(feature = "mocks")]
pub(crate) fn mocks() -> Vec<mock::Mock> {
    vec![
        mock::Mock::component("title_bar", "gallery", || {
            let bar = |title_bar: TitleBar| div().w(dp(960.)).child(title_bar).into_any_element();
            let tarkka = TitleBarProject {
                initial: "P".into(),
                name: "tarkka".into(),
                branch: Some("feat/command-palette".into()),
                worktrees: 1,
            };
            crate::Gallery::new("TitleBar")
                .section(
                    "Project open",
                    [(
                        "With window controls, as on Linux and Windows",
                        bar(TitleBar::new(Some(tarkka)).controls(true)),
                    )],
                )
                .section(
                    "Worktrees",
                    [
                        (
                            "Past its main worktree, a button says how many it has",
                            bar(TitleBar::new(Some(TitleBarProject {
                                initial: "H".into(),
                                name: "harbor".into(),
                                branch: Some("morgan/ui-scaling".into()),
                                worktrees: 6,
                            }))
                            .controls(true)),
                        ),
                        (
                            "The branch's menu open under it",
                            div()
                                .w(dp(960.))
                                .h(dp(360.))
                                .child(
                                    TitleBar::new(Some(TitleBarProject {
                                        initial: "H".into(),
                                        name: "harbor".into(),
                                        branch: Some("morgan/ui-scaling".into()),
                                        worktrees: 6,
                                    }))
                                    .controls(true)
                                    .menu(
                                        TitleBarCrumb::Branch,
                                        crate::command_palette::menu_mock(),
                                    ),
                                )
                                .into_any_element(),
                        ),
                    ],
                )
                .section(
                    "Restricted",
                    [(
                        "The repository isn't trusted",
                        bar(TitleBar::new(Some(TitleBarProject {
                            initial: "P".into(),
                            name: "tarkka".into(),
                            branch: Some("feat/command-palette".into()),
                            worktrees: 1,
                        }))
                        .controls(true)
                        .restricted(true)),
                    )],
                )
                .section(
                    "Settings open",
                    [(
                        "Settings in place of the branch",
                        bar(TitleBar::new(Some(TitleBarProject {
                            initial: "P".into(),
                            name: "tarkka".into(),
                            branch: Some("main".into()),
                            worktrees: 1,
                        }))
                        .controls(true)
                        .settings_open(true)),
                    )],
                )
                .section(
                    "Landing",
                    [(
                        "No project: only the controls",
                        bar(TitleBar::new(None).controls(true)),
                    )],
                )
                .section(
                    "Working",
                    [(
                        "Background work, the badge and Run, in that order",
                        bar(TitleBar::new(Some(TitleBarProject {
                            initial: "P".into(),
                            name: "tarkka".into(),
                            branch: Some("main".into()),
                            worktrees: 1,
                        }))
                        .controls(true)
                        .activity(crate::Activity::progress("indexing", 0.62))
                        .notices(1, 3, false)
                        .run(crate::RunButton::new(
                            vec![crate::RunChoice {
                                name: "tarkka".into(),
                                command: "cargo run".into(),
                            }],
                            Some(0),
                        ))),
                    )],
                )
                .section(
                    "Notices held",
                    [
                        (
                            "Errors and warnings",
                            bar(TitleBar::new(None).notices(2, 1, false)),
                        ),
                        (
                            "Warnings only, list open",
                            bar(TitleBar::new(None).notices(0, 3, true)),
                        ),
                    ],
                )
                .into_any_element()
        })
        .size(1088., 1340.),
    ]
}

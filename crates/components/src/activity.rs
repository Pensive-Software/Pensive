//! Background work in the title bar: a short bar that fills as the work goes, or sweeps when its
//! size isn't known, then one icon for any kind of work, or a label saying what it is. When the
//! work ends, the bar gives way to how it went.

use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, App, ElementId, FontWeight, SharedString, Window,
    deferred, div, ease_in_out, prelude::*, relative,
};
use theme::{ActiveTheme, Dp, IconSize, dp};

use crate::{Callback, Icon, IconName, OnClick as _, Tone, callback, child_id, outcome};

const TRACK: Dp = dp(56.);
/// How long the sweep takes to cross the track.
const SWEEP: Duration = Duration::from_millis(1400);
/// The sweep's length, as a share of the track.
const SWEEP_LENGTH: f32 = 0.35;
/// How long it takes to fade out before it's taken off.
const FADE: Duration = Duration::from_millis(250);

#[derive(IntoElement)]
pub struct Activity {
    id: ElementId,
    progress: Option<f32>,
    label: Option<SharedString>,
    outcome: Tone,
    notice: Option<AnyElement>,
    leaves_after: Option<Duration>,
    on_click: Option<Callback<()>>,
}

impl Activity {
    /// Work that knows how far along it is, from 0 to 1.
    pub fn progress(id: impl Into<ElementId>, progress: f32) -> Self {
        Self::new(id, Some(progress.clamp(0., 1.)))
    }

    /// Work whose size isn't known, such as a fetch.
    pub fn unknown(id: impl Into<ElementId>) -> Self {
        Self::new(id, None)
    }

    fn new(id: impl Into<ElementId>, progress: Option<f32>) -> Self {
        Self {
            id: id.into(),
            progress,
            label: None,
            outcome: Tone::Neutral,
            notice: None,
            leaves_after: None,
            on_click: None,
        }
    }

    /// Says what the work is, such as "Cloning zed", in place of the icon.
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// How the work went, once it's done: a success or failure's mark takes the bar's place, and
    /// its outline takes the tone's hue. The label should say what happened, such as "Cloned zed".
    pub fn outcome(mut self, outcome: Tone) -> Self {
        self.outcome = outcome;
        self
    }

    /// Shown under it, such as why the work failed.
    pub fn notice(mut self, notice: Option<AnyElement>) -> Self {
        self.notice = notice;
        self
    }

    /// Fades out over the end of `shown`, for an outcome that's taken off after that long.
    pub fn leaves_after(mut self, shown: Duration) -> Self {
        self.leaves_after = Some(shown);
        self
    }

    /// Called when clicked, to show the list of tasks.
    pub fn on_click(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(callback(handler));
        self
    }
}

impl RenderOnce for Activity {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let label = self.label.map(|label| {
            let size = cx.density().small;
            outcome::label(
                &self.id,
                label,
                self.outcome,
                size,
                FontWeight::NORMAL,
                window,
                cx,
            )
        });
        let radius = cx.density().radius_md;
        let ring = outcome::ring(&self.id, radius, self.outcome, window, cx);
        let mark = outcome::mark(self.outcome, IconSize::Medium, cx);
        let colors = &cx.theme().colors;
        let fill = div().h_full().rounded_full().bg(colors.text_muted);
        let fill = match self.progress {
            Some(progress) => fill.w(relative(progress)).into_any_element(),
            None => fill
                .absolute()
                .top_0()
                .w(relative(SWEEP_LENGTH))
                .with_animation(
                    "sweep",
                    Animation::new(SWEEP).repeat().with_easing(ease_in_out),
                    |sweep, delta| {
                        sweep.left(relative(-SWEEP_LENGTH + delta * (1. + SWEEP_LENGTH)))
                    },
                )
                .into_any_element(),
        };
        let track = div()
            .relative()
            .w(TRACK)
            .h(dp(3.))
            .overflow_hidden()
            .rounded_full()
            .bg(colors.surface_selected)
            .child(fill);
        let lead = match mark {
            Some(mark) => mark.into_any_element(),
            None => track.into_any_element(),
        };
        let icon = Icon::new(IconName::CircleHelpFilled)
            .size(IconSize::Medium)
            .color(colors.text_faint);
        let text = match self.outcome {
            Tone::Neutral => colors.text_muted,
            _ => colors.text,
        };
        // With motion reduced, an animation ends as it starts, so it's taken off without a fade.
        let leaves = self
            .leaves_after
            .filter(|_| !cx.reduce_motion())
            .map(|shown| (child_id(&self.id, "leaves"), shown));
        let activity = div()
            .id(self.id)
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .h(dp(28.))
            .px_2()
            .rounded(radius)
            .text_color(text)
            .child(lead)
            .map(|activity| match label {
                Some(label) => activity.child(label),
                None => activity.child(icon),
            })
            .child(ring)
            .children(self.notice.map(|notice| {
                div()
                    .absolute()
                    .top_full()
                    .right_0()
                    .mt_1p5()
                    .child(deferred(notice).priority(1))
            }))
            .on_click_callback(self.on_click);
        match leaves {
            Some((id, shown)) => {
                // Holds still until the last of its time, then fades.
                let still = 1. - FADE.as_secs_f32() / shown.as_secs_f32().max(FADE.as_secs_f32());
                activity
                    .with_animation(id, Animation::new(shown), move |activity, delta| {
                        activity.opacity(((1. - delta) / (1. - still)).min(1.))
                    })
                    .into_any_element()
            }
            None => activity.into_any_element(),
        }
    }
}

#[cfg(feature = "mocks")]
pub(crate) fn mocks() -> Vec<mock::Mock> {
    vec![
        mock::Mock::component("activity", "gallery", || {
            crate::Gallery::new("Activity")
                .section(
                    "Progress",
                    [
                        ("Just started", Activity::progress("start", 0.08)),
                        ("Most of the way", Activity::progress("most", 0.62)),
                        ("Size unknown, a sweep", Activity::unknown("sweep")),
                    ]
                    .map(|(label, activity)| (label, activity.into_any_element())),
                )
                .section(
                    "Labeled, and how it went",
                    [
                        ("Running", Activity::unknown("running").label("Cloning zed")),
                        (
                            "Succeeded",
                            Activity::unknown("succeeded")
                                .label("Cloned zed")
                                .outcome(Tone::Success),
                        ),
                        (
                            "Failed",
                            Activity::unknown("failed")
                                .label("Couldn't clone")
                                .outcome(Tone::Error),
                        ),
                    ]
                    .map(|(label, activity)| (label, activity.into_any_element())),
                )
                .into_any_element()
        })
        .size(640., 320.),
    ]
}

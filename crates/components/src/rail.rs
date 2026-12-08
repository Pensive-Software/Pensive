//! The rail down a view's left edge: a button per item, with the current one filled and marked by
//! a bar that slides when it changes, and tools at its foot. It can widen to name every button.

use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, App, ElementId, SharedString, Window, deferred, div,
    ease_out_quint, prelude::*,
};
use theme::{ActiveTheme, Dp, HAIRLINE, IconSize, Typeset, dp};

use crate::{Callback, Icon, IconName, OnClick as _, Tone, Tooltip, callback, outcome};

/// How long the fill and the bar take to reach a new item, and the rail to widen or narrow.
const SLIDE: Duration = Duration::from_millis(150);
/// Between buttons.
const GAP: Dp = dp(4.);
/// Around the buttons, on every side.
const INSET: Dp = dp(8.);
/// The rail's width while it names its buttons.
const NAMED_WIDTH: Dp = dp(184.);

/// A button is a row and 8 px tall, so it grows and shrinks with the density.
fn button_size(cx: &App) -> Dp {
    cx.density().row_height + dp(8.)
}

/// How far from the rail's left edge its icons are centered, for lining things up with them.
pub(crate) fn icon_center(cx: &App) -> Dp {
    INSET + button_size(cx) / 2.
}

/// One button on the rail, with its name beside it or in a tooltip while hovered.
#[derive(IntoElement)]
pub struct RailButton {
    id: ElementId,
    icon: IconName,
    name: SharedString,
    selected: bool,
    filled: bool,
    dimmed: bool,
    hovered: bool,
    named: bool,
    notice: Option<AnyElement>,
    outcome: Tone,
    on_click: Option<Callback<()>>,
    on_hover: Option<Callback<bool>>,
}

impl RailButton {
    pub fn new(id: impl Into<ElementId>, icon: IconName, name: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            icon,
            name: name.into(),
            selected: false,
            filled: false,
            dimmed: false,
            hovered: false,
            named: false,
            notice: None,
            outcome: Tone::Neutral,
            on_click: None,
            on_hover: None,
        }
    }

    /// The icon in `text_strong`. The rail draws the fill, so it can slide.
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// The icon in `text_strong` on its own fill, for a tool that marks where you are, such as
    /// the gear in Settings. The rail draws its items' fill instead, so it can slide.
    pub fn filled(mut self, filled: bool) -> Self {
        self.filled = filled;
        self
    }

    /// Shown beside the button in place of its name, such as a notice about clicking it.
    pub fn notice(mut self, notice: Option<AnyElement>) -> Self {
        self.notice = notice;
        self
    }

    /// How its last use went, shown on it for a moment as an outline in the tone's hue, beside
    /// its [`Self::notice`].
    pub fn outcome(mut self, outcome: Tone) -> Self {
        self.outcome = outcome;
        self
    }

    /// The icon in `text_disabled`, such as for a category with no search results.
    pub fn dimmed(mut self, dimmed: bool) -> Self {
        self.dimmed = dimmed;
        self
    }

    /// Fills the button and shows its tooltip. The view sets it from `on_hover`, since a
    /// component keeps no state.
    pub fn hovered(mut self, hovered: bool) -> Self {
        self.hovered = hovered;
        self
    }

    /// The name beside the icon rather than in a tooltip, with the button as wide as the rail.
    pub fn named(mut self, named: bool) -> Self {
        self.named = named;
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(callback(handler));
        self
    }

    pub fn on_hover(mut self, handler: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_hover = Some(std::rc::Rc::new(handler));
        self
    }
}

impl RenderOnce for RailButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let radius = cx.density().radius_md;
        let ring = outcome::ring(&self.id, radius, self.outcome, window, cx);
        let colors = &cx.theme().colors;
        let density = cx.density();
        let size = button_size(cx);
        let color = if self.selected || self.filled {
            colors.text_strong
        } else if self.dimmed {
            colors.text_disabled
        } else if self.hovered {
            colors.text
        } else {
            colors.text_faint
        };
        let tooltip = (self.hovered && !self.named).then(|| Tooltip::new(self.name.clone()));
        div()
            .id(self.id)
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .h(size)
            .map(|button| match self.named {
                true => button.w_full().overflow_hidden(),
                false => button.w(size),
            })
            .rounded(density.radius_md)
            .when(self.filled, |button| button.bg(colors.surface_selected))
            .when(self.hovered && !self.selected && !self.filled, |button| {
                button.bg(colors.surface_raised)
            })
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(size)
                    .child(Icon::new(self.icon).size(IconSize::XLarge).color(color)),
            )
            .when(self.named, |button| {
                button.child(
                    div()
                        .whitespace_nowrap()
                        .typeset(density.body)
                        .text_color(color)
                        .child(self.name),
                )
            })
            .child(ring)
            .children(
                self.notice
                    .or_else(|| tooltip.map(IntoElement::into_any_element))
                    .map(|tooltip| {
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left_full()
                            .ml_1p5()
                            .flex()
                            .items_center()
                            .child(deferred(tooltip).priority(1))
                    }),
            )
            .when_some(self.on_hover, |button, handler| {
                button.on_hover(move |hovered, window, cx| handler(*hovered, window, cx))
            })
            .on_click_callback(self.on_click)
    }
}

/// A category's button on the rail.
pub struct RailItem {
    pub icon: IconName,
    pub name: SharedString,
    /// Drawn in `text_disabled`, such as when a search finds nothing in it.
    pub dimmed: bool,
}

#[derive(IntoElement)]
pub struct Rail {
    items: Vec<RailItem>,
    selected: usize,
    /// The category the fill slides from, when it just changed.
    previous: Option<usize>,
    hovered: Option<usize>,
    notice: Option<(usize, Tone, AnyElement)>,
    named: bool,
    /// Tells one toggle of the names from the next, while the rail slides to its new width.
    names_toggled: Option<usize>,
    tools: Vec<AnyElement>,
    on_select: Option<Callback<usize>>,
    on_hover: Option<Callback<Option<usize>>>,
}

impl Rail {
    pub fn new(items: Vec<RailItem>, selected: usize) -> Self {
        Self {
            items,
            selected,
            previous: None,
            hovered: None,
            notice: None,
            named: false,
            names_toggled: None,
            tools: Vec::new(),
            on_select: None,
            on_hover: None,
        }
    }

    /// Slides the fill and the bar from `previous` to the selected category.
    pub fn previous(mut self, previous: Option<usize>) -> Self {
        self.previous = previous;
        self
    }

    pub fn hovered(mut self, hovered: Option<usize>) -> Self {
        self.hovered = hovered;
        self
    }

    /// Shown beside the item at its index in place of the item's name, such as a notice about
    /// clicking it, with the item outlined in the notice's tone.
    pub fn notice(mut self, notice: Option<(usize, Tone, AnyElement)>) -> Self {
        self.notice = notice;
        self
    }

    /// Widens the rail and names every item beside its icon. The tools name themselves, with
    /// [`RailButton::named`].
    pub fn named(mut self, named: bool) -> Self {
        self.named = named;
        self
    }

    /// Slides the width from the other state, as just after the names were toggled. Each toggle
    /// passes a new number, so its slide starts over.
    pub fn names_toggled(mut self, toggle: Option<usize>) -> Self {
        self.names_toggled = toggle;
        self
    }

    /// Buttons at the rail's foot, usually [`RailButton`]s.
    pub fn tools(mut self, tools: impl IntoIterator<Item = AnyElement>) -> Self {
        self.tools = tools.into_iter().collect();
        self
    }

    pub fn on_select(mut self, handler: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_select = Some(std::rc::Rc::new(handler));
        self
    }

    /// Called with the hovered category, or `None` when the pointer leaves it.
    pub fn on_hover(
        mut self,
        handler: impl Fn(Option<usize>, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_hover = Some(std::rc::Rc::new(handler));
        self
    }
}

impl RenderOnce for Rail {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = &cx.theme().colors;
        let density = cx.density();
        let size = button_size(cx);
        let top = move |index: usize| INSET + (size + GAP) * index as f32;
        let fill = div()
            .absolute()
            .left(INSET)
            .right(INSET)
            .h(size)
            .rounded(density.radius_md)
            .bg(colors.surface_selected);
        let bar = div()
            .absolute()
            .left(INSET)
            .w(dp(2.))
            .h(size - dp(16.))
            .rounded_r(dp(2.))
            .bg(colors.text_strong);
        let to = self.selected;
        let marks = match self.previous.filter(|from| *from != to) {
            Some(from) => {
                let slide = Animation::new(SLIDE).with_easing(ease_out_quint());
                let between = move |delta: f32| top(from) + (top(to) - top(from)) * delta;
                vec![
                    fill.with_animation(("rail-fill", from * 1000 + to), slide.clone(), {
                        move |fill, delta| fill.top(between(delta))
                    })
                    .into_any_element(),
                    bar.with_animation(("rail-bar", from * 1000 + to), slide, {
                        move |bar, delta| bar.top(between(delta) + dp(8.))
                    })
                    .into_any_element(),
                ]
            }
            None => vec![
                fill.top(top(to)).into_any_element(),
                bar.top(top(to) + dp(8.)).into_any_element(),
            ],
        };
        // Names stay while the rail narrows, so they slide out under its edge.
        let named = self.named || self.names_toggled.is_some();
        let mut notice = self.notice;
        let buttons = self.items.into_iter().enumerate().map(|(index, item)| {
            let (outcome, notice) = match notice.take_if(|(at, _, _)| *at == index) {
                Some((_, tone, notice)) => (tone, Some(notice)),
                None => (Tone::Neutral, None),
            };
            let on_select = self.on_select.clone();
            let on_hover = self.on_hover.clone();
            RailButton::new(("rail", index), item.icon, item.name)
                .selected(index == self.selected)
                .dimmed(item.dimmed)
                .hovered(self.hovered == Some(index) && notice.is_none())
                .named(named)
                .notice(notice)
                .outcome(outcome)
                .on_click(move |window, cx| {
                    if let Some(handler) = &on_select {
                        handler(index, window, cx)
                    }
                })
                .on_hover(move |hovered, window, cx| {
                    if let Some(handler) = &on_hover {
                        handler(hovered.then_some(index), window, cx)
                    }
                })
        });
        let rail = div()
            .relative()
            .flex()
            .flex_col()
            .flex_none()
            .gap(GAP)
            .h_full()
            .p(INSET)
            .bg(colors.surface_app)
            .border_r_1()
            .border_color(colors.border_subtle)
            .children(marks)
            .children(buttons)
            .child(div().flex_1())
            .children(self.tools);
        // The border is a hairline at any zoom, so the widths are in pixels.
        let rem_size = window.rem_size();
        let narrow = (size + INSET * 2.).to_pixels(rem_size) + HAIRLINE;
        let wide = NAMED_WIDTH.to_pixels(rem_size);
        let (from, to) = match self.named {
            true => (narrow, wide),
            false => (wide, narrow),
        };
        match self.names_toggled {
            Some(toggle) => rail
                .with_animation(
                    ("rail-names", toggle),
                    Animation::new(SLIDE).with_easing(ease_out_quint()),
                    move |rail, delta| rail.w(from + (to - from) * delta),
                )
                .into_any_element(),
            None => rail.w(to).into_any_element(),
        }
    }
}

#[cfg(feature = "mocks")]
pub(crate) fn mocks() -> Vec<mock::Mock> {
    fn items(dimmed: &[usize]) -> Vec<RailItem> {
        [
            (IconName::Palette, "Appearance"),
            (IconName::Command, "Command palette"),
            (IconName::Bell, "Notices"),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, (icon, name))| RailItem {
            icon,
            name: name.into(),
            dimmed: dimmed.contains(&index),
        })
        .collect()
    }
    fn rail(selected: usize, hovered: Option<usize>, dimmed: &[usize], named: bool) -> AnyElement {
        div()
            .h(dp(240.))
            .child(
                Rail::new(items(dimmed), selected)
                    .hovered(hovered)
                    .named(named)
                    .tools([
                        RailButton::new("file", IconName::FileCog, "Open settings.toml")
                            .named(named)
                            .into_any_element(),
                    ]),
            )
            .into_any_element()
    }

    vec![
        mock::Mock::component("rail", "gallery", || {
            crate::Gallery::new("Rail")
                .section(
                    "States",
                    [
                        ("First selected", rail(0, None, &[], false)),
                        ("Hovering Notices", rail(1, Some(2), &[], false)),
                        ("Searching", rail(1, None, &[0, 2], false)),
                    ],
                )
                .section(
                    "Named",
                    [
                        ("First selected", rail(0, None, &[], true)),
                        ("Hovering Notices", rail(1, Some(2), &[], true)),
                    ],
                )
                .into_any_element()
        })
        .size(520., 680.),
    ]
}

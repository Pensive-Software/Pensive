//! The settings view: a rail of categories, the current category's pages, and that category's
//! settings in a scroll the list follows down to the setting, with a search across every category.

#[cfg(feature = "mocks")]
mod mocks;
mod outline;
mod page;
mod search;
mod sidebar;

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    time::Duration,
};

use components::NextCard;
use gpui::{
    Animation, AnimationExt, AnyElement, App, Context, Entity, EventEmitter, FocusHandle,
    Focusable, Pixels, Point, ScrollEvent, SharedString, Subscription, Task, Window, actions,
    canvas, div, ease_out_quint, linear_color_stop, linear_gradient, prelude::*, relative,
};
#[cfg(feature = "mocks")]
pub(crate) use mocks::mocks;
use model::{Claim, Claims, ConfigFiles, Notice, Origin};
#[cfg(test)]
pub(crate) use outline::outline as outline_for_tests;
use outline::{Category, outline};
use search::search;
use settings::{Scope, Settings};
use theme::{ActiveTheme, Density, Dp, dp};

use crate::{
    PANEL, clear_after,
    control_notice::ControlNotice,
    key_binding,
    popover::{self, Popover, PopoverHost},
    rail_gear::GearClicked,
    smooth_scroll::SmoothScroll,
    text_input::{Changed, TextInput},
    view_callback,
};

actions!(settings_view, [Dismiss, FocusSearch]);

const CONTEXT: &str = "SettingsView";
/// A page or a setting becomes current once its top crosses this far below the top of the page.
const TRACKING_LINE: Dp = dp(60.);
/// Rows stop here, so a control stays near its name on a wide window. PEN-40 revisits it.
const READING_WIDTH: Dp = dp(680.);
/// How long a click takes to glide to its heading.
const CLICK_GLIDE: Duration = Duration::from_millis(200);
/// How long the list's highlight, the rail's fill and the rail's width take to slide, with a
/// frame to spare.
const SLIDE: Duration = Duration::from_millis(170);
/// When the category changes, its old list and page fade out, then the new ones fade in.
const CATEGORY_OUT: Duration = Duration::from_millis(100);
const CATEGORY_IN: Duration = Duration::from_millis(150);
/// How far the new category's page rises as it fades in, and the next card as it docks.
const RISE: Dp = dp(16.);
/// How long the next card takes to dock under the last page, or to leave.
const DOCK: Duration = Duration::from_millis(150);
pub(crate) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        key_binding("escape", Dismiss, Some(CONTEXT), cx),
        key_binding("/", FocusSearch, Some("SettingsView && !TextInput"), cx),
    ]);
}

pub(crate) enum SettingsEvent {
    /// Esc with nothing typed: back to the project.
    Close,
}

/// A page within a category, by their places in the outline.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Spot {
    category: usize,
    page: usize,
}

impl Spot {
    const START: Spot = Spot {
        category: 0,
        page: 0,
    };
}

/// What a child of the scroll shows, so a scroll position maps to a page. A category's heading
/// is part of its first page.
#[derive(Clone, Copy, PartialEq)]
enum Anchor {
    Page(Spot),
    Other,
}

/// What to show once every page is laid out again, such as after a search.
#[derive(Clone, Copy)]
enum Pending {
    /// A page's top, or one of its settings.
    Spot(Spot, Option<usize>),
    /// Where the page was scrolled to before the search.
    Offset(Pixels),
}

/// Where Settings opens when a control names a place in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// A category, from its top.
    Category(&'static settings::Category),
    /// The setting with this key, as `scope` holds it.
    Setting { key: &'static str, scope: Scope },
}

impl Place {
    /// The page `self` is on in `outline`, and the setting's place on it.
    fn find(self, outline: &[Category]) -> Option<(Spot, Option<usize>)> {
        outline
            .iter()
            .enumerate()
            .find_map(|(category, known)| match self {
                Place::Category(wanted) => {
                    (known.name == wanted.name()).then_some((Spot { category, page: 0 }, None))
                }
                Place::Setting { key, .. } => {
                    known.pages.iter().enumerate().find_map(|(page, listed)| {
                        let setting = listed.settings.iter().position(|it| it.key() == key)?;
                        Some((Spot { category, page }, Some(setting)))
                    })
                }
            })
    }
}

/// What a click scrolled to, which stays current instead of what the scroll passes.
#[derive(Clone, Copy)]
enum Pin {
    /// Until the glide lands, so the list doesn't step through the pages on the way.
    Page,
    /// Until the wheel moves the page, since a setting can't always reach the tracking line.
    Setting,
}

/// The buttons at the rail's foot, other than the gear.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tool {
    /// Opens `settings.toml`, or says there's none when the settings are only in memory.
    OpenFile,
    ShowNames,
}

pub(crate) struct SettingsView {
    focus_handle: FocusHandle,
    /// The window's project, as its id and name, whose settings the view can show.
    project: Option<(usize, SharedString)>,
    /// Whose settings the rows show and change.
    scope: Scope,
    search: Entity<TextInput>,
    /// The menu of the setting dropdown that's open, by the setting's key.
    menus: Popover<&'static str>,
    scroll: SmoothScroll,
    /// The list of pages or search results beside the page.
    list_scroll: SmoothScroll,
    /// The scroll's children as of the last render, which the scroll's bounds describe.
    anchors: Vec<Anchor>,
    current: Spot,
    /// Which of the current page's settings is being read.
    reading: usize,
    /// The page and setting that were current, which the list and the rail slide from, until
    /// the slide is over.
    previous: Option<(Spot, usize, Task<()>)>,
    /// The category fading out after a change, with where its page was scrolled to.
    fading: Option<(usize, Pixels, Task<()>)>,
    /// Counts category changes, so each one's fade starts over.
    changes: usize,
    pinned: Option<Pin>,
    /// Whether the next card is docked, or `None` until the category's settings are measured.
    docked: Option<bool>,
    /// Docks or hides the next card at once on its next change, as after a jump.
    dock_snap: bool,
    /// Where the category's settings end as last painted, unscrolled, with the category.
    settings_end: Rc<Cell<Option<(usize, Pixels)>>>,
    /// Where each setting of the current category starts as last painted, unscrolled, by its
    /// page and its place on it.
    setting_tops: Rc<RefCell<HashMap<(Spot, usize), Pixels>>>,
    /// The next card docking or leaving, until it's done.
    docking: Option<Task<()>>,
    /// Counts the next card's moves, so each one's slide starts over.
    dock_moves: usize,
    /// What to show as soon as the scroll has laid every page out again.
    pending: Option<Pending>,
    /// The category being read, and the scroll position, when a search started.
    search_from: Option<(usize, Point<Pixels>)>,
    hovered: Option<usize>,
    hovered_tool: Option<Tool>,
    gear_hovered: bool,
    notice: ControlNotice<Tool>,
    /// Claimed while Settings is open, since its Open file button says why it couldn't.
    open_file_claims: Claims,
    _open_file_claim: Claim,
    /// Whether the rail names its buttons, which fills the room beside a short list of pages.
    names: bool,
    /// Counts the names' toggles, so each one's slide starts over.
    names_toggles: usize,
    /// The rail sliding to its new width, until it's done.
    names_sliding: Option<Task<()>>,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<SettingsEvent> for SettingsView {}
impl EventEmitter<GearClicked> for SettingsView {}

impl SettingsView {
    /// Everyone's settings, which can switch to the window's `project`'s.
    pub fn new(project: Option<(usize, SharedString)>, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            let mut input = TextInput::new(cx);
            input.set_placeholder("Search all settings", cx);
            input
        });
        let typed = cx.subscribe(&search, |view, input, _: &Changed, cx| {
            let empty = input.read(cx).text().is_empty();
            match (empty, view.search_from) {
                (false, None) => {
                    let offset = view.scroll.handle().offset();
                    view.search_from = Some((view.current.category, offset));
                    view.scroll.jump_to(Pixels::ZERO);
                }
                (true, Some((_, offset))) => {
                    view.search_from = None;
                    view.pending = Some(Pending::Offset(offset.y));
                }
                _ => {}
            }
            cx.notify();
        });
        let changed = cx.observe_global::<Settings>(|_, cx| cx.notify());
        let open_file_claims = Claims::default();
        let open_file_claim = open_file_claims.claim(());
        Self {
            focus_handle: cx.focus_handle(),
            scope: Scope::Everywhere,
            project,
            search,
            menus: Popover::default(),
            scroll: SmoothScroll::new(),
            list_scroll: SmoothScroll::new(),
            anchors: Vec::new(),
            current: Spot::START,
            reading: 0,
            previous: None,
            fading: None,
            changes: 0,
            pinned: None,
            docked: None,
            dock_snap: true,
            settings_end: Rc::default(),
            setting_tops: Rc::default(),
            docking: None,
            dock_moves: 0,
            pending: None,
            search_from: None,
            hovered: None,
            hovered_tool: None,
            gear_hovered: false,
            notice: ControlNotice::default(),
            open_file_claims,
            _open_file_claim: open_file_claim,
            names: true,
            names_toggles: 0,
            names_sliding: None,
            _subscriptions: [typed, changed],
        }
    }

    /// The project's name while its settings are shown.
    fn project_name(&self) -> Option<SharedString> {
        let (id, name) = self.project.as_ref()?;
        (self.scope == Scope::Project(*id)).then(|| name.clone())
    }

    /// Shows and changes the settings of `scope`, staying in the category being read, or going
    /// to the top when `scope` has no settings there.
    fn show_scope(&mut self, scope: Scope, cx: &mut Context<Self>) {
        let reading = outline(self.scope, cx)
            .get(self.current.category)
            .map(|category| category.name);
        self.scope = scope;
        let category = outline(scope, cx)
            .iter()
            .position(|category| Some(category.name) == reading);
        match category {
            Some(category) if category == self.current.category => {}
            Some(category) => self.jump_to(Spot { category, page: 0 }, None, cx),
            None => self.jump_to(Spot::START, None, cx),
        }
        cx.notify();
    }

    fn query(&self, cx: &App) -> SharedString {
        self.search.read(cx).text().clone()
    }

    /// The category a search ranks first: the one being read when it started.
    fn home(&self) -> usize {
        self.search_from
            .map_or(self.current.category, |(category, _)| category)
    }

    /// Makes `reading` of `spot` current. When `slide`, the list and the rail move to it from the
    /// old one, as they should when the page scrolls. A jump just shows it.
    fn set_current(&mut self, spot: Spot, reading: usize, slide: bool, cx: &mut Context<Self>) {
        if spot == self.current && reading == self.reading {
            return;
        }
        if spot.category != self.current.category || !slide {
            self.docked = None;
            self.docking = None;
        }
        if !slide {
            self.previous = None;
            self.fading = None;
            self.dock_snap = true;
            self.current = spot;
            self.reading = reading;
            return;
        }
        if spot.category != self.current.category {
            let gone = clear_after(
                CATEGORY_OUT + CATEGORY_IN,
                |view: &mut Self| view.fading = None,
                cx,
            );
            let offset = self.scroll.handle().offset().y;
            self.fading = Some((self.current.category, offset, gone));
            self.changes += 1;
        }
        let done = clear_after(SLIDE, |view: &mut Self| view.previous = None, cx);
        self.previous = Some((self.current, self.reading, done));
        self.current = spot;
        self.reading = reading;
    }

    /// Makes current the last page whose heading is above the tracking line, as the scroll was
    /// last laid out, and the setting being read on it. The last page can always reach the line,
    /// since the page leaves room below it.
    fn track(&mut self, window: &Window, cx: &mut Context<Self>) {
        let held = match self.pinned {
            Some(Pin::Setting) => true,
            Some(Pin::Page) => self.scroll.is_gliding(),
            None => false,
        };
        if self.search_from.is_some() || held {
            return;
        }
        self.pinned = None;
        let scroll = self.scroll.handle();
        let tracking = TRACKING_LINE.to_pixels(window.rem_size());
        let line = scroll.bounds().top() - scroll.offset().y + tracking;
        let category = self.current.category;
        let mut current = None;
        for (index, anchor) in self.anchors.iter().enumerate() {
            let Anchor::Page(spot) = *anchor else {
                continue;
            };
            // Right after a change, the last layout is still the old category's.
            if spot.category != category {
                return;
            }
            let reached = scroll
                .bounds_for_item(index)
                .is_some_and(|bounds| bounds.top() <= line);
            if reached || current.is_none() {
                current = Some((index, spot));
            }
        }
        if let Some((index, spot)) = current {
            let reading = self.setting_at(spot, index, tracking);
            self.set_current(spot, reading, true, cx);
        }
    }

    /// The last of `spot`'s settings above the tracking line. `spot` is the scroll's child `item`.
    /// The scroll ends before the last page's lower settings reach the line, so over that page
    /// the line sweeps down to meet them.
    fn setting_at(&self, spot: Spot, item: usize, tracking: Pixels) -> usize {
        let tops = self.setting_tops.borrow();
        let tops: Vec<Pixels> = (0..)
            .map_while(|setting| tops.get(&(spot, setting)).copied())
            .collect();
        let scroll = self.scroll.handle();
        let start = scroll.bounds().top() + tracking;
        let scrolled = -scroll.offset().y;
        let mut line = start + scrolled;
        let last_page = item + 1 == self.anchors.len();
        if let (true, Some(last), Some(page)) =
            (last_page, tops.last(), scroll.bounds_for_item(item))
        {
            let most = scroll.max_offset().y;
            let arrives = (page.top() - start).max(Pixels::ZERO);
            let short = *last - (start + most);
            if short > Pixels::ZERO && most > arrives {
                line += short * ((scrolled - arrives) / (most - arrives)).clamp(0., 1.);
            }
        }
        tops.iter().rposition(|top| *top <= line).unwrap_or(0)
    }

    /// Scrolls to offset `to` and makes `reading` of `spot` current until `pin` lets go.
    fn scroll_to(
        &mut self,
        to: Pixels,
        (spot, reading): (Spot, usize),
        pin: Pin,
        smooth: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.set_current(spot, reading, smooth, cx);
        self.pinned = Some(pin);
        if smooth {
            self.scroll.glide_to(to, CLICK_GLIDE, window, cx);
        } else {
            self.scroll.jump_to(to);
        }
        cx.notify();
    }

    /// Scrolls so `spot`'s page is at the top.
    fn scroll_to_page(
        &mut self,
        spot: Spot,
        smooth: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let scroll = self.scroll.handle();
        let anchor = Anchor::Page(spot);
        let index = self.anchors.iter().position(|known| *known == anchor);
        let Some(item) = index.and_then(|index| scroll.bounds_for_item(index)) else {
            return;
        };
        let to = scroll.bounds().top() - item.top();
        self.scroll_to(to, (spot, 0), Pin::Page, smooth, window, cx);
    }

    /// Scrolls `setting` of `spot` to the tracking line, leaving its page's heading in view.
    /// Returns false when the setting hasn't been painted yet.
    fn scroll_to_setting(
        &mut self,
        spot: Spot,
        setting: usize,
        smooth: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(top) = self.setting_tops.borrow().get(&(spot, setting)).copied() else {
            return false;
        };
        let line = self.scroll.handle().bounds().top() + TRACKING_LINE.to_pixels(window.rem_size());
        self.scroll_to(
            line - top,
            (spot, setting),
            Pin::Setting,
            smooth,
            window,
            cx,
        );
        true
    }

    /// A wheel notch glides the page, and a trackpad moves it as it reports. Either way the page
    /// is back to following the scroll.
    fn wheel(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.close_popover(window, cx);
        self.pinned = None;
        let view = cx.entity_id();
        self.scroll.wheel(event, view, window, cx);
    }

    /// Fades the page over to `category`, from its top. The current category scrolls to its top.
    fn show_category(&mut self, category: usize, window: &Window, cx: &mut Context<Self>) {
        let spot = Spot { category, page: 0 };
        if self.search_from.is_some() {
            return self.show_after_search(spot, None, cx);
        }
        if category == self.current.category {
            return self.scroll_to_page(spot, true, window, cx);
        }
        self.pinned = None;
        self.set_current(spot, 0, true, cx);
        self.scroll.jump_to(Pixels::ZERO);
        cx.notify();
    }

    /// Shows `place` at once, as opening Settings from a control that names it does. A setting
    /// shows in the scope it names, whose outline is where it's looked for.
    pub(crate) fn jump_to_place(&mut self, place: Place, cx: &mut Context<Self>) {
        if let Place::Setting { scope, .. } = place {
            self.show_scope(scope, cx);
        }
        let Some((spot, setting)) = place.find(&outline(self.scope, cx)) else {
            return;
        };
        if self.search_from.is_some() {
            self.show_after_search(spot, setting, cx);
        } else {
            self.jump_to(spot, setting, cx);
        }
    }

    fn show_page(&mut self, spot: Spot, window: &Window, cx: &mut Context<Self>) {
        self.scroll_to_page(spot, true, window, cx);
    }

    fn show_setting(
        &mut self,
        spot: Spot,
        setting: usize,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.scroll_to_setting(spot, setting, true, window, cx);
    }

    /// Shows `spot`, or `setting` on it, without a glide, once its category is laid out.
    fn jump_to(&mut self, spot: Spot, setting: Option<usize>, cx: &mut Context<Self>) {
        self.set_current(spot, setting.unwrap_or(0), false, cx);
        self.pending = Some(Pending::Spot(spot, setting));
        cx.notify();
    }

    /// Clears the search and shows `spot`, or `setting` on it, in its category.
    fn show_after_search(&mut self, spot: Spot, setting: Option<usize>, cx: &mut Context<Self>) {
        self.search_from = None;
        self.search.update(cx, |input, cx| input.set_text("", cx));
        self.jump_to(spot, setting, cx);
    }

    /// Whether the category's settings end above the docked card's room, as last painted.
    fn settings_fit(&self, room: Pixels) -> Option<bool> {
        let (category, end) = self.settings_end.get()?;
        (category == self.current.category).then(|| {
            let scroll = self.scroll.handle();
            (end + scroll.offset().y).round() <= (scroll.bounds().bottom() - room).round()
        })
    }

    /// Docks or hides the next card, sliding it unless the page just jumped. `None` leaves it
    /// as it is until there's a measure.
    fn dock(&mut self, docked: Option<bool>, cx: &mut Context<Self>) {
        let Some(docked) = docked else {
            return;
        };
        if self.dock_snap {
            self.docking = None;
        } else if docked != self.docked.unwrap_or(false) {
            self.dock_moves += 1;
            self.docking = Some(clear_after(DOCK, |view: &mut Self| view.docking = None, cx));
        }
        self.dock_snap = false;
        self.docked = Some(docked);
    }

    /// Shows what's pending once the scroll's last layout had every page in it, so its bounds
    /// and how far it can scroll are the full page's.
    fn show_pending(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(pending) = self.pending else { return };
        let laid_out = self.scroll.handle().children_count() == self.anchors.len()
            && self
                .anchors
                .iter()
                .any(|anchor| matches!(anchor, Anchor::Page(_)));
        if !laid_out {
            // Render again once it is.
            cx.notify();
            return;
        }
        self.pending = None;
        match pending {
            Pending::Spot(spot, None) => self.scroll_to_page(spot, false, window, cx),
            Pending::Spot(spot, Some(setting)) => {
                if !self.scroll_to_setting(spot, setting, false, window, cx) {
                    self.pending = Some(pending);
                    cx.notify();
                }
            }
            Pending::Offset(offset) => {
                self.scroll.jump_to(offset);
                cx.notify();
            }
        }
    }

    fn use_tool(&mut self, tool: Tool, cx: &mut Context<Self>) {
        match tool {
            Tool::OpenFile => self.open_settings_file(cx),
            Tool::ShowNames => {
                self.names = !self.names;
                self.names_toggles += 1;
                let done = clear_after(SLIDE, |view: &mut Self| view.names_sliding = None, cx);
                self.names_sliding = Some(done);
            }
        }
        cx.notify();
    }

    /// Opens `settings.toml`, or says on its button why it couldn't.
    fn open_settings_file(&mut self, cx: &mut Context<Self>) {
        let claims = &self.open_file_claims;
        let opened = ConfigFiles::global(cx)
            .map(|files| files.update(cx, |files, cx| files.open_settings(claims, cx)));
        cx.spawn(async move |view, cx| {
            let opened = match opened {
                Some(opened) => opened.await,
                None => Ok(false),
            };
            let notice = match opened {
                Ok(true) => return,
                Ok(false) => Notice::hint("Settings are only in memory, so there's no file"),
                Err(error) => Notice::failed("Couldn't open settings.toml", Origin::Config, &error),
            };
            view.update(cx, |view, cx| {
                view.notice
                    .show(Tool::OpenFile, notice, |view| &mut view.notice, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Whether the rail's buttons show their names, which they keep while the rail narrows.
    fn names_shown(&self) -> bool {
        self.names || self.names_sliding.is_some()
    }

    fn dismiss(&mut self, _: &Dismiss, _: &mut Window, cx: &mut Context<Self>) {
        if self.query(cx).is_empty() {
            cx.emit(SettingsEvent::Close);
        } else {
            self.search.update(cx, |input, cx| input.set_text("", cx));
        }
    }

    fn focus_search(&mut self, _: &FocusSearch, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.search.focus_handle(cx), cx);
    }
}

impl PopoverHost for SettingsView {
    type Key = &'static str;

    fn popover(&mut self) -> &mut Popover<&'static str> {
        &mut self.menus
    }
}

impl Focusable for SettingsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl SettingsView {
    /// The page beside the sidebar, fading in after a category change.
    fn page_column(
        &self,
        blocks: Vec<(Anchor, AnyElement)>,
        outline: &[outline::Category],
        browsing: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let density = cx.density();
        let gutter = density.row_padding * 2.;
        let docked_room = docked_room(density);
        let category = self.current.category;
        let has_next = |category: usize| browsing && category + 1 < outline.len();
        let end = |category: usize| {
            browsing.then(|| match has_next(category) {
                true => docked_room,
                false => gutter,
            })
        };
        let page = div()
            .id("settings-page")
            .relative()
            .size_full()
            .debug_selector(|| "settings-page".into())
            // Hidden, so the wheel is ours to glide. The tracked handle still offsets the
            // children and keeps them clipped. This listens through the view rather than
            // `SmoothScroll::scrolls`, since a wheel also unpins the page.
            .overflow_hidden()
            .track_scroll(self.scroll.handle())
            .on_scroll(cx.listener(Self::wheel))
            .children(column(
                blocks,
                end(category),
                gutter,
                Some(self.end_marker()),
            ));
        let fading = self.fading.as_ref().filter(|_| browsing);
        let page = match fading {
            Some(_) => {
                let total = (CATEGORY_OUT + CATEGORY_IN).as_secs_f32();
                let out_share = CATEGORY_OUT.as_secs_f32() / total;
                let ease = ease_out_quint();
                page.with_animation(
                    ("page-in", self.changes),
                    Animation::new(CATEGORY_OUT + CATEGORY_IN),
                    move |page, delta| {
                        let shown = ease(((delta - out_share) / (1. - out_share)).max(0.));
                        page.opacity(shown).top(RISE * (1. - shown))
                    },
                )
                .into_any_element()
            }
            None => page.into_any_element(),
        };
        let leaving = fading.map(|(from, offset, _)| {
            let old = self.category_page(outline, *from, cx);
            div()
                .absolute()
                .inset_0()
                .overflow_hidden()
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(*offset)
                        .children(column(old, end(*from), gutter, None)),
                )
                .with_animation(
                    ("page-out", self.changes),
                    Animation::new(CATEGORY_OUT),
                    |layer, delta| layer.opacity(1. - delta),
                )
        });
        let shown = self.docked == Some(true);
        let dock = (has_next(category) && (shown || self.docking.is_some()))
            .then(|| self.next_card(&outline[category + 1], category + 1, gutter, cx))
            .map(|dock| match self.docking {
                Some(_) => dock
                    .with_animation(
                        ("dock", self.dock_moves),
                        Animation::new(DOCK).with_easing(ease_out_quint()),
                        move |dock, delta| {
                            let seen = if shown { delta } else { 1. - delta };
                            dock.opacity(seen).bottom(-(RISE * (1. - seen)))
                        },
                    )
                    .into_any_element(),
                None => dock.into_any_element(),
            });
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(page)
            .children(leaving)
            .children(dock)
            .into_any_element()
    }

    /// A line where the category's settings end, which notes where it is when painted. A new
    /// place draws again, so the next card can dock by it.
    fn end_marker(&self) -> AnyElement {
        let (settings_end, scroll) = (self.settings_end.clone(), self.scroll.handle().clone());
        let category = self.current.category;
        canvas(
            move |bounds, window, _| {
                let end = Some((category, bounds.top() - scroll.offset().y));
                if settings_end.replace(end) != end {
                    window.refresh();
                }
            },
            |_, _, _, _| {},
        )
        .w_full()
        .into_any_element()
    }

    /// A line at the top of a setting's row, which notes where the row is when painted. A new
    /// place draws again, so the list can follow it.
    fn setting_marker(&self, spot: Spot, setting: usize) -> AnyElement {
        let (tops, scroll) = (self.setting_tops.clone(), self.scroll.handle().clone());
        canvas(
            move |bounds, window, _| {
                let top = (bounds.top() - scroll.offset().y).round();
                if tops.borrow_mut().insert((spot, setting), top) != Some(top) {
                    window.refresh();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .w_full()
        .into_any_element()
    }

    /// The card that leads to `next`, docked under the page with the page fading out above it.
    fn next_card(
        &self,
        next: &outline::Category,
        index: usize,
        gutter: Dp,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let surface = cx.theme().colors.surface_app;
        let card = NextCard::new(("next", index), next.icon, next.name, next.description).on_click(
            view_callback(cx, move |view: &mut Self, window, cx| {
                view.show_category(index, window, cx)
            }),
        );
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .child(div().h(gutter).bg(linear_gradient(
                180.,
                linear_color_stop(theme::faded(surface, 0.), 0.),
                linear_color_stop(surface, 1.),
            )))
            .child(
                div()
                    .bg(surface)
                    .pb(gutter)
                    .child(div().max_w(READING_WIDTH).px(gutter).child(card)),
            )
    }
}

/// Room under the last page for the docked card: its fade, the card and the gutter below it.
fn docked_room(density: &Density) -> Dp {
    let gutter = density.row_padding * 2.;
    NextCard::height(density) + gutter * 2.
}

/// The page's blocks at the reading width. Given `end`, the last block is at least as tall as the
/// page, so it can scroll to the top, and leaves `end` under it for the next card. `marker` goes
/// right after the last block's settings.
fn column(
    blocks: Vec<(Anchor, AnyElement)>,
    end: Option<Dp>,
    gutter: Dp,
    mut marker: Option<AnyElement>,
) -> impl Iterator<Item = AnyElement> {
    let last = blocks.len().saturating_sub(1);
    blocks
        .into_iter()
        .enumerate()
        .map(move |(index, (_, block))| {
            div()
                .max_w(READING_WIDTH)
                .px(gutter)
                .when(index == last, |block| match end {
                    Some(end) => block.min_h(relative(1.)).pb(end),
                    None => block.pb(gutter),
                })
                .child(block)
                .when(index == last, |block| block.children(marker.take()))
                .into_any_element()
        })
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let outline = outline(self.scope, cx);
        self.track(window, cx);
        self.show_pending(window, cx);
        let query = self.query(cx);
        let hits = (!query.is_empty()).then(|| search(&outline, &query, self.home()));
        let blocks = match &hits {
            Some(hits) => self.matching(&outline, hits, cx),
            None => self.category_page(&outline, self.current.category, cx),
        };
        self.anchors = blocks.iter().map(|(anchor, _)| *anchor).collect();
        let browsing = hits.is_none();
        let room = docked_room(cx.density()).to_pixels(window.rem_size());
        let fits = match browsing {
            true => self.settings_fit(room),
            false => Some(false),
        };
        self.dock(fits, cx);
        let list = match &hits {
            Some(hits) => self.results_list(&outline, hits, cx),
            None => self.pages_list(&outline, cx),
        };
        let rail = self.rail(&outline, hits.as_ref(), cx);
        let search_field = self.search_field(window, cx);
        let scope_switch = self.scope_switch(cx);
        let page = self.page_column(blocks, &outline, browsing, cx);
        let colors = &cx.theme().colors;
        div()
            .id("settings")
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::dismiss))
            .on_action(popover::close_on_escape(cx))
            .on_action(cx.listener(Self::focus_search))
            .flex()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .h_full()
                    .bg(colors.surface_panel)
                    .border_r_1()
                    .border_color(colors.border_subtle)
                    .child(rail)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .w(PANEL)
                            .pt_2p5()
                            .child(search_field)
                            .children(scope_switch)
                            .child(
                                self.list_scroll
                                    .scrolls(div().id("settings-list"), cx)
                                    .flex_1()
                                    .min_h_0()
                                    .child(list),
                            ),
                    ),
            )
            .child(page)
    }
}

#[cfg(test)]
#[expect(
    clippy::disallowed_methods,
    reason = "tests click and scroll at window pixels"
)]
mod tests {
    use std::sync::Arc;

    use gpui::{Modifiers, ScrollDelta, TestAppContext, VisualTestContext, point, px};
    use model::fixtures::{FakeConfig, TARKKA};

    use super::*;
    use crate::{
        smooth_scroll::WHEEL_GLIDE,
        test_support::{run_frames, tarkka_window},
    };

    fn settings_window(cx: &mut TestAppContext) -> (Entity<SettingsView>, &mut VisualTestContext) {
        let (root, cx) = tarkka_window(cx);
        root.update_in(cx, |tarkka, window, cx| tarkka.open_settings(window, cx));
        cx.run_until_parked();
        let view = root.read_with(cx, |tarkka, _| tarkka.settings_view().unwrap());
        (view, cx)
    }

    #[gpui::test]
    fn settings_open_on_everywhere_and_the_window_keeps_its_projects(cx: &mut TestAppContext) {
        let (view, cx) = settings_window(cx);
        let project = Scope::Project(TARKKA.0);
        let drawn = |cx: &mut VisualTestContext| {
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
            cx.update(|window, cx| Scope::of(window, cx))
        };
        assert_eq!(view.read_with(cx, |view, _| view.scope), Scope::Everywhere);
        assert_eq!(drawn(cx), project);
    }

    /// A category only a project lists, and one after it that every scope lists, so it sits at a
    /// different place in each outline.
    static PROJECT_ONLY: settings::Category =
        settings::Category::new("Project only", "Listed for a project");
    static AFTER: settings::Category = settings::Category::new("After", "Listed everywhere");
    static PROJECT_ONLY_SETTING: settings::Setting<bool> = settings::Setting {
        key: "test.project_only",
        name: "Project only",
        description: "",
        default: false,
        control: settings::Control::Toggle,
    };
    static AFTER_SETTING: settings::Setting<bool> = settings::Setting {
        key: "test.after",
        name: "After",
        description: "",
        default: false,
        control: settings::Control::Toggle,
    };

    fn declare_project_only(cx: &mut VisualTestContext) {
        cx.update(|_, cx| {
            let page = settings::Page::new(&PROJECT_ONLY, "Page");
            Settings::declare_per_project(
                page,
                [&PROJECT_ONLY_SETTING as &dyn settings::AnySetting],
                cx,
            );
            let page = settings::Page::new(&AFTER, "Page");
            Settings::declare(page, [&AFTER_SETTING as &dyn settings::AnySetting], cx);
        });
    }

    #[gpui::test]
    fn leaving_a_category_only_projects_list_for_everywhere_goes_to_the_top(
        cx: &mut TestAppContext,
    ) {
        let (view, cx) = settings_window(cx);
        declare_project_only(cx);
        let project = Scope::Project(model::fixtures::TARKKA.0);
        let only = view.update(cx, |view, cx| {
            view.show_scope(project, cx);
            let outline = outline(project, cx);
            let only = outline
                .iter()
                .position(|it| it.name == PROJECT_ONLY.name())
                .unwrap();
            view.jump_to_place(Place::Category(&PROJECT_ONLY), cx);
            only
        });
        assert_eq!(current(&view, cx).category, only);
        view.update(cx, |view, cx| view.show_scope(Scope::Everywhere, cx));
        assert_eq!(current(&view, cx), Spot::START);
    }

    #[gpui::test]
    fn switching_scope_stays_in_a_category_both_list(cx: &mut TestAppContext) {
        let (view, cx) = settings_window(cx);
        declare_project_only(cx);
        let project = Scope::Project(model::fixtures::TARKKA.0);
        let after = |scope, cx: &mut VisualTestContext| {
            let outline = cx.update(|_, cx| outline(scope, cx));
            outline
                .iter()
                .position(|it| it.name == AFTER.name())
                .unwrap()
        };
        view.update(cx, |view, cx| {
            view.jump_to_place(Place::Category(&AFTER), cx)
        });
        view.update(cx, |view, cx| view.show_scope(project, cx));
        assert_eq!(current(&view, cx).category, after(project, cx));
        assert_ne!(after(project, cx), after(Scope::Everywhere, cx));
    }

    fn offset(view: &Entity<SettingsView>, cx: &mut VisualTestContext) -> Pixels {
        view.read_with(cx, |view, _| view.scroll.handle().offset().y)
    }

    fn scroll(delta: ScrollDelta, cx: &mut VisualTestContext) {
        let position = cx.debug_bounds("settings-page").unwrap().center();
        cx.simulate_mouse_move(position, None, Modifiers::none());
        cx.simulate_event(ScrollEvent {
            position,
            delta,
            ..Default::default()
        });
    }

    /// Lets every glide and fade finish a frame at a time, and draws the frames that follow.
    fn settle(cx: &mut VisualTestContext) {
        run_frames(cx, Duration::from_millis(480));
        for _ in 0..3 {
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
        }
    }

    fn current(view: &Entity<SettingsView>, cx: &mut VisualTestContext) -> Spot {
        view.read_with(cx, |view, _| view.current)
    }

    #[gpui::test]
    fn the_palettes_gear_opens_the_palettes_settings(cx: &mut TestAppContext) {
        let (root, cx) = tarkka_window(cx);
        cx.dispatch_action(crate::root::OpenPalette);
        cx.run_until_parked();
        let gear = cx.debug_bounds("palette-settings").unwrap();
        cx.simulate_click(gear.center(), Modifiers::none());
        settle(cx);
        let view = root.read_with(cx, |tarkka, _| tarkka.settings_view().unwrap());
        let palette = view.update(cx, |_, cx| {
            outline(Scope::Everywhere, cx)
                .iter()
                .position(|category| category.name == crate::palette::CATEGORY.name())
                .unwrap()
        });
        assert_eq!(
            current(&view, cx),
            Spot {
                category: palette,
                page: 0
            }
        );
    }

    #[gpui::test]
    fn ctrl_enter_on_a_palette_setting_shows_it_in_settings(cx: &mut TestAppContext) {
        let (root, cx) = tarkka_window(cx);
        cx.dispatch_action(crate::root::OpenPalette);
        cx.run_until_parked();
        // Second on the second page of its category, so landing on the page alone won't pass.
        let setting = &crate::project::files_options::OPEN_WITH;
        cx.simulate_input(&format!("setting:{}", setting.name));
        cx.dispatch_action(crate::palette::ConfirmSecondary);
        settle(cx);
        let view = root.read_with(cx, |tarkka, _| tarkka.settings_view().unwrap());
        let (spot, reading, scope) =
            view.read_with(cx, |view, _| (view.current, view.reading, view.scope));
        assert!(spot.page > 0 && reading > 0, "{spot:?} {reading}");
        let shown = view.update(cx, |_, cx| {
            outline(scope, cx)[spot.category].pages[spot.page].settings[reading].key()
        });
        assert_eq!(shown, setting.key);
    }

    #[gpui::test]
    fn ctrl_enter_shows_a_setting_where_the_project_sets_it(cx: &mut TestAppContext) {
        let (root, cx) = tarkka_window(cx);
        cx.update(|_, cx| Settings::load_project(TARKKA.0, "density = \"dense\"\n", cx));
        cx.dispatch_action(crate::root::OpenPalette);
        cx.run_until_parked();
        cx.simulate_input("setting:Density");
        cx.dispatch_action(crate::palette::ConfirmSecondary);
        settle(cx);
        let view = root.read_with(cx, |tarkka, _| tarkka.settings_view().unwrap());
        let scope = view.read_with(cx, |view, _| view.scope);
        assert_eq!(scope, Scope::Project(TARKKA.0));
    }

    #[gpui::test]
    fn ctrl_enter_shows_a_setting_only_a_project_has(cx: &mut TestAppContext) {
        let (root, cx) = tarkka_window(cx);
        cx.dispatch_action(crate::root::OpenPalette);
        cx.run_until_parked();
        cx.simulate_input("setting:Base branch");
        cx.dispatch_action(crate::palette::ConfirmSecondary);
        settle(cx);
        let view = root.read_with(cx, |tarkka, _| tarkka.settings_view().unwrap());
        let (scope, spot, reading) =
            view.read_with(cx, |view, _| (view.scope, view.current, view.reading));
        assert_eq!(scope, Scope::Project(TARKKA.0));
        let shown = view.update(cx, |_, cx| {
            outline(scope, cx)[spot.category].pages[spot.page].settings[reading].key()
        });
        assert_eq!(shown, "base_branch");
    }

    #[gpui::test]
    fn settings_toml_says_when_settings_are_only_in_memory(cx: &mut TestAppContext) {
        let (view, cx) = settings_window(cx);
        // As the demo and browser builds have it.
        cx.update(|_, cx| {
            let files = cx.new(|_| ConfigFiles::new(Arc::new(FakeConfig::default())));
            ConfigFiles::set_global(files, cx);
        });
        view.update(cx, |view, cx| view.use_tool(Tool::OpenFile, cx));
        cx.run_until_parked();
        let severity = view.read_with(cx, |view, _| {
            view.notice.on(Tool::OpenFile).map(|notice| notice.severity)
        });
        assert_eq!(severity, Some(model::Severity::Warning));
    }

    #[gpui::test]
    fn clicking_any_page_scrolls_it_to_the_top(cx: &mut TestAppContext) {
        let (view, cx) = settings_window(cx);
        let pages: Vec<usize> = view.update(cx, |_, cx| {
            outline(Scope::Everywhere, cx)
                .iter()
                .map(|category| category.pages.len())
                .collect()
        });
        for (category, count) in pages.into_iter().enumerate() {
            view.update_in(cx, |view, window, cx| {
                view.show_category(category, window, cx)
            });
            settle(cx);
            for page in 0..count {
                let spot = Spot { category, page };
                view.update_in(cx, |view, window, cx| view.show_page(spot, window, cx));
                settle(cx);
                // Items keep their unscrolled bounds, so add the offset to see where one shows.
                let (top, shown) = view.read_with(cx, |view, _| {
                    let scroll = view.scroll.handle();
                    let index = view.anchors.iter().position(|a| *a == Anchor::Page(spot));
                    let item = index.and_then(|index| scroll.bounds_for_item(index));
                    let shown = item.map(|item| item.top() + scroll.offset().y);
                    (scroll.bounds().top(), shown)
                });
                assert_eq!(shown, Some(top), "{spot:?}");
                assert_eq!(current(&view, cx), spot);
            }
        }
    }

    #[gpui::test]
    fn the_wheel_stops_at_the_end_of_a_category(cx: &mut TestAppContext) {
        let (view, cx) = settings_window(cx);
        let last = view.update(cx, |_, cx| {
            outline(Scope::Everywhere, cx)[0].pages.len() - 1
        });
        scroll(ScrollDelta::Pixels(point(px(0.), px(-10_000.))), cx);
        settle(cx);
        assert_eq!(
            current(&view, cx),
            Spot {
                category: 0,
                page: last
            }
        );
    }

    #[gpui::test]
    fn the_wheel_reaches_the_last_setting_of_a_category(cx: &mut TestAppContext) {
        let (view, cx) = settings_window(cx);
        settle(cx);
        scroll(ScrollDelta::Pixels(point(px(0.), px(-10_000.))), cx);
        settle(cx);
        let (reading, last) = view.update(cx, |view, cx| {
            let page = view.current.page;
            (
                view.reading,
                outline(Scope::Everywhere, cx)[0].pages[page].settings.len() - 1,
            )
        });
        assert_eq!(reading, last);
    }

    #[gpui::test]
    fn a_clicked_setting_stays_current_until_the_wheel_moves(cx: &mut TestAppContext) {
        let (view, cx) = settings_window(cx);
        settle(cx);
        let spot = Spot {
            category: 0,
            page: 1,
        };
        view.update_in(cx, |view, window, cx| {
            view.show_setting(spot, 2, window, cx)
        });
        settle(cx);
        let shown =
            |cx: &mut VisualTestContext| view.read_with(cx, |view, _| (view.current, view.reading));
        assert_eq!(shown(cx), (spot, 2));

        scroll(ScrollDelta::Pixels(point(px(0.), px(30.))), cx);
        settle(cx);
        assert_ne!(shown(cx), (spot, 2));
    }

    #[gpui::test]
    fn a_category_heading_is_part_of_its_first_page(cx: &mut TestAppContext) {
        let (view, cx) = settings_window(cx);
        view.update_in(cx, |view, window, cx| view.show_category(1, window, cx));
        settle(cx);
        scroll(ScrollDelta::Pixels(point(px(0.), px(-1.))), cx);
        settle(cx);
        assert_eq!(
            current(&view, cx),
            Spot {
                category: 1,
                page: 0
            }
        );
    }

    #[gpui::test]
    fn the_next_card_docks_once_the_settings_end_on_screen(cx: &mut TestAppContext) {
        let (view, cx) = settings_window(cx);
        settle(cx);
        let docked = |cx: &mut VisualTestContext| view.read_with(cx, |view, _| view.docked);
        // Appearance fits in the test window, though its first page is current.
        assert_eq!(current(&view, cx).page, 0);
        assert_eq!(docked(cx), Some(true));

        let search = view.read_with(cx, |view, _| view.search.clone());
        search.update(cx, |input, cx| input.set_text("font", cx));
        settle(cx);
        assert_eq!(docked(cx), Some(false));
    }

    #[gpui::test]
    fn a_wheel_notch_glides_and_a_trackpad_moves_at_once(cx: &mut TestAppContext) {
        let (view, cx) = settings_window(cx);
        scroll(ScrollDelta::Lines(point(0., -2.)), cx);
        run_frames(cx, WHEEL_GLIDE / 3);
        let partway = offset(&view, cx);
        run_frames(cx, WHEEL_GLIDE);
        let done = offset(&view, cx);
        assert!(
            done < partway && partway < px(0.),
            "{partway:?} then {done:?}"
        );

        scroll(ScrollDelta::Pixels(point(px(0.), px(-30.))), cx);
        assert_eq!(offset(&view, cx), done - px(30.));
    }

    #[gpui::test]
    fn clearing_a_search_goes_back_to_where_the_page_was(cx: &mut TestAppContext) {
        let (view, cx) = settings_window(cx);
        scroll(ScrollDelta::Pixels(point(px(0.), px(-300.))), cx);
        let before = offset(&view, cx);
        assert!(before < px(0.));

        let search = view.read_with(cx, |view, _| view.search.clone());
        search.update(cx, |input, cx| input.set_text("show", cx));
        cx.run_until_parked();
        assert_eq!(offset(&view, cx), px(0.));

        view.update_in(cx, |view, window, cx| view.dismiss(&Dismiss, window, cx));
        // The page is put back once every page is laid out again, a frame or two later.
        for _ in 0..3 {
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
        }
        assert_eq!(offset(&view, cx), before);
    }
}

//! The Changes panel: pull and push in its header, the branch as a timeline, and the commit box
//! pinned under it.

use std::sync::Arc;

use components::{
    Button, ButtonStyle, FadeText, Icon, IconButton, IconName, PanelMessage, RingFill,
    SegmentedControl, StatusRing, TimelineLine, TimelineNode, TimelineRow,
};
use gpui::{
    AnyElement, App, Context, ListAlignment, ListState, MouseButton, MouseDownEvent, Pixels,
    SharedString, Window, div, list, prelude::*, px,
};
use model::{Amended, Changes, Commit, Discarded, FileKey, Load, Merging, Staging, short_sha};
use strum::VariantArray;
use theme::{ActiveTheme, Dp, IconSize, Typeset, dp};

use super::{
    Control, FileLayout, ProjectView, Source,
    amend::Rewrite,
    changes_menu::ChangesMenu,
    files::{FileRow, file_rows},
};
use crate::{
    editor::Mode,
    list_splice::splice_keyed,
    popover::{self, Popover},
    shortcut::shortcut,
    smooth_scroll::SmoothScroll,
    view_callback, view_callback_with,
};

/// How far past the panel the timeline lays out rows, so scrolling doesn't show gaps.
#[expect(
    clippy::disallowed_methods,
    reason = "measured against the viewport in pixels"
)]
const OVERDRAW: Pixels = px(200.);
/// The base's commits shown under the branch's until Expand, the last of them fading.
const EARLIER_FOLDED: usize = 4;

/// What the Changes panel shows, and the timeline's rows laid out from it.
pub(super) struct ChangesPanel {
    layout: FileLayout,
    uncommitted_open: bool,
    /// Whether every earlier commit read shows, rather than the first few.
    earlier_expanded: bool,
    open_commit: Option<SharedString>,
    hovered_commit: Option<SharedString>,
    /// Files whose symbols are hidden in the symbol layout.
    folded: Vec<FileKey>,
    timeline: Timeline,
    /// The menu on an uncommitted file's row, or the More button's.
    pub(super) menu: Popover<ChangesMenu>,
    /// The commit the commit box is amending, which only counts while it's the newest.
    pub(super) amending: Option<SharedString>,
    /// The warning about changing a pushed commit, while it waits for an answer.
    pub(super) warning: Popover<Rewrite>,
    /// The commit last undone, whose description the next commit takes if it keeps the title.
    pub(super) undone: Option<Commit>,
    /// How the editor shows files while this panel is shown: their changes, until another mode
    /// is picked here.
    pub editor_mode: Mode,
}

impl ChangesPanel {
    /// Scrolls the timeline to its last row, as the wheel would.
    #[cfg(test)]
    pub(super) fn scroll_timeline_to_end(&self) {
        let list = &self.timeline.list;
        list.scroll_to_reveal_item(list.item_count().saturating_sub(1));
    }

    pub(super) fn new() -> Self {
        Self {
            layout: FileLayout::List,
            uncommitted_open: true,
            earlier_expanded: false,
            open_commit: None,
            hovered_commit: None,
            folded: Vec::new(),
            timeline: Timeline::new(),
            menu: Popover::default(),
            amending: None,
            warning: Popover::default(),
            undone: None,
            editor_mode: Mode::Changes,
        }
    }

    /// How many of the base's commits Git lists: all of them when expanded, or else one more
    /// than shows, to tell whether there are more to expand.
    pub(super) fn earlier_to_read(&self) -> usize {
        if self.earlier_expanded {
            usize::MAX
        } else {
            EARLIER_FOLDED + 1
        }
    }

    pub(super) fn layout(&self) -> FileLayout {
        self.layout
    }

    pub(super) fn is_folded(&self, key: &FileKey) -> bool {
        self.folded.contains(key)
    }

    pub(super) fn toggle_folded(&mut self, key: FileKey) {
        match self.folded.iter().position(|folded| *folded == key) {
            Some(position) => {
                self.folded.remove(position);
            }
            None => self.folded.push(key),
        }
    }

    pub(super) fn close_commit(&mut self) {
        self.open_commit = None;
    }

    fn is_open(&self, sha: &SharedString) -> bool {
        self.open_commit.as_ref() == Some(sha)
    }

    /// Tracks the commit title under the pointer, whose fade must end in the hover color.
    fn hover_commit(&mut self, sha: SharedString, hovered: bool) {
        if hovered {
            self.hovered_commit = Some(sha);
        } else if self.hovered_commit.as_ref() == Some(&sha) {
            self.hovered_commit = None;
        }
    }

    /// Lays out the timeline's rows again when what they show changed, and tells the list which
    /// ones to measure again.
    fn update_timeline(
        &mut self,
        changes: &Arc<Changes>,
        branch: Option<SharedString>,
        discarded: Vec<Discarded>,
        amended: Option<Amended>,
        window: &Window,
        cx: &App,
    ) {
        let metrics = RowMetrics::of(window, cx);
        if self
            .timeline
            .measured_at
            .replace(metrics)
            .is_some_and(|measured| measured != metrics)
        {
            self.timeline.list.remeasure();
        }
        let inputs = TimelineInputs {
            changes: changes.clone(),
            branch,
            discarded,
            amended,
            layout: self.layout,
            uncommitted_open: self.uncommitted_open,
            earlier_expanded: self.earlier_expanded,
            open_commit: self.open_commit.clone(),
            folded: self.folded.clone(),
        };
        if self.timeline.inputs.as_ref() == Some(&inputs) {
            return;
        }
        let items = self.timeline_items(changes, &inputs);
        splice_keyed(&self.timeline.list, &self.timeline.items, &items);
        self.timeline.items = items;
        self.timeline.inputs = Some(inputs);
    }

    /// The work stashed on `branch`, the uncommitted work and its files, with a line where each
    /// of `discarded` was, then HEAD, the branch's commits newest first with origin where pushed
    /// work starts and a line under one just amended, then the base's from before the branch, as
    /// the line fades out.
    fn timeline_items(&self, changes: &Changes, inputs: &TimelineInputs) -> Vec<Item> {
        let (branch, discarded) = (inputs.branch.as_deref(), &inputs.discarded);
        let mut items = Vec::new();
        if let Some(branch) = branch
            && changes.stashes_on(branch).next().is_some()
        {
            items.push(Item::Stashed);
        }
        items.push(Item::Uncommitted);
        if self.uncommitted_open {
            let files = &changes.uncommitted;
            let rows = file_rows(self.layout, &self.folded, &Source::Uncommitted, files);
            let mut rows: Vec<_> = rows.into_iter().map(Item::UncommittedFile).collect();
            for discarded in discarded {
                // Before the file that came after them, or last once that one is gone too.
                let after = |row: &Item| match row {
                    Item::UncommittedFile(FileRow::File { index, .. }) => {
                        Some(&files[*index].path) == discarded.before.as_ref()
                    }
                    _ => false,
                };
                let at = rows.iter().position(after).unwrap_or(rows.len());
                rows.insert(at, Item::Discarded(discarded.sha.clone()));
            }
            items.extend(rows);
        }
        items.push(Item::Head);
        let mut origin_shown = changes.upstream.is_none();
        for commit in &changes.commits {
            if commit.pushed && !origin_shown {
                items.push(Item::Origin);
                origin_shown = true;
            }
            self.commit_items(commit, Era::Branch, &mut items);
            let amended = inputs.amended.as_ref();
            if let Some(amended) = amended.filter(|amended| amended.commit == commit.sha) {
                items.push(Item::Amended(amended.replaced.clone()));
            }
        }
        let folded = !self.earlier_expanded;
        let more = changes.earlier.len() > EARLIER_FOLDED;
        let shown = if folded {
            EARLIER_FOLDED
        } else {
            changes.earlier.len()
        };
        for (index, commit) in changes.earlier.iter().take(shown).enumerate() {
            let era = if folded && more && index + 1 == shown {
                Era::Fading
            } else {
                Era::Earlier
            };
            self.commit_items(commit, era, &mut items);
        }
        // A fading commit already ends the line.
        if !(folded && more) {
            items.push(Item::End);
        }
        if more {
            items.push(Item::EarlierToggle);
        }
        items
    }

    /// The commit's row, then its files while it's open.
    fn commit_items(&self, commit: &Commit, era: Era, items: &mut Vec<Item>) {
        let open = self.is_open(&commit.sha);
        items.push(Item::Commit {
            sha: commit.sha.clone(),
            era,
            open,
        });
        if open {
            let source = Source::Commit(commit.sha.clone());
            items.extend(
                file_rows(self.layout, &self.folded, &source, &commit.files)
                    .into_iter()
                    .map(|row| Item::CommitFile {
                        sha: commit.sha.clone(),
                        era,
                        row,
                    }),
            );
            items.push(Item::CommitFilesEnd { era });
        }
    }
}

/// One row of the timeline. The list draws only the rows on screen, so thousands of files cost
/// no more than a screenful. Rows that compare equal keep their height, so a change measures
/// only the rows that differ.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Item {
    /// What's stashed on the branch, and Pop.
    Stashed,
    /// The node that stages everything, the label that folds the files, and the layout switcher.
    Uncommitted,
    UncommittedFile(FileRow),
    /// What the discard whose stash has this sha took away, and Undo.
    Discarded(SharedString),
    /// The commit with this sha that the amend above replaced, and Undo.
    Amended(SharedString),
    /// The marker where committed work starts.
    Head,
    /// The marker where pushed work starts.
    Origin,
    Commit {
        sha: SharedString,
        era: Era,
        open: bool,
    },
    /// A row of the open commit's files.
    CommitFile {
        sha: SharedString,
        era: Era,
        row: FileRow,
    },
    /// The space under the open commit's files.
    CommitFilesEnd {
        era: Era,
    },
    /// The line fading out under the last commit.
    End,
    /// Expand or Collapse under the earlier commits.
    EarlierToggle,
}

/// The timeline's rows, and what they were laid out from.
struct Timeline {
    list: ListState,
    /// Glides `list` for the wheel.
    scroll: SmoothScroll<ListState>,
    items: Vec<Item>,
    /// What `items` came from, to lay them out again only when it changes.
    inputs: Option<TimelineInputs>,
    measured_at: Option<RowMetrics>,
}

impl Timeline {
    fn new() -> Self {
        let list = ListState::new(0, ListAlignment::Top, OVERDRAW);
        Self {
            scroll: SmoothScroll::of(list.clone()),
            list,
            items: Vec::new(),
            inputs: None,
            measured_at: None,
        }
    }
}

/// The sizes that set how tall the timeline's rows measure.
#[derive(Clone, Copy, PartialEq)]
struct RowMetrics {
    rem_size: Pixels,
    row_height: Dp,
    body_line_height: Dp,
}

impl RowMetrics {
    fn of(window: &Window, cx: &App) -> Self {
        let density = cx.density();
        Self {
            rem_size: window.rem_size(),
            row_height: density.row_height,
            body_line_height: density.body.line_height,
        }
    }
}

/// Everything the timeline's rows depend on, besides hover and selection, which only change how
/// a row looks.
struct TimelineInputs {
    changes: Arc<Changes>,
    /// The branch whose stashes show.
    branch: Option<SharedString>,
    discarded: Vec<Discarded>,
    amended: Option<Amended>,
    layout: FileLayout,
    uncommitted_open: bool,
    earlier_expanded: bool,
    open_commit: Option<SharedString>,
    folded: Vec<FileKey>,
}

impl PartialEq for TimelineInputs {
    fn eq(&self, other: &Self) -> bool {
        // Changes are replaced, never changed in place, while anything else holds them.
        Arc::ptr_eq(&self.changes, &other.changes)
            && self.branch == other.branch
            && self.discarded == other.discarded
            && self.amended == other.amended
            && self.layout == other.layout
            && self.uncommitted_open == other.uncommitted_open
            && self.earlier_expanded == other.earlier_expanded
            && self.open_commit == other.open_commit
            && self.folded == other.folded
    }
}

impl ProjectView {
    pub fn set_layout(&mut self, layout: FileLayout, cx: &mut Context<Self>) {
        self.changes_panel.layout = layout;
        self.selected_symbol = None;
        cx.notify();
    }

    pub fn set_uncommitted_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.changes_panel.uncommitted_open = open;
        cx.notify();
    }

    /// Shows every earlier commit, up to as many as Git lists, or folds them back to the first
    /// few.
    pub fn set_earlier_expanded(&mut self, expanded: bool, cx: &mut Context<Self>) {
        self.changes_panel.earlier_expanded = expanded;
        let count = self.changes_panel.earlier_to_read();
        let worktree = self.worktree.clone();
        self.projects
            .update(cx, |projects, cx| projects.set_earlier(worktree, count, cx));
        cx.notify();
    }

    /// Opens the commit with `sha`, or closes it when it's already open. Opening one folds the
    /// uncommitted files and selects its first file.
    pub fn toggle_commit(&mut self, sha: SharedString, cx: &mut Context<Self>) {
        if self.changes_panel.is_open(&sha) {
            self.changes_panel.close_commit();
        } else {
            let first = self
                .changes(cx)
                .commit(&sha)
                .and_then(|commit| commit.files.first().map(|file| file.path.clone()));
            self.changes_panel.uncommitted_open = false;
            if let Some(path) = first {
                self.select(
                    FileKey {
                        source: Source::Commit(sha.clone()),
                        path,
                    },
                    None,
                    cx,
                );
            }
            self.changes_panel.open_commit = Some(sha);
        }
        cx.notify();
    }

    pub(super) fn render_changes_panel(
        &mut self,
        changes: &Arc<Changes>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let branch = self.branch(cx);
        let projects = self.projects.read(cx);
        let discarded = projects.discarded(&self.worktree).cloned().collect();
        let amended = projects.amended(&self.worktree).cloned();
        self.changes_panel
            .update_timeline(changes, branch, discarded, amended, window, cx);
        let colors = &cx.theme().colors;
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .border_r_1()
            .border_color(colors.border_subtle)
            .bg(colors.surface_panel)
            .child(self.header(changes, cx))
            .children(
                changes
                    .merging()
                    .map(|merging| merging_strip(merging, changes.conflicted_count(), cx)),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .pl_1()
                    .pr_2()
                    .map(|body| match self.changes_message(cx) {
                        Some(message) => body.child(message),
                        None => body.child(self.timeline(cx)),
                    }),
            )
            .child(self.commit_box(changes, cx))
            .children(self.changes_menu(cx))
            .children(self.rewrite_warning(window, cx))
    }

    /// What shows in place of the timeline until the changes are read: a spinner, or why the
    /// read failed. The view starts a read when there's none, so no read yet is one to come.
    fn changes_message(&self, cx: &mut Context<Self>) -> Option<PanelMessage> {
        match self.projects.read(cx).changes_load(&self.worktree) {
            Some(Load::Ready(_)) => None,
            Some(Load::Failed(why)) => Some(
                PanelMessage::failed("changes-message", "Couldn't read changes", why.clone())
                    .on_retry(view_callback(cx, |this: &mut Self, _, cx| {
                        this.read_changes(cx)
                    })),
            ),
            Some(Load::Loading) | None => {
                Some(PanelMessage::loading("changes-message", "Reading changes"))
            }
        }
    }

    /// The rows of the timeline, of which the list draws only those on screen.
    fn timeline(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .size_full()
            .child(
                list(
                    self.changes_panel.timeline.list.clone(),
                    cx.processor(|this, index, _, cx| {
                        // The list lays each row out on its own, so it must ask for the
                        // width.
                        div()
                            .flex()
                            .flex_col()
                            .w_full()
                            .child(this.render_item(index, cx))
                            .into_any_element()
                    }),
                )
                .size_full(),
            )
            .child(
                (self.changes_panel.timeline.scroll)
                    .wheel_layer_then(cx, popover::close_on_scroll::<ChangesMenu, _>(cx)),
            )
    }

    /// Draws the timeline's row at `index`, which the list asks for only while it's on screen.
    fn render_item(&mut self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(item) = self.changes_panel.timeline.items.get(index).cloned() else {
            return div().into_any_element();
        };
        let changes = self.changes(cx);
        match item {
            Item::Stashed => self.stashed(&changes, cx),
            Item::Uncommitted => self.uncommitted(&changes, cx).into_any_element(),
            Item::UncommittedFile(row) => file_line(
                TimelineLine::Dashed,
                self.render_file_row(&Source::Uncommitted, &changes.uncommitted, &row, cx),
            )
            .into_any_element(),
            Item::Discarded(sha) => {
                file_line(TimelineLine::Dashed, self.discarded_line(&sha, cx)).into_any_element()
            }
            Item::Amended(replaced) => {
                file_line(TimelineLine::Solid, self.amended_line(&replaced, cx)).into_any_element()
            }
            Item::Head => marker("HEAD", TimelineLine::Dashed, cx).into_any_element(),
            Item::Origin => {
                let remote = changes
                    .upstream
                    .as_ref()
                    .map(|upstream| upstream.remote.clone());
                marker(remote.unwrap_or_default(), TimelineLine::Solid, cx).into_any_element()
            }
            Item::Commit { sha, era, .. } => match changes.commit(&sha) {
                Some(commit) => self.commit_row(commit, era, cx),
                None => div().into_any_element(),
            },
            Item::CommitFile { sha, era, row } => {
                let files = changes.commit(&sha).map_or(&[][..], |commit| &commit.files);
                let source = Source::Commit(sha);
                file_line(
                    TimelineLine::Solid,
                    self.render_file_row(&source, files, &row, cx),
                )
                .when(era == Era::Fading, |row| row.opacity(0.4))
                .into_any_element()
            }
            // A fading commit's line fades out under its files instead.
            Item::CommitFilesEnd { era: Era::Fading } => TimelineRow::new()
                .h(dp(24.))
                .above(TimelineLine::Fade)
                .opacity(0.4)
                .into_any_element(),
            Item::CommitFilesEnd { .. } => TimelineRow::new()
                .h(dp(8.))
                .line(TimelineLine::Solid)
                .into_any_element(),
            Item::End => TimelineRow::new()
                .h(dp(24.))
                .above(TimelineLine::Fade)
                .node_y(dp(24.))
                .into_any_element(),
            Item::EarlierToggle => self.earlier_toggle(cx),
        }
    }

    /// How far the branch is from its base, then fetch, pull and push.
    fn header(&self, changes: &Changes, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = &cx.theme().colors;
        let density = cx.density();
        // A branch with no upstream yet has every commit to push.
        let behind = changes
            .upstream
            .as_ref()
            .map_or(0, |upstream| upstream.behind);
        let ahead = changes.ahead_of_upstream();
        div()
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .h(density.row_height + dp(12.))
            .pl_3()
            .pr_2()
            .border_b_1()
            .border_color(colors.border_subtle)
            .child(
                Icon::new(IconName::Cloud)
                    .size(IconSize::Medium)
                    .color(colors.text_faint),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .ml_1()
                    .typeset(density.small)
                    .text_color(colors.text_faint)
                    .children(changes.base.as_ref().map(|base| {
                        FadeText::new(format!(
                            "{} ahead of {}",
                            changes.ahead_of_base(),
                            base.branch
                        ))
                    })),
            )
            .child(
                self.with_notice(
                    Control::Fetch,
                    IconButton::new("fetch", IconName::RefreshCw)
                        .tooltip("Fetch")
                        .busy(self.is_running(Control::Fetch, cx))
                        .outcome(self.notice.tone(Control::Fetch))
                        .on_click(self.on_sync(Control::Fetch, cx)),
                    cx,
                ),
            )
            // Each stays while its outcome shows, though its count is gone by then.
            .when(
                (behind > 0 && changes.can_merge()) || self.notice.on(Control::Pull).is_some(),
                |header| {
                    header.child(
                        self.with_notice(
                            Control::Pull,
                            self.result_button("pull", Control::Pull, behind.to_string())
                                .icon(IconName::ArrowDownToLine)
                                .small()
                                .busy(self.is_running(Control::Pull, cx))
                                .on_click(self.on_sync(Control::Pull, cx)),
                            cx,
                        ),
                    )
                },
            )
            .when(
                ahead > 0 || self.notice.on(Control::Push).is_some(),
                |header| {
                    header.child(
                        self.with_notice(
                            Control::Push,
                            self.result_button("push", Control::Push, ahead.to_string())
                                .icon(IconName::ArrowUpFromLine)
                                .small()
                                .busy(self.is_running(Control::Push, cx))
                                .on_click(self.on_sync(Control::Push, cx)),
                            cx,
                        ),
                    )
                },
            )
            .children(self.header_tooltip())
    }

    fn on_sync(
        &self,
        control: Control,
        cx: &mut Context<Self>,
    ) -> impl Fn(&mut Window, &mut App) + 'static {
        view_callback(cx, move |this: &mut Self, _, cx| this.sync(control, cx))
    }

    /// The node that stages everything, the label that folds the files, and the layout switcher.
    fn uncommitted(&self, changes: &Changes, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = &cx.theme().colors;
        let density = cx.density();
        let total = changes.uncommitted.len();
        let fill = match changes.staging() {
            Staging::Unstaged => RingFill::Empty,
            Staging::Partly => RingFill::Half,
            Staging::Staged => RingFill::Full,
        };
        let ring = StatusRing::new("stage-all", fill)
            .color(|colors| colors.diff_modified)
            .size(dp(14.));
        let ring = if total > 0 {
            ring.on_click(view_callback(cx, |this: &mut Self, _, cx| {
                this.toggle_all_staged(cx)
            }))
        } else {
            ring
        };
        let open = self.changes_panel.uncommitted_open;
        let layout = FileLayout::VARIANTS
            .iter()
            .position(|layout| *layout == self.changes_panel.layout);
        TimelineRow::new()
            .items_center()
            .h(density.row_height + dp(8.))
            .below(TimelineLine::Dashed)
            .node(TimelineNode::Mark(ring.into_any_element()))
            .child(
                div()
                    .id("uncommitted")
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap_1()
                    .h(density.row_height)
                    .ml_1()
                    .px_1()
                    .rounded(density.radius_md)
                    .hover(|label| label.bg(colors.surface_raised))
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.set_uncommitted_open(!open, cx)),
                    )
                    .child(
                        div()
                            .typeset(density.body)
                            .text_color(colors.text_strong)
                            .child("Uncommitted"),
                    )
                    .when(total > 0, |label| {
                        label.child(
                            Icon::new(if open {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .size(IconSize::Small)
                            .color(colors.text_faint),
                        )
                    })
                    .when(!open || total == 0, |label| {
                        label.child(
                            div()
                                .ml_0p5()
                                .typeset(density.small)
                                .text_color(colors.text_faint)
                                .child(match total {
                                    0 => "none".to_string(),
                                    1 => "1 file".to_string(),
                                    total => format!("{total} files"),
                                }),
                        )
                    }),
            )
            .children(self.more_button(changes.offers_stash(), cx))
            .child(
                SegmentedControl::icons(
                    "file-layout",
                    FileLayout::VARIANTS.iter().map(|layout| layout.icon()),
                    layout,
                )
                .tooltips(FileLayout::VARIANTS.iter().map(|layout| layout.label()))
                .on_select(view_callback_with(
                    cx,
                    |this: &mut Self, index: usize, _, cx| {
                        this.set_layout(FileLayout::VARIANTS[index], cx)
                    },
                )),
            )
    }

    /// Expand under the first few earlier commits, or Collapse under all of them.
    fn earlier_toggle(&self, cx: &mut Context<Self>) -> AnyElement {
        let expanded = self.changes_panel.earlier_expanded;
        TimelineRow::new()
            .pt_1()
            .pb_2()
            .child(
                div().ml_1().child(
                    Button::new("earlier", if expanded { "Collapse" } else { "Expand" })
                        .style(ButtonStyle::Outline)
                        .small()
                        .on_click(view_callback(cx, move |this: &mut Self, _, cx| {
                            this.set_earlier_expanded(!expanded, cx)
                        })),
                ),
            )
            .into_any_element()
    }

    fn commit_row(&self, commit: &Commit, era: Era, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors.clone();
        let density = cx.density().clone();
        let open = self.changes_panel.is_open(&commit.sha);
        let rewritable = self.rewritable(cx);
        let newest = rewritable.is_some_and(|newest| newest.sha == commit.sha);
        let menu_open = newest && self.commit_menu_open();
        let hovered = menu_open || self.changes_panel.hovered_commit.as_ref() == Some(&commit.sha);
        let sha = commit.sha.clone();
        let title = div()
            .id(sha.clone())
            .flex()
            .gap_1p5()
            .ml_1()
            .px_1()
            .rounded(density.radius_md)
            .hover(|title| title.bg(colors.surface_raised))
            .when(menu_open, |title| title.bg(colors.surface_raised))
            .when(newest, |title| {
                title.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.open_commit_menu(event.position, window, cx)
                    }),
                )
            })
            .on_click(cx.listener({
                let sha = sha.clone();
                move |this, _, _, cx| this.toggle_commit(sha.clone(), cx)
            }))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                this.changes_panel.hover_commit(sha.clone(), *hovered);
                cx.notify()
            }))
            .typeset(density.body)
            .text_color(match era {
                Era::Branch if !commit.pushed => colors.text,
                Era::Branch => colors.text_muted,
                Era::Earlier | Era::Fading => colors.text_faint,
            })
            .map(|title| {
                if open {
                    // Open, the whole title shows, wrapped.
                    title.items_start().min_h(density.row_height).py_1().child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(colors.text_strong)
                            .child(commit.title.clone()),
                    )
                } else {
                    let fade = FadeText::new(commit.title.clone());
                    title
                        .items_center()
                        .h(density.row_height)
                        .child(if hovered {
                            fade.background(|colors| colors.surface_raised)
                        } else {
                            fade
                        })
                        .when(commit.description.is_some(), |title| {
                            title.child(description_chip(cx))
                        })
                        .child(div().flex_1())
                }
            })
            .child(
                div()
                    .flex_none()
                    .font_family(cx.theme().fonts.code.clone())
                    .typeset(density.small)
                    .line_height(density.body.line_height)
                    .text_color(colors.text_faint)
                    .child(short_sha(&commit.sha).to_owned()),
            );

        let row = TimelineRow::new().line(TimelineLine::Solid);
        let row = match era {
            // Open, its files carry the line on and fade it out.
            Era::Fading if open => row.opacity(0.4),
            Era::Fading => row.below(TimelineLine::Fade).opacity(0.4),
            Era::Branch | Era::Earlier => row,
        };
        row.node(match era {
            _ if open => TimelineNode::Open,
            Era::Branch => TimelineNode::Commit {
                pushed: commit.pushed,
            },
            Era::Earlier | Era::Fading => TimelineNode::Older,
        })
        .node_y(density.row_height / 2.)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(title)
                .when(open, |body| {
                    body.children(commit.description.clone().map(|description| {
                        div()
                            .ml_1()
                            .px_1()
                            .pb_1p5()
                            .typeset(density.small)
                            .text_color(colors.text_muted)
                            .child(description)
                    }))
                }),
        )
        .into_any_element()
    }

    /// The message box and the Commit button, which stays on screen however long the list gets.
    fn commit_box(&self, changes: &Changes, cx: &mut Context<Self>) -> impl IntoElement {
        let amending = self.amending(cx);
        let amending_line = amending
            .as_ref()
            .map(|commit| self.amending_line(commit, cx));
        let colors = &cx.theme().colors;
        let density = cx.density();
        let staged = changes.staged_count();
        let committing = self.is_running(Control::Commit, cx);
        let label = match staged {
            _ if committing && amending.is_some() => "Amending…".to_string(),
            _ if committing => "Committing…".to_string(),
            0 if amending.is_some() => "Amend message".to_string(),
            1 if amending.is_some() => "Amend with 1 file".to_string(),
            staged if amending.is_some() => format!("Amend with {staged} files"),
            _ if changes.merging().is_some() => "Commit merge".to_string(),
            0 => "Nothing staged".to_string(),
            1 => "Commit 1 file".to_string(),
            staged => format!("Commit {staged} files"),
        };
        let shown = self.notice.on(Control::Commit).is_some();
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_2()
            .p_2()
            .border_t_1()
            .border_color(colors.border_subtle)
            .children(amending_line)
            .child(
                div()
                    .h(density.row_height * 2. - dp(4.))
                    .px_2()
                    .py_1p5()
                    .rounded(density.radius_md)
                    .border_1()
                    .border_color(colors.border_subtle)
                    .bg(colors.surface_raised)
                    .typeset(density.body)
                    .text_color(colors.text_strong)
                    .child(self.message.clone()),
            )
            .child(
                div().flex().justify_end().child(
                    self.with_notice(
                        Control::Commit,
                        self.result_button("commit", Control::Commit, label)
                            .style(ButtonStyle::Outline)
                            .when_some(shortcut(&super::CommitStaged, cx), Button::shortcut)
                            .disabled(
                                !changes.can_commit()
                                    && amending.is_none()
                                    && !committing
                                    && !shown,
                            )
                            .busy(committing)
                            .on_click(|window: &mut Window, cx| {
                                window.dispatch_action(Box::new(super::CommitStaged), cx)
                            }),
                        cx,
                    ),
                ),
            )
    }
}

/// What a merge left to finish brings in, and how many conflicts are left before it can be
/// committed. The name gets its own line, since a remote branch's is often long.
fn merging_strip(merging: &Merging, conflicts: usize, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let (colors, density) = (&theme.colors, cx.density());
    let left = match conflicts {
        0 => "Ready to commit".to_string(),
        1 => "1 conflict".to_string(),
        conflicts => format!("{conflicts} conflicts"),
    };
    div()
        .flex()
        .flex_col()
        .flex_none()
        .gap_0p5()
        .mx_2()
        .mt_2()
        .px_2()
        .py_1p5()
        .rounded(density.radius_md)
        .border_1()
        .border_color(colors.warning_outline)
        .bg(colors.surface_raised)
        .typeset(density.small)
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_color(colors.diff_modified)
                .child(
                    Icon::new(IconName::GitMerge)
                        .size(IconSize::Small)
                        .color(colors.diff_modified),
                )
                .child("Merging")
                .child(
                    div()
                        .ml_auto()
                        .flex_none()
                        .text_color(colors.text_faint)
                        .child(left),
                ),
        )
        .child(
            div()
                .min_w_0()
                .pl(density.icon_sm + dp(8.))
                .font_family(theme.fonts.code.clone())
                .text_color(colors.text_strong)
                .child(
                    FadeText::new(merging.from.clone()).background(|colors| colors.surface_raised),
                ),
        )
}

/// A row of a file list on the timeline, beside `line`.
fn file_line(line: TimelineLine, row: AnyElement) -> TimelineRow {
    TimelineRow::new()
        .line(line)
        .child(div().flex().flex_col().flex_1().min_w_0().child(row))
}

/// Where a commit sits on the timeline, which sets how it's drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Era {
    /// The branch's own.
    Branch,
    /// The base's, from before the branch started.
    Earlier,
    /// The last earlier commit shown while more are folded away.
    Fading,
}

/// A tick on the line with a label, such as HEAD where committed work starts.
fn marker(
    label: impl Into<SharedString>,
    above: TimelineLine,
    cx: &mut Context<ProjectView>,
) -> impl IntoElement {
    let colors = &cx.theme().colors;
    let density = cx.density();
    TimelineRow::new()
        .items_center()
        .h(density.row_height + dp(4.))
        .above(above)
        .below(TimelineLine::Solid)
        .node(TimelineNode::Tick)
        .child(
            div()
                .ml_2()
                .font_family(cx.theme().fonts.code.clone())
                .typeset(density.small)
                .text_color(colors.text_muted)
                .child(label.into()),
        )
}

/// Marks a commit whose message has more than its title.
fn description_chip(cx: &mut Context<ProjectView>) -> impl IntoElement {
    let colors = &cx.theme().colors;
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w(dp(18.))
        .h(dp(12.))
        .rounded(cx.density().radius_sm)
        .bg(colors.surface_selected)
        .child(
            Icon::new(IconName::Ellipsis)
                .size(IconSize::Small)
                .color(colors.text_muted),
        )
}

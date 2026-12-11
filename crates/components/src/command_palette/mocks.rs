//! One mock per state on the design canvas, built from the same sample projects and branches.

use std::iter::once;

use gpui::{AnyElement, AnyView, App, div, prelude::*};
use mock::Mock;
use theme::{DensityPreset, dp};

use super::{CommandPalette, KeyHint, PaletteChip, PaletteEntry, PaletteSection, TrailingText};
use crate::{Button, ButtonStyle, IconButton, IconName, SegmentedControl, Select, Toggle};

const TABS: [&str; 3] = ["All", "Active", "Commands"];
const ALL: Option<usize> = Some(0);
const ACTIVE: Option<usize> = Some(1);
const COMMANDS: Option<usize> = Some(2);

pub(crate) fn mocks() -> Vec<Mock> {
    let calm = |name, render| Mock::component("command_palette", name, render).size(640., 560.);
    let dense = |name, build| Mock::new("command_palette", name, build).size(640., 560.);
    vec![
        calm("landing", || framed(landing())),
        calm("active", || framed(active())),
        calm("project", || framed(project())),
        calm("typing", || framed(typing())),
        calm("scoped", || framed(scoped())),
        calm("clone", || framed(clone())),
        calm("line", || framed(line())),
        calm("no_results", || framed(no_results())),
        calm("settings", || framed(settings())),
        calm("merge", || framed(merge())),
        calm("commands", || framed(commands())),
        calm("find_settings", || framed(find_settings())),
        calm("trailing", || framed(trailing())),
        calm("asking", || framed(asking())),
        calm("menu", || framed(menu())),
        dense("project_dense", |_, cx| in_dense(cx, || framed(project()))),
        dense("settings_dense", |_, cx| {
            in_dense(cx, || framed(settings()))
        }),
    ]
}

fn framed(palette: CommandPalette) -> AnyElement {
    div()
        .flex()
        .justify_center()
        .pt_8()
        .child(palette)
        .into_any_element()
}

fn in_dense(cx: &mut App, render: fn() -> AnyElement) -> AnyView {
    cx.set_global(DensityPreset::Dense.density());
    mock::element_view(cx, render)
}

fn open() -> Vec<KeyHint> {
    vec![
        KeyHint::new("Enter", "Open"),
        KeyHint::new("Ctrl Enter", "New window"),
    ]
}

fn switch() -> Vec<KeyHint> {
    vec![
        KeyHint::new("Enter", "Switch"),
        KeyHint::new("Ctrl Enter", "New window"),
    ]
}

fn project_entry(tile: &str, name: &str, path: &str, branch: &str, when: &str) -> PaletteEntry {
    PaletteEntry::new(name.to_string())
        .tile(tile.to_string())
        .detail(path.to_string())
        .trailing(
            TrailingText::new(branch.to_string())
                .code()
                .color(|colors| colors.text_muted),
        )
        .when(when.to_string())
        .hints(open())
}

fn tarkka() -> PaletteEntry {
    project_entry(
        "P",
        "tarkka",
        "~/Projects/tarkka",
        "feat/command-palette",
        "2m",
    )
}
fn harbor() -> PaletteEntry {
    project_entry("H", "harbor", "~/code/harbor", "morgan/ui-scaling", "26m")
}
fn lantern() -> PaletteEntry {
    project_entry(
        "L",
        "lantern",
        "~/code/lantern",
        "feat/thumbnail-batch",
        "48m",
    )
}
fn glyph_ui() -> PaletteEntry {
    project_entry("G", "glyph-ui", "~/code/glyph-ui", "main", "2h")
}
fn dotfiles() -> PaletteEntry {
    project_entry("D", "dotfiles", "~/dotfiles", "main", "3d")
}

fn work(icon: IconName, branch: &str, project: &str, when: &str) -> PaletteEntry {
    PaletteEntry::new(branch.to_string())
        .icon(icon)
        .code()
        .detail(project.to_string())
        .when(when.to_string())
        .hints(switch())
}

fn command(icon: IconName, name: &str) -> PaletteEntry {
    PaletteEntry::new(name.to_string()).icon(icon)
}

fn landing() -> CommandPalette {
    CommandPalette::new()
        .tabs(TABS, ALL)
        .placeholder("Search, or paste a clone URL")
        .section(PaletteSection::new(
            "Recent",
            [tarkka(), harbor(), lantern(), glyph_ui(), dotfiles()],
        ))
        .section(PaletteSection::new(
            "Start",
            [
                command(IconName::Folder, "Open folder…").kbd("Ctrl O"),
                command(IconName::Download, "Clone repository…").kbd("Ctrl Shift O"),
                command(IconName::Plus, "New repository…"),
            ],
        ))
        .selected(0)
}

fn active() -> CommandPalette {
    CommandPalette::new()
        .overlay()
        .tabs(TABS, ACTIVE)
        .placeholder("Filter recent work")
        .section(
            PaletteSection::new(
                "Last hour",
                [
                    work(IconName::FolderGit2, "feat/palette-scopes", "tarkka", "4m"),
                    work(IconName::FolderGit2, "fix/fuzzy-ranking", "tarkka", "11m"),
                    work(IconName::GitBranch, "morgan/ui-scaling", "harbor", "26m"),
                    work(
                        IconName::FolderGit2,
                        "agent/thumbnail-manifest",
                        "lantern",
                        "48m",
                    ),
                ],
            )
            .aside("7 across 4 projects"),
        )
        .section(PaletteSection::new(
            "Today",
            [
                work(IconName::FolderGit2, "chore/lint-pass", "glyph-ui", "2h"),
                work(IconName::GitBranch, "feat/command-palette", "tarkka", "3h"),
                work(IconName::FolderGit2, "fix/tooltip-clip", "harbor", "5h"),
            ],
        ))
        .selected(0)
}

fn project() -> CommandPalette {
    CommandPalette::new()
        .overlay()
        .tabs(TABS, ALL)
        .placeholder("Search, or paste a clone URL")
        .section(PaletteSection::new(
            "Projects",
            [
                harbor(),
                lantern(),
                glyph_ui(),
                dotfiles(),
                project_entry(
                    "P",
                    "tarkka",
                    "~/Projects/tarkka",
                    "feat/command-palette",
                    "This window",
                ),
            ],
        ))
        .section(PaletteSection::new(
            "Commands",
            [
                command(IconName::GitBranch, "Switch branch…").kbd("Ctrl B"),
                command(IconName::GitMerge, "Merge into feat/command-palette…"),
                command(IconName::Download, "Clone repository…").kbd("Ctrl Shift O"),
            ],
        ))
        .selected(0)
}

fn typing() -> CommandPalette {
    CommandPalette::new()
        .overlay()
        .tabs(TABS, ALL)
        .query("gui")
        .section(PaletteSection::new(
            "Best matches",
            [
                work(IconName::GitBranch, "morgan/gui-tooltips", "harbor", "1d")
                    .matches(once(7..10)),
                glyph_ui().matches([0..1, 6..8]),
                work(IconName::FolderGit2, "fix/gutter-icons", "tarkka", "2d")
                    .matches([4..6, 11..12]),
                work(IconName::GitBranch, "feat/gpu-instancing", "glyph-ui", "3w").matches([
                    5..6,
                    7..8,
                    9..10,
                ]),
            ],
        ))
        .section(PaletteSection::new(
            "Narrow to",
            [
                command(IconName::Search, "branch: gui")
                    .code()
                    .detail("Branches and worktrees"),
                command(IconName::Search, "project: gui")
                    .code()
                    .detail("Projects"),
            ],
        ))
        .selected(0)
}

fn scoped() -> CommandPalette {
    let branch = |icon, name: &str, matched: std::ops::Range<usize>, when: &str| {
        PaletteEntry::new(name.to_string())
            .icon(icon)
            .code()
            .matches(once(matched))
            .when(when.to_string())
    };
    CommandPalette::new()
        .overlay()
        .tabs(TABS, None)
        .chip(PaletteChip::new("project:").value("harbor").removable())
        .query("fix")
        .section(PaletteSection::new(
            "Branches and worktrees in harbor",
            [
                branch(IconName::FolderGit2, "fix/tooltip-clip", 0..3, "5h")
                    .detail("~/code/harbor-wt/tooltip-clip")
                    .hints(switch()),
                branch(IconName::GitBranch, "fix/crash-on-resize", 0..3, "1w"),
                branch(
                    IconName::GitBranch,
                    "morgan/fix-locale-fallback",
                    7..10,
                    "3d",
                ),
                branch(IconName::GitBranch, "hotfix/1.8.2", 3..6, "2w"),
            ],
        ))
        .section(PaletteSection::new(
            "Commands",
            [command(IconName::Plus, "Create branch fix in harbor").kbd("Ctrl N")],
        ))
        .selected(0)
}

fn line() -> CommandPalette {
    CommandPalette::new()
        .overlay()
        .tabs(TABS, None)
        .chip(PaletteChip::new("line:").removable())
        .query("128")
        .section(PaletteSection::new(
            "palette.rs",
            [command(IconName::CornerDownRight, "Go to line 128")
                .code_detail(".child(self.status)")
                .trailing(TrailingText::new("of 240"))
                .hints([KeyHint::new("Enter", "Go")])],
        ))
        .selected(0)
}

fn clone() -> CommandPalette {
    CommandPalette::new()
        .overlay()
        .tabs(TABS, ALL)
        .query("https://github.com/zed-industries/zed.git")
        .section(PaletteSection::new(
            "Clone",
            [command(IconName::Download, "Clone zed-industries/zed")
                .detail("into ~/Projects/zed")
                .hints([
                    KeyHint::new("Enter", "Clone"),
                    KeyHint::new("Ctrl Enter", "Clone into…"),
                ])],
        ))
        .section(PaletteSection::new(
            "Already on disk",
            [project_entry("Z", "zed", "~/src/zed", "main", "5w")],
        ))
        .selected(0)
}

fn no_results() -> CommandPalette {
    CommandPalette::new()
        .overlay()
        .tabs(TABS, None)
        .chip(PaletteChip::new("project:").value("harbor").removable())
        .query("qwerty")
        .empty(
            "Nothing in harbor matches \"qwerty\"",
            "Searched branches, worktrees and commands",
        )
        .section(PaletteSection::new(
            "Try",
            [
                command(IconName::Search, "Search every project for \"qwerty\"")
                    .hints([KeyHint::new("Enter", "Search")]),
                command(IconName::Plus, "Create branch qwerty in harbor").kbd("Ctrl N"),
            ],
        ))
        .selected(0)
}

fn settings() -> CommandPalette {
    let show_in_settings = || KeyHint::new("Ctrl Enter", "Show in Settings");
    let toggle = |id: &'static str, name: &str, description: &str, on: bool| {
        PaletteEntry::new(name.to_string())
            .description(description.to_string())
            .control(Toggle::new(id, on))
            .hints([KeyHint::new("Enter", "Toggle"), show_in_settings()])
    };
    CommandPalette::new()
        .overlay()
        .tabs(TABS, None)
        .chip(PaletteChip::new("setting:"))
        .placeholder("Search settings")
        .section(PaletteSection::new(
            "Diff",
            [
                PaletteEntry::new("Line numbers")
                    .description("Which line numbers the diff shows. Ctrl L cycles them.")
                    .control(SegmentedControl::new(
                        "line-numbers",
                        ["Off", "New file", "Both"],
                        1,
                    ))
                    .hints([KeyHint::new("←→", "Change"), show_in_settings()]),
                PaletteEntry::new("Change marker")
                    .description("How changed lines are marked")
                    .control(Select::new("change-marker", "Edge bar")),
                toggle(
                    "line-fill",
                    "Line fill",
                    "A faint fill behind changed lines",
                    true,
                ),
                toggle(
                    "gutter-tint",
                    "Gutter tint",
                    "Tint the line number gutter on changed lines",
                    false,
                ),
                toggle(
                    "word-highlight",
                    "Changed-word highlight",
                    "A stronger fill on the words that changed",
                    true,
                ),
            ],
        ))
        .section(PaletteSection::new(
            "Appearance",
            [PaletteEntry::new("Density")
                .description("Calm has larger text and 30 px rows")
                .control(Select::new("density", "Calm"))],
        ))
        .selected(0)
}

fn merge() -> CommandPalette {
    let target = |icon, name: &str, description: &str, when: &str| {
        PaletteEntry::new(name.to_string())
            .icon(icon)
            .code()
            .description(description.to_string())
            .when(when.to_string())
    };
    CommandPalette::new()
        .overlay()
        .tabs(TABS, None)
        .chip(PaletteChip::new("merge:"))
        .placeholder("Branch to merge in")
        .section(PaletteSection::new(
            "Into feat/command-palette",
            [
                target(
                    IconName::FolderGit2,
                    "feat/palette-scopes",
                    "6 commits, merges cleanly",
                    "4m",
                )
                .hints([
                    KeyHint::new("Enter", "Merge"),
                    KeyHint::new("Ctrl Enter", "Squash and merge"),
                ]),
                target(
                    IconName::FolderGit2,
                    "fix/fuzzy-ranking",
                    "2 commits, conflicts in palette.rs",
                    "11m",
                ),
                target(
                    IconName::GitBranch,
                    "master",
                    "3 commits, fast-forward",
                    "2h",
                ),
            ],
        ))
        .selected(0)
}

fn commands() -> CommandPalette {
    CommandPalette::new()
        .overlay()
        .tabs(TABS, COMMANDS)
        .placeholder("Search commands")
        .section(PaletteSection::new(
            "Recently used",
            [
                command(IconName::GitBranch, "Switch branch…").kbd("Ctrl B"),
                command(IconName::GitMerge, "Merge into feat/command-palette…"),
            ],
        ))
        .section(PaletteSection::new(
            "Git",
            [
                command(IconName::GitCommitHorizontal, "Commit…"),
                command(IconName::RefreshCw, "Fetch"),
                command(IconName::ArrowDownToLine, "Pull"),
                command(IconName::ArrowUpFromLine, "Push"),
                command(IconName::Archive, "Stash changes"),
                command(IconName::FolderGit2, "Worktrees…"),
            ],
        ))
        .section(PaletteSection::new(
            "Projects",
            [
                command(IconName::Folder, "Open folder…").kbd("Ctrl O"),
                command(IconName::Download, "Clone repository…").kbd("Ctrl Shift O"),
            ],
        ))
        .selected(0)
}

fn find_settings() -> CommandPalette {
    CommandPalette::new()
        .overlay()
        .tabs(TABS, ALL)
        .query("sett")
        .section(PaletteSection::new(
            "Best matches",
            [
                command(IconName::Settings, "Settings")
                    .matches(once(0..4))
                    .kbd("Ctrl ,")
                    .hints([KeyHint::new("Enter", "Open")]),
                work(
                    IconName::FolderGit2,
                    "agent/settings-search",
                    "harbor",
                    "1h",
                )
                .matches(once(6..10)),
            ],
        ))
        .section(PaletteSection::new(
            "Narrow to",
            [command(IconName::Search, "setting:")
                .code()
                .detail("Search every setting")],
        ))
        .selected(0)
}

/// A row whose trash shows while it's selected, and one asking before it discards work: its
/// second line says what goes, and its button is the answer.
fn asking() -> CommandPalette {
    let worktree = |branch: &str| {
        PaletteEntry::new(branch.to_string())
            .icon(IconName::FolderGit2)
            .code()
    };
    let merged = TrailingText::new("Merged")
        .icon(IconName::Check)
        .color(|colors| colors.diff_added);
    CommandPalette::new()
        .chip(PaletteChip::new("worktree:").removable())
        .placeholder("Branch name")
        .tabs(TABS, None)
        .section(
            PaletteSection::new(
                "Worktrees in harbor",
                [
                    worktree("fix/tooltip-clip")
                        .detail("~/code/harbor-wt/tooltip-clip")
                        .hover_control(IconButton::new("delete", IconName::Trash2))
                        .trailing(merged)
                        .when("5h"),
                    worktree("agent/settings-search")
                        .loses("Discards 3 uncommitted files")
                        .control(
                            Button::new("confirm", "Delete")
                                .style(ButtonStyle::Danger)
                                .small(),
                        )
                        .hints([
                            KeyHint::new("Enter", "Delete"),
                            KeyHint::new("Esc", "Cancel"),
                        ]),
                ],
            )
            .aside("Compared with master"),
        )
        .selected(1)
}

/// As a menu under the control that opened it: a short field, a few rows, and its commands under
/// a rule.
pub(crate) fn menu() -> CommandPalette {
    let branch = |name: &str, when: &str| {
        PaletteEntry::new(name.to_string())
            .icon(IconName::GitBranch)
            .code()
            .when(when.to_string())
    };
    let remote = |name: &str, when: &str| branch(name, when).icon(IconName::Cloud);
    CommandPalette::new()
        .menu(dp(460.))
        .placeholder("Search branches")
        .section(PaletteSection::new(
            "Local",
            [
                branch("morgan/gui-tooltips", "1d").trailing(
                    TrailingText::new("2")
                        .icon(IconName::ArrowUpFromLine)
                        .color(|colors| colors.diff_added),
                ),
                branch("fix/crash-on-resize", "1w").trailing(TrailingText::new("Remote deleted")),
                branch("master", "2w").trailing(
                    TrailingText::new("12")
                        .icon(IconName::ArrowDownToLine)
                        .color(|colors| colors.accent_fg),
                ),
            ],
        ))
        .section(
            PaletteSection::new(
                "Remote",
                [
                    remote("origin/release/1.9", "2d"),
                    remote("origin/agent/color-roles", "1w"),
                ],
            )
            .aside("Fetched 4m ago"),
        )
        .section(PaletteSection::ruled([
            PaletteEntry::new("New branch…").icon(IconName::Plus)
        ]))
        .selected(0)
}

/// What a scope can put before the time. Only the gray time is the default.
fn trailing() -> CommandPalette {
    CommandPalette::new()
        .tabs(TABS, ALL)
        .section(PaletteSection::new(
            "Trailing text: only the gray time by default",
            [
                PaletteEntry::new("Default").when("4m"),
                PaletteEntry::new("A scope may add colored text")
                    .trailing(TrailingText::new("+214").color(|colors| colors.diff_added))
                    .trailing(TrailingText::new("−38").color(|colors| colors.diff_removed))
                    .when("4m"),
                PaletteEntry::new("With an icon before it")
                    .trailing(
                        TrailingText::new("3")
                            .icon(IconName::ArrowDownToLine)
                            .color(|colors| colors.accent_fg),
                    )
                    .trailing(
                        TrailingText::new("1")
                            .icon(IconName::ArrowUpFromLine)
                            .color(|colors| colors.diff_added),
                    )
                    .when("3d"),
                PaletteEntry::new("Any meaning color works")
                    .trailing(TrailingText::new("2 conflicts").color(|colors| colors.diff_removed))
                    .when("48m"),
                PaletteEntry::new("Or plain text")
                    .trailing(TrailingText::new("detached"))
                    .when("1w"),
            ],
        ))
        .selected(0)
}

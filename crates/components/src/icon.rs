//! A bundled icon, tinted like text.

use gpui::{App, Hsla, IntoElement, RenderOnce, SharedString, Styled, Window, svg};
use strum::{IntoStaticStr, VariantArray};
use theme::{ActiveTheme, Dp, IconSize};

/// A Lucide icon, named as Lucide names it, a language's logo from Simple Icons, or a window
/// control, which are drawn to match each other in size where Lucide's minus, square and x don't.
/// Each one is a file in `assets/icons`, and each logo one in `assets/icons/languages`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, VariantArray, IntoStaticStr)]
#[strum(serialize_all = "kebab-case")]
pub enum IconName {
    Archive,
    ArchiveRestore,
    ArrowDown,
    ArrowDownToLine,
    ArrowUp,
    ArrowUpFromLine,
    Bell,
    Box,
    Braces,
    Check,
    ChevronDown,
    ChevronRight,
    ChevronUp,
    ChevronsDownUp,
    ChevronsLeft,
    ChevronsRight,
    ChevronsUpDown,
    CircleHelpFilled,
    CircleX,
    Cloud,
    #[strum(serialize = "columns-3")]
    Columns3,
    Command,
    Copy,
    CornerDownRight,
    Download,
    Ellipsis,
    File,
    FileCode,
    FileCog,
    FileDiff,
    FileImage,
    FileLock,
    FileTerminal,
    FileText,
    Files,
    FoldVertical,
    Folder,
    #[strum(serialize = "folder-git-2")]
    FolderGit2,
    FolderOpen,
    GitBranch,
    GitCommitHorizontal,
    GitMerge,
    GitPullRequest,
    Hash,
    List,
    ListTree,
    LoaderCircle,
    LocateFixed,
    Minus,
    Palette,
    PanelLeft,
    Play,
    Plus,
    RefreshCw,
    RotateCcw,
    #[strum(serialize = "rows-3")]
    Rows3,
    ScrollText,
    Search,
    SearchX,
    Settings,
    ShieldOff,
    Square,
    #[strum(serialize = "trash-2")]
    Trash2,
    TriangleAlert,
    WindowClose,
    WindowMaximize,
    WindowMinimize,
    X,

    #[strum(serialize = "languages/git")]
    Git,
    #[strum(serialize = "languages/go")]
    Go,
    #[strum(serialize = "languages/javascript")]
    JavaScript,
    #[strum(serialize = "languages/json")]
    Json,
    #[strum(serialize = "languages/markdown")]
    Markdown,
    #[strum(serialize = "languages/python")]
    Python,
    #[strum(serialize = "languages/rust")]
    Rust,
    #[strum(serialize = "languages/toml")]
    Toml,
    #[strum(serialize = "languages/typescript")]
    TypeScript,
}

impl IconName {
    pub fn path(self) -> SharedString {
        format!("icons/{}.svg", <&str>::from(self)).into()
    }

    /// A language's logo, which fills its box edge to edge where Lucide's icons leave a margin.
    pub fn is_logo(self) -> bool {
        <&str>::from(self).starts_with("languages/")
    }
}

#[derive(IntoElement)]
pub struct Icon {
    name: IconName,
    size: Size,
    color: Option<Hsla>,
}

/// An icon's size: one that follows the density, or an exact one.
#[derive(Clone, Copy)]
pub(crate) enum Size {
    Density(IconSize),
    Exact(Dp),
}

impl Size {
    pub(crate) fn resolve(self, cx: &App) -> Dp {
        match self {
            Size::Density(size) => cx.density().icon(size),
            Size::Exact(size) => size,
        }
    }
}

impl Icon {
    /// A large icon in `text_muted`.
    pub fn new(name: IconName) -> Self {
        Self {
            name,
            size: Size::Density(IconSize::Large),
            color: None,
        }
    }

    /// A size that follows the density.
    pub fn size(mut self, size: IconSize) -> Self {
        self.size = Size::Density(size);
        self
    }

    /// An exact size, for an icon sized by its own layout or one that stays put in every density.
    pub fn exact_size(mut self, size: Dp) -> Self {
        self.size = Size::Exact(size);
        self
    }

    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }
}

impl RenderOnce for Icon {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        svg()
            .path(self.name.path())
            .size(self.size.resolve(cx))
            .flex_none()
            .text_color(self.color.unwrap_or(cx.theme().colors.text_muted))
    }
}

#[cfg(feature = "mocks")]
pub(crate) fn mocks() -> Vec<mock::Mock> {
    use theme::dp;

    vec![
        mock::Mock::component("icon", "gallery", || {
            let named = |size: f32| {
                IconName::VARIANTS.iter().map(move |&name| {
                    (
                        <&str>::from(name),
                        Icon::new(name).exact_size(dp(size)).into_any_element(),
                    )
                })
            };
            crate::Gallery::new("Icon")
                .section("16 px", named(16.))
                .section("20 px", named(20.))
                .into_any_element()
        })
        .size(960., 520.),
    ]
}

#[cfg(test)]
mod tests {
    use gpui::AssetSource;

    use super::*;

    #[test]
    fn every_icon_is_bundled() {
        for &name in IconName::VARIANTS {
            let file = assets::Assets.load(&name.path()).unwrap();
            assert!(file.is_some(), "{} is missing from assets", name.path());
        }
    }
}

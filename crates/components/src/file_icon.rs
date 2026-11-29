//! The icon before a file or folder in a tree: a language's logo or a Lucide icon for the kind of
//! file, in its kind's color or in the arrows' color.

use std::path::Path;

use gpui::{App, IntoElement, ParentElement, RenderOnce, Styled, Window, div};
use theme::{ActiveTheme, ColorRole, dp};

use crate::{Icon, IconName, ListRow};

#[derive(IntoElement)]
pub struct FileIcon {
    icon: IconName,
    color: ColorRole,
    mono: bool,
    dimmed: bool,
}

impl FileIcon {
    /// The icon for the file called `name`, in its kind's color.
    pub fn file(name: &str) -> Self {
        let (icon, color) = for_file(name);
        Self {
            icon,
            color,
            mono: false,
            dimmed: false,
        }
    }

    pub fn folder(open: bool) -> Self {
        Self {
            icon: if open {
                IconName::FolderOpen
            } else {
                IconName::Folder
            },
            color: |colors| colors.text_faint,
            mono: false,
            dimmed: false,
        }
    }

    /// In `text_faint`, the arrows' color, whatever the kind.
    pub fn mono(mut self, mono: bool) -> Self {
        self.mono = mono;
        self
    }

    /// In `text_disabled`, for what `.gitignore` leaves out.
    pub fn dimmed(mut self, dimmed: bool) -> Self {
        self.dimmed = dimmed;
        self
    }
}

/// The icon for the file called `name`, and its kind's color. The colors borrow syntax roles until
/// themes have roles of their own for icons.
fn for_file(name: &str) -> (IconName, ColorRole) {
    let name = name.to_lowercase();
    if name.starts_with("license") {
        return (IconName::ScrollText, |colors| colors.text_faint);
    }
    if name.starts_with(".git") {
        return (IconName::Git, |colors| colors.syntax_tag);
    }
    let extension = Path::new(&name)
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default();
    match extension {
        "rs" => (IconName::Rust, |colors| colors.syntax_number),
        "toml" => (IconName::Toml, |colors| colors.syntax_keyword),
        "md" | "markdown" | "mdx" => (IconName::Markdown, |colors| colors.syntax_function),
        "json" | "jsonc" | "json5" => (IconName::Json, |colors| colors.syntax_type),
        "ts" | "tsx" | "mts" | "cts" => (IconName::TypeScript, |colors| colors.syntax_function),
        "js" | "jsx" | "mjs" | "cjs" => (IconName::JavaScript, |colors| colors.syntax_type),
        "py" | "pyi" => (IconName::Python, |colors| colors.syntax_keyword),
        "go" => (IconName::Go, |colors| colors.syntax_operator),
        "c" | "h" | "cc" | "cpp" | "hpp" | "cs" | "java" | "kt" | "swift" | "rb" | "php"
        | "lua" | "zig" | "wgsl" | "glsl" | "css" | "scss" | "html" | "vue" | "svelte" | "sql" => {
            (IconName::FileCode, |colors| colors.syntax_number)
        }
        "sh" | "bash" | "zsh" | "fish" | "ps1" => {
            (IconName::FileTerminal, |colors| colors.syntax_string)
        }
        "yaml" | "yml" | "ini" | "cfg" | "conf" => {
            (IconName::FileCog, |colors| colors.syntax_keyword)
        }
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "ico" | "bmp" => {
            (IconName::FileImage, |colors| colors.syntax_operator)
        }
        "txt" => (IconName::FileText, |colors| colors.syntax_function),
        "lock" => (IconName::FileLock, |colors| colors.text_faint),
        _ => (IconName::File, |colors| colors.text_faint),
    }
}

impl RenderOnce for FileIcon {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = &cx.theme().colors;
        let color = if self.dimmed {
            colors.text_disabled
        } else if self.mono {
            colors.text_faint
        } else {
            (self.color)(colors)
        };
        let size = ListRow::mark(cx.density());
        // A logo fills its box edge to edge, where Lucide's icons leave a margin.
        let drawn = if self.icon.is_logo() {
            size - dp(2.)
        } else {
            size
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(size)
            .child(Icon::new(self.icon).exact_size(drawn).color(color))
    }
}

#[cfg(feature = "mocks")]
pub(crate) fn mocks() -> Vec<mock::Mock> {
    use gpui::IntoElement as _;

    const FILES: [&str; 16] = [
        "lib.rs",
        "Cargo.toml",
        "README.md",
        "package.json",
        "index.ts",
        "main.js",
        "setup.py",
        "main.go",
        ".gitignore",
        "shader.wgsl",
        "check.sh",
        "ci.yml",
        "logo.svg",
        "notes.txt",
        "Cargo.lock",
        "LICENSE",
    ];
    vec![
        mock::Mock::component("file_icon", "gallery", || {
            let files = |style: fn(FileIcon) -> FileIcon| {
                FILES
                    .into_iter()
                    .chain(["check"])
                    .map(move |name| (name, style(FileIcon::file(name)).into_any_element()))
            };
            crate::Gallery::new("FileIcon")
                .section("Color", files(|icon| icon))
                .section("Mono", files(|icon| icon.mono(true)))
                .section("Dimmed", files(|icon| icon.dimmed(true)))
                .section(
                    "Folders",
                    [
                        ("Closed", FileIcon::folder(false).into_any_element()),
                        ("Open", FileIcon::folder(true).into_any_element()),
                        (
                            "Dimmed",
                            FileIcon::folder(false).dimmed(true).into_any_element(),
                        ),
                    ],
                )
                .into_any_element()
        })
        .size(960., 640.),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_without_a_known_extension_have_their_own_rules() {
        let icon = |name| for_file(name).0;
        assert_eq!(icon("LICENSE-MIT"), IconName::ScrollText);
        assert_eq!(icon(".gitattributes"), IconName::Git);
        assert_eq!(icon("Cargo.lock"), IconName::FileLock);
        assert_eq!(icon("README.MD"), IconName::Markdown, "ignoring case");
        assert_eq!(icon("Makefile"), IconName::File);
    }
}

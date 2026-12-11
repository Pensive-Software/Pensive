//! Files bundled into the app binary, served to GPUI by their path under `assets/`, and the app
//! icon.

use std::{
    borrow::Cow,
    sync::{Arc, LazyLock},
};

use gpui::{AssetSource, Result, SharedString};
use image::{ImageFormat, RgbaImage};

macro_rules! bundled {
    ($($path:literal),* $(,)?) => {
        &[$(($path, include_bytes!(concat!("../../../assets/", $path)).as_slice())),*]
    };
}

/// Tarkka's logo, Lucide icons (ISC license, `assets/icons/LICENSE`) and language logos from Simple
/// Icons (CC0, `assets/icons/languages/LICENSE`), each at the version named in its file, and the
/// window controls, drawn for Tarkka.
const FILES: &[(&str, &[u8])] = bundled![
    "logo.svg",
    "icons/archive.svg",
    "icons/archive-restore.svg",
    "icons/arrow-down.svg",
    "icons/arrow-down-to-line.svg",
    "icons/arrow-up-from-line.svg",
    "icons/arrow-up.svg",
    "icons/bell.svg",
    "icons/box.svg",
    "icons/braces.svg",
    "icons/check.svg",
    "icons/chevron-down.svg",
    "icons/chevron-right.svg",
    "icons/chevron-up.svg",
    "icons/chevrons-down-up.svg",
    "icons/chevrons-left.svg",
    "icons/chevrons-right.svg",
    "icons/chevrons-up-down.svg",
    "icons/circle-help-filled.svg",
    "icons/circle-x.svg",
    "icons/cloud.svg",
    "icons/columns-3.svg",
    "icons/command.svg",
    "icons/copy.svg",
    "icons/corner-down-right.svg",
    "icons/download.svg",
    "icons/ellipsis.svg",
    "icons/file.svg",
    "icons/file-code.svg",
    "icons/file-cog.svg",
    "icons/file-diff.svg",
    "icons/file-image.svg",
    "icons/file-lock.svg",
    "icons/file-terminal.svg",
    "icons/file-text.svg",
    "icons/files.svg",
    "icons/fold-vertical.svg",
    "icons/folder.svg",
    "icons/folder-git-2.svg",
    "icons/folder-open.svg",
    "icons/git-branch.svg",
    "icons/git-commit-horizontal.svg",
    "icons/git-merge.svg",
    "icons/git-pull-request.svg",
    "icons/hash.svg",
    "icons/languages/git.svg",
    "icons/languages/go.svg",
    "icons/languages/javascript.svg",
    "icons/languages/json.svg",
    "icons/languages/markdown.svg",
    "icons/languages/python.svg",
    "icons/languages/rust.svg",
    "icons/languages/toml.svg",
    "icons/languages/typescript.svg",
    "icons/list.svg",
    "icons/list-tree.svg",
    "icons/loader-circle.svg",
    "icons/locate-fixed.svg",
    "icons/minus.svg",
    "icons/palette.svg",
    "icons/panel-left.svg",
    "icons/play.svg",
    "icons/plus.svg",
    "icons/refresh-cw.svg",
    "icons/rotate-ccw.svg",
    "icons/rows-3.svg",
    "icons/scroll-text.svg",
    "icons/search-x.svg",
    "icons/search.svg",
    "icons/settings.svg",
    "icons/shield-off.svg",
    "icons/square.svg",
    "icons/trash-2.svg",
    "icons/triangle-alert.svg",
    "icons/window-close.svg",
    "icons/window-maximize.svg",
    "icons/window-minimize.svg",
    "icons/x.svg",
];

/// The app icon, which X11 shows on each window.
pub fn app_icon() -> Arc<RgbaImage> {
    static ICON: LazyLock<Arc<RgbaImage>> = LazyLock::new(|| {
        let png = include_bytes!("../../../assets/icon.png");
        let image = image::load_from_memory_with_format(png, ImageFormat::Png)
            .expect("icon.png is a valid PNG");
        Arc::new(image.into_rgba8())
    });
    ICON.clone()
}

/// Serves the bundled files. The app and the mock renderer both install it, so `svg()` can load
/// icons by path.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(FILES
            .iter()
            .find(|(name, _)| *name == path)
            .map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(FILES
            .iter()
            .filter(|(name, _)| name.starts_with(path))
            .map(|(name, _)| SharedString::from(*name))
            .collect())
    }
}

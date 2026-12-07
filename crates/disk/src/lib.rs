//! Reads and writes the text files backends keep on disk, the same way for each backend.

use std::{
    fs,
    io::{self, Write as _},
    path::{Path, PathBuf},
};

use anyhow::{Context as _, Result};
use model::TomlFile;

/// Each `.toml` file in `folder`, sorted by name. Links are followed, unreadable files are left
/// out, and a folder that doesn't exist has none.
pub fn toml_files(folder: &Path) -> Result<Vec<TomlFile>> {
    let entries = match fs::read_dir(folder) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    let mut files: Vec<_> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "toml")
        })
        .filter_map(|path| {
            let name = path.file_stem()?.to_string_lossy();
            Some(TomlFile::new(name, fs::read_to_string(&path).ok()?))
        })
        .collect();
    files.sort();
    Ok(files)
}

/// Replaces the file at `path` in one step, so a crash never leaves half of it. A symlink's
/// target is replaced, even one that doesn't exist yet, so the link survives, and the file keeps
/// its permissions. A new file is created with the default permissions, along with any folder it
/// needs.
pub fn replace_file(path: &Path, text: &str) -> Result<()> {
    let target = link_target(path);
    let folder = target
        .parent()
        .with_context(|| format!("{} has no folder", target.display()))?;
    let Ok(metadata) = fs::metadata(&target) else {
        fs::create_dir_all(folder)?;
        fs::write(&target, text)?;
        return Ok(());
    };
    let mut temporary = tempfile::NamedTempFile::new_in(folder)?;
    temporary.write_all(text.as_bytes())?;
    temporary
        .as_file()
        .set_permissions(metadata.permissions())?;
    temporary.as_file().sync_all()?;
    temporary.persist(&target)?;
    Ok(())
}

/// Creates an empty file at `path` in the folder at `root`, along with any folder it needs. Fails,
/// leaving it alone, when a file, folder or link is already there, and when a folder on the way is
/// a link, which could lead out of `root`. Errors name `path`, not `root`.
pub fn create_file(root: &Path, path: &Path) -> Result<()> {
    let folders = path.ancestors().skip(1);
    for folder in folders.filter(|folder| !folder.as_os_str().is_empty()) {
        let metadata = fs::symlink_metadata(root.join(folder));
        if metadata.is_ok_and(|metadata| metadata.file_type().is_symlink()) {
            anyhow::bail!("{} is a link", folder.display());
        }
    }
    let full = root.join(path);
    let folder = full
        .parent()
        .with_context(|| format!("{} has no folder", path.display()))?;
    fs::create_dir_all(folder)
        .with_context(|| format!("Couldn't make the folders for {}", path.display()))?;
    match fs::File::create_new(&full) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            anyhow::bail!("{} already exists", path.display())
        }
        created => created
            .map(drop)
            .with_context(|| format!("Couldn't create {}", path.display())),
    }
}

/// Where `path` ends up after following its symlinks. Unlike `fs::canonicalize`, the end doesn't
/// have to exist.
pub fn link_target(path: &Path) -> PathBuf {
    let mut path = path.to_path_buf();
    // A loop of links stops here and fails when it's written.
    for _ in 0..32 {
        let Ok(target) = fs::read_link(&path) else {
            break;
        };
        path = match path.parent() {
            Some(folder) => folder.join(target),
            None => target,
        };
    }
    path
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    use super::*;

    #[test]
    fn toml_files_follow_links_and_leave_out_what_cant_be_read() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("shared");
        fs::create_dir_all(folder.join("folder.toml")).unwrap();
        fs::write(folder.join("folder.toml/inside.toml"), "no\n").unwrap();
        fs::write(folder.join("b.toml"), "b\n").unwrap();
        fs::write(folder.join("notes.md"), "no\n").unwrap();
        fs::write(folder.join(".toml"), "no\n").unwrap();
        fs::write(folder.join("bad.toml"), [0xff]).unwrap();
        fs::write(dir.path().join("elsewhere"), "a\n").unwrap();
        symlink("../elsewhere", folder.join("a.toml")).unwrap();

        assert_eq!(
            toml_files(&folder).unwrap(),
            [TomlFile::new("a", "a\n"), TomlFile::new("b", "b\n")]
        );
    }

    #[test]
    fn replacing_keeps_permissions_and_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("run.sh");
        let link = dir.path().join("link.sh");
        fs::write(&script, "echo old\n").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        symlink("run.sh", &link).unwrap();

        replace_file(&link, "echo new\n").unwrap();

        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(fs::read_to_string(&script).unwrap(), "echo new\n");
        let mode = fs::metadata(&script).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
    }

    #[test]
    fn creating_makes_folders_and_never_replaces_what_is_there() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let file = Path::new("new/file.rs");

        create_file(root, file).unwrap();
        assert_eq!(fs::read_to_string(root.join(file)).unwrap(), "");

        fs::write(root.join(file), "kept\n").unwrap();
        let error = create_file(root, file).unwrap_err();
        assert_eq!(error.to_string(), "new/file.rs already exists");
        assert_eq!(fs::read_to_string(root.join(file)).unwrap(), "kept\n");
        assert!(create_file(root, Path::new("new")).is_err());
        let inside_a_file = create_file(root, Path::new("new/file.rs/inside.rs")).unwrap_err();
        assert!(format!("{inside_a_file:#}").contains("new/file.rs/inside.rs"));
        symlink("missing", root.join("dangling")).unwrap();
        assert!(create_file(root, Path::new("dangling")).is_err());
    }

    #[test]
    fn creating_never_follows_a_folder_thats_a_link() {
        let (outside, dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        symlink(outside.path(), dir.path().join("link")).unwrap();

        assert!(create_file(dir.path(), Path::new("link/escaped.rs")).is_err());
        assert!(!outside.path().join("escaped.rs").exists());
    }

    #[test]
    fn replacing_through_a_dangling_symlink_creates_its_target_and_folder() {
        let dir = tempfile::tempdir().unwrap();
        let dotfiles = dir.path().join("dotfiles").join("pensive.toml");
        let link = dir.path().join("settings.toml");
        symlink(&dotfiles, &link).unwrap();

        replace_file(&link, "density = \"dense\"\n").unwrap();

        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(
            fs::read_to_string(&dotfiles).unwrap(),
            "density = \"dense\"\n"
        );
    }
}

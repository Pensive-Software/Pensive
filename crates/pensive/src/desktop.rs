//! Reads what Pensive shows about this computer: the home folder and the file manager's name.

use model::Desktop;

/// It runs a command on Linux, so the app calls it off the UI thread.
pub fn read() -> Desktop {
    let default = Desktop::default();
    Desktop {
        home: std::env::home_dir(),
        file_manager: file_manager().map_or(default.file_manager, Into::into),
    }
}

#[cfg(target_os = "macos")]
fn file_manager() -> Option<String> {
    Some("Finder".into())
}

#[cfg(target_os = "windows")]
fn file_manager() -> Option<String> {
    Some("File Explorer".into())
}

/// The name of the app `xdg-mime` opens folders with, from its desktop entry.
#[cfg(all(unix, not(target_os = "macos")))]
fn file_manager() -> Option<String> {
    use std::{env, path::PathBuf, process::Command};

    let output = Command::new("xdg-mime")
        .args(["query", "default", "inode/directory"])
        .output()
        .ok()?;
    let entry = String::from_utf8(output.stdout).ok()?.trim().to_string();
    if entry.is_empty() {
        return None;
    }
    let home = env::home_dir()?;
    let data_home = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local/share"));
    let data_dirs = env::var("XDG_DATA_DIRS").unwrap_or("/usr/local/share:/usr/share".into());
    std::iter::once(data_home)
        .chain(data_dirs.split(':').map(PathBuf::from))
        .find_map(|dir| std::fs::read_to_string(dir.join("applications").join(&entry)).ok())
        .and_then(|text| entry_name(&text).map(String::from))
}

#[cfg(not(any(unix, target_os = "windows")))]
fn file_manager() -> Option<String> {
    None
}

/// The `Name` of a desktop entry's main section.
#[cfg_attr(not(any(test, all(unix, not(target_os = "macos")))), expect(dead_code))]
fn entry_name(entry: &str) -> Option<&str> {
    let mut main = false;
    entry.lines().map(str::trim).find_map(|line| {
        if line.starts_with('[') {
            main = line == "[Desktop Entry]";
            return None;
        }
        line.strip_prefix("Name=").filter(|_| main)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_is_named_by_its_main_section() {
        let entry = "[Desktop Action new-window]\nName=New Window\n\n[Desktop Entry]\nName=Files\nName[de]=Dateien\n";
        assert_eq!(entry_name(entry), Some("Files"));
    }
}

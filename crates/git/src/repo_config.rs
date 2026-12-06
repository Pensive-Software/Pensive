//! The settings that keep Git from running what a restricted repository names. A folder
//! unpacked from an archive keeps whatever `.git/config` and hooks it was packed with.

use std::ffi::OsString;

use crate::parse::os_string;

/// Every setting, each after the scope of the file it came from.
pub(crate) const LIST: &[&str] = &["config", "--list", "--show-scope", "--null"];

/// Set whatever the repository's config says.
const ALWAYS: [(&str, &str); 2] = [
    // A folder that holds no hooks, so none runs, not even one in `.git/hooks`.
    ("core.hooksPath", "/dev/null"),
    // Checking a signature runs the program `gpg.program` names.
    ("log.showSignature", "false"),
];

/// Reads `LIST`: each key and value that switches off a command Git would run for the repository.
pub(crate) fn overrides(listed: &[u8]) -> impl Iterator<Item = (OsString, &'static str)> {
    let always = ALWAYS.map(|(key, value)| (OsString::from(key), value));
    always.into_iter().chain(listed_commands(listed))
}

/// Reads `LIST`: a key and value for each command the repository's own config gives `status`,
/// `diff`, `ls-files` or `cat-file --filters`, that switches it off. The user's global and system
/// config are left alone, since the user wrote them.
fn listed_commands(listed: &[u8]) -> Vec<(OsString, &'static str)> {
    let mut overrides = Vec::new();
    let mut fields = listed.split(|&byte| byte == 0);
    while let (Some(scope), Some(setting)) = (fields.next(), fields.next()) {
        // A file the repository's config includes is listed with the repository's scope.
        if !matches!(scope, b"local" | b"worktree") {
            continue;
        }
        let (key, value) = match setting.iter().position(|&byte| byte == b'\n') {
            Some(newline) => (&setting[..newline], &setting[newline + 1..]),
            // A key with no value is true.
            None => (setting, &b"true"[..]),
        };
        if key == b"core.fsmonitor" {
            if !is_bool(value) {
                overrides.push((os_string(key), "false"));
            }
        } else if let Some(section) = filter_section(key)
            && !value.is_empty()
        {
            overrides.push((os_string(key), ""));
            // Git fails a required filter that has no command.
            overrides.push((os_string(&[section, b".required"].concat()), "false"));
        }
    }
    overrides
}

/// `filter.<driver>`, when `key` gives that filter driver a command.
fn filter_section(key: &[u8]) -> Option<&[u8]> {
    [&b".clean"[..], b".smudge", b".process"]
        .iter()
        .find_map(|command| key.strip_suffix(*command))
        .filter(|section| section.starts_with(b"filter."))
}

/// Whether Git reads `value` as a boolean. For `core.fsmonitor` that means Git's own daemon, or
/// none, rather than a command. Git reads a number as one only when it fits in an `int`.
fn is_bool(value: &[u8]) -> bool {
    let value = String::from_utf8_lossy(value).to_ascii_lowercase();
    matches!(
        value.as_str(),
        "" | "true" | "yes" | "on" | "false" | "no" | "off"
    ) || value.parse::<i32>().is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn overridden(listed: &str) -> Vec<(String, &'static str)> {
        listed_commands(listed.as_bytes())
            .into_iter()
            .map(|(key, value)| (key.into_string().unwrap(), value))
            .collect()
    }

    #[test]
    fn switches_off_the_commands_the_repository_sets() {
        let listed = "local\0core.fsmonitor\n./watch\0\
                      local\0core.fsmonitor\n99999999999\0\
                      worktree\0filter.a=b.smudge\n./smudge\0";
        assert_eq!(
            overridden(listed),
            [
                ("core.fsmonitor".into(), "false"),
                ("core.fsmonitor".into(), "false"),
                ("filter.a=b.smudge".into(), ""),
                ("filter.a=b.required".into(), "false"),
            ]
        );
    }

    #[test]
    fn leaves_the_users_own_config_alone() {
        let listed = "global\0filter.lfs.clean\ngit-lfs clean -- %f\0\
                      system\0core.fsmonitor\n./watch\0";
        assert!(overridden(listed).is_empty());
    }

    #[test]
    fn keeps_what_runs_no_command() {
        let listed = "local\0core.fsmonitor\ntrue\0\
                      local\0core.fsmonitor\0\
                      local\0filter.lfs.clean\n\0\
                      local\0filter.lfs.required\ntrue\0\
                      local\0core.editor\nvim\0";
        assert!(overridden(listed).is_empty());
    }
}

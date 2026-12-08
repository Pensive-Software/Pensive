//! Pensive's own commands, as the palette lists them.

use components::IconName;
use gpui::{Keymap, SharedString};

use super::{Action, Keyword};
use crate::{
    project::Control,
    root::{OpenFolder, OpenSettings, SwitchBranch},
    shortcut::shortcut_in,
};

pub(crate) struct Command {
    pub icon: IconName,
    pub name: SharedString,
    /// The keys bound to it, read from the keymap.
    pub kbd: Option<SharedString>,
    pub group: &'static str,
    pub action: Action,
}

/// Where a command shows when the field is empty. Settings shows nowhere until it's searched for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Listed {
    /// On the landing screen, under Start.
    Start,
    /// In a project window, under the projects.
    Project,
    /// Only in the Commands tab.
    Tab,
    /// Only when the query matches it.
    Searched,
}

/// The commands available with this project open, or on the landing screen without one. Most
/// answer with a notice until their feature lands. While `merging`, Merge gives way to Abort.
pub(crate) fn commands(
    current_branch: Option<&SharedString>,
    merging: bool,
    keymap: &Keymap,
) -> Vec<(Listed, Command)> {
    let command = |icon, name: &str, keys: Option<&dyn gpui::Action>, group, action| Command {
        icon,
        name: name.to_string().into(),
        kbd: keys.and_then(|keys| shortcut_in(keymap, keys)),
        group,
        action,
    };
    let mut commands = Vec::new();
    if let Some(branch) = current_branch {
        commands.extend([
            (
                Listed::Project,
                command(
                    IconName::GitBranch,
                    "Switch branch…",
                    Some(&SwitchBranch),
                    "Git",
                    Action::Narrow(Keyword::Branch),
                ),
            ),
            (
                Listed::Project,
                command(
                    IconName::GitMerge,
                    &format!("Merge into {branch}…"),
                    None,
                    "Git",
                    Action::Narrow(Keyword::Merge),
                ),
            ),
            (
                Listed::Tab,
                command(
                    IconName::GitCommitHorizontal,
                    "Commit…",
                    None,
                    "Git",
                    Action::Commit,
                ),
            ),
            (
                Listed::Tab,
                command(
                    IconName::RefreshCw,
                    "Fetch",
                    None,
                    "Git",
                    Action::Sync(Control::Fetch),
                ),
            ),
            (
                Listed::Tab,
                command(
                    IconName::ArrowDownToLine,
                    "Pull",
                    None,
                    "Git",
                    Action::Sync(Control::Pull),
                ),
            ),
            (
                Listed::Tab,
                command(
                    IconName::ArrowUpFromLine,
                    "Push",
                    None,
                    "Git",
                    Action::Sync(Control::Push),
                ),
            ),
            (
                Listed::Tab,
                command(
                    IconName::File,
                    "New file…",
                    // Ctrl N makes a branch while the palette is open, so it isn't shown here.
                    None,
                    "Files",
                    Action::NewFile,
                ),
            ),
            (
                Listed::Tab,
                command(
                    IconName::Archive,
                    "Stash changes",
                    None,
                    "Git",
                    Action::Stash,
                ),
            ),
            (
                Listed::Tab,
                command(
                    IconName::ArchiveRestore,
                    "Restore stash…",
                    None,
                    "Git",
                    Action::Narrow(Keyword::Stash),
                ),
            ),
            (
                Listed::Tab,
                command(
                    IconName::FolderGit2,
                    "New worktree…",
                    None,
                    "Git",
                    Action::Narrow(Keyword::Worktree),
                ),
            ),
        ]);
    }
    // Abort takes Merge's place, and a merge can be left to finish on a detached head too.
    if merging {
        let abort = command(
            IconName::RotateCcw,
            "Abort merge",
            None,
            "Git",
            Action::AbortMerge,
        );
        let merge = Action::Narrow(Keyword::Merge);
        match commands.iter().position(|(_, it)| it.action == merge) {
            Some(index) => commands[index] = (Listed::Project, abort),
            None => commands.insert(0, (Listed::Project, abort)),
        }
    }
    let start = if current_branch.is_some() {
        Listed::Tab
    } else {
        Listed::Start
    };
    commands.extend([
        (
            start,
            command(
                IconName::Folder,
                "Open folder…",
                Some(&OpenFolder),
                "Projects",
                Action::OpenFolder,
            ),
        ),
        (
            if current_branch.is_some() {
                Listed::Project
            } else {
                Listed::Start
            },
            command(
                IconName::Download,
                "Clone repository…",
                None,
                "Projects",
                Action::Narrow(Keyword::Clone),
            ),
        ),
        (
            start,
            command(
                IconName::Plus,
                "New repository…",
                None,
                "Projects",
                Action::NotWired("New repository"),
            ),
        ),
        (
            Listed::Searched,
            command(
                IconName::Settings,
                "Settings",
                Some(&OpenSettings),
                "Pensive",
                Action::OpenSettings,
            ),
        ),
    ]);
    commands
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;

    #[gpui::test]
    fn commands_name_only_the_keys_bound_to_them(cx: &mut TestAppContext) {
        crate::test_support::init(cx);
        let keymap = cx.update(|cx| cx.key_bindings());
        let keymap = keymap.borrow();
        let commands = commands(Some(&"main".into()), false, &keymap);
        let kbd = |name: &str| {
            let (_, command) = commands.iter().find(|(_, it)| it.name == name).unwrap();
            command.kbd.clone()
        };
        let main = if cfg!(target_os = "macos") {
            "Cmd"
        } else {
            "Ctrl"
        };
        assert_eq!(kbd("Switch branch…"), Some(format!("{main} B").into()));
        assert_eq!(kbd("Settings"), Some(format!("{main} ,").into()));
        assert_eq!(kbd("Clone repository…"), None, "nothing binds Clone");
    }

    #[gpui::test]
    fn abort_merge_shows_on_a_detached_head(cx: &mut TestAppContext) {
        crate::test_support::init(cx);
        let keymap = cx.update(|cx| cx.key_bindings());
        let keymap = keymap.borrow();
        let commands = commands(None, true, &keymap);
        let actions: Vec<_> = commands.iter().map(|(_, it)| &it.action).collect();
        assert!(actions.contains(&&Action::AbortMerge));
    }
}

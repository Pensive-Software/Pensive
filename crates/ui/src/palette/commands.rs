//! Tarkka's own commands, as the palette lists them.

use std::path::Path;

use components::IconName;
use gpui::{Keymap, SharedString};
use model::Changes;

use super::{Action, Keyword};
use crate::{
    project::{Control, DiscardVerb},
    root::{GoToLine, OpenFolder, OpenSettings, SwitchBranch},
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
/// answer with a notice until their feature lands. Git's commands are listed when the worktree's
/// `changes` allow them, or before they're read. While merging, Merge gives way to Abort.
/// Discard is offered for `open_file`, the uncommitted file the window shows, and for every file.
pub(crate) fn commands(
    current_branch: Option<&SharedString>,
    changes: Option<&Changes>,
    open_file: Option<&Path>,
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
                    IconName::GitCommitHorizontal,
                    "Amend last commit…",
                    None,
                    "Git",
                    Action::Amend,
                ),
            ),
            (
                Listed::Tab,
                command(
                    IconName::RotateCcw,
                    "Undo last commit",
                    None,
                    "Git",
                    Action::UndoCommit,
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
                    IconName::CornerDownRight,
                    "Go to line…",
                    Some(&GoToLine),
                    "Editor",
                    Action::Narrow(Keyword::Line),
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
                    "Worktrees…",
                    None,
                    "Git",
                    Action::Narrow(Keyword::Worktree),
                ),
            ),
        ]);
    }
    let open_file = open_file.and_then(|path| changes?.file(path));
    if let Some(file) = open_file {
        let verb = DiscardVerb::of(file);
        let discard = Action::Discard(file.path.clone());
        let name = verb.command(&file.name());
        commands.push((
            Listed::Tab,
            command(verb.icon(), &name, None, "Git", discard),
        ));
    }
    if changes.is_some_and(|changes| !changes.uncommitted.is_empty()) {
        commands.push((
            Listed::Tab,
            command(
                IconName::RotateCcw,
                "Discard all changes",
                None,
                "Git",
                Action::DiscardAll,
            ),
        ));
    }
    // Abort takes Merge's place, and a merge can be left to finish on a detached head too.
    if changes.is_some_and(|changes| changes.merging().is_some()) {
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
                Action::Narrow(Keyword::New),
            ),
        ),
        (
            Listed::Searched,
            command(
                IconName::Settings,
                "Settings",
                Some(&OpenSettings),
                "Tarkka",
                Action::OpenSettings,
            ),
        ),
    ]);
    let allows = |rule: fn(&Changes) -> bool| changes.is_none_or(rule);
    commands.retain(|(_, command)| match command.action {
        Action::Narrow(Keyword::Branch) => allows(Changes::can_switch),
        Action::Narrow(Keyword::Merge) | Action::Sync(Control::Pull) => allows(Changes::can_merge),
        Action::Stash | Action::Discard(_) | Action::DiscardAll => allows(Changes::offers_stash),
        Action::Amend => allows(Changes::can_rewrite),
        Action::UndoCommit => allows(Changes::can_undo_commit),
        Action::Narrow(Keyword::Stash) => allows(Changes::can_apply_stash),
        _ => true,
    });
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
        let commands = commands(Some(&"main".into()), None, None, &keymap);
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

    /// Harbor's sample is partway through a merge with a conflict left.
    fn harbor() -> Changes {
        let git = model::fixtures::FakeGit::default();
        let harbor = std::path::Path::new("~/code/harbor");
        model::GitBackend::changes(&git, harbor, model::Trust::Trusted, 0, None).unwrap()
    }

    /// Mid-merge, the commands Git would refuse aren't listed.
    #[gpui::test]
    fn mid_merge_only_what_git_allows_is_listed(cx: &mut TestAppContext) {
        crate::test_support::init(cx);
        let keymap = cx.update(|cx| cx.key_bindings());
        let keymap = keymap.borrow();
        let listed = |changes: &Changes| -> Vec<SharedString> {
            let open = changes.uncommitted.first().map(|file| file.path.as_path());
            let commands = commands(Some(&"main".into()), Some(changes), open, &keymap);
            commands.into_iter().map(|(_, it)| it.name).collect()
        };
        let refused = [
            "Switch branch…",
            "Merge into main…",
            "Pull",
            "Restore stash…",
            "Stash changes",
            "Discard changes to palette.rs",
            "Discard all changes",
            "Amend last commit…",
            "Undo last commit",
        ];
        let settled = listed(&model::fixtures::changes());
        let merging = listed(&harbor());
        for name in refused {
            assert!(settled.iter().any(|it| it == name), "{name} isn't listed");
            assert!(!merging.iter().any(|it| it == name), "{name} is listed");
        }
        assert!(merging.iter().any(|it| it == "Abort merge"));
    }
}

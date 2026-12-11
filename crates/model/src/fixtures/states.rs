//! What Git allows in each of a few named worktree states, as a table both Git backends are
//! checked against, with how each backend is put in each state.
//!
//! Every cell was read off real Git: the git crate's tests run the table on repositories built
//! from [`State::recipe`], so a cell that's wrong fails there. Where `Changes` has a rule for an
//! action, the rule must agree with the cell, which is how a wrong rule fails too.

use std::collections::BTreeMap;

use super::fake_git::{FakeWorktree, SetAside};
use crate::{
    Changes, Checkout, FileStatus, GitBackend, InProgress, Merging, Repository, Restore, Staging,
    Version,
};

/// A worktree partway through something, or not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Clean,
    /// Merging `side`, which changed the same line as `main`.
    ConflictsLeft,
    /// The same merge, with the conflicted file fixed and staged.
    ConflictsResolved,
    /// A stash popped over a commit that changed the same line, with no merge.
    StashPopConflicts,
    /// HEAD on `main`'s commit, on no branch.
    Detached,
}

/// A Git write tried in each state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Commit,
    Stash,
    /// Applies the newest stash.
    RestoreStash,
    /// Switches to `side`, on another commit.
    SwitchBranch,
    /// Switches to a new branch at HEAD.
    NewBranch,
    AddWorktree,
    /// Adds a worktree in a folder that has a file in it already.
    AddWorktreeInFullFolder,
    /// Merges `main`, which brings in nothing.
    Merge,
    AbortMerge,
}

/// What Git does with an action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Allowed,
    Refused,
    /// Git allows it, but Tarkka doesn't offer it: a stash, which would drop a merge, and a new
    /// branch with a stash's conflicts left, which Switch branch doesn't tell apart from another.
    NotOffered,
}

use Action::*;
use Outcome::{Allowed as Y, NotOffered as Tarkka, Refused as N};
use State::*;

pub const ACTIONS: [Action; 9] = [
    Commit,
    Stash,
    RestoreStash,
    SwitchBranch,
    NewBranch,
    AddWorktree,
    AddWorktreeInFullFolder,
    Merge,
    AbortMerge,
];

/// Each state's outcome for each of [`ACTIONS`], in order.
#[rustfmt::skip]
pub const TABLE: [(State, [Outcome; 9]); 5] = [
    //                  commit stash    restore switch new      worktree full merge abort
    (Clean,             [N,    N,       Y,      Y,     Y,       Y,       N,   Y,    N]),
    (ConflictsLeft,     [N,    N,       N,      N,     N,       Y,       N,   N,    Y]),
    (ConflictsResolved, [Y,    Tarkka, Y,      N,     N,       Y,       N,   N,    Y]),
    (StashPopConflicts, [N,    N,       N,      N,     Tarkka, Y,       N,   N,    N]),
    (Detached,          [N,    N,       Y,      Y,     Y,       Y,       N,   Y,    N]),
];

/// A step in a state's recipe, run in a new repository on `main`.
#[derive(Clone, Copy, Debug)]
pub enum Step {
    /// Writes a file in the main worktree.
    Write(&'static str, &'static str),
    /// Runs Git, which succeeds.
    Git(&'static [&'static str]),
    /// Runs Git, which stops on conflicts.
    Stops(&'static [&'static str]),
}

const CONFLICTED: &str = "<<<<<<< HEAD\nmain\n=======\nside\n>>>>>>> side\n";

impl State {
    pub const ALL: [State; 5] = [
        Clean,
        ConflictsLeft,
        ConflictsResolved,
        StashPopConflicts,
        Detached,
    ];

    /// The Git commands that make this state. Every state starts on `main`, which with `side`
    /// changed `f.txt` from one commit, and with a stash that changes `other.txt`.
    pub fn recipe(self) -> Vec<Step> {
        use Step::{Git, Stops, Write};
        let mut steps = vec![
            Write("f.txt", "base\n"),
            Write("other.txt", "other\n"),
            Write("full/left-behind", ""),
            Git(&["add", "-A"]),
            Git(&["commit", "-q", "-m", "base"]),
            Git(&["switch", "-q", "-c", "side"]),
            Write("f.txt", "side\n"),
            Git(&["commit", "-q", "-am", "side"]),
            Git(&["switch", "-q", "main"]),
            Write("f.txt", "main\n"),
            Git(&["commit", "-q", "-am", "main"]),
            Write("other.txt", "stashed\n"),
            Git(&["stash", "push", "-q", "-m", "Kept"]),
        ];
        steps.extend_from_slice(match self {
            Clean => &[],
            ConflictsLeft => &[Stops(&["merge", "-q", "side"])],
            ConflictsResolved => &[
                Stops(&["merge", "-q", "side"]),
                Write("f.txt", "both\n"),
                Git(&["add", "f.txt"]),
            ],
            StashPopConflicts => &[
                Write("f.txt", "popped\n"),
                Git(&["stash", "push", "-q", "-m", "Conflicting"]),
                Write("f.txt", "moved on\n"),
                Git(&["commit", "-q", "-am", "moved on"]),
                Stops(&["stash", "pop", "-q"]),
            ],
            Detached => &[Git(&["switch", "-q", "--detach", "main"])],
        });
        steps
    }

    /// What the state's changes read as: each uncommitted file's path, status and staging, and
    /// whether a merge is in progress. Both backends must read it so.
    pub fn reads_as(self) -> (&'static [(&'static str, FileStatus, Staging)], bool) {
        let conflicted = &[("f.txt", FileStatus::Conflicted, Staging::Unstaged)];
        match self {
            Clean | Detached => (&[], false),
            ConflictsLeft => (conflicted, true),
            ConflictsResolved => (&[("f.txt", FileStatus::Modified, Staging::Staged)], true),
            StashPopConflicts => (conflicted, false),
        }
    }

    /// The conflicted file's two sides as the index holds them, ours then theirs, in a state
    /// that has one.
    pub fn sides(self) -> Option<(&'static str, &'static str)> {
        match self {
            ConflictsLeft => Some(("main\n", "side\n")),
            StashPopConflicts => Some(("moved on\n", "popped\n")),
            Clean | ConflictsResolved | Detached => None,
        }
    }

    /// The same state in FakeGit's terms: the worktree's files, index and HEAD, and its stashes,
    /// newest first, by message.
    pub(crate) fn seed(self) -> (FakeWorktree, Vec<(&'static str, Vec<SetAside>)>) {
        let text = |text: &str| Version::Text(text.into());
        let committed = |f: &str| {
            let files = [
                ("f.txt", f),
                ("other.txt", "other\n"),
                ("full/left-behind", ""),
            ];
            files.map(|(path, it)| (path.into(), text(it))).into()
        };
        let mut worktree = FakeWorktree {
            head: committed("main\n"),
            index: committed("main\n"),
            disk: committed("main\n"),
            ..FakeWorktree::default()
        };
        let kept = vec![(
            "other.txt".into(),
            Some(text("other\n")),
            Some(text("stashed\n")),
        )];
        let mut stashes = vec![("Kept", kept)];
        let merging = Some(InProgress::Merge(Merging {
            from: "side".into(),
            message: "Merge branch 'side'".into(),
        }));
        let theirs = |theirs: &str| BTreeMap::from([("f.txt".into(), text(theirs))]);
        match self {
            Clean | Detached => {}
            ConflictsLeft => {
                worktree.disk.insert("f.txt".into(), text(CONFLICTED));
                (worktree.in_progress, worktree.conflicts) = (merging, theirs("side\n"));
            }
            ConflictsResolved => {
                worktree.disk.insert("f.txt".into(), text("both\n"));
                worktree.index.insert("f.txt".into(), text("both\n"));
                worktree.in_progress = merging;
            }
            StashPopConflicts => {
                worktree.head.insert("f.txt".into(), text("moved on\n"));
                worktree.index.insert("f.txt".into(), text("moved on\n"));
                worktree.disk.insert("f.txt".into(), text(CONFLICTED));
                worktree.conflicts = theirs("popped\n");
                let popped = ("f.txt".into(), Some(text("main\n")), Some(text("popped\n")));
                stashes.insert(0, ("Conflicting", vec![popped]));
            }
        }
        (worktree, stashes)
    }
}

impl Action {
    /// The rule in `Changes` that says whether Git allows this, if there is one.
    pub fn rule(self) -> Option<fn(&Changes) -> bool> {
        match self {
            Commit => Some(Changes::can_commit),
            Stash => Some(Changes::can_stash),
            RestoreStash => Some(Changes::can_apply_stash),
            SwitchBranch => Some(Changes::can_switch),
            NewBranch => Some(Changes::can_start_branch),
            Merge => Some(Changes::can_merge),
            AbortMerge => Some(Changes::can_abort_merge),
            AddWorktree | AddWorktreeInFullFolder => None,
        }
    }

    /// What says whether Tarkka offers this, where it's stricter than the rule.
    pub fn offered(self) -> Option<fn(&Changes) -> bool> {
        match self {
            Stash => Some(Changes::offers_stash),
            NewBranch => Some(Changes::can_switch),
            _ => self.rule(),
        }
    }

    /// Tries this in the worktree at `worktree`, whose `changes` and `repository` were just read.
    pub fn run(
        self,
        backend: &dyn GitBackend,
        worktree: &std::path::Path,
        changes: &Changes,
        repository: &Repository,
    ) -> anyhow::Result<()> {
        use crate::Trust::Trusted;
        let new = |name: &str| Checkout::New(name.into());
        match self {
            Commit => backend.commit(worktree, Trusted, "Commit from the table"),
            Stash => backend.stash(worktree, Trusted, "Stash from the table"),
            RestoreStash => {
                let newest = &changes.stashes[0].sha;
                backend
                    .restore_stash(worktree, Trusted, newest, Restore::Apply)
                    .map(drop)
            }
            SwitchBranch => {
                let side = Checkout::Existing("side".into());
                backend.check_out(worktree, Trusted, &side)
            }
            NewBranch => backend.check_out(worktree, Trusted, &new("table/new")),
            AddWorktree => {
                let folder = repository.worktree_folder("table/added", None);
                let added = backend.add_worktree(worktree, Trusted, &folder, &new("table/added"));
                added.map(drop)
            }
            AddWorktreeInFullFolder => {
                let folder = worktree.join("full");
                let added = backend.add_worktree(worktree, Trusted, &folder, &new("table/full"));
                added.map(drop)
            }
            Merge => backend.merge(worktree, Trusted, "main").map(drop),
            AbortMerge => backend.abort_merge(worktree, Trusted),
        }
    }
}

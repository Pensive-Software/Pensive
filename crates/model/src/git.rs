//! The trait that Git backends implement, and the repository it reads.

use std::{
    fmt::Debug,
    path::{Path, PathBuf},
};

use anyhow::Result;
use gpui::SharedString;

use crate::{
    Branch, Changes, FileKey, FileVersions, Loss, RemoteBranch, TomlFile, Trust, Unmerged, Version,
    Worktree, WorktreeFiles,
};

/// Calls block, so models run them off the UI thread. Each call that runs Git takes the
/// repository's [`Trust`].
pub trait GitBackend: Send + Sync + Debug {
    /// Reads the repository that contains `path`.
    fn repository(&self, path: &Path, trust: Trust) -> Result<Repository>;
    /// Keeps `id` in the Git config of the repository at `path`, where its worktrees all read it.
    /// Git never commits it. It's kept in a restricted repository too, since setting it runs
    /// nothing.
    fn set_project_id(&self, path: &Path, trust: Trust, id: &str) -> Result<()>;
    /// Makes a trust key and keeps it in the Git config of the repository at `path`, unless it
    /// keeps one already, and returns the key it keeps. Like the project id, keeping it runs
    /// nothing.
    fn make_trust_key(&self, path: &Path, trust: Trust) -> Result<String>;

    /// Reads the uncommitted changes and the branch's commits in the worktree at `worktree`, with
    /// each file's line counts but not its lines, then up to `earlier` of the base's commits from
    /// where the branch started. The base is the branch named `base` when the repository has it,
    /// and otherwise a guess.
    fn changes(
        &self,
        worktree: &Path,
        trust: Trust,
        earlier: usize,
        base: Option<&str>,
    ) -> Result<Changes>;

    /// Reads both versions of the file `key` names. The old version is read at `renamed_from`
    /// when that's given, and at `key.path` otherwise, where a renamed file has none.
    /// Retains each original path and resolves committed origins once, before reading
    /// their bytes, so moving HEAD cannot relabel a snapshot from another revision.
    fn versions(
        &self,
        worktree: &Path,
        trust: Trust,
        key: &FileKey,
        renamed_from: Option<&Path>,
    ) -> Result<FileVersions>;

    /// Reads the two sides of the conflicted file at `path` as Git's index holds them. Fails when
    /// the file isn't conflicted.
    fn conflict_sides(&self, worktree: &Path, trust: Trust, path: &Path) -> Result<ConflictSides>;

    /// Lists every file in the worktree at `worktree`, and what `.gitignore` leaves out.
    fn files(&self, worktree: &Path, trust: Trust) -> Result<WorktreeFiles>;

    /// Reads the file at `path` in the worktree as it is on disk.
    fn read_file(&self, worktree: &Path, path: &Path) -> Result<Version>;

    /// Each `.toml` file in the worktree's `folder`, sorted by name. Unreadable files are left out, and a folder that doesn't exist has none.
    fn toml_files(&self, worktree: &Path, folder: &Path) -> Result<Vec<TomlFile>>;

    /// Replaces the file at `path` in the worktree with `text`.
    fn write_file(&self, worktree: &Path, path: &Path, text: &str) -> Result<()>;

    /// Creates an empty file at `path` in the worktree, along with any folder it needs. Fails,
    /// leaving it alone, when a file or folder is already there.
    fn create_file(&self, worktree: &Path, path: &Path) -> Result<()>;

    /// Stages all of each file at `paths`, relative to the worktree's root, or unstages it back
    /// to its committed state. A path can be a deleted file. Unstaging a rename takes the path it
    /// came from too, but staging one doesn't: the index no longer has that path, so Git refuses
    /// it.
    fn set_staged(
        &self,
        worktree: &Path,
        trust: Trust,
        paths: &[PathBuf],
        staged: bool,
    ) -> Result<()>;

    /// Commits what's staged in the worktree, with `message`'s first line as the title and the
    /// rest as the description. Fails with nothing staged, an empty message, or a conflict left
    /// to resolve.
    fn commit(&self, worktree: &Path, trust: Trust, message: &str) -> Result<()>;

    /// Downloads what the remotes have, so the changes can say how far behind the upstream is.
    /// Returns whether a remote branch moved.
    fn fetch(&self, worktree: &Path, trust: Trust, prompts: Prompts) -> Result<bool>;

    /// Moves the branch up to its upstream. Fails rather than merge or rebase when both have
    /// commits the other doesn't, and while a merge is left to finish.
    fn pull(&self, worktree: &Path, trust: Trust) -> Result<()>;

    /// Brings in an upstream the branch has diverged from, by merging it in with Git's message or
    /// by rebasing the branch's commits onto it. Either stops on conflicts, which it leaves to
    /// resolve. Git refuses while something is left to finish, and a rebase while anything is
    /// uncommitted.
    fn pull_with(&self, worktree: &Path, trust: Trust, how: Reconcile) -> Result<Merged>;

    /// Goes on with the rebase left to finish, committing the commit that stopped as it's now
    /// resolved, with its own message. Stops again on the next commit that conflicts. Fails with
    /// no rebase, and while a conflict is left to resolve.
    fn continue_rebase(&self, worktree: &Path, trust: Trust) -> Result<Merged>;

    /// Puts the branch and the worktree back as they were before the rebase left to finish.
    /// Fails with none.
    fn abort_rebase(&self, worktree: &Path, trust: Trust) -> Result<()>;

    /// Sends the branch's commits to its upstream, setting one up on the repository's remote when
    /// the branch has none.
    fn push(&self, worktree: &Path, trust: Trust) -> Result<()>;

    /// Checks out a branch in the worktree. Uncommitted changes come along, and Git refuses when
    /// they'd be overwritten, when the branch is checked out in another worktree, or while a merge
    /// is left to finish. A new branch fails when its name is taken or isn't one Git allows.
    fn check_out(&self, worktree: &Path, trust: Trust, checkout: &Checkout) -> Result<()>;

    /// Clones the repository at `url` into `path`, making the folders above it. Git refuses a
    /// `path` that already has files in it, and removes what it made when the clone fails.
    /// Submodules aren't cloned. Nothing in the new repository runs, since it isn't trusted yet.
    fn clone_repository(&self, url: &str, path: &Path) -> Result<()>;

    /// Makes an empty repository at `path`, making the folders above it. Refuses a `path` that
    /// already has files in it, so it never takes over a folder that's in use.
    fn init(&self, path: &Path) -> Result<()>;

    /// Adds a worktree at `folder` with a branch checked out, as [`Self::check_out`] would in
    /// `worktree`, and returns its path as the repository lists it, which resolves any symlink in
    /// `folder`. It's refused, creating no branch, when `folder` has files in it, and when the
    /// branch is checked out in another worktree.
    fn add_worktree(
        &self,
        worktree: &Path,
        trust: Trust,
        folder: &Path,
        checkout: &Checkout,
    ) -> Result<PathBuf>;

    /// Deletes the linked worktree at `folder`, with the files in it, run from the worktree at
    /// `worktree`. One with uncommitted changes or untracked files is refused, and so is one on a
    /// detached head with commits no branch or tag has, unless `loss` accepts losing them. The
    /// main worktree is always refused.
    fn remove_worktree(
        &self,
        worktree: &Path,
        trust: Trust,
        folder: &Path,
        loss: Loss,
    ) -> Result<()>;

    /// Deletes the local branch `branch`. It's refused while a worktree has it checked out, and
    /// when it has commits the base lacks, counted as [`Self::unmerged`] counts them against
    /// `base`, unless `loss` accepts losing them.
    fn delete_branch(
        &self,
        worktree: &Path,
        trust: Trust,
        branch: &str,
        base: Option<&str>,
        loss: Loss,
    ) -> Result<()>;

    /// The commits each local branch has that the base branch lacks, in the repository that
    /// contains `path`. The base is the branch named `base` when the repository has it, and
    /// otherwise a guess, as in [`Self::changes`]. Its copies on `origin` count too.
    fn unmerged(&self, path: &Path, trust: Trust, base: Option<&str>) -> Result<Unmerged>;

    /// Merges the local or remote branch `branch` into the worktree's, committing the merge with
    /// Git's message unless it stops on conflicts, which it leaves to resolve. Git refuses when
    /// uncommitted changes would be overwritten, and while a merge is left to finish.
    fn merge(&self, worktree: &Path, trust: Trust, branch: &str) -> Result<Merged>;

    /// Puts the worktree back as it was before the merge left to finish. Fails with none.
    fn abort_merge(&self, worktree: &Path, trust: Trust) -> Result<()>;

    /// Sets aside every uncommitted change in the worktree, untracked files too but not ignored
    /// ones, as a stash with `message`, and leaves nothing uncommitted. Fails when there's nothing
    /// to stash, and while a conflict is left to resolve. A merge in progress ends, as Git's stash
    /// ends it.
    fn stash(&self, worktree: &Path, trust: Trust, message: &str) -> Result<()>;

    /// Brings back the stash at `sha`, with its staged files staged again when nothing is staged
    /// and Git can do that. A conflict leaves its files to resolve and keeps the stash, even when
    /// popping. Fails when there's no such stash, and when the stash would overwrite uncommitted
    /// changes, which Git may refuse partway through.
    fn restore_stash(
        &self,
        worktree: &Path,
        trust: Trust,
        sha: &str,
        restore: Restore,
    ) -> Result<Restored>;

    /// Deletes the stash at `sha` without bringing it back.
    fn drop_stash(&self, worktree: &Path, trust: Trust, sha: &str) -> Result<()>;
}

/// Whether Git may ask for a password, in a window a credential helper or SSH opens. Git never
/// asks on a terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prompts {
    Allowed,
    /// For work the user didn't ask for, which fails instead.
    Never,
}

/// A conflicted file as each branch has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConflictSides {
    /// The branch that was checked out. Missing when it deleted the file.
    pub ours: Version,
    /// The branch coming in. Missing when it deleted the file.
    pub theirs: Version,
}

/// How a pull brings in an upstream the branch has diverged from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reconcile {
    /// Merges the upstream in, with a merge commit.
    Merge,
    /// Puts the branch's own commits on top of the upstream's.
    Rebase,
}

/// How a merge or a rebase went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Merged {
    /// Finished, or there was nothing to bring in.
    Done,
    /// Stopped on conflicts, with the merge or the rebase left to finish.
    Conflicted,
}

/// The branch to check out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Checkout {
    Existing(SharedString),
    /// Starts where the worktree is.
    New(SharedString),
    /// Starts at `start`, a local or remote branch, without tracking it.
    NewFrom {
        branch: SharedString,
        start: SharedString,
    },
    /// Starts at the remote branch `upstream`, such as `origin/release/1.9`, and tracks it.
    Track {
        branch: SharedString,
        upstream: SharedString,
    },
}

impl Checkout {
    /// The local branch checked out.
    pub fn branch(&self) -> &SharedString {
        match self {
            Self::Existing(branch)
            | Self::New(branch)
            | Self::NewFrom { branch, .. }
            | Self::Track { branch, .. } => branch,
        }
    }
}

/// What happens to a stash once it's brought back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Restore {
    /// Drops it.
    Pop,
    /// Keeps it.
    Apply,
}

/// How a stash came back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Restored {
    Clean,
    /// With files left to resolve, and the stash kept.
    Conflicted,
}

/// A repository as Git reports it.
#[derive(Clone, Debug, Default)]
pub struct Repository {
    /// The first folder `git worktree list` gives: the main worktree, or the repository itself
    /// when it's bare.
    pub root: PathBuf,
    /// The worktrees that are checked out, the main one first.
    pub worktrees: Vec<Worktree>,
    pub branches: Vec<Branch>,
    /// The branches fetched from remotes.
    pub remote_branches: Vec<RemoteBranch>,
    pub identity: Identity,
    /// The key Tarkka keeps in the repository's own Git config once the user trusts it, kept
    /// apart from the identity since trust never follows that. A clone never copies Git config,
    /// so another repository put at the same path has none.
    pub trust_key: Option<String>,
}

impl Repository {
    /// The worktree that `path` is in, or the root when it's in none of them. A linked worktree
    /// can sit inside another, so the deepest one wins.
    pub fn worktree_containing(&self, path: &Path) -> &Path {
        self.worktrees
            .iter()
            .map(|worktree| worktree.path.as_path())
            .filter(|worktree| path.starts_with(worktree))
            .max_by_key(|worktree| worktree.components().count())
            .unwrap_or(&self.root)
    }

    /// The worktree with the branch `name` checked out, if any.
    pub fn checked_out(&self, name: &str) -> Option<&Path> {
        let mut worktrees = self.worktrees.iter();
        let holding = worktrees.find(|worktree| worktree.branch.as_deref() == Some(name));
        holding.map(|worktree| worktree.path.as_path())
    }

    /// Where new work from the base branch `name` starts: the newest of the local branch and its
    /// copies on `remote`, the upstream's when there is one, and on `origin`, since any of them
    /// may be ahead.
    pub fn base_start(&self, name: &str, remote: Option<&str>) -> Option<SharedString> {
        let remotes = [remote.unwrap_or("origin"), "origin"];
        let local = self.branches.iter().filter(|branch| branch.name == name);
        let local = local.map(|branch| (branch.last_commit, &branch.name));
        let copies = self
            .remote_branches
            .iter()
            .filter(|branch| branch.name() == name && remotes.contains(&branch.remote()));
        let copies = copies.map(|branch| (branch.last_commit, branch.full_name()));
        local
            .chain(copies)
            .max_by_key(|(last_commit, _)| *last_commit)
            .map(|(_, name)| name.clone())
    }

    /// Where a new worktree for `branch` goes: in `parent`, or else in a folder beside the
    /// repository named after it. A `/` in the branch's name would make a folder in a folder.
    pub fn worktree_folder(&self, branch: &str, parent: Option<&Path>) -> PathBuf {
        let parent = parent.map_or_else(
            || {
                let name = self.root.file_name().unwrap_or(self.root.as_os_str());
                let mut name = name.to_os_string();
                name.push("-worktrees");
                self.root.with_file_name(name)
            },
            Path::to_path_buf,
        );
        parent.join(branch.replace('/', "-"))
    }
}

/// What tells a repository apart wherever it's cloned or moved, to find its settings by.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Identity {
    /// The id Tarkka keeps in the repository's own Git config, once it has given it one.
    pub id: Option<String>,
    /// The commits its history starts from. Empty before the first commit, and in a shallow
    /// clone, whose oldest commit isn't where the history starts.
    pub first_commits: Vec<String>,
    /// Its remotes, each as `host/path`, so a repository matches however it was cloned.
    pub remotes: Vec<String>,
}

/// `url` as `host/path`, without the scheme, user, port or `.git`, so HTTPS and SSH clones of a
/// repository read the same.
pub fn remote_key(url: &str) -> String {
    let url = url.trim().trim_end_matches('/');
    let url = url.strip_suffix(".git").unwrap_or(url);
    let (host, path) = match url.split_once("://") {
        Some((_, rest)) => rest.split_once('/').unwrap_or((rest, "")),
        // `user@host:path`, the form `git clone` takes for SSH.
        None => url.split_once(':').unwrap_or(("", url)),
    };
    let host = host.rsplit('@').next().unwrap_or(host);
    let host = host.split(':').next().unwrap_or(host).to_lowercase();
    match host.is_empty() {
        true => path.to_string(),
        false => format!("{host}/{}", path.trim_start_matches('/')),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_remote_reads_the_same_however_it_was_cloned() {
        for url in [
            "https://github.com/Pensive-Software/Tarkka.git",
            "https://user@GitHub.com:443/Pensive-Software/Tarkka/",
            "git@github.com:Pensive-Software/Tarkka.git",
            "ssh://git@github.com/Pensive-Software/Tarkka",
        ] {
            assert_eq!(
                remote_key(url),
                "github.com/Pensive-Software/Tarkka",
                "{url}"
            );
        }
        assert_eq!(remote_key("/srv/git/tarkka.git"), "/srv/git/tarkka");
    }

    #[test]
    fn a_folder_belongs_to_the_deepest_worktree_around_it() {
        let worktree = |path: &str| Worktree {
            path: path.into(),
            branch: None,
            last_change: std::time::SystemTime::UNIX_EPOCH,
            uncommitted: 0,
            commits_only_here: 0,
        };
        let repository = Repository {
            root: "/code/app".into(),
            worktrees: vec![
                worktree("/code/app"),
                worktree("/code/app/.worktrees/fix"),
                worktree("/code/app-wt/feature"),
            ],
            ..Repository::default()
        };
        for (picked, worktree) in [
            ("/code/app/src", "/code/app"),
            ("/code/app/.worktrees/fix/src", "/code/app/.worktrees/fix"),
            ("/code/app-wt/feature", "/code/app-wt/feature"),
            ("/elsewhere", "/code/app"),
        ] {
            let found = repository.worktree_containing(Path::new(picked));
            assert_eq!(found, Path::new(worktree), "{picked}");
        }
    }

    #[test]
    fn new_work_on_the_base_starts_from_its_newest_copy() {
        let at =
            |seconds| std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(seconds);
        let branch = |name: &str, seconds| Branch {
            name: name.to_string().into(),
            last_commit: at(seconds),
            upstream: None,
        };
        let remote = |remote, seconds| RemoteBranch::new(remote, "main", at(seconds));
        let repository = Repository {
            branches: vec![branch("main", 20), branch("dev", 10)],
            remote_branches: vec![
                remote("origin", 30),
                remote("fork", 40),
                remote("team/mirror", 50),
            ],
            ..Repository::default()
        };
        let start = |name, remote| repository.base_start(name, remote);
        assert_eq!(start("main", None).as_deref(), Some("origin/main"));
        assert_eq!(start("main", Some("fork")).as_deref(), Some("fork/main"));
        assert_eq!(
            start("main", Some("team/mirror")).as_deref(),
            Some("team/mirror/main")
        );
        assert_eq!(start("dev", None).as_deref(), Some("dev"));
        assert_eq!(start("gone", None), None);
    }

    #[test]
    fn a_new_worktree_goes_beside_the_repository_unless_told_where() {
        let repository = Repository {
            root: "/code/app".into(),
            ..Repository::default()
        };
        assert_eq!(
            repository.worktree_folder("fix/crash", None),
            Path::new("/code/app-worktrees/fix-crash")
        );
        assert_eq!(
            repository.worktree_folder("fix/crash", Some(Path::new("/worktrees"))),
            Path::new("/worktrees/fix-crash")
        );
    }
}

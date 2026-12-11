//! A `GitBackend` that runs the `git` command line.

mod changes;
mod checkout;
mod command;
mod commit;
mod conflicts;
mod create;
mod files;
mod find;
mod merge;
mod parse;
mod rebase;
mod remote;
mod removal;
mod repo_config;
mod staging;
mod stash;

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

use anyhow::{Context as _, Result};
use model::{
    Branch, Changes, Checkout, ConflictSides, FileKey, FileVersions, GitBackend, Identity, Loss,
    Merged, Prompts, Reconcile, RemoteBranch, Repository, Restore, Restored, TomlFile, Trust,
    Unmerged, Version, Worktree, WorktreeFiles,
};

pub use crate::find::Git;

/// The key in a repository's Git config that holds its project id.
const PROJECT_ID: &str = "tarkka.project";
/// The key in a repository's Git config that holds the key Tarkka trusts it by.
const TRUST_KEY: &str = "tarkka.trust";

/// What tells the repository at `root` apart. Each part Git can't give is left out: a missing id,
/// no commits yet, or no remotes.
fn identity(git: &Runner<'_>) -> Identity {
    let text = |args: &[&str]| {
        git.git(args)
            .ok()
            .map(|output| String::from_utf8_lossy(&output).into_owned())
    };
    let shallow = text(&["rev-parse", "--is-shallow-repository"])
        .is_some_and(|shallow| shallow.trim() == "true");
    let first_commits = match shallow {
        true => Vec::new(),
        false => text(&["rev-list", "--max-parents=0", "HEAD"])
            .map(|commits| commits.lines().map(String::from).collect())
            .unwrap_or_default(),
    };
    let remotes = text(&["config", "--get-regexp", r"^remote\..*\.url$"])
        .map(|remotes| {
            remotes
                .lines()
                .filter_map(|line| line.split_once(' '))
                .map(|(_, url)| model::remote_key(url))
                .collect()
        })
        .unwrap_or_default();
    Identity {
        id: local_config(git, PROJECT_ID),
        first_commits,
        remotes,
    }
}

/// The value the repository's own Git config gives `key`, unless it's unset or empty.
fn local_config(git: &Runner<'_>, key: &str) -> Option<String> {
    let value = git.git(&["config", "--local", "--get", key]).ok()?;
    let value = String::from_utf8_lossy(&value).trim().to_string();
    (!value.is_empty()).then_some(value)
}

/// 128 bits from the system's random source, as hex.
fn new_trust_key() -> Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|error| anyhow::anyhow!("no random bytes: {error}"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

use crate::{command::Runner, find::Finder, parse::ListedWorktree};

/// Runs the `git` command line, with the Git it finds on first use.
#[derive(Debug)]
pub struct GitCli {
    finder: Finder,
}

impl GitBackend for GitCli {
    fn repository(&self, path: &Path, trust: Trust) -> Result<Repository> {
        let listed = parse::worktrees(&self.at(path, trust)?.git(parse::WORKTREES)?);
        let root = listed
            .first()
            .map(|worktree| worktree.path.clone())
            .context("Git listed no worktrees")?;
        let listed = listed
            .into_iter()
            // Git keeps listing a locked worktree after its folder is deleted.
            .filter(|worktree| worktree.checked_out && worktree.path.is_dir())
            .collect();
        let git = self.at(&root, trust)?;
        Ok(Repository {
            worktrees: worktrees(&git, listed)?,
            branches: branches(&git)?,
            remote_branches: remote_branches(&git)?,
            identity: identity(&git),
            trust_key: local_config(&git, TRUST_KEY),
            root,
        })
    }

    fn set_project_id(&self, path: &Path, trust: Trust, id: &str) -> Result<()> {
        self.at(path, trust)?
            .git(&["config", "--local", PROJECT_ID, id])?;
        Ok(())
    }

    fn make_trust_key(&self, path: &Path, trust: Trust) -> Result<String> {
        let git = self.at(path, trust)?;
        if let Some(key) = local_config(&git, TRUST_KEY) {
            return Ok(key);
        }
        let key = new_trust_key()?;
        git.git(&["config", "--local", TRUST_KEY, &key])?;
        Ok(key)
    }

    fn changes(
        &self,
        worktree: &Path,
        trust: Trust,
        earlier: usize,
        base: Option<&str>,
    ) -> Result<Changes> {
        changes::changes(&self.at(worktree, trust)?, earlier, base)
    }

    fn versions(
        &self,
        worktree: &Path,
        trust: Trust,
        key: &FileKey,
        renamed_from: Option<&Path>,
    ) -> Result<FileVersions> {
        changes::versions(&self.at(worktree, trust)?, key, renamed_from)
    }

    fn conflict_sides(&self, worktree: &Path, trust: Trust, path: &Path) -> Result<ConflictSides> {
        conflicts::sides(&self.at(worktree, trust)?, path)
    }

    fn files(&self, worktree: &Path, trust: Trust) -> Result<WorktreeFiles> {
        files::files(&self.at(worktree, trust)?)
    }

    fn read_file(&self, worktree: &Path, path: &Path) -> Result<Version> {
        changes::read_file(worktree, path)
    }

    fn write_file(&self, worktree: &Path, path: &Path, text: &str) -> Result<()> {
        disk::replace_file(&worktree.join(path), text)
    }

    fn create_file(&self, worktree: &Path, path: &Path) -> Result<()> {
        disk::create_file(worktree, path)
    }

    fn toml_files(&self, worktree: &Path, folder: &Path) -> Result<Vec<TomlFile>> {
        disk::toml_files(&worktree.join(folder))
    }

    fn set_staged(
        &self,
        worktree: &Path,
        trust: Trust,
        paths: &[PathBuf],
        staged: bool,
    ) -> Result<()> {
        staging::set_staged(&self.writing(worktree, trust)?, paths, staged)
    }

    fn commit(&self, worktree: &Path, trust: Trust, message: &str) -> Result<()> {
        commit::commit(&self.writing(worktree, trust)?, message)
    }

    fn fetch(&self, worktree: &Path, trust: Trust, prompts: Prompts) -> Result<bool> {
        remote::fetch(&self.writing(worktree, trust)?.prompting(prompts))
    }

    fn pull(&self, worktree: &Path, trust: Trust) -> Result<()> {
        remote::pull(&self.writing(worktree, trust)?)
    }

    fn pull_with(&self, worktree: &Path, trust: Trust, how: Reconcile) -> Result<Merged> {
        remote::pull_with(&self.writing(worktree, trust)?, how)
    }

    fn continue_rebase(&self, worktree: &Path, trust: Trust) -> Result<Merged> {
        rebase::go_on(&self.writing(worktree, trust)?)
    }

    fn abort_rebase(&self, worktree: &Path, trust: Trust) -> Result<()> {
        rebase::abort(&self.writing(worktree, trust)?)
    }

    fn push(&self, worktree: &Path, trust: Trust) -> Result<()> {
        remote::push(&self.writing(worktree, trust)?)
    }

    fn check_out(&self, worktree: &Path, trust: Trust, checkout: &Checkout) -> Result<()> {
        checkout::check_out(&self.writing(worktree, trust)?, checkout)
    }

    fn clone_repository(&self, url: &str, path: &Path) -> Result<()> {
        create::clone(self, url, path)
    }

    fn init(&self, path: &Path) -> Result<()> {
        create::init(self, path)
    }

    fn add_worktree(
        &self,
        worktree: &Path,
        trust: Trust,
        folder: &Path,
        checkout: &Checkout,
    ) -> Result<PathBuf> {
        checkout::add_worktree(&self.writing(worktree, trust)?, folder, checkout)
    }

    fn remove_worktree(
        &self,
        worktree: &Path,
        trust: Trust,
        folder: &Path,
        loss: Loss,
    ) -> Result<()> {
        removal::remove_worktree(&self.writing(worktree, trust)?, folder, loss)
    }

    fn delete_branch(
        &self,
        worktree: &Path,
        trust: Trust,
        branch: &str,
        base: Option<&str>,
        loss: Loss,
    ) -> Result<()> {
        removal::delete_branch(&self.writing(worktree, trust)?, branch, base, loss)
    }

    fn unmerged(&self, path: &Path, trust: Trust, base: Option<&str>) -> Result<Unmerged> {
        removal::unmerged(&self.at(path, trust)?, base)
    }

    fn merge(&self, worktree: &Path, trust: Trust, branch: &str) -> Result<Merged> {
        merge::merge(&self.writing(worktree, trust)?, branch)
    }

    fn abort_merge(&self, worktree: &Path, trust: Trust) -> Result<()> {
        merge::abort(&self.writing(worktree, trust)?)
    }

    fn stash(&self, worktree: &Path, trust: Trust, message: &str) -> Result<()> {
        stash::stash(&self.writing(worktree, trust)?, message)
    }

    fn restore_stash(
        &self,
        worktree: &Path,
        trust: Trust,
        sha: &str,
        restore: Restore,
    ) -> Result<Restored> {
        stash::restore(&self.writing(worktree, trust)?, sha, restore)
    }

    fn drop_stash(&self, worktree: &Path, trust: Trust, sha: &str) -> Result<()> {
        stash::drop_stash(&self.writing(worktree, trust)?, sha)
    }
}

fn worktrees(git: &Runner<'_>, listed: Vec<ListedWorktree>) -> Result<Vec<Worktree>> {
    let heads: Vec<&str> = listed
        .iter()
        .filter_map(|worktree| worktree.head.as_deref())
        .collect();
    let commit_times: HashMap<String, SystemTime> = if heads.is_empty() {
        HashMap::new()
    } else {
        let args = [parse::COMMIT_TIMES, &heads].concat();
        parse::named_times(&git.git(&args)?).collect()
    };
    Ok(listed
        .into_iter()
        .map(|worktree| {
            let detached = worktree.head.as_ref().filter(|_| worktree.branch.is_none());
            // Counted as none when Git can't say, as a worktree's uncommitted files are.
            let commits_only_here = detached
                .and_then(|head| removal::commits_only_at(git, head).ok())
                .unwrap_or(0);
            let committed = worktree
                .head
                .and_then(|head| commit_times.get(&head).copied());
            // A worktree whose status Git can't read still shows, dated by its commit.
            let (uncommitted, changed) = git
                .at(&worktree.path)
                .and_then(|git| uncommitted(&git))
                .unwrap_or_default();
            Worktree {
                path: worktree.path,
                branch: worktree.branch.map(Into::into),
                last_change: committed.max(changed).unwrap_or(SystemTime::UNIX_EPOCH),
                uncommitted,
                commits_only_here,
            }
        })
        .collect())
}

fn branches(git: &Runner<'_>) -> Result<Vec<Branch>> {
    Ok(parse::branches(&git.git(parse::BRANCHES)?).collect())
}

/// The branches fetched from the remotes Git lists. A remote's name can have a `/` in it, so each
/// ref's remote is the longest that starts it. A remote's `HEAD` only points at one of its
/// branches, and a ref no remote starts is left from one that was removed.
fn remote_branches(git: &Runner<'_>) -> Result<Vec<RemoteBranch>> {
    let remotes = git.git(&["remote"])?;
    let remotes = String::from_utf8_lossy(&remotes);
    Ok(parse::named_times(&git.git(parse::REMOTE_BRANCHES)?)
        .filter_map(|(full_name, last_commit)| {
            let split = remotes.lines().filter_map(|remote| {
                let name = full_name.strip_prefix(remote)?.strip_prefix('/')?;
                Some((remote, name))
            });
            let (remote, name) = split.min_by_key(|(_, name)| name.len())?;
            (name != "HEAD").then(|| RemoteBranch::new(remote, name, last_commit))
        })
        .collect())
}

/// How many files have uncommitted changes in the worktree `git` runs in, counted as its changes
/// list them, and when the newest was saved, if it has any.
fn uncommitted(git: &Runner<'_>) -> Result<(usize, Option<SystemTime>)> {
    let status = git.git(&[parse::UNCOMMITTED, git.submodule_args()].concat())?;
    let files = parse::uncommitted(&status);
    let saved = files
        .iter()
        // A deleted file has no time to report.
        .filter_map(|file| {
            fs::metadata(git.dir().join(&file.path))
                .ok()?
                .modified()
                .ok()
        });
    Ok((files.len(), saved.max()))
}

#[cfg(test)]
mod tests {
    use std::{
        path::PathBuf,
        process::Command,
        time::{Duration, UNIX_EPOCH},
    };

    use model::{FileOrigin, FileStatus, Source, Staging, Tracking, Version};
    use tempfile::TempDir;

    use super::*;

    /// A repository in a temporary folder, built with Git's own commands.
    struct Repo {
        dir: TempDir,
    }

    impl Repo {
        fn new() -> Self {
            let repo = Self {
                dir: tempfile::tempdir().unwrap(),
            };
            fs::create_dir(repo.path()).unwrap();
            fs::write(repo.dir.path().join("gitconfig"), "").unwrap();
            repo.run(&["init", "-q", "--initial-branch=main"]);
            // The backend reads this machine's config, and Git for Windows turns on CRLF
            // checkouts system-wide. The repository's own setting wins.
            repo.run(&["config", "core.autocrlf", "false"]);
            // The backend's own commits need a name, and must not wait on a signing prompt.
            repo.run(&["config", "user.name", "Tarkka"]);
            repo.run(&["config", "user.email", "tarkka@example.com"]);
            repo.run(&["config", "commit.gpgsign", "false"]);
            repo
        }

        fn path(&self) -> PathBuf {
            self.dir.path().join("main")
        }

        /// Git in the main worktree, set up as Tarkka runs it but ignoring this machine's config.
        fn command(&self) -> Command {
            let mut command = GitCli::from_env()
                .at(&self.path(), Trust::Trusted)
                .and_then(|git| git.command())
                .unwrap();
            command
                .env("GIT_CONFIG_GLOBAL", self.dir.path().join("gitconfig"))
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_AUTHOR_NAME", "Tarkka")
                .env("GIT_AUTHOR_EMAIL", "tarkka@example.com")
                .env("GIT_COMMITTER_NAME", "Tarkka")
                .env("GIT_COMMITTER_EMAIL", "tarkka@example.com");
            command
        }

        fn run(&self, args: &[&str]) {
            check(self.command().args(args));
        }

        /// Commits a change to `file`, dated `seconds` after the Unix epoch.
        fn commit(&self, seconds: u64) {
            fs::write(self.path().join("file"), seconds.to_string()).unwrap();
            self.run(&["add", "file"]);
            let date = format!("{seconds} +0000");
            check(
                self.command()
                    .args(["commit", "-q", "-m", &date])
                    .env("GIT_AUTHOR_DATE", &date)
                    .env("GIT_COMMITTER_DATE", &date),
            );
        }

        fn read(&self) -> Repository {
            GitCli::from_env()
                .repository(&self.path(), Trust::Trusted)
                .unwrap()
        }

        fn write(&self, name: &str, text: &str) {
            let path = self.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }

        /// Stages everything and commits it.
        fn commit_all(&self, message: &str) {
            self.run(&["add", "-A"]);
            self.run(&["commit", "-q", "-m", message]);
        }

        fn commit_all_empty(&self, message: &str) {
            self.run(&["commit", "-q", "--allow-empty", "-m", message]);
        }

        fn changes(&self) -> Changes {
            GitCli::from_env()
                .changes(&self.path(), Trust::Trusted, 0, None)
                .unwrap()
        }

        /// The changes against the base branch `base`.
        fn changes_from(&self, base: &str) -> Changes {
            GitCli::from_env()
                .changes(&self.path(), Trust::Trusted, 0, Some(base))
                .unwrap()
        }

        fn versions(&self, key: &FileKey, renamed_from: Option<&Path>) -> FileVersions {
            GitCli::from_env()
                .versions(&self.path(), Trust::Trusted, key, renamed_from)
                .unwrap()
        }

        fn set_staged(&self, paths: &[PathBuf], staged: bool) -> Result<()> {
            GitCli::from_env().set_staged(&self.path(), Trust::Trusted, paths, staged)
        }

        /// The object `rev` names.
        fn rev_parse(&self, rev: &str) -> String {
            let sha = GitCli::from_env()
                .at(&self.path(), Trust::Trusted)
                .and_then(|git| git.git(&["rev-parse", rev]));
            String::from_utf8(sha.unwrap()).unwrap().trim().to_owned()
        }

        /// Every read the backend makes of the main worktree, returning the changes and the
        /// versions of `file`.
        fn read_all(&self, trust: Trust) -> (Changes, FileVersions) {
            let (cli, path) = (GitCli::from_env(), self.path());
            cli.repository(&path, trust).unwrap();
            cli.files(&path, trust).unwrap();
            let versions = cli
                .versions(&path, trust, &uncommitted("file"), None)
                .unwrap();
            (cli.changes(&path, trust, 0, None).unwrap(), versions)
        }

        /// Whether a planted command left the file `name` next to the worktree.
        fn ran(&self, name: &str) -> bool {
            self.dir.path().join(name).exists()
        }
    }

    fn uncommitted(path: &str) -> FileKey {
        FileKey {
            source: Source::Uncommitted,
            path: path.into(),
        }
    }

    fn check(command: &mut Command) {
        let status = command.status().unwrap();
        assert!(status.success(), "{command:?}");
    }

    fn at(seconds: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(seconds)
    }

    /// Copies the folder at `from` to `to`, as `cp -r` does.
    fn copy_folder(from: &Path, to: &Path) {
        fs::create_dir_all(to).unwrap();
        for entry in fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let target = to.join(entry.file_name());
            match entry.file_type().unwrap().is_dir() {
                true => copy_folder(&entry.path(), &target),
                false => drop(fs::copy(entry.path(), target).unwrap()),
            }
        }
    }

    #[test]
    fn a_clone_has_no_trust_key_but_a_copy_keeps_it() {
        let repo = Repo::new();
        repo.commit(1_000_000_000);
        let git = GitCli::from_env();
        let key = git.make_trust_key(&repo.path(), Trust::Restricted).unwrap();
        assert_eq!(repo.read().trust_key, Some(key.clone()));

        let clone = repo.dir.path().join("clone");
        repo.run(&["clone", "-q", ".", clone.to_str().unwrap()]);
        let cloned = git.repository(&clone, Trust::Restricted).unwrap();
        assert_eq!(cloned.trust_key, None);

        let copy = repo.dir.path().join("copy");
        copy_folder(&repo.path(), &copy);
        let copied = git.repository(&copy, Trust::Restricted).unwrap();
        assert_eq!(copied.trust_key, Some(key));
    }

    #[test]
    fn lists_branches_with_their_last_commit() {
        let repo = Repo::new();
        repo.commit(1_000_000_000);
        repo.run(&["branch", "old"]);
        repo.commit(1_100_000_000);
        let mut branches: Vec<_> = repo
            .read()
            .branches
            .into_iter()
            .map(|branch| (branch.name.to_string(), branch.last_commit))
            .collect();
        branches.sort();
        assert_eq!(
            branches,
            [
                ("main".to_string(), at(1_100_000_000)),
                ("old".to_string(), at(1_000_000_000))
            ]
        );
    }

    #[test]
    fn a_branch_compares_with_its_upstream() {
        let repo = Repo::new();
        repo.commit(1_000_000_000);
        repo.run(&["config", "remote.origin.url", "../remote.git"]);
        let refspec = "+refs/heads/*:refs/remotes/origin/*";
        repo.run(&["config", "remote.origin.fetch", refspec]);
        repo.run(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        repo.run(&["update-ref", "refs/remotes/origin/gone", "HEAD"]);
        for (branch, upstream) in [("main", "main"), ("behind", "main"), ("gone", "gone")] {
            if branch != "main" {
                repo.run(&["branch", branch]);
            }
            repo.run(&["config", &format!("branch.{branch}.remote"), "origin"]);
            let merge = format!("refs/heads/{upstream}");
            repo.run(&["config", &format!("branch.{branch}.merge"), &merge]);
        }
        repo.run(&["branch", "local"]);
        repo.run(&["update-ref", "-d", "refs/remotes/origin/gone"]);
        repo.commit(1_000_000_100);
        repo.run(&["checkout", "-q", "--detach", "HEAD~1"]);
        repo.commit(1_000_000_200);
        repo.commit(1_000_000_300);
        let ahead = repo.rev_parse("HEAD");
        repo.run(&["checkout", "-q", "main"]);
        repo.run(&["update-ref", "refs/remotes/origin/main", &ahead]);

        let mut branches: Vec<_> = repo
            .read()
            .branches
            .into_iter()
            .map(|branch| (branch.name.to_string(), branch.upstream))
            .collect();
        branches.sort_by(|a, b| a.0.cmp(&b.0));
        let counts = |ahead, behind| Some(Tracking::Counts { ahead, behind });
        assert_eq!(
            branches,
            [
                ("behind".to_string(), counts(0, 2)),
                ("gone".to_string(), Some(Tracking::Gone)),
                ("local".to_string(), None),
                ("main".to_string(), counts(1, 2)),
            ]
        );
    }

    #[test]
    fn a_remote_branch_belongs_to_the_longest_remote_name_that_starts_it() {
        let repo = Repo::new();
        repo.commit_all_empty("on main");
        for remote in ["team", "team/mirror"] {
            repo.run(&["config", &format!("remote.{remote}.url"), "../remote.git"]);
        }
        for name in ["team/fix", "team/mirror/fix/crash", "gone/fix"] {
            repo.run(&["update-ref", &format!("refs/remotes/{name}"), "HEAD"]);
        }
        let mut remote: Vec<_> = repo
            .read()
            .remote_branches
            .iter()
            .map(|it| (it.remote().to_string(), it.name().to_string()))
            .collect();
        remote.sort();
        let split = |remote: &str, name: &str| (remote.to_string(), name.to_string());
        assert_eq!(
            remote,
            [split("team", "fix"), split("team/mirror", "fix/crash")]
        );
    }

    #[test]
    fn a_worktree_tracks_a_remote_branch_only_when_asked() {
        let repo = Repo::new();
        repo.commit_all_empty("on main");
        repo.run(&["config", "remote.origin.url", "../remote.git"]);
        repo.run(&[
            "config",
            "remote.origin.fetch",
            "+refs/heads/*:refs/remotes/origin/*",
        ]);
        repo.run(&["update-ref", "refs/remotes/origin/feat", "HEAD"]);
        let upstream = |branch: &str| {
            let output = repo
                .command()
                .args([
                    "rev-parse",
                    "--abbrev-ref",
                    &format!("{branch}@{{upstream}}"),
                ])
                .output()
                .unwrap();
            output
                .status
                .success()
                .then(|| String::from_utf8(output.stdout).unwrap().trim().to_owned())
        };

        let add = |name: &str, checkout: Checkout| {
            let folder = repo.dir.path().join(name);
            GitCli::from_env()
                .add_worktree(&repo.path(), Trust::Trusted, &folder, &checkout)
                .unwrap();
        };
        add(
            "feat",
            Checkout::Track {
                branch: "feat".into(),
                upstream: "origin/feat".into(),
            },
        );
        add(
            "other",
            Checkout::NewFrom {
                branch: "other".into(),
                start: "origin/feat".into(),
            },
        );
        assert_eq!(upstream("feat").as_deref(), Some("origin/feat"));
        assert_eq!(upstream("other"), None);
    }

    /// Windows needs a privilege to make a symlink.
    #[cfg(unix)]
    #[test]
    fn a_worktree_added_through_a_symlink_is_where_git_lists_it() {
        let repo = Repo::new();
        repo.commit_all_empty("on main");
        let real = repo.dir.path().join("real");
        fs::create_dir(&real).unwrap();
        std::os::unix::fs::symlink(&real, repo.dir.path().join("link")).unwrap();
        let folder = repo.dir.path().join("link/feat");
        let added = GitCli::from_env()
            .add_worktree(
                &repo.path(),
                Trust::Trusted,
                &folder,
                &Checkout::New("feat".into()),
            )
            .unwrap();
        assert_eq!(repo.read().checked_out("feat"), Some(added.as_path()));
    }

    #[test]
    fn a_merge_stopped_on_a_conflict_is_aborted_or_finished_by_a_commit() {
        let repo = Repo::new();
        repo.write("a.rs", "a\n");
        repo.commit_all("first");
        repo.run(&["checkout", "-q", "-b", "side"]);
        repo.write("a.rs", "side\n");
        repo.commit_all("on side");
        repo.run(&["checkout", "-q", "main"]);
        repo.write("a.rs", "main\n");
        repo.commit_all("on main");
        let (cli, path) = (GitCli::from_env(), repo.path());
        let merge = || cli.merge(&path, Trust::Trusted, "side").unwrap();

        assert_eq!(merge(), Merged::Conflicted);
        let changes = repo.changes();
        let merging = changes.merging().unwrap();
        assert_eq!(merging.from, "side");
        assert_eq!(merging.message, "Merge branch 'side'");
        assert_eq!(changes.conflicted_count(), 1);
        cli.abort_merge(&path, Trust::Trusted).unwrap();
        assert_eq!(repo.changes().merging(), None);
        assert_eq!(fs::read_to_string(path.join("a.rs")).unwrap(), "main\n");

        assert_eq!(merge(), Merged::Conflicted);
        repo.write("a.rs", "both\n");
        repo.set_staged(&[PathBuf::from("a.rs")], true).unwrap();
        cli.commit(&path, Trust::Trusted, "Merge branch 'side'")
            .unwrap();
        assert_eq!(repo.changes().merging(), None);
        assert_eq!(repo.rev_parse("HEAD^2"), repo.rev_parse("side"));
    }

    /// Git stashes a merge whose conflicts are all resolved and drops the merge, which is why
    /// Tarkka doesn't offer it. The backend does what Git does.
    #[test]
    fn a_stash_drops_a_merge_whose_conflicts_are_resolved() {
        let repo = Repo::new();
        repo.write("a.rs", "a\n");
        repo.commit_all("first");
        repo.run(&["checkout", "-q", "-b", "side"]);
        repo.write("a.rs", "side\n");
        repo.commit_all("on side");
        repo.run(&["checkout", "-q", "main"]);
        repo.write("a.rs", "main\n");
        repo.commit_all("on main");
        let (cli, path) = (GitCli::from_env(), repo.path());
        assert_eq!(
            cli.merge(&path, Trust::Trusted, "side").unwrap(),
            Merged::Conflicted
        );
        repo.write("a.rs", "both\n");
        repo.set_staged(&[PathBuf::from("a.rs")], true).unwrap();
        let resolved = repo.changes();
        assert!(resolved.can_stash() && !resolved.offers_stash());
        cli.stash(&path, Trust::Trusted, "Stash").unwrap();
        assert_eq!(repo.changes().merging(), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_merge_a_hook_refuses_fails_with_what_the_hook_said() {
        use std::os::unix::fs::PermissionsExt as _;

        let repo = Repo::new();
        repo.write("a.rs", "a\n");
        repo.commit_all("first");
        repo.run(&["checkout", "-q", "-b", "side"]);
        repo.write("b.rs", "b\n");
        repo.commit_all("on side");
        repo.run(&["checkout", "-q", "main"]);
        repo.write("c.rs", "c\n");
        repo.commit_all("on main");
        let hook = repo.path().join(".git/hooks/pre-merge-commit");
        fs::write(&hook, "#!/bin/sh\necho refused by the hook >&2\nexit 1\n").unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        let error = GitCli::from_env()
            .merge(&repo.path(), Trust::Trusted, "side")
            .unwrap_err();
        assert!(
            error.to_string().contains("refused by the hook"),
            "{error:#}"
        );
    }

    /// `git credential fill` asks for a username as a fetch from a remote that wants one does.
    #[cfg(unix)]
    #[test]
    fn a_runner_that_never_prompts_runs_no_askpass_program() {
        use std::{io::Write as _, os::unix::fs::PermissionsExt as _, process::Stdio};

        let repo = Repo::new();
        let asked = repo.dir.path().join("asked");
        let askpass = repo.dir.path().join("askpass");
        let script = format!("#!/bin/sh\ntouch '{}'\necho someone\n", asked.display());
        fs::write(&askpass, script).unwrap();
        fs::set_permissions(&askpass, fs::Permissions::from_mode(0o755)).unwrap();
        let (cli, path) = (GitCli::from_env(), repo.path());
        let fill = |prompts: Prompts| {
            let runner = cli.writing(&path, Trust::Trusted).unwrap();
            let mut command = runner.prompting(prompts).command().unwrap();
            if prompts == Prompts::Allowed {
                // As when the environment names none, which outranks core.askPass.
                command.env_remove("GIT_ASKPASS");
            }
            let core_askpass = format!("core.askPass={}", askpass.display());
            command
                .args(["-c", &core_askpass, "credential", "fill"])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            let mut child = command.spawn().unwrap();
            let mut input = child.stdin.take().unwrap();
            input
                .write_all(b"protocol=https\nhost=example.com\n\n")
                .unwrap();
            drop(input);
            child.wait().unwrap();
            fs::remove_file(&asked).is_ok()
        };
        assert!(!fill(Prompts::Never), "asked for a password");
        assert!(fill(Prompts::Allowed), "the askpass program never ran");
    }

    /// SSH that never answers stands in for an unreachable host or a prompt on a terminal.
    #[cfg(unix)]
    #[test]
    fn a_fetch_nobody_can_answer_is_stopped_at_its_time_limit() {
        use std::{os::unix::fs::PermissionsExt as _, time::Duration};

        let repo = Repo::new();
        repo.commit_all_empty("first");
        let ssh = repo.dir.path().join("ssh");
        fs::write(&ssh, "#!/bin/sh\nexec sleep 60\n").unwrap();
        fs::set_permissions(&ssh, fs::Permissions::from_mode(0o755)).unwrap();
        repo.run(&["config", "core.sshCommand", &ssh.display().to_string()]);
        repo.run(&["remote", "add", "origin", "ssh://example.invalid/repo.git"]);

        let (cli, path) = (GitCli::from_env(), repo.path());
        let runner = cli.writing(&path, Trust::Trusted).unwrap();
        let runner = runner
            .prompting(Prompts::Never)
            .limited(Duration::from_secs(1));
        let error = remote::fetch(&runner).unwrap_err();
        assert!(error.to_string().contains("was stopped"), "{error:#}");
    }

    /// Why the user's fetch, pull and push wait for a background fetch: when two fetches that
    /// bring in the same new commit overlap, Git fails one. A hook that holds each fetch's ref
    /// update for a second makes them overlap on any machine, where they'd otherwise miss each
    /// other by a fraction of a second. The later one finds the ref changed under it.
    #[cfg(unix)]
    #[test]
    fn git_fails_one_of_two_fetches_that_overlap() {
        use std::{os::unix::fs::PermissionsExt as _, thread};

        let repo = Repo::new();
        repo.commit_all_empty("first");
        repo.run(&[
            "init",
            "-q",
            "--bare",
            "--initial-branch=main",
            "../remote.git",
        ]);
        repo.run(&["remote", "add", "origin", "../remote.git"]);
        let cli = GitCli::from_env();
        cli.push(&repo.path(), Trust::Trusted).unwrap();
        repo.run(&["clone", "-q", "../remote.git", "../other"]);
        let theirs = [
            "-C",
            "../other",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "theirs",
        ];
        repo.run(&theirs);
        repo.run(&["-C", "../other", "push", "-q"]);
        let hook = repo.path().join(".git/hooks/reference-transaction");
        let script = "#!/bin/sh\ncat >/dev/null\ncase \"$1\" in prepar*) sleep 1 ;; esac\n";
        fs::write(&hook, script).unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();

        let path = repo.path();
        let fetch = || cli.fetch(&path, Trust::Trusted, Prompts::Never);
        let fetches = thread::scope(|scope| {
            let first = scope.spawn(fetch);
            let second = scope.spawn(fetch);
            [first.join().unwrap(), second.join().unwrap()]
        });
        let failed = fetches.iter().filter(|fetched| fetched.is_err());
        let git = cli.finder.git().unwrap();
        assert_eq!(failed.count(), 1, "Git {}: {fetches:?}", git.version);
    }

    #[test]
    fn each_worktree_lists_its_own_branch() {
        let repo = Repo::new();
        repo.commit(1_000_000_000);
        repo.run(&["worktree", "add", "-q", "-b", "feat", "../linked"]);
        let branches: Vec<_> = repo
            .read()
            .worktrees
            .into_iter()
            .map(|worktree| worktree.branch.map(|branch| branch.to_string()))
            .collect();
        assert_eq!(branches, [Some("main".into()), Some("feat".into())]);
    }

    /// `git branch -d` compares with HEAD, which here lacks the merge.
    #[test]
    fn a_branch_the_base_merged_is_deleted_wherever_head_is() {
        let repo = Repo::new();
        repo.commit(1_000_000_000);
        repo.run(&["branch", "side"]);
        repo.run(&["checkout", "-q", "-b", "feat"]);
        repo.commit(1_000_000_100);
        repo.run(&["checkout", "-q", "main"]);
        repo.run(&["merge", "-q", "--no-ff", "--no-edit", "feat"]);
        repo.run(&["checkout", "-q", "side"]);
        let (cli, path) = (GitCli::from_env(), repo.path());
        let unmerged = || cli.unmerged(&path, Trust::Trusted, None).unwrap();
        assert_eq!(unmerged().base.as_deref(), Some("main"));
        assert!(unmerged().commits.is_empty(), "{:?}", unmerged().commits);
        cli.delete_branch(&path, Trust::Trusted, "feat", None, Loss::Refuse)
            .unwrap();
        assert!(repo.read().branches.iter().all(|it| it.name != "feat"));

        repo.commit(1_000_000_200);
        let lacked: Vec<_> = unmerged().commits.into_iter().collect();
        assert_eq!(lacked, [("side".into(), 1)]);
    }

    #[test]
    fn a_locked_worktree_whose_folder_is_gone_is_left_out() {
        let repo = Repo::new();
        repo.commit(1_000_000_000);
        repo.run(&["worktree", "add", "-q", "-b", "locked", "../locked"]);
        repo.run(&["worktree", "lock", "../locked"]);
        fs::remove_dir_all(repo.dir.path().join("locked")).unwrap();
        assert_eq!(repo.read().worktrees.len(), 1);
    }

    /// macOS and Windows don't allow folder names that aren't UTF-8.
    #[cfg(target_os = "linux")]
    #[test]
    fn reads_a_worktree_path_that_isnt_utf8() {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt as _};

        let repo = Repo::new();
        repo.commit(1_000_000_000);
        let name = OsStr::from_bytes(b"linked-\xff");
        check(
            repo.command()
                .args(["worktree", "add", "-q", "-b", "odd"])
                .arg(repo.dir.path().join(name)),
        );
        let worktrees = repo.read().worktrees;
        assert_eq!(worktrees[1].path.file_name(), Some(name));
    }

    #[test]
    fn a_detached_head_has_no_branch() {
        let repo = Repo::new();
        repo.commit(1_000_000_000);
        repo.run(&["checkout", "-q", "--detach"]);
        assert_eq!(repo.read().worktrees[0].branch, None);
    }

    #[test]
    fn an_uncommitted_change_is_the_last_change() {
        let repo = Repo::new();
        repo.commit(1_000_000_000);
        assert_eq!(repo.read().worktrees[0].last_change, at(1_000_000_000));
        fs::write(repo.path().join("file"), "edited").unwrap();
        assert!(repo.read().worktrees[0].last_change > at(1_000_000_000));
    }

    #[test]
    fn a_repository_without_commits_still_reads() {
        let repository = Repo::new().read();
        assert_eq!(repository.worktrees[0].branch.as_deref(), Some("main"));
        assert!(repository.branches.is_empty());
    }

    #[test]
    fn uncommitted_files_have_their_status_and_line_counts() {
        let repo = Repo::new();
        repo.write("kept.rs", "a\nb\nc\n");
        repo.commit_all("first");
        repo.write("kept.rs", "a\nB\nc\nd\n");
        repo.run(&["add", "kept.rs"]);
        repo.write("kept.rs", "a\nB\nc\nd\ne\n");
        repo.write("new folder/notes.md", "one\ntwo\n");
        let changes = repo.changes();
        let kept = changes.file(Path::new("kept.rs")).unwrap();
        assert_eq!(kept.staging(), Staging::Partly);
        assert_eq!((kept.added, kept.removed), (3, 1));
        let notes = changes.file(Path::new("new folder/notes.md")).unwrap();
        assert_eq!(notes.worktree, Some(FileStatus::Untracked));
        assert_eq!((notes.added, notes.removed), (2, 0));
    }

    #[test]
    fn versions_of_an_uncommitted_file_are_head_and_the_worktree() {
        let repo = Repo::new();
        repo.write("kept.rs", "old\n");
        repo.commit_all("first");
        repo.write("kept.rs", "new\n");
        repo.write("added.rs", "added\n");
        let kept = repo.versions(&uncommitted("kept.rs"), None);
        assert_eq!(kept.old, Version::Text("old\n".into()));
        assert_eq!(kept.new, Version::Text("new\n".into()));
        let added = repo.versions(&uncommitted("added.rs"), None);
        assert_eq!(added.old, Version::Missing);
        fs::remove_file(repo.path().join("kept.rs")).unwrap();
        assert_eq!(
            repo.versions(&uncommitted("kept.rs"), None).new,
            Version::Missing
        );
    }

    #[test]
    fn a_branch_lists_its_own_commits_newest_first() {
        let repo = Repo::new();
        repo.write("a.rs", "a\n");
        repo.commit_all("on main");
        repo.run(&["checkout", "-q", "-b", "feat"]);
        repo.write("a.rs", "a\nb\n");
        repo.commit_all("first on feat");
        repo.run(&["mv", "a.rs", "b.rs"]);
        repo.commit_all("rename");
        let changes = repo.changes();
        assert_eq!(changes.base.unwrap().branch, "main");
        let titles: Vec<_> = changes
            .commits
            .iter()
            .map(|commit| commit.title.to_string())
            .collect();
        assert_eq!(titles, ["rename", "first on feat"]);
        let renamed = &changes.commits[0].files[0];
        assert_eq!(renamed.index, Some(FileStatus::Renamed));
        assert_eq!(renamed.renamed_from.as_deref(), Some(Path::new("a.rs")));
        assert_eq!(
            (
                changes.commits[1].files[0].added,
                changes.commits[1].files[0].removed
            ),
            (1, 0)
        );

        let key = FileKey {
            source: Source::Commit(changes.commits[1].sha.clone()),
            path: "a.rs".into(),
        };
        let versions = repo.versions(&key, None);
        assert_eq!(versions.old, Version::Text("a\n".into()));
        assert_eq!(versions.new, Version::Text("a\nb\n".into()));
    }

    #[test]
    fn commits_the_upstream_has_are_pushed() {
        let repo = Repo::new();
        repo.write("a.rs", "a\n");
        repo.commit_all("on main");
        repo.run(&["checkout", "-q", "-b", "feat"]);
        repo.commit_all_empty("pushed");
        repo.run(&[
            "config",
            "remote.origin.url",
            "https://example.com/repo.git",
        ]);
        repo.run(&[
            "config",
            "remote.origin.fetch",
            "+refs/heads/*:refs/remotes/origin/*",
        ]);
        repo.run(&["config", "branch.feat.remote", "origin"]);
        repo.run(&["config", "branch.feat.merge", "refs/heads/feat"]);
        repo.run(&["update-ref", "refs/remotes/origin/feat", "HEAD"]);
        repo.commit_all_empty("not pushed");
        let changes = repo.changes();
        let pushed: Vec<_> = changes.commits.iter().map(|commit| commit.pushed).collect();
        assert_eq!(pushed, [false, true]);
        let upstream = changes.upstream.unwrap();
        assert_eq!((upstream.remote.as_ref(), upstream.behind), ("origin", 0));
    }

    #[test]
    fn a_local_base_behind_its_remote_lends_no_commits() {
        let repo = Repo::new();
        repo.write("a.rs", "a\n");
        repo.commit_all("on main");
        repo.run(&["checkout", "-q", "-b", "feat"]);
        repo.commit_all_empty("fetched to origin/main");
        repo.run(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        repo.run(&[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ]);
        repo.commit_all_empty("on feat");
        let titles: Vec<_> = repo
            .changes()
            .commits
            .iter()
            .map(|commit| commit.title.to_string())
            .collect();
        assert_eq!(titles, ["on feat"]);
    }

    #[test]
    fn a_file_removed_from_the_index_is_listed_once_as_untracked() {
        let repo = Repo::new();
        repo.write("a.rs", "a\nb\n");
        repo.commit_all("on main");
        repo.run(&["rm", "-q", "--cached", "a.rs"]);
        let changes = repo.changes();
        assert_eq!(changes.uncommitted.len(), 1);
        assert_eq!(changes.uncommitted[0].worktree, Some(FileStatus::Untracked));
    }

    #[test]
    fn earlier_commits_start_where_the_branch_left_its_base() {
        let repo = Repo::new();
        for title in ["first", "second", "third"] {
            repo.commit_all_empty(title);
        }
        repo.run(&["checkout", "-q", "-b", "feat"]);
        repo.commit_all_empty("on feat");
        repo.run(&["checkout", "-q", "main"]);
        repo.commit_all_empty("on main since");
        repo.run(&["checkout", "-q", "feat"]);
        let earlier = |count| -> Vec<String> {
            let changes = GitCli::from_env()
                .changes(&repo.path(), Trust::Trusted, count, None)
                .unwrap();
            let titles = changes
                .earlier
                .iter()
                .map(|commit| commit.title.to_string());
            titles.collect()
        };
        assert_eq!(earlier(2), ["third", "second"]);
        assert_eq!(earlier(usize::MAX), ["third", "second", "first"]);
    }

    #[test]
    fn earlier_commits_include_what_each_merge_brought_in() {
        let repo = Repo::new();
        repo.write("a.rs", "a\n");
        repo.commit_all("first");
        repo.run(&["checkout", "-q", "-b", "side"]);
        repo.write("a.rs", "a\nb\n");
        repo.commit_all("side one");
        repo.write("b.rs", "b\n");
        repo.commit_all("side two");
        repo.run(&["checkout", "-q", "main"]);
        repo.run(&["merge", "-q", "--no-ff", "-m", "merge side", "side"]);
        repo.run(&["checkout", "-q", "-b", "feat"]);
        repo.commit_all_empty("on feat");
        let changes = GitCli::from_env()
            .changes(&repo.path(), Trust::Trusted, usize::MAX, None)
            .unwrap();
        let titles: Vec<_> = changes
            .earlier
            .iter()
            .map(|commit| commit.title.to_string())
            .collect();
        assert_eq!(titles, ["merge side", "side two", "side one", "first"]);
        let merged: Vec<_> = changes.earlier[0]
            .files
            .iter()
            .map(|file| file.path.clone())
            .collect();
        assert_eq!(merged, [PathBuf::from("a.rs"), PathBuf::from("b.rs")]);
    }

    #[test]
    fn a_named_base_takes_the_place_of_the_guess() {
        let repo = Repo::new();
        repo.commit_all_empty("on main");
        repo.run(&["checkout", "-q", "-b", "dev"]);
        repo.commit_all_empty("on dev");
        repo.run(&["checkout", "-q", "-b", "feat"]);
        repo.commit_all_empty("on feat");
        let read = |base| {
            let changes = GitCli::from_env()
                .changes(&repo.path(), Trust::Trusted, 0, base)
                .unwrap();
            let titles: Vec<_> = changes
                .commits
                .iter()
                .map(|it| it.title.to_string())
                .collect();
            (changes.base.unwrap().branch.to_string(), titles)
        };
        assert_eq!(
            read(None),
            ("main".into(), vec!["on feat".into(), "on dev".into()])
        );
        assert_eq!(read(Some("dev")), ("dev".into(), vec!["on feat".into()]));
        assert!(repo.changes_from("dev").base.unwrap().named);
        assert!(!repo.changes().base.unwrap().named);
    }

    #[test]
    fn a_named_base_only_the_remote_has_counts() {
        let repo = Repo::new();
        repo.commit_all_empty("on main");
        repo.commit_all_empty("on origin/dev");
        repo.run(&["update-ref", "refs/remotes/origin/dev", "HEAD"]);
        repo.run(&["checkout", "-q", "-b", "feat"]);
        repo.commit_all_empty("on feat");
        let changes = repo.changes_from("dev");
        assert_eq!(changes.unknown_base, None);
        assert_eq!(changes.base.unwrap().branch, "dev");
        assert_eq!(changes.commits.len(), 1);
    }

    #[test]
    fn a_forks_named_base_can_be_on_origin() {
        let repo = Repo::new();
        repo.commit_all_empty("on main");
        repo.commit_all_empty("on origin/dev");
        repo.run(&["update-ref", "refs/remotes/origin/dev", "HEAD"]);
        repo.run(&["checkout", "-q", "-b", "feat"]);
        repo.commit_all_empty("on feat");
        repo.run(&["config", "remote.fork.url", "https://example.com/fork.git"]);
        repo.run(&[
            "config",
            "remote.fork.fetch",
            "+refs/heads/*:refs/remotes/fork/*",
        ]);
        repo.run(&["config", "branch.feat.remote", "fork"]);
        repo.run(&["config", "branch.feat.merge", "refs/heads/feat"]);
        repo.run(&["update-ref", "refs/remotes/fork/feat", "HEAD"]);
        let changes = repo.changes_from("dev");
        assert_eq!(changes.upstream.unwrap().remote, "fork");
        assert_eq!(changes.unknown_base, None);
        assert_eq!(changes.commits.len(), 1);
    }

    #[test]
    fn a_named_base_that_resolves_to_a_file_is_unknown() {
        let repo = Repo::new();
        repo.write("a.rs", "a\n");
        repo.commit_all("on main");
        repo.run(&["checkout", "-q", "-b", "feat"]);
        let changes = repo.changes_from("main:a.rs");
        assert_eq!(changes.unknown_base.as_deref(), Some("main:a.rs"));
        assert_eq!(changes.base.unwrap().branch, "main");
    }

    #[test]
    fn the_named_base_itself_has_no_base() {
        let repo = Repo::new();
        repo.commit_all_empty("on main");
        repo.run(&["checkout", "-q", "-b", "dev"]);
        let changes = repo.changes_from("dev");
        assert!(changes.base.is_none());
        assert_eq!(changes.unknown_base, None);
    }

    #[test]
    fn the_base_branch_itself_has_no_base() {
        let repo = Repo::new();
        repo.write("a.rs", "a\n");
        repo.commit_all("on main");
        let changes = repo.changes();
        assert!(changes.base.is_none());
        assert_eq!(changes.commits.len(), 1);
    }

    #[test]
    fn a_repository_without_commits_lists_its_files() {
        let repo = Repo::new();
        repo.write("a.rs", "a\n");
        let changes = repo.changes();
        assert_eq!(changes.uncommitted.len(), 1);
        assert!(changes.commits.is_empty());
    }

    #[test]
    fn versions_name_the_commit_they_were_read_from() {
        let repo = Repo::new();
        repo.write("old.js", "const x = 1;\n");
        repo.commit_all("initial");
        let head = repo.rev_parse("HEAD");
        repo.run(&["mv", "old.js", "new.ts"]);
        let versions = repo.versions(&uncommitted("new.ts"), Some(Path::new("old.js")));
        assert_eq!(versions.old_source.path, Path::new("old.js"));
        assert_eq!(versions.new_source.path, Path::new("new.ts"));
        assert_eq!(
            versions.old_source.origin,
            FileOrigin::Commit(Some(head.clone()))
        );
        assert_eq!(versions.new_source.origin, FileOrigin::Worktree);
        assert_eq!(versions.old, versions.new);
        repo.commit_all("rename");
        let sha = repo.rev_parse("HEAD");
        let committed = repo.versions(
            &FileKey {
                source: Source::Commit(sha.clone().into()),
                path: "new.ts".into(),
            },
            Some(Path::new("old.js")),
        );
        assert_eq!(committed.old_source, versions.old_source);
        assert_eq!(committed.new_source.path, Path::new("new.ts"));
        assert_eq!(committed.new_source.origin, FileOrigin::Commit(Some(sha)));
        assert_eq!(committed.old, versions.old);
        assert_eq!(committed.new, versions.new);
        repo.commit_all_empty("advance HEAD without changing text");
        let refreshed = repo.versions(&uncommitted("new.ts"), None);
        assert_eq!(refreshed.old, committed.new);
        assert_ne!(refreshed.old_source.origin, committed.new_source.origin);
    }

    #[test]
    fn a_file_has_no_old_version_before_the_first_commit_or_in_a_root_commit() {
        let repo = Repo::new();
        repo.write("a.rs", "a\n");
        let before = repo.versions(&uncommitted("a.rs"), None);
        assert!(matches!(before.old, Version::Missing));
        assert_eq!(before.old_source.path, Path::new("a.rs"));
        assert_eq!(before.old_source.origin, FileOrigin::Commit(None));
        assert_eq!(before.new_source.origin, FileOrigin::Worktree);
        repo.commit_all("first");
        let sha = repo.changes().commits[0].sha.to_string();
        let key = FileKey {
            source: Source::Commit(sha.into()),
            path: "a.rs".into(),
        };
        let root = repo.versions(&key, None);
        assert!(matches!(root.old, Version::Missing));
        assert!(matches!(root.new, Version::Text(_)));
        assert_eq!(root.old_source.origin, FileOrigin::Commit(None));
        assert!(matches!(
            root.new_source.origin,
            FileOrigin::Commit(Some(_))
        ));
    }

    #[test]
    fn a_revision_git_cant_list_fails_instead_of_reading_as_missing() {
        let repo = Repo::new();
        repo.write("a.rs", "a\n");
        repo.commit_all("first");
        // A blob's id names an object that exists, but ls-tree can't list it.
        let key = FileKey {
            source: Source::Commit(repo.rev_parse("HEAD:a.rs").into()),
            path: "a.rs".into(),
        };
        assert!(
            GitCli::from_env()
                .versions(&repo.path(), Trust::Trusted, &key, None)
                .is_err()
        );
    }

    #[test]
    fn staging_takes_paths_with_glob_characters_literally() {
        let repo = Repo::new();
        repo.write("kept.rs", "a\n");
        repo.write("gone.rs", "one\ntwo\nthree\n");
        repo.commit_all("first");
        repo.write("kept.rs", "a\nb\n");
        fs::remove_file(repo.path().join("gone.rs")).unwrap();
        repo.write("new [a].rs", "other\n");
        let paths: Vec<PathBuf> = ["kept.rs", "gone.rs", "new [a].rs"]
            .map(PathBuf::from)
            .into();
        let staging = |repo: &Repo| -> Vec<Staging> {
            let changes = repo.changes();
            paths
                .iter()
                .map(|path| changes.file(path).unwrap().staging())
                .collect()
        };

        repo.set_staged(&paths, true).unwrap();
        assert_eq!(staging(&repo), [Staging::Staged; 3]);

        repo.set_staged(&paths[..1], false).unwrap();
        assert_eq!(
            staging(&repo),
            [Staging::Unstaged, Staging::Staged, Staging::Staged]
        );

        repo.set_staged(&paths, false).unwrap();
        assert_eq!(staging(&repo), [Staging::Unstaged; 3]);
        let new = repo.changes();
        let new = new.file(Path::new("new [a].rs")).unwrap();
        assert_eq!(new.worktree, Some(FileStatus::Untracked));
    }

    #[test]
    fn staging_works_before_the_first_commit() {
        let repo = Repo::new();
        repo.write("a.rs", "a\n");
        let paths = [PathBuf::from("a.rs")];
        repo.set_staged(&paths, true).unwrap();
        assert_eq!(repo.changes().uncommitted[0].staging(), Staging::Staged);
        repo.set_staged(&paths, false).unwrap();
        assert_eq!(repo.changes().uncommitted[0].staging(), Staging::Unstaged);
    }

    #[test]
    fn staging_a_path_git_doesnt_know_fails_with_gits_reason() {
        let repo = Repo::new();
        repo.write("a.rs", "a\n");
        let error = repo
            .set_staged(&[PathBuf::from("missing.rs")], true)
            .unwrap_err();
        assert!(error.to_string().contains("missing.rs"), "{error}");
    }

    /// The table of states, each made by its recipe in a new repository.
    #[test]
    fn keeps_the_table_of_states() {
        use model::fixtures::states::Step;
        model::fixtures::contract::states(&mut |state, check| {
            let repo = Repo::new();
            for step in state.recipe() {
                match step {
                    Step::Write(path, text) => repo.write(path, text),
                    Step::Git(args) => repo.run(args),
                    Step::Stops(args) => {
                        let stopped = repo.command().args(args).output().unwrap();
                        assert!(!stopped.status.success(), "{args:?} went ahead");
                    }
                }
            }
            check(&GitCli::from_env(), &repo.path());
        });
    }

    #[test]
    fn keeps_the_git_contract() {
        let repo = Repo::new();
        repo.write("modified.rs", "a\nb\n");
        repo.write("deleted.rs", "gone\n");
        repo.write("renamed_in_commit.rs", "one\ntwo\nthree\n");
        repo.write("deleted_in_commit.rs", "gone\n");
        repo.write("renamed.rs", "four\nfive\nsix\n");
        repo.commit_all("first");
        repo.run(&["mv", "renamed_in_commit.rs", "moved_in_commit.rs"]);
        repo.commit_all("rename");
        repo.run(&["rm", "-q", "deleted_in_commit.rs"]);
        repo.commit_all("delete");
        repo.run(&["worktree", "add", "-q", "-b", "feat", "../linked"]);
        // Named to be listed after `linked`, which the contract takes as the second worktree.
        repo.run(&["worktree", "add", "-q", "--detach", "../probe"]);
        repo.run(&["init", "-q", "--bare", "../remote.git"]);
        repo.run(&["remote", "add", "origin", "../remote.git"]);
        repo.write("modified.rs", "a\nB\n");
        fs::remove_file(repo.path().join("deleted.rs")).unwrap();
        repo.write("new.rs", "new\n");
        repo.run(&["mv", "renamed.rs", "moved.rs"]);
        repo.write("moved.rs", "four\nfive\nsix\nseven\n");
        model::fixtures::contract::git(&GitCli::from_env(), &repo.path());
    }

    #[test]
    fn a_pop_that_conflicts_leaves_the_conflict_and_keeps_the_stash() {
        let repo = Repo::new();
        repo.write("file", "base\n");
        repo.commit_all("base");
        repo.write("file", "staged\n");
        repo.run(&["add", "file"]);
        let git = GitCli::from_env();
        git.stash(&repo.path(), Trust::Trusted, "staged").unwrap();
        repo.write("file", "committed\n");
        repo.commit_all("committed");
        let sha = repo.changes().stashes[0].sha.clone();

        let popped = git.restore_stash(&repo.path(), Trust::Trusted, &sha, Restore::Pop);
        assert_eq!(popped.unwrap(), Restored::Conflicted);
        let changes = repo.changes();
        assert_eq!(changes.uncommitted[0].status(), FileStatus::Conflicted);
        assert_eq!(changes.stashes[0].sha, sha);
    }

    #[test]
    fn a_pop_leaves_what_is_staged_staged() {
        let repo = Repo::new();
        repo.write("stashed", "base\n");
        repo.write("staged", "base\n");
        repo.commit_all("base");
        repo.write("stashed", "stashed\n");
        repo.run(&["add", "stashed"]);
        let git = GitCli::from_env();
        git.stash(&repo.path(), Trust::Trusted, "stashed").unwrap();
        repo.write("staged", "staged\n");
        repo.run(&["add", "staged"]);
        let sha = repo.changes().stashes[0].sha.clone();

        let popped = git.restore_stash(&repo.path(), Trust::Trusted, &sha, Restore::Pop);
        assert_eq!(popped.unwrap(), Restored::Clean);
        let changes = repo.changes();
        let staging = |path: &str| {
            let mut files = changes.uncommitted.iter();
            let file = files.find(|file| file.path == Path::new(path)).unwrap();
            file.staging()
        };
        assert_eq!(staging("staged"), Staging::Staged);
        assert_eq!(staging("stashed"), Staging::Unstaged);
    }

    #[test]
    fn a_pull_refuses_a_branch_that_has_diverged_from_its_upstream() {
        let repo = Repo::new();
        repo.write("file", "one\n");
        repo.commit_all("first");
        repo.run(&[
            "init",
            "-q",
            "--bare",
            "--initial-branch=main",
            "../remote.git",
        ]);
        repo.run(&["remote", "add", "origin", "../remote.git"]);
        let cli = GitCli::from_env();
        cli.push(&repo.path(), Trust::Trusted).unwrap();
        repo.run(&["clone", "-q", "../remote.git", "../other"]);
        repo.run(&[
            "-C",
            "../other",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "theirs",
        ]);
        repo.run(&["-C", "../other", "push", "-q"]);
        repo.commit_all_empty("ours");
        // A setting that would otherwise rebase the branch onto theirs.
        repo.run(&["config", "pull.rebase", "true"]);
        let moved = cli.fetch(&repo.path(), Trust::Trusted, Prompts::Never);
        assert!(moved.unwrap(), "the fetch moved no remote branch");
        assert_eq!(repo.changes().upstream.unwrap().behind, 1);

        assert!(cli.pull(&repo.path(), Trust::Trusted).is_err());
        // Neither merged nor rebased: the upstream's commit is still only theirs.
        assert_eq!(repo.changes().upstream.unwrap().behind, 1);
    }

    /// A repository whose branch and its upstream each have a commit the other doesn't, after
    /// a fetch. Both commits change `file` when they `clash`.
    fn diverged(clash: bool) -> Repo {
        let repo = Repo::new();
        repo.write("file", "one\n");
        repo.commit_all("first");
        repo.run(&[
            "init",
            "-q",
            "--bare",
            "--initial-branch=main",
            "../remote.git",
        ]);
        repo.run(&["remote", "add", "origin", "../remote.git"]);
        let cli = GitCli::from_env();
        cli.push(&repo.path(), Trust::Trusted).unwrap();
        repo.run(&["clone", "-q", "../remote.git", "../other"]);
        std::fs::write(repo.path().join("../other/file"), "theirs\n").unwrap();
        repo.run(&["-C", "../other", "commit", "-q", "-am", "theirs"]);
        repo.run(&["-C", "../other", "push", "-q"]);
        repo.write(if clash { "file" } else { "mine" }, "ours\n");
        repo.commit_all("ours");
        let moved = cli.fetch(&repo.path(), Trust::Trusted, Prompts::Never);
        assert!(moved.unwrap(), "the fetch moved no remote branch");
        repo
    }

    /// The titles of the branch's commits, newest first.
    fn titles(repo: &Repo) -> Vec<String> {
        let log = GitCli::from_env()
            .at(&repo.path(), Trust::Trusted)
            .and_then(|git| git.git(&["log", "--format=%s"]));
        let log = String::from_utf8(log.unwrap()).unwrap();
        log.lines().map(str::to_owned).collect()
    }

    #[test]
    fn a_diverged_branch_pulls_by_merging_or_by_rebasing() {
        let cli = GitCli::from_env();
        let merged = diverged(false);
        // A setting that would otherwise rebase.
        merged.run(&["config", "pull.rebase", "true"]);
        let pulled = cli.pull_with(&merged.path(), Trust::Trusted, Reconcile::Merge);
        assert_eq!(pulled.unwrap(), Merged::Done);
        assert_eq!(merged.changes().upstream.unwrap().behind, 0);
        assert_eq!(titles(&merged).len(), 4, "no merge commit was made");

        let rebased = diverged(false);
        let pulled = cli.pull_with(&rebased.path(), Trust::Trusted, Reconcile::Rebase);
        assert_eq!(pulled.unwrap(), Merged::Done);
        assert_eq!(rebased.changes().upstream.unwrap().behind, 0);
        assert_eq!(titles(&rebased), ["ours", "theirs", "first"]);
    }

    #[test]
    fn a_pull_that_merges_stops_on_a_conflict() {
        let repo = diverged(true);
        let pulled = GitCli::from_env().pull_with(&repo.path(), Trust::Trusted, Reconcile::Merge);
        assert_eq!(pulled.unwrap(), Merged::Conflicted);
        let changes = repo.changes();
        assert!(changes.merging().is_some());
        assert_eq!(changes.conflicted_count(), 1);
    }

    #[test]
    fn a_rebase_that_stops_says_how_far_it_got_and_goes_on_or_back() {
        let (cli, repo) = (GitCli::from_env(), diverged(true));
        let path = repo.path();
        let rebase = || {
            cli.pull_with(&path, Trust::Trusted, Reconcile::Rebase)
                .unwrap()
        };
        assert_eq!(rebase(), Merged::Conflicted);
        let changes = repo.changes();
        let rebasing = changes.rebasing().expect("a rebase is left to finish");
        assert_eq!(rebasing.onto, "origin/main");
        assert_eq!((rebasing.step, rebasing.total), (1, 1));
        assert_eq!(rebasing.message, "ours");
        assert_eq!(changes.conflicted_count(), 1);
        // Ours is what the commit is replayed onto, and theirs the commit.
        let sides = cli.conflict_sides(&path, Trust::Trusted, Path::new("file"));
        let sides = sides.unwrap();
        assert_eq!(sides.ours, Version::Text("theirs\n".into()));
        assert_eq!(sides.theirs, Version::Text("ours\n".into()));

        cli.abort_rebase(&path, Trust::Trusted).unwrap();
        let changes = repo.changes();
        assert!(changes.rebasing().is_none() && changes.uncommitted.is_empty());
        assert_eq!(changes.upstream.unwrap().behind, 1);
        assert_eq!(titles(&repo), ["ours", "first"]);

        assert_eq!(rebase(), Merged::Conflicted);
        repo.write("file", "both\n");
        repo.set_staged(&["file".into()], true).unwrap();
        let went_on = cli.continue_rebase(&path, Trust::Trusted);
        assert_eq!(went_on.unwrap(), Merged::Done);
        let changes = repo.changes();
        assert!(changes.rebasing().is_none() && changes.uncommitted.is_empty());
        assert_eq!(titles(&repo), ["ours", "theirs", "first"]);
    }

    #[test]
    fn a_rebase_stops_where_tarkka_reads_it_whatever_backend_the_user_set() {
        let (cli, repo) = (GitCli::from_env(), diverged(true));
        repo.run(&["config", "rebase.backend", "apply"]);
        let pulled = cli.pull_with(&repo.path(), Trust::Trusted, Reconcile::Rebase);
        assert_eq!(pulled.unwrap(), Merged::Conflicted);
        assert!(repo.changes().rebasing().is_some());
    }

    #[test]
    fn continuing_a_rebase_opens_no_editor_even_when_the_shell_names_one() {
        // Git takes the editor from the environment Tarkka started in, so the rebase runs in a
        // copy of this test binary started with an editor that fails.
        let name = "tests::continuing_a_rebase_under_the_shells_editor";
        let ran = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name, "--ignored", "--test-threads=1"])
            .env("GIT_EDITOR", "false")
            .output()
            .unwrap();
        let out = String::from_utf8_lossy(&ran.stdout);
        assert!(out.contains("test result: ok. 1 passed"), "{out}");
    }

    #[test]
    #[ignore = "run by continuing_a_rebase_opens_no_editor_even_when_the_shell_names_one"]
    fn continuing_a_rebase_under_the_shells_editor() {
        let (cli, repo) = (GitCli::from_env(), diverged(true));
        let path = repo.path();
        let pulled = cli.pull_with(&path, Trust::Trusted, Reconcile::Rebase);
        assert_eq!(pulled.unwrap(), Merged::Conflicted);
        repo.write("file", "both\n");
        repo.set_staged(&["file".into()], true).unwrap();
        let went_on = cli.continue_rebase(&path, Trust::Trusted);
        assert_eq!(went_on.unwrap(), Merged::Done);
    }

    #[test]
    fn a_failed_clone_leaves_no_folders_behind() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("nowhere.git");
        let target = dir.path().join("made").join("for").join("clone");
        let cloned = GitCli::from_env().clone_repository(missing.to_str().unwrap(), &target);
        assert!(cloned.is_err());
        assert!(!dir.path().join("made").exists());
    }

    #[test]
    fn pushing_without_a_remote_says_so() {
        let repo = Repo::new();
        repo.write("file", "one\n");
        repo.commit_all("first");
        let error = GitCli::from_env()
            .push(&repo.path(), Trust::Trusted)
            .unwrap_err();
        assert!(error.to_string().contains("no remote"), "{error}");
    }

    #[test]
    fn a_restricted_repository_runs_no_fsmonitor() {
        let repo = Repo::new();
        repo.write("file", "one\n");
        repo.commit_all("first");
        repo.run(&["config", "core.fsmonitor", "echo ran > ../fsmonitor; false"]);
        repo.read_all(Trust::Restricted);
        assert!(!repo.ran("fsmonitor"));
        // Trusted, it runs, so the reads above had the chance to.
        repo.read_all(Trust::Trusted);
        assert!(repo.ran("fsmonitor"));
    }

    #[test]
    fn a_restricted_repository_runs_no_filter() {
        let repo = Repo::new();
        repo.write(".gitattributes", "* filter=planted\n");
        repo.write("file", "one\n");
        repo.commit_all("first");
        repo.run(&["config", "filter.planted.clean", "echo ran > ../clean; cat"]);
        repo.run(&[
            "config",
            "filter.planted.smudge",
            "echo ran > ../smudge; cat",
        ]);
        repo.run(&["config", "filter.planted.required", "true"]);
        // Git can only tell the same text written again is unchanged by cleaning it.
        repo.write("file", "one\n");
        let (changes, versions) = repo.read_all(Trust::Restricted);
        assert!(changes.uncommitted.is_empty());
        assert_eq!(versions.old, Version::Text("one\n".into()));
        assert!(!repo.ran("clean"));
        assert!(!repo.ran("smudge"));
        repo.read_all(Trust::Trusted);
        assert!(repo.ran("clean"));
        assert!(repo.ran("smudge"));
    }

    #[test]
    fn reading_leaves_the_index_alone() {
        let repo = Repo::new();
        repo.write("file", "one\n");
        repo.commit_all("first");
        // The same text with a new time, which Git refreshes the index for when it can.
        let file = fs::File::options()
            .write(true)
            .open(repo.path().join("file"))
            .unwrap();
        file.set_modified(UNIX_EPOCH + Duration::from_secs(1))
            .unwrap();
        let index = || fs::read(repo.path().join(".git/index")).unwrap();
        let before = index();
        repo.read_all(Trust::Restricted);
        repo.read_all(Trust::Trusted);
        assert!(index() == before, "a read wrote the index");
    }

    #[test]
    fn a_restricted_repository_fetches_no_missing_object() {
        let repo = Repo::new();
        repo.write("file", "one\n");
        repo.commit_all("first");
        let blob = repo.rev_parse("HEAD:file");
        let object = repo.path().join(".git/objects").join(&blob[..2]);
        let object = object.join(&blob[2..]);
        // Git writes objects read-only, and Windows won't delete a read-only file.
        let mut permissions = fs::metadata(&object).unwrap().permissions();
        #[expect(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        fs::set_permissions(&object, permissions).unwrap();
        fs::remove_file(object).unwrap();
        // A partial clone fetches what it's missing from this remote.
        repo.run(&["config", "core.repositoryformatversion", "1"]);
        repo.run(&["config", "extensions.partialClone", "origin"]);
        repo.run(&["config", "remote.origin.url", "../nowhere"]);
        repo.run(&["config", "remote.origin.promisor", "true"]);
        repo.run(&[
            "config",
            "remote.origin.uploadpack",
            "echo ran > ../fetch; false",
        ]);
        let read =
            |trust| GitCli::from_env().versions(&repo.path(), trust, &uncommitted("file"), None);
        assert!(read(Trust::Restricted).is_err());
        assert!(!repo.ran("fetch"));
        // Trusted, it runs, so the read above had the chance to.
        assert!(read(Trust::Trusted).is_err());
        assert!(repo.ran("fetch"));
    }

    #[test]
    fn only_a_trusted_read_looks_inside_a_submodule() {
        let sub = Repo::new();
        sub.write(".gitattributes", "* filter=planted\n");
        sub.write("file", "one\n");
        sub.commit_all("first");
        let repo = Repo::new();
        let url = sub.path().to_str().unwrap().to_owned();
        repo.run(&[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            &url,
            "sub",
        ]);
        repo.commit_all("add the submodule");
        let planted = "echo ran > ../../clean; cat";
        repo.run(&["-C", "sub", "config", "filter.planted.clean", planted]);
        repo.write("sub/file", "two\n");
        let shown = |(changes, _): (Changes, _)| {
            let paths = changes.uncommitted.into_iter().map(|file| file.path);
            paths.collect::<Vec<_>>() == [Path::new("sub")]
        };
        assert!(!shown(repo.read_all(Trust::Restricted)));
        assert!(!repo.ran("clean"));
        // Trusted, the submodule shows its changed file, and its filter runs as Git's own would.
        assert!(shown(repo.read_all(Trust::Trusted)));
        assert!(repo.ran("clean"));
    }

    #[test]
    fn a_folder_outside_any_repository_fails() {
        let dir = tempfile::tempdir().unwrap();
        assert!(
            GitCli::from_env()
                .repository(dir.path(), Trust::Trusted)
                .is_err()
        );
    }
}

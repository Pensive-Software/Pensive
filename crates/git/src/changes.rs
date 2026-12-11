//! A worktree's uncommitted files, its branch's commits and the repository's stashes, and the two
//! versions of one file.

use std::{collections::HashSet, ffi::OsString, fs, io, path::Path};

use anyhow::{Context as _, Result};
use model::{
    Base, Changes, Commit, FileChange, FileKey, FileOrigin, FileSource, FileStatus, FileVersions,
    Source, Upstream, Version,
};

use crate::{command::Runner, merge, parse, stash};

/// The most commits listed from the branch, or from the base where the branch started, so a
/// long-lived branch still reads quickly.
const MAX_COMMITS: usize = 100;
/// An untracked file larger than this counts no lines, rather than being read to count them.
const MAX_COUNTED_BYTES: u64 = 4 * 1024 * 1024;

pub(crate) fn changes(
    cli: &Runner<'_>,
    earlier: usize,
    named_base: Option<&str>,
) -> Result<Changes> {
    let head = text(cli.git(&["rev-parse", "-q", "--verify", "HEAD"]).ok());
    let branch = text(cli.git(&["symbolic-ref", "-q", "--short", "HEAD"]).ok());
    let uncommitted = uncommitted(cli, head.is_some())?;
    let Some(head) = head else {
        // Before the first commit there's nothing to compare with.
        return Ok(Changes {
            uncommitted,
            ..Changes::default()
        });
    };
    let tracking = match &branch {
        Some(branch) => tracking(cli, branch)?,
        None => None,
    };
    let remote = tracking
        .as_ref()
        .map_or("origin", |tracking| tracking.remote.as_str());
    let named = named_base.and_then(|name| base_refs(cli, remote, name));
    let unknown_base = named_base.filter(|_| named.is_none()).map(Into::into);
    let was_named = named.is_some();
    let base = named
        .or_else(|| guessed_base(cli, remote))
        .filter(|(name, _)| branch.as_deref() != Some(name.as_str()));
    let unpushed: Option<HashSet<String>> = match &tracking {
        Some(tracking) => {
            let exclude = format!("^{}", tracking.reference);
            let listed = cli.git(&["rev-list", &head, &exclude, "--"])?;
            Some(lines(&listed).collect())
        }
        None => None,
    };
    let excluded = base.iter().flat_map(|(_, references)| references);
    let commits = log(
        cli,
        MAX_COMMITS,
        std::iter::once(head.clone()).chain(excluded.map(|reference| format!("^{reference}"))),
        |sha| {
            unpushed
                .as_ref()
                .is_some_and(|unpushed| !unpushed.contains(sha))
        },
    )?;
    let earlier = match &base {
        Some((_, references)) if earlier > 0 => {
            let mut merge_base = vec!["merge-base", head.as_str()];
            merge_base.extend(references.iter().map(String::as_str));
            // Unrelated histories have no commit in common, and so nothing earlier.
            match text(cli.git(&merge_base).ok()) {
                Some(start) => log(cli, earlier.min(MAX_COMMITS), [start], |_| true)?,
                None => Vec::new(),
            }
        }
        _ => Vec::new(),
    };
    Ok(Changes {
        base: base.map(|(branch, _)| Base {
            branch: branch.into(),
            named: was_named,
        }),
        upstream: tracking.map(|tracking| Upstream {
            remote: tracking.remote.into(),
            behind: tracking.behind,
        }),
        unknown_base,
        uncommitted,
        commits,
        earlier,
        in_progress: merge::in_progress(cli),
        stashes: stash::list(cli)?,
    })
}

/// Up to `count` commits in `range`, newest first, with `pushed` telling which the upstream has.
fn log(
    cli: &Runner<'_>,
    count: usize,
    range: impl IntoIterator<Item = String>,
    pushed: impl Fn(&str) -> bool,
) -> Result<Vec<Commit>> {
    let mut args: Vec<String> = parse::LOG.iter().map(|arg| arg.to_string()).collect();
    args.push(format!("--max-count={count}"));
    args.extend(range);
    args.push("--".to_owned());
    Ok(parse::log(&cli.git(&args)?)
        .into_iter()
        .map(|logged| Commit {
            pushed: pushed(&logged.sha),
            sha: logged.sha.into(),
            title: logged.title.into(),
            description: logged.description.map(Into::into),
            files: logged.files.into(),
        })
        .collect())
}

/// Each changed file with its line counts against HEAD, staged and unstaged together.
fn uncommitted(cli: &Runner<'_>, has_head: bool) -> Result<Vec<FileChange>> {
    let submodules = cli.submodule_args();
    let mut files = parse::uncommitted(&cli.git(&[parse::UNCOMMITTED, submodules].concat())?);
    // `git diff` against HEAD refreshes the index, writing it even in a restricted repository and
    // taking the lock the user's own Git needs, so it's `diff-index`, which only reads it. Before
    // the first commit only staged files can be compared, with nothing, and `diff --cached` never
    // looks at the worktree.
    let (command, against) = match has_head {
        true => ("diff-index", "HEAD"),
        false => ("diff", "--cached"),
    };
    let args = [&[command], parse::LINE_COUNTS, submodules, &[against, "--"]].concat();
    let counts = parse::line_counts(&cli.git(&args)?);
    for file in &mut files {
        (file.added, file.removed) = match counts.get(&file.path) {
            Some(&count)
                if file.index.is_some() || file.worktree != Some(FileStatus::Untracked) =>
            {
                count
            }
            _ => (untracked_lines(&cli.dir().join(&file.path)), 0),
        };
    }
    Ok(files)
}

/// The lines in a file Git doesn't track yet, all of them added.
fn untracked_lines(path: &Path) -> usize {
    let small = fs::metadata(path).is_ok_and(|metadata| metadata.len() <= MAX_COUNTED_BYTES);
    match small
        .then(|| fs::read(path).ok())
        .flatten()
        .map(Version::from_bytes)
    {
        Some(Version::Text(text)) => text.lines().count(),
        _ => 0,
    }
}

/// The remote branch `branch` tracks.
struct Tracking {
    remote: String,
    /// Its full ref, such as `refs/remotes/origin/main`.
    reference: String,
    behind: usize,
}

fn tracking(cli: &Runner<'_>, branch: &str) -> Result<Option<Tracking>> {
    let local = format!("refs/heads/{branch}");
    let listed = cli.git(&[
        "for-each-ref",
        "--format=%(upstream:remotename)%00%(upstream)",
        &local,
    ])?;
    let Some((remote, reference)) = lines(&listed)
        .next()
        .and_then(|line| {
            line.split_once('\0')
                .map(|(a, b)| (a.to_owned(), b.to_owned()))
        })
        .filter(|(_, reference)| !reference.is_empty())
    else {
        return Ok(None);
    };
    // The upstream is configured but hasn't been fetched yet.
    let Some(reference) = resolve(cli, &reference) else {
        return Ok(None);
    };
    let range = format!("HEAD..{reference}");
    let behind = text(Some(cli.git(&["rev-list", "--count", &range, "--"])?))
        .and_then(|count| count.parse().ok())
        .unwrap_or(0);
    Ok(Some(Tracking {
        remote,
        reference,
        behind,
    }))
}

/// The base branch every branch of the repository is compared with, as [`base_refs`] gives it
/// for a branch that tracks nothing: the one named `named` when the repository has it, or else
/// the guess.
pub(crate) fn repository_base(
    cli: &Runner<'_>,
    named: Option<&str>,
) -> Option<(String, Vec<String>)> {
    named
        .and_then(|name| base_refs(cli, "origin", name))
        .or_else(|| guessed_base(cli, "origin"))
}

/// The branch this one most likely started from, as [`base_refs`] gives it: the remote's default
/// branch, or failing that `main` or `master`.
fn guessed_base(cli: &Runner<'_>, remote: &str) -> Option<(String, Vec<String>)> {
    let remote_head = format!("refs/remotes/{remote}/HEAD");
    let default = text(cli.git(&["symbolic-ref", "-q", &remote_head]).ok()).and_then(|target| {
        Some(
            target
                .strip_prefix(&format!("refs/remotes/{remote}/"))?
                .to_owned(),
        )
    });
    let fallbacks = ["main", "master"].map(String::from);
    let fallbacks = fallbacks
        .into_iter()
        .filter(|name| Some(name) != default.as_ref());
    default
        .clone()
        .into_iter()
        .chain(fallbacks)
        .find_map(|name| base_refs(cli, remote, &name))
}

/// The base branch `name`, as its name and the refs whose commits aren't this branch's, when the
/// repository has it. Its refs on `remote` and on `origin` count, for a fork whose upstream is
/// `origin`, and so does the local one, since any may be behind the others.
fn base_refs(cli: &Runner<'_>, remote: &str, name: &str) -> Option<(String, Vec<String>)> {
    let mut references = vec![format!("refs/remotes/{remote}/{name}")];
    if remote != "origin" {
        references.push(format!("refs/remotes/origin/{name}"));
    }
    references.push(format!("refs/heads/{name}"));
    // A name such as `main:README` resolves too, to a file, so only a commit counts.
    references.retain(|reference| {
        let commit = format!("{reference}^{{commit}}");
        resolve(cli, &commit).is_some()
    });
    (!references.is_empty()).then(|| (name.to_owned(), references))
}

/// `reference` if it exists.
fn resolve(cli: &Runner<'_>, reference: &str) -> Option<String> {
    cli.git(&["rev-parse", "-q", "--verify", reference])
        .is_ok()
        .then(|| reference.to_owned())
}

pub(crate) fn versions(
    cli: &Runner<'_>,
    key: &FileKey,
    renamed_from: Option<&Path>,
) -> Result<FileVersions> {
    let old_path = renamed_from.unwrap_or(&key.path);
    let (old_revision, new_revision) = match &key.source {
        Source::Uncommitted => ("HEAD".to_owned(), None),
        Source::Commit(sha) => (format!("{sha}^"), Some(sha.as_ref())),
    };
    let (old, old_origin) = committed_version(cli, &old_revision, old_path)?;
    let (new, new_origin) = match new_revision {
        Some(revision) => committed_version(cli, revision, &key.path)?,
        None => (read_file(cli.dir(), &key.path)?, FileOrigin::Worktree),
    };
    Ok(FileVersions {
        old,
        new,
        old_source: FileSource {
            path: old_path.to_path_buf(),
            origin: old_origin,
        },
        new_source: FileSource {
            path: key.path.clone(),
            origin: new_origin,
        },
    })
}

fn committed_version(
    cli: &Runner<'_>,
    revision: &str,
    path: &Path,
) -> Result<(Version, FileOrigin)> {
    let resolved = match cli.git(&["rev-parse", "--verify", &format!("{revision}^{{commit}}")]) {
        Ok(output) => String::from_utf8(output)?.trim().to_owned(),
        Err(_) if resolve(cli, revision).is_none() => {
            return Ok((Version::Missing, FileOrigin::Commit(None)));
        }
        Err(error) => return Err(error),
    };
    let version = blob(cli, &resolved, path)?;
    Ok((version, FileOrigin::Commit(Some(resolved))))
}

/// The file at `path` in the worktree. A submodule or nested repository is a folder, with no text
/// of its own, so it's missing.
pub(crate) fn read_file(worktree: &Path, path: &Path) -> Result<Version> {
    let full = worktree.join(path);
    if full.is_dir() {
        return Ok(Version::Missing);
    }
    match fs::read(full) {
        Ok(bytes) => Ok(Version::from_bytes(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Version::Missing),
        Err(error) => Err(error).with_context(|| format!("couldn't read {}", path.display())),
    }
}

/// The file at `path` in commit `revision`, as checkout would write it, so its line endings
/// match the worktree's. A submodule there is a commit, not a file, so it's missing, and so is
/// every file in a revision that doesn't exist, such as HEAD before the first commit or the parent
/// of a root commit.
fn blob(cli: &Runner<'_>, revision: &str, path: &Path) -> Result<Version> {
    let listed = match cli.git(&[
        OsString::from("ls-tree"),
        "-z".into(),
        "--full-tree".into(),
        "--format=%(objecttype) %(objectname)".into(),
        revision.into(),
        "--".into(),
        path.into(),
    ]) {
        Ok(listed) => listed,
        Err(_) if resolve(cli, revision).is_none() => return Ok(Version::Missing),
        Err(error) => return Err(error),
    };
    // Nothing listed means the revision has no file at `path`.
    let entry = listed.split(|&byte| byte == 0).next().unwrap_or_default();
    let Some(id) = entry.strip_prefix(b"blob ") else {
        return Ok(Version::Missing);
    };
    object(cli, &String::from_utf8_lossy(id), path)
}

/// The blob `id` names, as checking it out at `path` would write it.
pub(crate) fn object(cli: &Runner<'_>, id: &str, path: &Path) -> Result<Version> {
    let mut path_arg = OsString::from("--path=");
    path_arg.push(path);
    let content = cli.git(&[
        OsString::from("cat-file"),
        "--filters".into(),
        path_arg,
        id.into(),
    ])?;
    Ok(Version::from_bytes(content))
}

/// The lines of a command's output.
pub(crate) fn lines(output: &[u8]) -> impl Iterator<Item = String> + '_ {
    output
        .split(|&byte| byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| String::from_utf8_lossy(line).into_owned())
}

/// The first line of a command's output, if it printed one.
fn text(output: Option<Vec<u8>>) -> Option<String> {
    lines(&output?).next()
}

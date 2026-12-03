//! A worktree's uncommitted files and its branch's commits, and the two versions of one file.

use std::{
    collections::HashSet,
    ffi::OsString,
    fs,
    io::{self, Write as _},
    path::Path,
};

use anyhow::{Context as _, Result};
use model::{
    Base, Changes, Commit, FileChange, FileKey, FileOrigin, FileSource, FileStatus, FileVersions,
    Source, Upstream, Version,
};

use crate::{GitCli, parse};

/// The most commits listed from the branch, or from the base where the branch started, so a
/// long-lived branch still reads quickly.
const MAX_COMMITS: usize = 100;
/// An untracked file larger than this counts no lines, rather than being read to count them.
const MAX_COUNTED_BYTES: u64 = 4 * 1024 * 1024;

pub(crate) fn changes(
    cli: &GitCli,
    worktree: &Path,
    earlier: usize,
    named_base: Option<&str>,
) -> Result<Changes> {
    let head = text(
        cli.git(worktree, &["rev-parse", "-q", "--verify", "HEAD"])
            .ok(),
    );
    let branch = text(
        cli.git(worktree, &["symbolic-ref", "-q", "--short", "HEAD"])
            .ok(),
    );
    let uncommitted = uncommitted(cli, worktree, head.is_some())?;
    let Some(head) = head else {
        // Before the first commit there's nothing to compare with.
        return Ok(Changes {
            uncommitted,
            ..Changes::default()
        });
    };
    let tracking = match &branch {
        Some(branch) => tracking(cli, worktree, branch)?,
        None => None,
    };
    let remote = tracking
        .as_ref()
        .map_or("origin", |tracking| tracking.remote.as_str());
    let named = named_base.and_then(|name| base_refs(cli, worktree, remote, name));
    let unknown_base = named_base.filter(|_| named.is_none()).map(Into::into);
    let was_named = named.is_some();
    let base = named
        .or_else(|| guessed_base(cli, worktree, remote))
        .filter(|(name, _)| branch.as_deref() != Some(name.as_str()));
    let unpushed: Option<HashSet<String>> = match &tracking {
        Some(tracking) => {
            let exclude = format!("^{}", tracking.reference);
            let listed = cli.git(worktree, &["rev-list", &head, &exclude, "--"])?;
            Some(lines(&listed).collect())
        }
        None => None,
    };
    let excluded = base.iter().flat_map(|(_, references)| references);
    let commits = log(
        cli,
        worktree,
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
            match text(cli.git(worktree, &merge_base).ok()) {
                Some(start) => log(cli, worktree, earlier.min(MAX_COMMITS), [start], |_| true)?,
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
    })
}

/// Up to `count` commits in `range`, newest first, with `pushed` telling which the upstream has.
fn log(
    cli: &GitCli,
    worktree: &Path,
    count: usize,
    range: impl IntoIterator<Item = String>,
    pushed: impl Fn(&str) -> bool,
) -> Result<Vec<Commit>> {
    let mut args: Vec<String> = parse::LOG.iter().map(|arg| arg.to_string()).collect();
    args.push(format!("--max-count={count}"));
    args.extend(range);
    args.push("--".to_owned());
    Ok(parse::log(&cli.git(worktree, &args)?)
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
fn uncommitted(cli: &GitCli, worktree: &Path, has_head: bool) -> Result<Vec<FileChange>> {
    let mut files = parse::uncommitted(&cli.git(worktree, parse::UNCOMMITTED)?);
    // Before the first commit only staged files can be compared, with nothing.
    let against = if has_head { "HEAD" } else { "--cached" };
    let counts =
        parse::line_counts(&cli.git(worktree, &[parse::LINE_COUNTS, &[against, "--"]].concat())?);
    for file in &mut files {
        (file.added, file.removed) = match counts.get(&file.path) {
            Some(&count)
                if file.index.is_some() || file.worktree != Some(FileStatus::Untracked) =>
            {
                count
            }
            _ => (untracked_lines(&worktree.join(&file.path)), 0),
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

fn tracking(cli: &GitCli, worktree: &Path, branch: &str) -> Result<Option<Tracking>> {
    let local = format!("refs/heads/{branch}");
    let listed = cli.git(
        worktree,
        &[
            "for-each-ref",
            "--format=%(upstream:remotename)%00%(upstream)",
            &local,
        ],
    )?;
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
    let Some(reference) = resolve(cli, worktree, &reference) else {
        return Ok(None);
    };
    let range = format!("HEAD..{reference}");
    let behind = text(Some(
        cli.git(worktree, &["rev-list", "--count", &range, "--"])?,
    ))
    .and_then(|count| count.parse().ok())
    .unwrap_or(0);
    Ok(Some(Tracking {
        remote,
        reference,
        behind,
    }))
}

/// The branch this one most likely started from, as [`base_refs`] gives it: the remote's default
/// branch, or failing that `main` or `master`.
fn guessed_base(cli: &GitCli, worktree: &Path, remote: &str) -> Option<(String, Vec<String>)> {
    let remote_head = format!("refs/remotes/{remote}/HEAD");
    let default = text(
        cli.git(worktree, &["symbolic-ref", "-q", &remote_head])
            .ok(),
    )
    .and_then(|target| {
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
        .find_map(|name| base_refs(cli, worktree, remote, &name))
}

/// The base branch `name`, as its name and the refs whose commits aren't this branch's, when the
/// repository has it. Its refs on `remote` and on `origin` count, for a fork whose upstream is
/// `origin`, and so does the local one, since any may be behind the others.
fn base_refs(
    cli: &GitCli,
    worktree: &Path,
    remote: &str,
    name: &str,
) -> Option<(String, Vec<String>)> {
    let mut references = vec![format!("refs/remotes/{remote}/{name}")];
    if remote != "origin" {
        references.push(format!("refs/remotes/origin/{name}"));
    }
    references.push(format!("refs/heads/{name}"));
    // A name such as `main:README` resolves too, to a file, so only a commit counts.
    references.retain(|reference| {
        let commit = format!("{reference}^{{commit}}");
        resolve(cli, worktree, &commit).is_some()
    });
    (!references.is_empty()).then(|| (name.to_owned(), references))
}

/// `reference` if it exists.
fn resolve(cli: &GitCli, worktree: &Path, reference: &str) -> Option<String> {
    cli.git(worktree, &["rev-parse", "-q", "--verify", reference])
        .is_ok()
        .then(|| reference.to_owned())
}

pub(crate) fn versions(
    cli: &GitCli,
    worktree: &Path,
    key: &FileKey,
    renamed_from: Option<&Path>,
) -> Result<FileVersions> {
    let old_path = renamed_from.unwrap_or(&key.path);
    let (old_revision, new_revision) = match &key.source {
        Source::Uncommitted => ("HEAD".to_owned(), None),
        Source::Commit(sha) => (format!("{sha}^"), Some(sha.as_ref())),
    };
    let (old, old_origin) = committed_version(cli, worktree, &old_revision, old_path)?;
    let (new, new_origin) = match new_revision {
        Some(revision) => committed_version(cli, worktree, revision, &key.path)?,
        None => (read_file(worktree, &key.path)?, FileOrigin::Worktree),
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
    cli: &GitCli,
    worktree: &Path,
    revision: &str,
    path: &Path,
) -> Result<(Version, FileOrigin)> {
    let resolved = match cli.git(
        worktree,
        &["rev-parse", "--verify", &format!("{revision}^{{commit}}")],
    ) {
        Ok(output) => String::from_utf8(output)?.trim().to_owned(),
        Err(_) if resolve(cli, worktree, revision).is_none() => {
            return Ok((Version::Missing, FileOrigin::Commit(None)));
        }
        Err(error) => return Err(error),
    };
    let version = blob(cli, worktree, &resolved, path)?;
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

/// Replaces the file in one step, so a crash never leaves half of it. A symlink's target is
/// replaced, so the link survives, and the file keeps its permissions. A file that's gone is
/// written as any new file is, with the default permissions.
pub(crate) fn write_file(worktree: &Path, path: &Path, text: &str) -> Result<()> {
    let link = worktree.join(path);
    let target = fs::canonicalize(&link).unwrap_or(link);
    let Ok(metadata) = fs::metadata(&target) else {
        fs::write(&target, text)?;
        return Ok(());
    };
    let folder = target
        .parent()
        .with_context(|| format!("{} has no folder", target.display()))?;
    let mut temporary = tempfile::NamedTempFile::new_in(folder)?;
    temporary.write_all(text.as_bytes())?;
    temporary
        .as_file()
        .set_permissions(metadata.permissions())?;
    temporary.as_file().sync_all()?;
    temporary.persist(&target)?;
    Ok(())
}

/// The file at `path` in commit `revision`, as checkout would write it, so its line endings
/// match the worktree's. A submodule there is a commit, not a file, so it's missing, and so is
/// every file in a revision that doesn't exist, such as HEAD before the first commit or the parent
/// of a root commit.
fn blob(cli: &GitCli, worktree: &Path, revision: &str, path: &Path) -> Result<Version> {
    let listed = match cli.git(
        worktree,
        &[
            OsString::from("ls-tree"),
            "-z".into(),
            "--full-tree".into(),
            "--format=%(objecttype) %(objectname)".into(),
            revision.into(),
            "--".into(),
            path.into(),
        ],
    ) {
        Ok(listed) => listed,
        Err(_) if resolve(cli, worktree, revision).is_none() => return Ok(Version::Missing),
        Err(error) => return Err(error),
    };
    // Nothing listed means the revision has no file at `path`.
    let entry = listed.split(|&byte| byte == 0).next().unwrap_or_default();
    let Some(id) = entry.strip_prefix(b"blob ") else {
        return Ok(Version::Missing);
    };
    let id = OsString::from(String::from_utf8_lossy(id).into_owned());
    let mut path_arg = OsString::from("--path=");
    path_arg.push(path);
    let content = cli.git(
        worktree,
        &[OsString::from("cat-file"), "--filters".into(), path_arg, id],
    )?;
    Ok(Version::from_bytes(content))
}

/// The lines of a command's output.
fn lines(output: &[u8]) -> impl Iterator<Item = String> + '_ {
    output
        .split(|&byte| byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| String::from_utf8_lossy(line).into_owned())
}

/// The first line of a command's output, if it printed one.
fn text(output: Option<Vec<u8>>) -> Option<String> {
    lines(&output?).next()
}

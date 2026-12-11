//! Checks that a backend keeps the promises its trait makes, so the real backend's tests and the
//! fake's run the same ones.

use std::{
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use futures::{StreamExt, executor::block_on};
use text::{Rope, SourceId, SourceStamp, TextSnapshot};

use gpui::SharedString;

use crate::{
    Changes, Checkout, ConfigBackend, FileChange, FileEvent, FileKey, FileOrigin, FileStatus,
    FileVersions, GitBackend, InProgress, LanguageServerBackend, Loss, Merged, Prompts,
    RecentBackend, RecentProject, Restore, Restored, SessionFile, Source, Staging, Started,
    TokenRole, TomlFile, Tracking, Trust, Version, WorktreeFiles,
};
use Trust::{Restricted, Trusted};

use super::states::{self, Outcome, State};

/// Checks `backend` on the main worktree at `worktree`, whose repository must also have a linked
/// worktree. A worktree on a detached head is checked when there is one. Its uncommitted files must include a modified, a new and a deleted file, and its
/// branch's commits must rename a file and delete one. An uncommitted rename is checked when there
/// is one. Its repository needs a remote to push to. The checks write a file, change what's
/// staged, stash, commit, push, create and switch branches, add worktrees beside the repository
/// and remove them, delete branches, and merge, aborting a merge left to finish.
pub fn git(backend: &dyn GitBackend, worktree: &Path) {
    lists_the_main_worktree_first(backend, worktree);
    every_worktree_reads_the_project_id(backend, worktree);
    a_trust_key_is_made_once_and_kept(backend, worktree);
    a_written_file_reads_back(backend, worktree);
    uncommitted_versions_match_the_files(backend, worktree);
    commit_versions_match_the_changes(backend, worktree);
    earlier_commits_stop_at_the_count(backend, worktree);
    a_base_the_repository_lacks_is_reported_and_guessed(backend, worktree);
    a_restricted_repository_is_only_read(backend, worktree);
    staging_shows_in_the_changes(backend, worktree);
    files_are_what_is_on_disk(backend, worktree);
    stashed_work_comes_back_as_it_was(backend, worktree);
    a_discarded_file_is_as_committed_until_its_stash_is_popped(backend, worktree);
    committing_takes_what_is_staged(backend, worktree);
    the_newest_commit_is_amended_and_undone(backend, worktree);
    the_upstream_has_every_commit_after_a_push(backend, worktree);
    a_new_branch_is_checked_out_and_switched_back_from(backend, worktree);
    a_worktree_is_added_with_its_branch(backend, worktree);
    a_worktree_and_a_branch_go_unless_work_would_be_lost(backend, worktree);
    a_merge_left_to_finish_is_aborted_and_a_merge_of_nothing_new_is_done(backend, worktree);
    a_clone_and_a_new_repository_open_where_they_were_made(backend, worktree);
    // Last, as the files they write stay.
    a_created_file_is_untracked_and_empty(backend, worktree);
    a_committed_new_file_leaves_the_uncommitted_files(backend, worktree);
    a_stash_sets_a_created_file_aside_and_brings_it_back(backend, worktree);
    a_folder_lists_its_toml_files_as_last_written(backend, worktree);
}

/// Checks every cell of the table in [`states`]. `set_up` makes a backend with a worktree in the
/// state given, then calls back with them, once for each action, so each starts afresh. A write
/// must go ahead exactly when the table says Git allows it, and a refused one must leave the
/// worktree as it was. Where `Changes` has a rule for the action, it must agree with the table.
pub fn states(set_up: &mut dyn FnMut(State, &mut Check)) {
    for (state, outcomes) in states::TABLE {
        for (action, outcome) in states::ACTIONS.into_iter().zip(outcomes) {
            set_up(state, &mut |backend, worktree| {
                a_write_goes_ahead_as_the_table_says(backend, worktree, state, action, outcome);
            });
        }
    }
}

fn a_write_goes_ahead_as_the_table_says(
    backend: &dyn GitBackend,
    worktree: &Path,
    state: State,
    action: states::Action,
    outcome: Outcome,
) {
    let at = format!("{action:?} in {state:?}");
    let changes = backend.changes(worktree, Trusted, 0, None).unwrap();
    let repository = backend.repository(worktree, Trusted).unwrap();
    let (files, merging) = state.reads_as();
    let read: Vec<_> = (changes.uncommitted.iter())
        .map(|file| (file.path.to_str().unwrap(), file.status(), file.staging()))
        .collect();
    assert_eq!(read, files, "{state:?} reads as another state");
    assert_eq!(changes.merging().is_some(), merging, "{state:?}'s merge");
    let detached = repository.worktrees[0].branch.is_none();
    assert_eq!(detached, state == State::Detached, "{state:?}'s branch");

    let allowed = outcome != Outcome::Refused;
    if let Some(rule) = action.rule() {
        assert_eq!(rule(&changes), allowed, "{at}: the rule disagrees with Git");
    }
    if let Some(offered) = action.offered() {
        let expected = outcome == Outcome::Allowed;
        assert_eq!(offered(&changes), expected, "{at}: Tarkka's offer");
    }
    let before = Snapshot::of(backend, worktree, Trusted);
    match action.run(backend, worktree, &changes, &repository) {
        Ok(()) => assert!(allowed, "{at} went ahead, though Git refuses it"),
        Err(error) => {
            assert!(!allowed, "{at} was refused, though Git allows it: {error}");
            let after = Snapshot::of(backend, worktree, Trusted);
            assert_eq!(after, before, "{at} was refused, but changed the worktree");
        }
    }
}

/// Checks a backend with a worktree in it.
pub type Check<'a> = dyn FnMut(&dyn GitBackend, &Path) + 'a;

/// What a refused write must leave as it was: the repository's worktrees and branches, and the
/// worktree's changes and files.
#[derive(Debug, PartialEq)]
struct Snapshot {
    worktrees: Vec<(PathBuf, Option<SharedString>)>,
    branches: Vec<SharedString>,
    remote_branches: Vec<String>,
    uncommitted: Vec<(PathBuf, FileStatus, Staging, Version)>,
    commits: Vec<SharedString>,
    in_progress: Option<InProgress>,
    stashes: Vec<SharedString>,
    files: WorktreeFiles,
}

impl Snapshot {
    fn of(backend: &dyn GitBackend, worktree: &Path, trust: Trust) -> Self {
        let repository = backend.repository(worktree, trust).unwrap();
        let changes = backend.changes(worktree, trust, 0, None).unwrap();
        let uncommitted = changes.uncommitted.iter().map(|file| {
            let text = backend.read_file(worktree, &file.path).unwrap();
            (file.path.clone(), file.status(), file.staging(), text)
        });
        let shas = |commits: Vec<crate::Commit>| commits.into_iter().map(|it| it.sha).collect();
        Self {
            worktrees: (repository.worktrees.iter())
                .map(|it| (it.path.clone(), it.branch.clone()))
                .collect(),
            branches: repository.branches.into_iter().map(|it| it.name).collect(),
            remote_branches: (repository.remote_branches.iter())
                .map(|it| it.full_name().to_string())
                .collect(),
            uncommitted: uncommitted.collect(),
            commits: shas(changes.commits),
            in_progress: changes.in_progress,
            stashes: changes.stashes.into_iter().map(|it| it.sha).collect(),
            files: backend.files(worktree, trust).unwrap(),
        }
    }
}

/// Checks `backend` before anything is stored in it. For `ConfigFolder` that's a folder that
/// doesn't exist yet. The checks write `settings.toml`, `trusted.toml` and a theme.
pub fn config(backend: &dyn ConfigBackend) {
    nothing_stored_reads_as_empty(backend);
    written_settings_read_back(backend);
    written_trust_reads_back(backend);
    opening_settings_never_changes_them(backend);
    a_written_theme_reads_back_and_is_never_replaced(backend);
    a_project_file_is_replaced_by_each_write(backend);
}

/// Checks `backend` before anything is written to it, remembering projects at `roots`, which
/// must exist, since a project whose root is gone reads as forgotten.
pub fn recent(backend: &dyn RecentBackend, roots: [&Path; 2]) {
    assert_eq!(backend.read().unwrap(), []);
    let remembered = |root: &Path, seconds| RecentProject {
        root: root.into(),
        worktree: root.join("worktree"),
        opened: SystemTime::UNIX_EPOCH + Duration::from_secs(seconds),
    };
    let (older, newer) = (remembered(roots[0], 100), remembered(roots[1], 200));
    backend.write(&[older.clone(), newer.clone()]).unwrap();
    assert_eq!(backend.read().unwrap(), [newer.clone(), older]);
    backend.write(std::slice::from_ref(&newer)).unwrap();
    assert_eq!(backend.read().unwrap(), [newer]);
}

/// Checks `backend`'s server `provider` on the worktree at `worktree`, opening `path` in it with
/// `text` and then `edited`. Both texts must hold something the server has a problem with, and
/// something it colors.
pub fn language_server(
    backend: &dyn LanguageServerBackend,
    worktree: &Path,
    provider: &str,
    path: &Path,
    (text, edited): (&str, &str),
) {
    providers_are_distinct(backend, provider);
    assert!(
        block_on(backend.start(worktree, "no-such-server")).is_err(),
        "an unknown server starts"
    );
    let Started { session, .. } = block_on(backend.start(worktree, provider)).unwrap();
    assert!(session.is_running());
    let source = SourceId::default();
    let snapshot = |revision, text: &str| {
        TextSnapshot::new(
            SourceStamp {
                source: source.clone(),
                revision,
            },
            &Rope::from_str(text),
        )
    };
    let (first, second) = (snapshot(0, text), snapshot(1, edited));
    let language = backend.providers()[0].languages[0].clone();
    let (mut file, mut events) = session.open(path, &language, first.clone()).unwrap();
    assert!(
        session.open(path, &language, first.clone()).is_err(),
        "a file opens twice"
    );
    answers_are_for_the_latest_text(file.as_ref(), &first);
    file.change(second.clone()).unwrap();
    answers_are_for_the_latest_text(file.as_ref(), &second);
    // Diagnostics for the first text may come before the second's.
    loop {
        match block_on(events.next()).expect("the session ends the file's events") {
            FileEvent::Diagnostics(diagnostics) if diagnostics.stamp == *second.stamp() => {
                let rope = second.rope();
                assert!(!diagnostics.value.is_empty(), "no problems in {edited:?}");
                for diagnostic in diagnostics.value {
                    text::validate_range(rope, &diagnostic.range).unwrap();
                }
                break;
            }
            FileEvent::Stopped(reason) => panic!("the server stopped: {reason}"),
            _ => {}
        }
    }
    file.saved().unwrap();
    drop(file);
    let (file, _) = session.open(path, &language, second.clone()).unwrap();
    answers_are_for_the_latest_text(file.as_ref(), &second);
}

fn providers_are_distinct(backend: &dyn LanguageServerBackend, provider: &str) {
    let providers = backend.providers();
    assert!(providers.iter().any(|known| known.id == provider));
    for (index, known) in providers.iter().enumerate() {
        assert!(!known.id.is_empty() && !known.languages.is_empty());
        assert!(providers[..index].iter().all(|other| other.id != known.id));
    }
}

/// Hints, tokens, hovers and definitions are stamped with `latest`. Hints', tokens' and hovers'
/// offsets are in it, and a definition is in the worktree.
fn answers_are_for_the_latest_text(file: &dyn SessionFile, latest: &TextSnapshot) {
    tokens_are_ordered_and_on_the_lines_asked_for(file, latest);
    let rope = latest.rope();
    let hints = block_on(file.inlay_hints(0..rope.len_bytes())).unwrap();
    assert_eq!(hints.stamp, *latest.stamp());
    assert!(hints.value.is_sorted_by_key(|hint| hint.offset));
    for hint in hints.value {
        text::validate_range(rope, &(hint.offset..hint.offset)).unwrap();
        assert!(!hint.label.is_empty());
    }
    for offset in [0, rope.len_bytes()] {
        let hover = block_on(file.hover(offset)).unwrap();
        assert_eq!(hover.stamp, *latest.stamp());
        if let Some(range) = hover.value.and_then(|hover| hover.range) {
            text::validate_range(rope, &range).unwrap();
        }
        let definition = block_on(file.definition(offset)).unwrap();
        assert_eq!(definition.stamp, *latest.stamp());
        if let Some(definition) = definition.value {
            assert!(definition.path.is_relative(), "{definition:?}");
        }
    }
}

/// Tokens are in order without overlapping, each has a color, and asking for one line gives only
/// tokens on that line.
fn tokens_are_ordered_and_on_the_lines_asked_for(file: &dyn SessionFile, latest: &TextSnapshot) {
    let rope = latest.rope();
    let tokens = block_on(file.semantic_tokens(0..rope.len_bytes())).unwrap();
    assert_eq!(tokens.stamp, *latest.stamp());
    assert!(!tokens.value.is_empty(), "no tokens in {rope}");
    for pair in tokens.value.windows(2) {
        assert!(pair[0].bytes().end <= pair[1].bytes().start, "{pair:?}");
    }
    for token in &tokens.value {
        assert_ne!(token.role(), TokenRole::Plain);
    }
    let line = rope.byte_to_line(tokens.value[0].bytes().start);
    let start = rope.line_to_byte(line);
    let one_line = block_on(file.semantic_tokens(start..start)).unwrap();
    let on_line: Vec<_> = tokens
        .value
        .into_iter()
        .filter(|token| rope.byte_to_line(token.bytes().start) == line)
        .collect();
    assert_eq!(one_line.value, on_line);
}

fn lists_the_main_worktree_first(backend: &dyn GitBackend, worktree: &Path) {
    let repository = backend.repository(worktree, Trusted).unwrap();
    assert!(
        repository.worktrees.len() > 1,
        "the repository needs a linked worktree"
    );
    let first = &repository.worktrees[0].path;
    assert_eq!(resolved(first), resolved(worktree));
    assert_eq!(repository.root, *first);
    for listed in &repository.worktrees {
        let root = backend.repository(&listed.path, Trusted).unwrap().root;
        assert_eq!(root, repository.root, "from {}", listed.path.display());
    }
}

/// Uses a folder of its own, since a worktree's root can already hold `.toml` files, such as the
/// tarkka sample's `Cargo.toml`.
fn a_folder_lists_its_toml_files_as_last_written(backend: &dyn GitBackend, worktree: &Path) {
    let folder = Path::new("contract-toml");
    let listed = |folder: &Path| backend.toml_files(worktree, folder).unwrap();
    assert_eq!(listed(folder), []);
    for text in ["b = 1\n", "a = 2\n"] {
        for file in ["listed.toml", "listed.txt"] {
            backend
                .write_file(worktree, &folder.join(file), text)
                .unwrap();
        }
        assert_eq!(listed(folder), [TomlFile::new("listed", text)]);
    }
}

fn every_worktree_reads_the_project_id(backend: &dyn GitBackend, worktree: &Path) {
    let repository = backend.repository(worktree, Trusted).unwrap();
    assert!(!repository.identity.first_commits.is_empty());
    let linked = &repository.worktrees[1].path;
    backend.set_project_id(linked, Trusted, "7f3a9c2e").unwrap();
    for path in [worktree, linked] {
        let id = backend.repository(path, Trusted).unwrap().identity.id;
        assert_eq!(id.as_deref(), Some("7f3a9c2e"), "from {}", path.display());
    }
}

fn a_trust_key_is_made_once_and_kept(backend: &dyn GitBackend, worktree: &Path) {
    let linked = backend.repository(worktree, Trusted).unwrap().worktrees[1]
        .path
        .clone();
    let key = backend
        .make_trust_key(linked.as_path(), Restricted)
        .unwrap();
    assert_eq!(backend.make_trust_key(worktree, Restricted).unwrap(), key);
    for path in [worktree, &linked] {
        let kept = backend.repository(path, Trusted).unwrap().trust_key;
        assert_eq!(kept.as_ref(), Some(&key), "from {}", path.display());
    }
}

fn a_written_file_reads_back(backend: &dyn GitBackend, worktree: &Path) {
    let uncommitted = backend
        .changes(worktree, Trusted, 0, None)
        .unwrap()
        .uncommitted;
    let modified = find(&uncommitted, &[FileStatus::Modified], "a modified file");
    let text = "written by the contract\n";
    backend.write_file(worktree, &modified.path, text).unwrap();
    assert_eq!(
        backend.read_file(worktree, &modified.path).unwrap(),
        Version::Text(text.into())
    );
}

/// A created file is listed, untracked and empty, along with the folder it made. Creating it again,
/// over a modified file, over a folder or inside a file fails and leaves them alone.
fn a_created_file_is_untracked_and_empty(backend: &dyn GitBackend, worktree: &Path) {
    let path = Path::new("created/by/the/contract.txt");
    backend.create_file(worktree, path).unwrap();
    assert_eq!(
        backend.read_file(worktree, path).unwrap(),
        Version::Text("".into())
    );
    assert!(
        backend
            .files(worktree, Trusted)
            .unwrap()
            .files
            .contains(&path.to_path_buf())
    );
    let uncommitted = backend
        .changes(worktree, Trusted, 0, None)
        .unwrap()
        .uncommitted;
    let created = uncommitted.iter().find(|file| file.path == path);
    let created = created.expect("the created file is uncommitted");
    assert_eq!(created.status(), FileStatus::Untracked);
    checked_versions(backend, worktree, Source::Uncommitted, created);

    let modified = find(&uncommitted, &[FileStatus::Modified], "a modified file");
    let text = backend.read_file(worktree, &modified.path).unwrap();
    let inside_a_file = modified.path.join("inside.txt");
    for taken in [
        path,
        &modified.path,
        Path::new("created/by"),
        &inside_a_file,
    ] {
        let display = taken.display();
        assert!(
            backend.create_file(worktree, taken).is_err(),
            "created {display} again"
        );
    }
    assert_eq!(backend.read_file(worktree, &modified.path).unwrap(), text);
}

/// A created file, once committed, is in the commit and no longer uncommitted, and another one
/// created beside it is listed once, still untracked.
fn a_committed_new_file_leaves_the_uncommitted_files(backend: &dyn GitBackend, worktree: &Path) {
    let (path, left) = (
        Path::new("created/committed.txt"),
        Path::new("created/left.txt"),
    );
    for created in [path, left] {
        backend.create_file(worktree, created).unwrap();
    }
    let before = backend.changes(worktree, Trusted, 0, None).unwrap();
    let unstage = paths(&before.uncommitted, false);
    backend
        .set_staged(worktree, Trusted, &unstage, false)
        .unwrap();
    let staged = [path.to_path_buf()];
    backend
        .set_staged(worktree, Trusted, &staged, true)
        .unwrap();
    let allowed = backend.changes(worktree, Trusted, 0, None).unwrap();
    let committed = backend.commit(worktree, Trusted, "Commit a created file");
    if !as_ruled(committed, allowed.can_commit(), "committing") {
        return;
    }

    let after = backend.changes(worktree, Trusted, 0, None).unwrap();
    let commit = &after.commits[0];
    let files: Vec<_> = commit.files.iter().map(|file| &file.path).collect();
    assert_eq!(files, [path]);
    assert_eq!(commit.files[0].status(), FileStatus::Added);
    checked_versions(
        backend,
        worktree,
        Source::Commit(commit.sha.clone()),
        &commit.files[0],
    );
    assert!(
        after.file(path).is_none(),
        "the committed file is still uncommitted"
    );
    let listed = after.uncommitted.iter().filter(|file| file.path == left);
    assert_eq!(listed.count(), 1, "{} isn't listed once", left.display());
    assert_eq!(
        after.file(left).map(FileChange::status),
        Some(FileStatus::Untracked)
    );
    let files = backend.files(worktree, Trusted).unwrap().files;
    assert!(
        files.contains(&path.to_path_buf()),
        "the committed file isn't listed"
    );
}

/// A stash sets an untracked file that was created aside with the rest, and popping it brings the
/// file back, still untracked and empty.
fn a_stash_sets_a_created_file_aside_and_brings_it_back(backend: &dyn GitBackend, worktree: &Path) {
    let path = Path::new("created/stashed.txt");
    backend.create_file(worktree, path).unwrap();
    let read = || backend.changes(worktree, Trusted, 0, None).unwrap();
    let listed = || backend.files(worktree, Trusted).unwrap().files;
    let allowed = read().can_stash();
    let stashed = backend.stash(worktree, Trusted, "Stash a created file");
    if !as_ruled(stashed, allowed, "stashing") {
        return;
    }
    assert_eq!(backend.read_file(worktree, path).unwrap(), Version::Missing);
    assert!(
        read().file(path).is_none(),
        "the created file is still uncommitted"
    );
    assert!(
        !listed().contains(&path.to_path_buf()),
        "the created file is still listed"
    );

    let sha = read().stashes[0].sha.clone();
    backend
        .restore_stash(worktree, Trusted, &sha, Restore::Pop)
        .unwrap();
    assert_eq!(
        backend.read_file(worktree, path).unwrap(),
        Version::Text("".into())
    );
    let status = read().file(path).map(FileChange::status);
    assert_eq!(status, Some(FileStatus::Untracked));
    assert!(
        listed().contains(&path.to_path_buf()),
        "the created file isn't listed"
    );
}

/// An uncommitted file's new version is the file as it is on disk.
fn uncommitted_versions_match_the_files(backend: &dyn GitBackend, worktree: &Path) {
    let uncommitted = backend
        .changes(worktree, Trusted, 0, None)
        .unwrap()
        .uncommitted;
    find(
        &uncommitted,
        &[FileStatus::Added, FileStatus::Untracked],
        "a new file",
    );
    find(&uncommitted, &[FileStatus::Deleted], "a deleted file");
    for file in &uncommitted {
        let versions = checked_versions(backend, worktree, Source::Uncommitted, file);
        let on_disk = backend.read_file(worktree, &file.path).unwrap();
        let path = file.path.display();
        assert_eq!(versions.new, on_disk, "{path}'s new version isn't on disk");
    }
}

fn commit_versions_match_the_changes(backend: &dyn GitBackend, worktree: &Path) {
    let commits = backend.changes(worktree, Trusted, 0, None).unwrap().commits;
    let files = || commits.iter().flat_map(|commit| commit.files.iter());
    find(
        files(),
        &[FileStatus::Renamed],
        "a commit that renames a file",
    );
    find(
        files(),
        &[FileStatus::Deleted],
        "a commit that deletes a file",
    );
    for commit in &commits {
        for file in commit.files.iter() {
            checked_versions(backend, worktree, Source::Commit(commit.sha.clone()), file);
        }
    }
}

/// Asking for fewer of the base's commits gives the newest of them, none of them the branch's own.
fn earlier_commits_stop_at_the_count(backend: &dyn GitBackend, worktree: &Path) {
    let shas = |count| -> Vec<_> {
        let changes = backend.changes(worktree, Trusted, count, None).unwrap();
        for commit in &changes.earlier {
            let own = changes.commits.iter().any(|own| own.sha == commit.sha);
            assert!(!own, "{} is the branch's own", commit.sha);
        }
        changes
            .earlier
            .into_iter()
            .map(|commit| commit.sha)
            .collect()
    };
    let all = shas(usize::MAX);
    assert_eq!(shas(2), all[..all.len().min(2)]);
    assert!(shas(0).is_empty());
}

/// Naming a base branch that doesn't exist reads the changes as naming none does, and says so.
fn a_base_the_repository_lacks_is_reported_and_guessed(backend: &dyn GitBackend, worktree: &Path) {
    let guessed = backend.changes(worktree, Trusted, 0, None).unwrap();
    assert_eq!(guessed.unknown_base, None);
    let named = backend
        .changes(worktree, Trusted, 0, Some("no-such-branch"))
        .unwrap();
    assert_eq!(named.unknown_base.as_deref(), Some("no-such-branch"));
    let branch = |changes: &Changes| changes.base.as_ref().map(|base| base.branch.clone());
    assert_eq!(branch(&named), branch(&guessed));
    let shas = |changes: &Changes| -> Vec<_> {
        changes
            .commits
            .iter()
            .map(|commit| commit.sha.clone())
            .collect()
    };
    assert_eq!(shas(&named), shas(&guessed));
}

/// A restricted repository reads as it does trusted, and every call that would change it fails
/// and leaves it as it was.
fn a_restricted_repository_is_only_read(backend: &dyn GitBackend, worktree: &Path) {
    let read = |trust| Snapshot::of(backend, worktree, trust);
    let before = read(Trusted);
    assert_eq!(read(Restricted), before);

    let all: Vec<_> = before.uncommitted.iter().map(|it| it.0.clone()).collect();
    let root = backend.repository(worktree, Trusted).unwrap().root;
    let branch = Checkout::New("restricted".into());
    let refused = [
        (
            "staging",
            backend.set_staged(worktree, Restricted, &all, true),
        ),
        (
            "unstaging",
            backend.set_staged(worktree, Restricted, &all, false),
        ),
        (
            "committing",
            backend.commit(worktree, Restricted, "Restricted"),
        ),
        (
            "amending",
            backend.amend(worktree, Restricted, "Restricted").map(drop),
        ),
        (
            "undoing an amend",
            backend.undo_amend(worktree, Restricted, "HEAD"),
        ),
        (
            "undoing a commit",
            backend.undo_commit(worktree, Restricted),
        ),
        (
            "fetching",
            backend
                .fetch(worktree, Restricted, Prompts::Allowed)
                .map(drop),
        ),
        ("pulling", backend.pull(worktree, Restricted)),
        ("pushing", backend.push(worktree, Restricted)),
        (
            "switching branch",
            backend.check_out(worktree, Restricted, &branch),
        ),
        (
            "merging",
            backend.merge(worktree, Restricted, "restricted").map(drop),
        ),
        (
            "aborting a merge",
            backend.abort_merge(worktree, Restricted),
        ),
        (
            "adding a worktree",
            backend
                .add_worktree(worktree, Restricted, &root.join("restricted"), &branch)
                .map(drop),
        ),
        (
            "removing a worktree",
            backend.remove_worktree(worktree, Restricted, &root.join("restricted"), Loss::Accept),
        ),
        (
            "deleting a branch",
            backend.delete_branch(worktree, Restricted, "restricted", None, Loss::Accept),
        ),
        (
            "stashing",
            backend.stash(worktree, Restricted, "Restricted"),
        ),
        (
            "restoring a stash",
            backend
                .restore_stash(worktree, Restricted, "HEAD", Restore::Apply)
                .map(drop),
        ),
        (
            "dropping a stash",
            backend.drop_stash(worktree, Restricted, "HEAD"),
        ),
        (
            "discarding",
            backend
                .discard(worktree, Restricted, &all, "Restricted")
                .map(drop),
        ),
    ];
    for (call, result) in refused {
        assert!(
            result.is_err(),
            "{call} went ahead in a restricted repository"
        );
    }
    assert_eq!(read(Trusted), before);
}

/// Staging all of the files, none of them, then one, shows that way when the changes are read.
fn staging_shows_in_the_changes(backend: &dyn GitBackend, worktree: &Path) {
    let set_staged = |files: &[FileChange], staged| {
        let paths = paths(files, staged);
        backend
            .set_staged(worktree, Trusted, &paths, staged)
            .unwrap();
        backend
            .changes(worktree, Trusted, 0, None)
            .unwrap()
            .uncommitted
    };
    let uncommitted = backend
        .changes(worktree, Trusted, 0, None)
        .unwrap()
        .uncommitted;

    let uncommitted = set_staged(&uncommitted, true);
    assert_staged(&uncommitted, |_| true);

    let uncommitted = set_staged(&uncommitted, false);
    assert_staged(&uncommitted, |_| false);

    let first = uncommitted.first().expect("a file is uncommitted").clone();
    let uncommitted = set_staged(std::slice::from_ref(&first), true);
    assert_staged(&uncommitted, |file| file.path == first.path);
}

/// A stash leaves nothing uncommitted, every file as committed, and is listed first, on the
/// worktree's branch. Applying it brings every file back as it was, staged or not, and keeps it,
/// and applying it again over those files is refused, as is applying it once dropped. Popping
/// drops it. Stashing nothing is refused, and so is stashing while a conflict is left to resolve.
fn stashed_work_comes_back_as_it_was(backend: &dyn GitBackend, worktree: &Path) {
    let read = || backend.changes(worktree, Trusted, 0, None).unwrap();
    let files = |changes: &Changes| -> Vec<_> {
        let files = changes.uncommitted.iter();
        let file = |file: &FileChange| {
            let text = backend.read_file(worktree, &file.path).unwrap();
            (file.path.clone(), file.status(), file.staging(), text)
        };
        files.map(file).collect()
    };
    let before = read();
    let committed: Vec<_> = before
        .uncommitted
        .iter()
        .map(|file| {
            let key = FileKey {
                source: Source::Uncommitted,
                path: file.path.clone(),
            };
            let versions = backend.versions(worktree, Trusted, &key, None).unwrap();
            (file.path.clone(), versions.old)
        })
        .collect();
    let stashed = backend.stash(worktree, Trusted, "Stashed by the contract");
    if !as_ruled(stashed, before.can_stash(), "stashing") {
        assert_eq!(files(&read()), files(&before));
        return;
    }
    let after = read();
    assert_eq!(files(&after), [], "files left uncommitted");
    let read_now = committed.iter().map(|(path, _)| {
        let version = backend.read_file(worktree, path).unwrap();
        (path.clone(), version)
    });
    assert_eq!(
        read_now.collect::<Vec<_>>(),
        committed,
        "files left changed"
    );
    assert_eq!(after.stashes.len(), before.stashes.len() + 1);
    let stash = after.stashes[0].clone();
    assert_eq!(stash.message, "Stashed by the contract");
    let repository = backend.repository(worktree, Trusted).unwrap();
    assert_eq!(stash.branch, repository.worktrees[0].branch);
    assert!(
        backend.stash(worktree, Trusted, "Nothing").is_err(),
        "stashed nothing"
    );

    let apply = |restore| backend.restore_stash(worktree, Trusted, &stash.sha, restore);
    assert_eq!(apply(Restore::Apply).unwrap(), Restored::Clean);
    assert_eq!(files(&read()), files(&before));
    assert_eq!(read().stashes[0], stash, "applying dropped the stash");
    assert!(apply(Restore::Pop).is_err(), "overwrote uncommitted files");
    assert_eq!(files(&read()), files(&before));
    backend.drop_stash(worktree, Trusted, &stash.sha).unwrap();
    assert!(apply(Restore::Apply).is_err(), "applied a dropped stash");

    backend.stash(worktree, Trusted, "Popped").unwrap();
    let popped = read().stashes[0].sha.clone();
    let pop = backend.restore_stash(worktree, Trusted, &popped, Restore::Pop);
    assert_eq!(pop.unwrap(), Restored::Clean);
    let after = read();
    assert_eq!(files(&after), files(&before));
    assert_eq!(after.stashes, before.stashes, "popping kept the stash");
}

/// Discarding each uncommitted file in turn takes that file alone out of the uncommitted list,
/// leaves it on disk as committed, which is not at all for a file no commit has, and lists a
/// stash that pops it back as it was, staged or not. A rename is discarded with the path it came
/// from. A staged deletion is refused until it's unstaged, as is the path a rename came from.
/// Discarding a file with no change is refused, and so is discarding while a conflict is left to
/// resolve.
fn a_discarded_file_is_as_committed_until_its_stash_is_popped(
    backend: &dyn GitBackend,
    worktree: &Path,
) {
    let read = || backend.changes(worktree, Trusted, 0, None).unwrap();
    let files = |changes: &Changes| -> Vec<_> {
        let file = |file: &FileChange| {
            let text = backend.read_file(worktree, &file.path).unwrap();
            (file.path.clone(), file.status(), file.staging(), text)
        };
        changes.uncommitted.iter().map(file).collect()
    };
    let before = read();
    let unchanged = backend.discard(worktree, Trusted, &["no/such/file".into()], "Nothing");
    assert!(unchanged.is_err(), "discarded a file with no change");
    for file in &before.uncommitted {
        let key = FileKey {
            source: Source::Uncommitted,
            path: file.path.clone(),
        };
        let renamed_from = file.renamed_from.as_deref();
        let versions = backend.versions(worktree, Trusted, &key, renamed_from);
        let committed = match renamed_from {
            Some(_) => Version::Missing,
            None => versions.unwrap().old,
        };
        let pathspecs: Vec<_> = (file.renamed_from.iter().cloned())
            .chain([file.path.clone()])
            .collect();
        let discard =
            || backend.discard(worktree, Trusted, &pathspecs, "Discarded by the contract");
        let deleted = (file.index == Some(FileStatus::Deleted)).then(|| file.path.clone());
        let staged_deletion: Vec<_> = file.renamed_from.iter().cloned().chain(deleted).collect();
        if before.can_stash() && !staged_deletion.is_empty() {
            assert!(discard().is_err(), "set aside a staged deletion");
            assert_eq!(files(&read()), files(&before));
            assert_eq!(read().stashes, before.stashes);
            backend
                .set_staged(worktree, Trusted, &staged_deletion, false)
                .unwrap();
        }
        let discarded = discard();
        let sha = discarded.as_ref().ok().cloned();
        if !as_ruled(discarded, before.can_stash(), "discarding") {
            assert_eq!(files(&read()), files(&before));
            return;
        }
        let sha = sha.expect("it went ahead");
        let after = read();
        let others = |changes: &Changes| -> Vec<_> {
            let mut files = files(changes);
            files.retain(|(path, ..)| !pathspecs.contains(path));
            files
        };
        assert_eq!(files(&after), others(&before), "{}", file.path.display());
        let on_disk = backend.read_file(worktree, &file.path).unwrap();
        assert_eq!(on_disk, committed, "{}", file.path.display());
        assert_eq!(after.stashes[0].sha, sha);
        assert_eq!(after.stashes[0].message, "Discarded by the contract");

        let pop = backend.restore_stash(worktree, Trusted, &sha, Restore::Pop);
        assert_eq!(pop.unwrap(), Restored::Clean);
        backend
            .set_staged(worktree, Trusted, &staged_deletion, true)
            .unwrap();
        let after = read();
        assert_eq!(files(&after), files(&before), "{}", file.path.display());
        assert_eq!(after.stashes, before.stashes, "popping kept the stash");
    }
}

/// A commit takes the staged file and leaves the others uncommitted. It's refused with an empty
/// message, and whenever the changes say it can't be made, as with nothing staged outside a merge.
fn committing_takes_what_is_staged(backend: &dyn GitBackend, worktree: &Path) {
    let uncommitted = backend
        .changes(worktree, Trusted, 0, None)
        .unwrap()
        .uncommitted;
    backend
        .set_staged(worktree, Trusted, &paths(&uncommitted, false), false)
        .unwrap();
    let unstaged = backend.changes(worktree, Trusted, 0, None).unwrap();
    as_ruled(
        backend.commit(worktree, Trusted, "Nothing staged"),
        unstaged.can_commit(),
        "committing nothing staged",
    );
    let uncommitted = backend
        .changes(worktree, Trusted, 0, None)
        .unwrap()
        .uncommitted;
    let first = uncommitted
        .iter()
        .find(|file| !file.is_conflicted())
        .expect("a file is uncommitted")
        .clone();
    backend
        .set_staged(
            worktree,
            Trusted,
            &paths(std::slice::from_ref(&first), true),
            true,
        )
        .unwrap();
    assert!(
        backend.commit(worktree, Trusted, "\n").is_err(),
        "committed with an empty message"
    );

    let before = backend.changes(worktree, Trusted, 0, None).unwrap();
    let committed = backend.commit(
        worktree,
        Trusted,
        "Commit from the contract\n\nIts description.\n",
    );
    if !as_ruled(committed, before.can_commit(), "committing") {
        return;
    }
    let after = backend.changes(worktree, Trusted, 0, None).unwrap();
    assert_eq!(after.commits.len(), before.commits.len() + 1);
    let commit = &after.commits[0];
    assert_eq!(commit.title, "Commit from the contract");
    assert_eq!(commit.description.as_deref(), Some("Its description."));
    assert!(!commit.pushed, "the upstream can't have a new commit");
    let files: Vec<_> = commit.files.iter().map(|file| &file.path).collect();
    assert_eq!(files, [&first.path]);
    for file in commit.files.iter() {
        checked_versions(backend, worktree, Source::Commit(commit.sha.clone()), file);
    }
    let path = first.path.display();
    assert!(
        after.file(&first.path).is_none(),
        "{path} is still uncommitted"
    );
    assert_eq!(after.uncommitted.len(), before.uncommitted.len() - 1);
    assert_staged(&after.uncommitted, |_| false);
}

/// Amending replaces the branch's newest commit with one under the new message that also has
/// what was staged, and says which commit it replaced. Undoing the amend puts that commit back
/// with the same files staged again. Undoing the commit takes it off the branch and leaves its
/// files staged, as they are on disk. Each is refused whenever the changes say the commit can't
/// be rewritten, and an amend with an empty message is too. The commit is made again at the end.
fn the_newest_commit_is_amended_and_undone(backend: &dyn GitBackend, worktree: &Path) {
    let read = || backend.changes(worktree, Trusted, 0, None).unwrap();
    let files = |changes: &Changes| -> Vec<_> {
        let file = |file: &FileChange| {
            let text = backend.read_file(worktree, &file.path).unwrap();
            (file.path.clone(), file.status(), file.staging(), text)
        };
        changes.uncommitted.iter().map(file).collect()
    };
    let shas = |changes: &Changes| -> Vec<_> {
        let commits = changes.commits.iter();
        commits.map(|commit| commit.sha.clone()).collect()
    };
    let before = read();
    let allowed = before.can_rewrite();
    if !allowed {
        let amended = backend.amend(worktree, Trusted, "Refused");
        as_ruled(amended, allowed, "amending");
        as_ruled(backend.undo_commit(worktree, Trusted), allowed, "undoing");
        assert_eq!(files(&read()), files(&before));
        assert_eq!(shas(&read()), shas(&before));
        return;
    }
    assert!(before.can_undo_commit(), "the newest commit is a merge");
    let unstaged = |file: &&FileChange| file.staging() == Staging::Unstaged;
    let more = before.uncommitted.iter().find(unstaged).cloned();
    let more = [more.expect("a file is left unstaged")];
    let (more, unstage) = (paths(&more, true), paths(&more, false));
    backend.set_staged(worktree, Trusted, &more, true).unwrap();
    let staged = read();
    let newest = staged.commits[0].clone();
    assert!(
        backend.amend(worktree, Trusted, "\n").is_err(),
        "amended with an empty message"
    );

    let message = "Amended by the contract\n\nIts new description.\n";
    let replaced = backend.amend(worktree, Trusted, message).unwrap();
    assert_eq!(replaced, newest.sha.as_ref());
    let amended = read();
    assert_eq!(shas(&amended)[1..], shas(&staged)[1..]);
    let commit = &amended.commits[0];
    assert_ne!(commit.sha, newest.sha);
    assert_eq!(commit.title, "Amended by the contract");
    assert_eq!(commit.description.as_deref(), Some("Its new description."));
    assert!(!commit.pushed, "the upstream can't have the new commit");
    let committed = |commit: &crate::Commit| -> Vec<_> {
        commit.files.iter().map(|file| file.path.clone()).collect()
    };
    for path in committed(&newest).iter().chain(&more) {
        assert!(committed(commit).contains(path), "{}", path.display());
    }
    assert!(
        more.iter().all(|path| amended.file(path).is_none()),
        "the amend left what was staged uncommitted"
    );

    backend.undo_amend(worktree, Trusted, &replaced).unwrap();
    let undone = read();
    assert_eq!(shas(&undone), shas(&staged));
    assert_eq!(undone.commits[0].title, newest.title);
    assert_eq!(files(&undone), files(&staged));

    backend.undo_commit(worktree, Trusted).unwrap();
    let off = read();
    assert_eq!(shas(&off), shas(&staged)[1..]);
    for path in committed(&newest) {
        let staging = off.file(&path).map(FileChange::staging);
        assert_eq!(staging, Some(Staging::Staged), "{}", path.display());
    }
    let on_disk = |changes: &Changes| -> Vec<_> {
        let files = files(changes).into_iter();
        files.map(|(path, _, _, text)| (path, text)).collect()
    };
    for file in on_disk(&staged) {
        assert!(
            on_disk(&off).contains(&file),
            "{} changed",
            file.0.display()
        );
    }
    backend
        .set_staged(worktree, Trusted, &unstage, false)
        .unwrap();
    backend
        .commit(worktree, Trusted, "Commit from the contract again")
        .unwrap();
    assert_eq!(files(&read()), files(&before));
}

/// Checks `backend` on a worktree whose branch's newest commit is a merge, with nothing left to
/// finish. The changes say it's one and that it can't be undone, and undoing it is refused and
/// leaves it, since its changes would commit again as an ordinary commit. Amending it keeps it
/// a merge.
pub fn merge_commit(backend: &dyn GitBackend, worktree: &Path) {
    let read = || backend.changes(worktree, Trusted, 0, None).unwrap();
    let before = read();
    assert!(before.commits[0].merge, "the newest commit isn't a merge");
    assert!(before.can_rewrite() && !before.can_undo_commit());
    assert!(
        backend.undo_commit(worktree, Trusted).is_err(),
        "undid a merge"
    );
    assert_eq!(read().commits[0].sha, before.commits[0].sha);

    backend.amend(worktree, Trusted, "Merged, amended").unwrap();
    let amended = read();
    assert_eq!(amended.commits[0].title, "Merged, amended");
    assert!(amended.commits[0].merge, "amending left an ordinary commit");
    assert_eq!(amended.commits.len(), before.commits.len());
    assert!(backend.undo_commit(worktree, Trusted).is_err());
}

/// After a fetch and a push, the branch has an upstream with every commit. A pull then leaves
/// nothing behind, when the changes allow a merge. A fetch right after another moves no remote
/// branch.
fn the_upstream_has_every_commit_after_a_push(backend: &dyn GitBackend, worktree: &Path) {
    backend.fetch(worktree, Trusted, Prompts::Never).unwrap();
    let moved = backend.fetch(worktree, Trusted, Prompts::Never).unwrap();
    assert!(!moved, "a second fetch moved a remote branch");
    backend.push(worktree, Trusted).unwrap();
    let changes = backend.changes(worktree, Trusted, 0, None).unwrap();
    assert!(changes.upstream.is_some(), "the push set up no upstream");
    assert_eq!(changes.ahead_of_upstream(), 0, "commits left unpushed");
    assert_eq!(
        branch_upstream(backend, worktree),
        Some(Tracking::Counts {
            ahead: 0,
            behind: changes.upstream.as_ref().map_or(0, |it| it.behind),
        }),
        "the branch list and the changes disagree about the upstream"
    );
    let pulled = backend.pull(worktree, Trusted);
    if !as_ruled(pulled, changes.can_merge(), "pulling") {
        return;
    }
    let upstream = backend
        .changes(worktree, Trusted, 0, None)
        .unwrap()
        .upstream
        .unwrap();
    assert_eq!(upstream.behind, 0, "the pull left commits behind");
}

/// How the branch checked out at `worktree` compares with its upstream, as the branch list says.
fn branch_upstream(backend: &dyn GitBackend, worktree: &Path) -> Option<Tracking> {
    let repository = backend.repository(worktree, Trusted).unwrap();
    let mut worktrees = repository.worktrees.iter();
    let here = worktrees.find(|it| resolved(&it.path) == resolved(worktree));
    let name = here.and_then(|it| it.branch.clone());
    let name = name.expect("the worktree is on a branch");
    let mut branches = repository.branches.into_iter();
    let branch = branches.find(|it| it.name == name);
    branch.expect("the branch is listed").upstream
}

/// A clone of the repository is on its branch, tracking it on origin, and a new repository opens
/// with no branches and nothing in it. Each is made in a folder that doesn't exist yet, beside the
/// repository, and neither takes a folder that has files in it.
fn a_clone_and_a_new_repository_open_where_they_were_made(
    backend: &dyn GitBackend,
    worktree: &Path,
) {
    let beside = worktree.parent().expect("the worktree is in a folder");
    let branch = |path: &Path| {
        let repository = backend.repository(path, Trusted).unwrap();
        assert_eq!(resolved(&repository.root), resolved(path));
        repository.worktrees[0].branch.clone()
    };

    let clone = beside.join("contract-clones").join("clone");
    let url = worktree.to_str().expect("the worktree's path is UTF-8");
    backend.clone_repository(url, &clone).unwrap();
    assert_eq!(branch(&clone), branch(worktree));
    let level = Tracking::Counts {
        ahead: 0,
        behind: 0,
    };
    let tracking = branch_upstream(backend, &clone);
    assert_eq!(
        tracking,
        Some(level),
        "the clone's branch isn't level with origin's"
    );
    assert!(
        backend.clone_repository(url, &clone).is_err(),
        "cloned into a folder that has files in it"
    );

    let new = beside.join("contract-new").join("repository");
    backend.init(&new).unwrap();
    assert!(branch(&new).is_some(), "the new repository is on no branch");
    let repository = backend.repository(&new, Trusted).unwrap();
    assert!(repository.branches.is_empty(), "a branch with no commits");
    let changes = backend.changes(&new, Trusted, 0, None).unwrap();
    assert!(changes.commits.is_empty() && changes.uncommitted.is_empty());
    assert!(
        backend.init(worktree).is_err(),
        "made a repository in a folder that has files in it"
    );
}

/// A new branch is checked out where it starts, and switching back returns to the first one. A
/// taken name and a branch checked out in another worktree are refused, and so is any change of
/// branch the changes don't allow.
fn a_new_branch_is_checked_out_and_switched_back_from(backend: &dyn GitBackend, worktree: &Path) {
    let branch = || {
        let repository = backend.repository(worktree, Trusted).unwrap();
        repository.worktrees[0].branch.clone()
    };
    let first = branch().expect("the worktree is on a branch");
    let allowed = backend.changes(worktree, Trusted, 0, None).unwrap();
    let new = Checkout::New("contract/new".into());
    let created = backend.check_out(worktree, Trusted, &new);
    if !as_ruled(created, allowed.can_start_branch(), "making a branch") {
        return;
    }
    assert_eq!(branch().as_deref(), Some("contract/new"));
    assert!(
        backend.check_out(worktree, Trusted, &new).is_err(),
        "created a branch whose name is taken"
    );
    let repository = backend.repository(worktree, Trusted).unwrap();
    let linked = repository.worktrees[1].branch.clone();
    let linked = linked.expect("the linked worktree is on a branch");
    assert!(
        backend
            .check_out(worktree, Trusted, &Checkout::Existing(linked.clone()))
            .is_err(),
        "checked out {linked}, which another worktree has"
    );
    backend
        .check_out(worktree, Trusted, &Checkout::Existing(first.clone()))
        .unwrap();
    assert_eq!(branch(), Some(first));
    let branches = backend.repository(worktree, Trusted).unwrap().branches;
    assert!(branches.iter().any(|branch| branch.name == "contract/new"));
}

/// A worktree is added for a new branch, for one tracking a remote branch, and for one that isn't
/// checked out, and is listed with its branch at the path the call returns. A branch checked out
/// in another worktree is refused, and so is a folder that's already a worktree, without leaving
/// the new branch behind.
fn a_worktree_is_added_with_its_branch(backend: &dyn GitBackend, worktree: &Path) {
    let repository = || backend.repository(worktree, Trusted).unwrap();
    let folder = |branch: &str| repository().worktree_folder(branch, None);
    let add = |checkout: &Checkout| {
        let folder = folder(checkout.branch());
        let added = backend.add_worktree(worktree, Trusted, &folder, checkout)?;
        assert_eq!(resolved(&added), resolved(&folder));
        let listed = repository()
            .checked_out(checkout.branch())
            .map(Path::to_path_buf);
        assert_eq!(
            listed,
            Some(added.clone()),
            "{} isn't listed where it was added",
            checkout.branch()
        );
        anyhow::Ok(added)
    };

    add(&Checkout::New("contract/worktree".into())).unwrap();
    assert!(
        add(&Checkout::Existing("contract/worktree".into())).is_err(),
        "checked out contract/worktree in a second worktree"
    );
    let taken = Checkout::New("contract/taken".into());
    let into_taken = backend.add_worktree(worktree, Trusted, &folder("contract/worktree"), &taken);
    assert!(into_taken.is_err(), "added a worktree where there's one");
    let branches = repository().branches;
    assert!(
        branches
            .iter()
            .all(|branch| branch.name != "contract/taken"),
        "a refused worktree left its new branch behind"
    );

    let remote = repository().remote_branches.first().cloned();
    let remote = remote.expect("the push made a remote branch");
    let from_remote = Checkout::Track {
        branch: "contract/from-remote".into(),
        upstream: remote.full_name().clone(),
    };
    let tracking = add(&from_remote).unwrap();
    assert_eq!(
        branch_upstream(backend, &tracking),
        Some(Tracking::Counts {
            ahead: 0,
            behind: 0
        }),
        "a branch made to track a remote branch doesn't"
    );

    let repository = repository();
    let mut free = repository.branches.iter();
    let free = free.find(|branch| repository.checked_out(&branch.name).is_none());
    let free = free.expect("a branch is free");
    add(&Checkout::Existing(free.name.clone())).unwrap();
}

/// A worktree added here on a new branch lacks the commits this branch lacks, and one more once
/// it commits a file. A worktree with an uncommitted file is only removed when losing the file is
/// accepted, and the main worktree never is. Removing a worktree leaves its branch, which a
/// worktree keeps from being deleted. Without accepting a loss, a branch is deleted exactly when
/// the base has every commit of it. A commit made on a detached head is on no branch, so its
/// worktree is only removed when losing the commit is accepted.
fn a_worktree_and_a_branch_go_unless_work_would_be_lost(backend: &dyn GitBackend, worktree: &Path) {
    let repository = || backend.repository(worktree, Trusted).unwrap();
    let unmerged = || backend.unmerged(worktree, Trusted, None).unwrap();
    let lacked = |branch: &str| unmerged().commits.get(branch).copied().unwrap_or(0);
    let has_base = unmerged().base.is_some();
    let here = repository().worktrees[0].branch.clone();
    let started_with = lacked(&here.expect("the worktree is on a branch"));
    let add = |branch: &str| {
        let folder = repository().worktree_folder(branch, None);
        let checkout = Checkout::New(branch.to_owned().into());
        let added = backend.add_worktree(worktree, Trusted, &folder, &checkout);
        added.unwrap()
    };
    let uncommitted = |path: &Path| {
        let worktrees = repository().worktrees;
        let listed = worktrees.iter().find(|it| it.path == path);
        listed.map(|it| it.uncommitted)
    };
    let has_branch = |branch: &str| repository().branches.iter().any(|it| it.name == branch);
    let remove = |folder: &Path, loss| backend.remove_worktree(worktree, Trusted, folder, loss);
    let delete = |branch: &str, loss| backend.delete_branch(worktree, Trusted, branch, None, loss);
    let file = Path::new("contract_removed.txt");

    let kept = "contract/kept";
    let added = add(kept);
    assert_eq!(lacked(kept), started_with, "{kept} started here");
    assert_eq!(uncommitted(&added), Some(0));
    backend.create_file(&added, file).unwrap();
    assert_eq!(uncommitted(&added), Some(1));
    assert!(
        remove(&added, Loss::Refuse).is_err(),
        "removed a worktree with an uncommitted file"
    );
    assert_eq!(uncommitted(&added), Some(1), "a refused removal changed it");
    backend
        .set_staged(&added, Trusted, &[file.to_path_buf()], true)
        .unwrap();
    backend.commit(&added, Trusted, "Contract kept").unwrap();
    let with_commit = started_with + usize::from(has_base);
    assert_eq!(lacked(kept), with_commit, "after a commit");
    assert!(
        remove(&repository().root, Loss::Accept).is_err(),
        "removed the main worktree"
    );
    assert!(
        delete(kept, Loss::Accept).is_err(),
        "deleted a branch that a worktree has checked out"
    );
    remove(&added, Loss::Refuse).unwrap();
    assert_eq!(uncommitted(&added), None, "a removed worktree is listed");
    assert!(has_branch(kept), "removing a worktree deleted its branch");
    assert_eq!(lacked(kept), with_commit, "after its worktree went");
    assert!(
        delete(kept, Loss::Refuse).is_err(),
        "deleted a branch with a commit the base lacks"
    );
    assert!(has_branch(kept), "a refused delete took the branch");
    delete(kept, Loss::Accept).unwrap();
    assert!(!has_branch(kept));

    let started = "contract/started";
    let added = add(started);
    backend.create_file(&added, file).unwrap();
    remove(&added, Loss::Accept).unwrap();
    assert_eq!(uncommitted(&added), None, "a removed worktree is listed");
    let nothing_lost = has_base && started_with == 0;
    assert_eq!(
        delete(started, Loss::Refuse).is_ok(),
        nothing_lost,
        "the base lacks {started_with} of {started}'s commits"
    );
    if !nothing_lost {
        delete(started, Loss::Accept).unwrap();
    }
    assert!(!has_branch(started));

    let detached = repository().worktrees.into_iter();
    let Some(detached) = detached
        .map(|it| (it.path, it.branch))
        .find(|it| it.1.is_none())
    else {
        return;
    };
    let detached = detached.0;
    let only_here = |path: &Path| {
        let worktrees = repository().worktrees;
        let listed = worktrees.iter().find(|it| it.path == path);
        listed.map(|it| it.commits_only_here)
    };
    assert_eq!(only_here(&detached), Some(0));
    backend.create_file(&detached, file).unwrap();
    backend
        .set_staged(&detached, Trusted, &[file.to_path_buf()], true)
        .unwrap();
    backend
        .commit(&detached, Trusted, "Contract detached")
        .unwrap();
    assert_eq!(only_here(&detached), Some(1), "after a commit");
    assert!(
        remove(&detached, Loss::Refuse).is_err(),
        "removed a detached worktree with a commit no branch has"
    );
    assert_eq!(
        only_here(&detached),
        Some(1),
        "a refused removal changed it"
    );
    remove(&detached, Loss::Accept).unwrap();
    assert_eq!(only_here(&detached), None, "a removed worktree is listed");
}

/// A merge goes ahead when the changes allow one. Aborting a merge left to finish leaves no
/// conflict.
/// Merging the branch the worktree is on brings nothing in, so it's done with no merge left, and
/// aborting then fails.
fn a_merge_left_to_finish_is_aborted_and_a_merge_of_nothing_new_is_done(
    backend: &dyn GitBackend,
    worktree: &Path,
) {
    let changes = || backend.changes(worktree, Trusted, 0, None).unwrap();
    let repository = backend.repository(worktree, Trusted).unwrap();
    let own = repository.worktrees[0].branch.clone();
    let own = own.expect("the worktree is on a branch");
    let allowed = changes().can_merge();
    as_ruled(backend.merge(worktree, Trusted, &own), allowed, "merging");
    if changes().merging().is_some() {
        backend.abort_merge(worktree, Trusted).unwrap();
        let aborted = changes();
        assert_eq!(aborted.merging(), None);
        assert_eq!(aborted.conflicted_count(), 0);
    }
    assert!(changes().can_merge(), "a merge is refused after the abort");
    assert_eq!(
        backend.merge(worktree, Trusted, &own).unwrap(),
        Merged::Done
    );
    assert_eq!(changes().merging(), None);
    assert!(
        backend.abort_merge(worktree, Trusted).is_err(),
        "aborted a merge that wasn't there"
    );
}

/// Both versions of `file`, checked against its status: a new file has no old version, a deleted
/// one has no new version, and a renamed one's old version is at `renamed_from`, not its new path.
fn checked_versions(
    backend: &dyn GitBackend,
    worktree: &Path,
    source: Source,
    file: &FileChange,
) -> FileVersions {
    let key = FileKey {
        source,
        path: file.path.clone(),
    };
    let versions = backend
        .versions(worktree, Trusted, &key, file.renamed_from.as_deref())
        .unwrap();
    let path = file.path.display();
    assert_eq!(
        versions.old_source.path,
        file.renamed_from.as_ref().unwrap_or(&file.path).clone()
    );
    assert_eq!(versions.new_source.path, file.path);
    assert!(matches!(versions.old_source.origin, FileOrigin::Commit(_)));
    match &key.source {
        Source::Uncommitted => assert_eq!(versions.new_source.origin, FileOrigin::Worktree),
        Source::Commit(sha) => assert_eq!(
            versions.new_source.origin,
            FileOrigin::Commit(Some(sha.to_string()))
        ),
    }
    match file.status() {
        FileStatus::Added | FileStatus::Untracked => {
            assert_eq!(versions.old, Version::Missing, "{path} is new");
        }
        FileStatus::Deleted => {
            assert_eq!(versions.new, Version::Missing, "{path} is deleted");
        }
        FileStatus::Renamed => {
            assert!(file.renamed_from.is_some(), "{path} has no old path");
            assert_ne!(
                versions.old,
                Version::Missing,
                "{path} has no old version at its old path"
            );
            let at_new_path = backend.versions(worktree, Trusted, &key, None).unwrap();
            assert_eq!(
                at_new_path.old,
                Version::Missing,
                "{path} has an old version at its new path"
            );
        }
        FileStatus::Modified | FileStatus::Conflicted => {}
    }
    versions
}

/// Checks that `result` went ahead exactly when the changes' rule `allowed` it, and says whether
/// it did.
fn as_ruled<T>(result: anyhow::Result<T>, allowed: bool, what: &str) -> bool {
    match result {
        Ok(_) => assert!(allowed, "{what} went ahead, though the changes refuse it"),
        Err(error) => assert!(
            !allowed,
            "{what} failed, though the changes allow it: {error}"
        ),
    }
    allowed
}

/// Each file is all staged when `staged` says so, and else all unstaged.
fn assert_staged(files: &[FileChange], staged: impl Fn(&FileChange) -> bool) {
    for file in files {
        let expected = if staged(file) {
            Staging::Staged
        } else {
            Staging::Unstaged
        };
        assert_eq!(file.staging(), expected, "{}", file.path.display());
    }
}

fn find<'a>(
    files: impl IntoIterator<Item = &'a FileChange>,
    statuses: &[FileStatus],
    what: &str,
) -> &'a FileChange {
    files
        .into_iter()
        .find(|file| statuses.contains(&file.status()))
        .unwrap_or_else(|| panic!("the worktree needs {what}"))
}

/// What to pass `set_staged` for all of each file. Unstaging a rename takes the path it came from
/// too.
fn paths(files: &[FileChange], staged: bool) -> Vec<PathBuf> {
    files
        .iter()
        .flat_map(|file| {
            let from = file.renamed_from.iter().filter(|_| !staged);
            from.chain([&file.path])
        })
        .cloned()
        .collect()
}

/// `path` with its symlinks resolved, since Git reports a temporary folder on macOS by its real
/// path under `/private`. A fake's paths aren't on disk, so they stay as they are.
fn resolved(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn nothing_stored_reads_as_empty(backend: &dyn ConfigBackend) {
    assert_eq!(backend.read_settings().unwrap(), "");
    assert_eq!(backend.read_trusted().unwrap(), "");
    assert_eq!(backend.read_themes().unwrap(), []);
}

/// Each write replaces the whole file, and leaves the settings alone.
fn written_trust_reads_back(backend: &dyn ConfigBackend) {
    backend.write_settings("theme = \"nord\"\n").unwrap();
    for text in ["repositories = [\"/code/a\"]\n", ""] {
        backend.write_trusted(text).unwrap();
        assert_eq!(backend.read_trusted().unwrap(), text, "{text:?}");
    }
    assert_eq!(backend.read_settings().unwrap(), "theme = \"nord\"\n");
}

/// Each write replaces the whole file, down to nothing, and keeps its line endings as written.
fn written_settings_read_back(backend: &dyn ConfigBackend) {
    for text in [
        "density = \"dense\"\ntheme = \"nord\"\n",
        "theme = \"nord\"\n",
        "density = \"dense\"\r\ntheme = \"nord\"\r\n",
        "theme = \"nord\"",
        "",
    ] {
        backend.write_settings(text).unwrap();
        assert_eq!(backend.read_settings().unwrap(), text, "{text:?}");
    }
}

/// Asking where the file is, to open it, keeps what it holds.
fn opening_settings_never_changes_them(backend: &dyn ConfigBackend) {
    let text = "theme = \"nord\"\n";
    backend.write_settings(text).unwrap();
    backend.settings_file().unwrap();
    assert_eq!(backend.read_settings().unwrap(), text);
}

fn a_project_file_is_replaced_by_each_write(backend: &dyn ConfigBackend) {
    assert_eq!(backend.read_projects().unwrap(), []);
    for text in ["theme = \"tarkka-paper\"\n", "density = \"dense\"\n"] {
        backend.write_project("tarkka", text).unwrap();
        let project = TomlFile::new("tarkka", text);
        assert_eq!(backend.read_projects().unwrap(), [project]);
    }
}

fn a_written_theme_reads_back_and_is_never_replaced(backend: &dyn ConfigBackend) {
    let theme = TomlFile::new("nord-copy", "extends = \"nord\"\n");
    backend.write_theme(&theme.name, &theme.text).unwrap();
    assert_eq!(backend.read_themes().unwrap(), std::slice::from_ref(&theme));
    assert!(backend.write_theme(&theme.name, "").is_err());
    assert_eq!(backend.read_themes().unwrap(), [theme]);
}

/// Every uncommitted file on disk is listed, and a deleted one isn't.
fn files_are_what_is_on_disk(backend: &dyn GitBackend, worktree: &Path) {
    let listed = backend.files(worktree, Trusted).unwrap();
    for file in backend
        .changes(worktree, Trusted, 0, None)
        .unwrap()
        .uncommitted
    {
        let deleted = [file.index, file.worktree].contains(&Some(FileStatus::Deleted));
        assert_eq!(
            listed.files.contains(&file.path),
            !deleted,
            "{} listed: {:?}",
            file.path.display(),
            listed.files
        );
    }
    for ignored in listed.ignored_files.iter().chain(&listed.ignored_folders) {
        assert!(
            !listed.files.contains(ignored),
            "{} is ignored",
            ignored.display()
        );
    }
}

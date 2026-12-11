//! Application state, and the traits that I/O backends implement for it.

mod backend;
mod changes;
mod claims;
mod clock;
mod config;
mod conflict;
mod desktop;
mod diff;
mod document;
#[cfg(any(test, feature = "fixtures"))]
pub mod fixtures;
mod generation;
mod git;
mod git_problem;
mod language_server;
mod load;
mod notice;
mod notices;
mod project_file;
mod projects;
mod queue;
mod recent;
mod toml_file;
mod unmerged;
mod worktree_files;

pub use backend::{Backend, Failure};
pub use changes::{
    Base, Changes, Commit, FileChange, FileKey, FileStatus, InProgress, Merging, Rebasing, Source,
    Staging, Stash, Symbol, SymbolKind, Upstream, short_sha,
};
pub use claims::{Claim, Claims};
pub use config::{ConfigBackend, ConfigEvent, ConfigFiles};
pub use conflict::{Conflict, ConflictSide, conflicts, taking};
pub use desktop::Desktop;
pub use diff::{
    ChangedLines, FileOrigin, FileSource, FileVersions, LineDiff, Version, changed_words,
};
pub use document::{
    Document, DocumentEvent, DocumentSide, DocumentSnapshot, LinesStamp, SyntaxViewport,
};
pub(crate) use generation::Ticket;
pub use git::{
    Checkout, ConflictSides, GitBackend, Identity, Merged, Prompts, Reconcile, Repository, Restore,
    Restored, remote_key,
};
pub use git_problem::{GitProblem, GitVersion, Platform};
pub use language::{Comment, TokenRole, TokenSpan};
pub use language_server::{
    Definition, Diagnostic, DiagnosticSeverity, FileEvent, Hover, InlayHint, InlayHintKind,
    LanguageServerBackend, LanguageSession, Reply, ServerProvider, SessionFile, Stamped, Started,
    Starting,
};
pub use load::Load;
pub use notice::{FixtureGap, Notice, Origin, Severity};
pub use notices::{Held, Notices};
pub use project_file::{PROJECT_FILE, ProjectFile, RunConfig};
pub use projects::{
    Branch, Finished, GitWork, Opened, Operation, PROJECT_THEMES, Project, ProjectId, Projects,
    ProjectsEvent, RemoteBranch, Tracking, Trust, TrustedRepositories, Work, WorkKind, Worktree,
    stash_conflicted, stopped_on_conflicts,
};
pub use recent::{RecentBackend, RecentProject};
pub use text::Rope;
pub use toml_file::TomlFile;
pub use unmerged::{Loss, Unmerged};
pub use worktree_files::WorktreeFiles;

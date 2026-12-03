//! The servers Pensive knows how to start.

use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ServerKind {
    RustAnalyzer,
    TsGo,
}

/// An executable to start, and its arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ServerCommand {
    pub program: PathBuf,
    pub args: Vec<String>,
}

impl ServerKind {
    pub const ALL: [Self; 2] = [Self::RustAnalyzer, Self::TsGo];

    /// Its executable's name, which is also its provider ID.
    pub fn program(self) -> &'static str {
        match self {
            Self::RustAnalyzer => "rust-analyzer",
            Self::TsGo => "tsgo",
        }
    }

    pub fn named(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.program() == id)
    }

    /// The registry's IDs for the languages it analyzes.
    pub fn languages(self) -> &'static [&'static str] {
        match self {
            Self::RustAnalyzer => &["rust"],
            Self::TsGo => &["typescript", "tsx", "javascript"],
        }
    }

    /// For what the user reads, such as "Setting up JavaScript/TypeScript support".
    pub fn label(self) -> &'static str {
        match self {
            Self::RustAnalyzer => "Rust",
            Self::TsGo => "JavaScript/TypeScript",
        }
    }

    pub fn command(self, program: PathBuf) -> ServerCommand {
        ServerCommand {
            program,
            args: match self {
                Self::RustAnalyzer => vec![],
                Self::TsGo => vec!["--lsp".into(), "--stdio".into()],
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_ids_name_each_server() {
        for kind in ServerKind::ALL {
            assert_eq!(ServerKind::named(kind.program()), Some(kind));
        }
        assert_eq!(ServerKind::named("ts-go"), None);
    }
}

//! The servers Pensive knows how to start, and finding one already installed.

use std::path::{Path, PathBuf};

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

    /// The server a project installed for itself, then one on `paths`, the `PATH` folders. A
    /// project's own tsgo comes first, as its build uses that version.
    pub fn discover(self, root: &Path, paths: &[PathBuf]) -> Option<ServerCommand> {
        if self == Self::TsGo {
            for directory in root.ancestors().chain(paths.iter().map(PathBuf::as_path)) {
                if let Some(program) = npm_binary(directory) {
                    return Some(self.command(program));
                }
            }
            // npm's shim is a script there, which can't be started as a process directly.
            #[cfg(not(windows))]
            for directory in root.ancestors() {
                let program = directory.join("node_modules/.bin/tsgo");
                if program.is_file() {
                    return Some(self.command(program));
                }
            }
        }
        paths
            .iter()
            .map(|directory| {
                directory.join(format!(
                    "{}{}",
                    self.program(),
                    std::env::consts::EXE_SUFFIX
                ))
            })
            .find(|program| program.is_file())
            .map(|program| self.command(program))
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

/// tsgo's native executable inside the npm package for this platform, under `directory`.
fn npm_binary(directory: &Path) -> Option<PathBuf> {
    let os = match std::env::consts::OS {
        "windows" => "win32",
        "macos" => "darwin",
        os => os,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        arch => arch,
    };
    let package = format!(
        "@typescript/native-preview-{os}-{arch}/lib/tsgo{}",
        std::env::consts::EXE_SUFFIX
    );
    let mut modules = vec![
        directory.join("node_modules"),
        directory.join("node_modules/@typescript/native-preview/node_modules"),
    ];
    // pnpm links the wrapper into a store whose platform package is beside it.
    if let Ok(wrapper) = directory
        .join("node_modules/@typescript/native-preview")
        .canonicalize()
        && let Some(parent) = wrapper.parent().and_then(Path::parent)
    {
        modules.push(parent.to_path_buf());
    }
    modules
        .into_iter()
        .map(|modules| modules.join(&package))
        .find(|program| program.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn npm_package() -> String {
        let os = match std::env::consts::OS {
            "windows" => "win32",
            "macos" => "darwin",
            os => os,
        };
        let arch = match std::env::consts::ARCH {
            "x86_64" => "x64",
            "aarch64" => "arm64",
            arch => arch,
        };
        format!(
            "node_modules/@typescript/native-preview-{os}-{arch}/lib/tsgo{}",
            std::env::consts::EXE_SUFFIX
        )
    }

    #[test]
    fn a_server_on_the_path_must_be_a_file() {
        let folder = tempfile::tempdir().unwrap();
        let program = folder
            .path()
            .join(format!("rust-analyzer{}", std::env::consts::EXE_SUFFIX));
        let paths = [folder.path().to_path_buf()];
        std::fs::create_dir(&program).unwrap();
        assert_eq!(
            ServerKind::RustAnalyzer.discover(folder.path(), &paths),
            None
        );
        std::fs::remove_dir(&program).unwrap();
        std::fs::write(&program, "an executable").unwrap();
        let found = ServerKind::RustAnalyzer
            .discover(folder.path(), &paths)
            .unwrap();
        assert_eq!(found.program, program);
        assert!(found.args.is_empty());
    }

    #[test]
    fn a_projects_own_tsgo_comes_first_even_from_a_nested_folder() {
        let folder = tempfile::tempdir().unwrap();
        let program = folder.path().join(npm_package());
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        std::fs::write(&program, "an executable").unwrap();
        let nested = folder.path().join("packages/app");
        std::fs::create_dir_all(&nested).unwrap();
        let found = ServerKind::TsGo.discover(&nested, &[]).unwrap();
        assert_eq!(found.program, program);
        assert_eq!(found.args, ["--lsp", "--stdio"]);

        // npm -g can nest the platform package below the wrapper.
        let global = folder.path().join("global");
        let nested_program = global
            .join("node_modules/@typescript/native-preview")
            .join(npm_package());
        std::fs::create_dir_all(nested_program.parent().unwrap()).unwrap();
        std::fs::write(&nested_program, "an executable").unwrap();
        assert_eq!(npm_binary(&global).unwrap(), nested_program);
    }

    #[test]
    fn provider_ids_name_each_server() {
        for kind in ServerKind::ALL {
            assert_eq!(ServerKind::named(kind.program()), Some(kind));
        }
        assert_eq!(ServerKind::named("ts-go"), None);
    }
}

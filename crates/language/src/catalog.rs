//! Bundled catalog: each language's filenames and extensions, and how it writes a comment.

use crate::{Comment, LanguageRegistration, syntax};

/// The bundled languages that write a comment each way. A language left out has no comments, or
/// none Tarkka knows.
const COMMENTS: &[(Comment, &[&str])] = &[
    (
        Comment::Line("//"),
        &[
            "asciidoc",
            "c",
            "c-sharp",
            "cedar",
            "cedarschema",
            "cpp",
            "d",
            "dart",
            "devicetree",
            "dot",
            "fsharp",
            "gleam",
            "glsl",
            "go",
            "groovy",
            "hlsl",
            "java",
            "javascript",
            "json",
            "kdl",
            "kotlin",
            "objc",
            "odin",
            "php",
            "proto",
            "rescript",
            "ron",
            "rust",
            "scala",
            "scss",
            "solidity",
            "swift",
            "thrift",
            "tsx",
            "typescript",
            "typst",
            "verilog",
            "wit",
            "zig",
        ],
    ),
    (
        Comment::Line("#"),
        &[
            "awk",
            "bash",
            "caddy",
            "capnp",
            "cmake",
            "dockerfile",
            "elixir",
            "fish",
            "gitattributes",
            "graphql",
            "hcl",
            "ini",
            "jq",
            "julia",
            "just",
            "kconfig",
            "make",
            "meson",
            "ninja",
            "nix",
            "perl",
            "powershell",
            "python",
            "r",
            "rego",
            "ruby",
            "sparql",
            "ssh-config",
            "starlark",
            "textproto",
            "toml",
            "uiua",
            "yaml",
            "zsh",
        ],
    ),
    (
        Comment::Line("--"),
        &[
            "ada", "agda", "elm", "haskell", "idris", "lean", "lua", "sql", "vhdl",
        ],
    ),
    (
        Comment::Line(";"),
        &[
            "asm",
            "clojure",
            "commonlisp",
            "elisp",
            "query",
            "scheme",
            "x86asm",
        ],
    ),
    (
        Comment::Line("%"),
        &["erlang", "matlab", "postscript", "prolog"],
    ),
    (Comment::Line("REM"), &["batch"]),
    (Comment::Line("'"), &["vb"]),
    (Comment::Line("\""), &["vim"]),
    (Comment::Line("\\*"), &["tlaplus"]),
    (Comment::Block("/*", "*/"), &["css"]),
    (
        Comment::Block("<!--", "-->"),
        &["html", "markdown", "svelte", "vue", "xml"],
    ),
    (Comment::Block("{#", "#}"), &["jinja2"]),
    (Comment::Block("(*", "*)"), &["ocaml"]),
];

fn comment(language: &str) -> Option<Comment> {
    let (comment, _) = COMMENTS
        .iter()
        .find(|(_, languages)| languages.contains(&language))?;
    Some(*comment)
}

pub(crate) fn registrations() -> Vec<LanguageRegistration> {
    let entries: &[(&str, &[&str], &[&str])] = &[
        ("ada", &[], &["ada"]),
        ("agda", &[], &["agda"]),
        ("asciidoc", &[], &["adoc", "asciidoc"]),
        ("asm", &[], &["asm", "assembly"]),
        ("awk", &[], &["awk"]),
        (
            "bash",
            &[".bashrc", ".bash_profile"],
            &["bash", "sh", "shell"],
        ),
        ("batch", &[], &["bat", "batch", "cmd"]),
        ("c", &[], &["c", "h"]),
        ("c-sharp", &[], &["c-sharp", "cs", "csharp"]),
        ("caddy", &[], &["caddy"]),
        ("capnp", &[], &["capnp"]),
        ("cedar", &[], &["cedar"]),
        ("cedarschema", &[], &["cedarschema"]),
        ("clojure", &[], &["clj", "clojure"]),
        ("cmake", &["cmakelists.txt"], &["cmake"]),
        ("cobol", &[], &["cbl", "cob", "cobol", "cpy"]),
        ("commonlisp", &[], &["cl", "commonlisp", "lisp"]),
        ("cpp", &[], &["cxx", "hxx", "hh", "cc", "c++", "cpp", "hpp"]),
        ("css", &[], &["css"]),
        ("d", &[], &["d", "dlang"]),
        ("dart", &[], &["dart"]),
        ("devicetree", &[], &["devicetree"]),
        ("diff", &[], &["diff", "patch"]),
        (
            "dockerfile",
            &["dockerfile", "containerfile"],
            &["docker", "dockerfile"],
        ),
        ("dot", &[], &["dot"]),
        ("elisp", &[], &["el", "elisp", "emacs-lisp"]),
        ("elixir", &[], &["elixir", "ex", "exs"]),
        ("elm", &[], &["elm"]),
        ("erlang", &[], &["erl", "erlang"]),
        ("fish", &[], &["fish"]),
        ("fsharp", &[], &["f#", "fs", "fsharp"]),
        ("gitattributes", &[".gitattributes"], &["gitattributes"]),
        ("gleam", &[], &["gleam"]),
        ("glsl", &[], &["frag", "glsl", "vert"]),
        ("go", &[], &["go", "golang"]),
        ("graphql", &[], &["gql", "graphql"]),
        (
            "groovy",
            &["jenkinsfile"],
            &["gradle", "groovy", "gsh", "gvy", "gy"],
        ),
        ("haskell", &[], &["haskell", "hs"]),
        ("hcl", &[], &["hcl", "terraform", "tf"]),
        ("hlsl", &[], &["hlsl"]),
        ("html", &[], &["htm", "html"]),
        ("idris", &[], &["idr", "idris"]),
        ("ini", &[".gitconfig"], &["cfg", "conf", "ini"]),
        ("java", &[], &["java"]),
        (
            "javascript",
            &[],
            &["cjs", "javascript", "js", "jsx", "mjs"],
        ),
        ("jinja2", &[], &["j2", "jinja", "jinja2"]),
        ("jq", &[], &["jq"]),
        ("jsdoc", &[], &["jsdoc"]),
        ("json", &[], &["json", "jsonc"]),
        ("julia", &[], &["jl", "julia"]),
        ("just", &["justfile", ".justfile"], &["just"]),
        ("kconfig", &[], &["kconfig"]),
        ("kdl", &[], &["kdl"]),
        ("kotlin", &[], &["kotlin", "kt", "kts"]),
        ("lean", &[], &["lean"]),
        ("lua", &[], &["lua"]),
        ("make", &["makefile", "gnumakefile"], &["make"]),
        ("markdown", &[], &["markdown", "md", "mdx"]),
        ("matlab", &[], &["m", "matlab"]),
        ("meson", &["meson.build", "meson.options"], &["meson"]),
        ("ninja", &[], &["ninja"]),
        ("nix", &[], &["nix"]),
        ("objc", &[], &["mm", "objc", "objective-c"]),
        ("ocaml", &[], &["mli", "ml", "ocaml"]),
        ("odin", &[], &["odin"]),
        ("perl", &[], &["perl", "pl", "pm"]),
        ("php", &[], &["php"]),
        ("postscript", &[], &["postscript", "ps"]),
        ("powershell", &[], &["powershell", "ps1", "pwsh"]),
        ("prolog", &[], &["pro", "prolog"]),
        ("proto", &[], &["proto", "protobuf"]),
        ("python", &[], &["py", "py3", "python", "python3"]),
        ("query", &[], &["query", "scm"]),
        ("r", &[], &["r", "rlang"]),
        ("regex", &[], &["regex"]),
        ("rego", &[], &["opa", "rego"]),
        ("rescript", &[], &["res", "rescript"]),
        ("ron", &[], &["ron"]),
        ("ruby", &[], &["rb", "ruby"]),
        ("rust", &[], &["rs", "rust"]),
        ("scala", &[], &["scala"]),
        ("scheme", &[], &["rkt", "scheme", "ss"]),
        ("scss", &[], &["sass", "scss"]),
        ("solidity", &[], &["sol", "solidity"]),
        ("sparql", &[], &["rq", "sparql"]),
        (
            "sql",
            &[],
            &["mysql", "postgres", "postgresql", "sql", "sqlite"],
        ),
        ("ssh-config", &[], &["ssh-config"]),
        (
            "starlark",
            &["build", "workspace", "build.bazel", "workspace.bazel"],
            &["bazel", "bzl", "starlark"],
        ),
        ("styx", &[], &["styx"]),
        ("svelte", &[], &["svelte"]),
        ("swift", &[], &["swift"]),
        ("text", &[], &["txt", "text"]),
        ("textproto", &[], &["pbtxt", "textpb", "textproto"]),
        ("thrift", &[], &["thrift"]),
        ("tlaplus", &[], &["tla", "tlaplus"]),
        (
            "toml",
            &["cargo.lock", "uv.lock", "poetry.lock", "pdm.lock"],
            &["toml"],
        ),
        ("tsx", &[], &["tsx"]),
        ("typescript", &[], &["cts", "mts", "ts", "typescript"]),
        ("typst", &[], &["typ", "typst"]),
        ("uiua", &[], &["ua", "uiua"]),
        ("vb", &[], &["vb", "vbnet", "visualbasic"]),
        ("verilog", &[], &["sv", "systemverilog", "v", "verilog"]),
        ("vhdl", &[], &["vhd", "vhdl"]),
        ("vim", &[], &["vim", "viml", "vimscript"]),
        ("vue", &[], &["vue"]),
        ("wit", &[], &["wasm-interface", "wit"]),
        ("x86asm", &[], &["nasm", "x86", "x86asm"]),
        ("xml", &[], &["svg", "xml", "xsl", "xslt"]),
        ("yaml", &[], &["yaml", "yml"]),
        ("yuri", &[], &["yuri"]),
        ("zig", &[], &["zig"]),
        ("zsh", &[".zshrc", ".zprofile"], &["zsh"]),
    ];
    entries
        .iter()
        .map(|(id, filenames, extensions)| {
            let mut registration = LanguageRegistration::new(*id);
            registration.filenames = filenames.iter().map(|name| (*name).into()).collect();
            registration.extensions = extensions
                .iter()
                .map(|extension| (*extension).into())
                .collect();
            registration.aliases = registration.extensions.clone();
            registration.comment = comment(id);
            registration.providers.extend(syntax::registration(id));
            registration
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_language_with_a_comment_is_in_the_catalog_once() {
        let catalog = registrations();
        let mut listed: Vec<&str> = Vec::new();
        for (_, languages) in COMMENTS {
            listed.extend(*languages);
        }
        for language in &listed {
            let found = catalog.iter().any(|entry| entry.id == *language);
            assert!(found, "{language} isn't a bundled language");
        }
        let count = listed.len();
        listed.sort_unstable();
        listed.dedup();
        assert_eq!(listed.len(), count, "a language is listed twice");
    }
}

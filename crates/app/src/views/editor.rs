//! Shared by the code editor: the save action and the language of a file.

use gpui_kit::*;

actions!(editor, [Save]);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("ctrl-s", Save, Some("FileEditor")), KeyBinding::new("cmd-s", Save, Some("FileEditor"))]);
}

/// A language name the editor knows, from a file name.
pub fn language_of(name: &str) -> &'static str {
    let base = name.rsplit('/').next().unwrap_or(name);
    let lower = base.to_ascii_lowercase();
    // Names MyRemote matches by themselves (codeLanguage.ts).
    match lower.as_str() {
        ".bashrc" | ".bash_profile" | ".profile" | ".zshrc" | ".bash_aliases" => return "bash",
        "makefile" | "gnumakefile" => return "make",
        "cmakelists.txt" => return "cmake",
        _ => {}
    }
    let ext = if lower.contains('.') { lower.rsplit('.').next().unwrap_or_default() } else { "" };
    match ext {
        "rs" => "rust",
        "go" => "go",
        "py" | "pyw" => "python",
        "js" | "mjs" | "cjs" | "jsx" => "javascript",
        "ts" | "mts" | "cts" => "typescript",
        "tsx" => "tsx",
        "json" | "jsonc" => "json",
        "yml" | "yaml" => "yaml",
        "toml" => "toml",
        "sh" | "bash" | "zsh" => "bash",
        "md" | "markdown" | "mdx" => "markdown",
        "html" | "htm" | "xhtml" => "html",
        "css" | "scss" => "css",
        "c" | "h" => "c",
        "cpp" | "hpp" | "cc" | "cxx" | "hh" => "cpp",
        "cs" => "csharp",
        "java" => "java",
        "kt" | "kts" => "kotlin",
        "scala" => "scala",
        "swift" => "swift",
        "sql" => "sql",
        "php" | "phtml" => "php",
        "rb" => "ruby",
        "lua" => "lua",
        "zig" => "zig",
        "ex" | "exs" => "elixir",
        "erb" => "erb",
        "ejs" => "ejs",
        "graphql" | "gql" => "graphql",
        "proto" => "proto",
        "diff" | "patch" => "diff",
        "mk" => "make",
        "cmake" => "cmake",
        "svelte" => "svelte",
        "astro" => "astro",
        _ => "text",
    }
}

/// The language of a file, also from its first line ("#!/bin/sh").
pub fn language_for(path: &str, first_line: &str) -> &'static str {
    let by_name = language_of(path);
    if by_name != "text" || !first_line.starts_with("#!") {
        return by_name;
    }
    let l = first_line;
    let has = |w: &str| l.split(|c: char| !c.is_ascii_alphanumeric() && c != '.').any(|t| t == w || (w == "python" && t.starts_with("python")));
    if has("sh") || has("bash") || has("zsh") || has("dash") {
        "bash"
    } else if has("python") {
        "python"
    } else if has("node") {
        "javascript"
    } else if has("ruby") {
        "ruby"
    } else if has("php") {
        "php"
    } else {
        "text"
    }
}

/// The language as MyRemote's status bar names it (CodeMirror's names;
/// "Teks" without one).
pub fn language_label(lang: &str) -> &'static str {
    match lang {
        "rust" => "Rust",
        "go" => "Go",
        "python" => "Python",
        "javascript" => "JavaScript",
        "typescript" => "TypeScript",
        "tsx" => "TSX",
        "json" => "JSON",
        "yaml" => "YAML",
        "toml" => "TOML",
        "bash" => "Shell",
        "markdown" => "Markdown",
        "html" => "HTML",
        "css" => "CSS",
        "c" => "C",
        "cpp" => "C++",
        "csharp" => "C#",
        "java" => "Java",
        "kotlin" => "Kotlin",
        "scala" => "Scala",
        "swift" => "Swift",
        "sql" => "SQL",
        "php" => "PHP",
        "ruby" => "Ruby",
        "lua" => "Lua",
        "zig" => "Zig",
        "elixir" => "Elixir",
        "erb" => "ERB",
        "ejs" => "EJS",
        "graphql" => "GraphQL",
        "proto" => "Protobuf",
        "diff" => "Diff",
        "make" => "Makefile",
        "cmake" => "CMake",
        "svelte" => "Svelte",
        "astro" => "Astro",
        _ => "Teks",
    }
}

/// Shell highlighting as MyRemote's CodeMirror shell mode colors it:
/// keywords, strings, comments, numbers and `-options`; command names
/// (`echo`, `grep`) and `$variables` keep the text color.
const BASH_HIGHLIGHTS: &str = r#"
[(string) (raw_string) (heredoc_body) (heredoc_start)] @string
["case" "do" "done" "elif" "else" "esac" "export" "fi" "for" "function" "if" "in" "select" "then" "unset" "until" "while"] @keyword
(comment) @comment
(file_descriptor) @number
(number) @number
((word) @number (#match? @number "^[0-9]+$"))
[(command_substitution) (process_substitution) (expansion) (simple_expansion)] @embedded
["$" "&&" ">" ">>" "<" "|"] @operator
((command argument: (word) @attribute) (#match? @attribute "^-"))
"#;

/// Registers OpenRemote's grammars over the bundled ones (once, at start).
pub fn register_languages() {
    use gpui_kit::component::highlighter::{LanguageConfig, LanguageRegistry};
    let bash = LanguageConfig::new("bash", tree_sitter::Language::new(tree_sitter_bash::LANGUAGE), vec![], BASH_HIGHLIGHTS, "", "");
    LanguageRegistry::singleton().register("bash", &bash);
}

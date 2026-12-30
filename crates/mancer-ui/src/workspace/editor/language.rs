//! Map a file path to a tree-sitter language name.

/// The tree-sitter language for `path`, or `text` when none is known.
pub(crate) fn language_from_path(path: &str) -> &'static str {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    let by_name = match name.as_str() {
        "makefile" | "gnumakefile" | "justfile" => Some("make"),
        "cmakelists.txt" => Some("cmake"),
        "cargo.lock" | "uv.lock" | "poetry.lock" | "pipfile" => Some("toml"),
        "gemfile" | "rakefile" | "podfile" | "vagrantfile" => Some("ruby"),
        ".bashrc" | ".bash_profile" | ".bash_aliases" | ".profile" | ".zshrc" | ".zshenv"
        | ".zprofile" | ".envrc" | "pkgbuild" => Some("bash"),
        ".babelrc" | ".eslintrc" | "flake.lock" => Some("json"),
        _ => None,
    };
    if let Some(language) = by_name {
        return language;
    }
    let extension = name
        .rsplit_once('.')
        .filter(|(stem, _)| !stem.is_empty())
        .map_or("", |(_, extension)| extension);
    match extension {
        "astro" => "astro",
        "sh" | "bash" | "zsh" | "ksh" => "bash",
        "c" | "h" => "c",
        "cmake" => "cmake",
        "cs" | "csx" => "csharp",
        "cpp" | "cc" | "cxx" | "c++" | "hpp" | "hh" | "hxx" | "h++" | "ino" => "cpp",
        "css" | "scss" | "less" => "css",
        "diff" | "patch" => "diff",
        "ejs" => "ejs",
        "ex" | "exs" | "heex" => "elixir",
        "erb" => "erb",
        "go" => "go",
        "graphql" | "gql" | "graphqls" => "graphql",
        "html" | "htm" | "xhtml" => "html",
        "java" => "java",
        "js" | "mjs" | "cjs" | "jsx" => "javascript",
        "json" | "jsonc" | "json5" | "geojson" | "webmanifest" | "ipynb" => "json",
        "kt" | "kts" | "ktm" => "kotlin",
        "lua" => "lua",
        "mk" | "mak" | "just" => "make",
        "md" | "markdown" | "mdx" | "mdown" => "markdown",
        "php" | "phtml" | "php3" | "php4" | "php5" => "php",
        "proto" => "proto",
        "py" | "pyi" | "pyw" => "python",
        "rb" | "rake" | "gemspec" | "ru" => "ruby",
        "rs" => "rust",
        "scala" | "sc" | "sbt" => "scala",
        "sql" => "sql",
        "svelte" => "svelte",
        "swift" => "swift",
        "toml" => "toml",
        "tsx" => "tsx",
        "ts" | "mts" | "cts" => "typescript",
        "yaml" | "yml" => "yaml",
        "zig" | "zon" => "zig",
        _ => "text",
    }
}

/// Whether tree-sitter parse errors for `path` are reliable enough to show.
///
/// Dialects, templates, and macro-heavy grammars report errors on valid files.
pub(super) fn checks_syntax(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    let loose_file = name.ends_with(".jsonc")
        || name.ends_with(".json5")
        || name.ends_with(".heex")
        || name.ends_with(".zon")
        || name.ends_with(".d.ts")
        || name.ends_with(".ipynb")
        || name.starts_with("tsconfig")
        || name.starts_with("jsconfig")
        || name.starts_with(".babelrc")
        || name.starts_with(".eslintrc")
        || path.contains(".vscode/")
        || path.contains(".devcontainer/");
    if loose_file {
        return false;
    }
    matches!(
        language_from_path(path),
        "csharp"
            | "elixir"
            | "go"
            | "graphql"
            | "java"
            | "javascript"
            | "json"
            | "lua"
            | "proto"
            | "python"
            | "rust"
            | "toml"
            | "tsx"
            | "typescript"
            | "yaml"
            | "zig"
    )
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::highlighter::LanguageRegistry;

    use super::*;

    #[test]
    fn every_mapped_language_has_a_grammar() {
        let files = [
            "a.astro",
            "a.sh",
            "a.c",
            "a.cmake",
            "a.cs",
            "a.cpp",
            "a.css",
            "a.diff",
            "a.ejs",
            "a.ex",
            "a.erb",
            "a.go",
            "a.graphql",
            "a.html",
            "a.java",
            "a.js",
            "a.json",
            "a.kt",
            "a.lua",
            "a.mk",
            "a.md",
            "a.php",
            "a.proto",
            "a.py",
            "a.rb",
            "a.rs",
            "a.scala",
            "a.sql",
            "a.svelte",
            "a.swift",
            "a.toml",
            "a.tsx",
            "a.ts",
            "a.yaml",
            "a.zig",
        ];
        for file in files {
            let language = language_from_path(file);
            let config = LanguageRegistry::singleton().language(language);
            assert!(
                config.is_some_and(|config| config.has_grammar()),
                "{file} -> {language}"
            );
        }
    }

    #[test]
    fn known_file_names_map_without_an_extension() {
        assert_eq!(language_from_path("Makefile"), "make");
        assert_eq!(language_from_path("CMakeLists.txt"), "cmake");
        assert_eq!(language_from_path("Cargo.lock"), "toml");
        assert_eq!(language_from_path("home/.zshrc"), "bash");
    }

    #[test]
    fn jsx_and_tsx_use_grammars_that_parse_markup() {
        assert_eq!(language_from_path("app.tsx"), "tsx");
        assert_eq!(language_from_path("app.jsx"), "javascript");
    }

    #[test]
    fn a_dot_in_a_folder_name_is_not_an_extension() {
        assert_eq!(language_from_path("pkg.rs/LICENSE"), "text");
        assert_eq!(language_from_path(".json"), "text");
    }

    #[test]
    fn loose_dialects_skip_syntax_checks() {
        assert!(checks_syntax("src/main.rs"));
        assert!(!checks_syntax("tsconfig.json"));
        assert!(!checks_syntax(".vscode/settings.json"));
        assert!(!checks_syntax("README.md"));
        assert!(!checks_syntax("query.sql"));
    }
}

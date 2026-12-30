//! Known language servers and where they are installed.

use std::ffi::OsStr;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use super::catalog::{self, Release};
use super::install::servers_dir;

/// One language server command.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ServerSpec {
    pub(crate) program: &'static str,
    pub(crate) args: &'static [&'static str],
}

const fn spec(program: &'static str, args: &'static [&'static str]) -> ServerSpec {
    ServerSpec { program, args }
}

const STDIO: &[&str] = &["--stdio"];

const ASTRO: &[ServerSpec] = &[spec("astro-ls", STDIO)];
const BASH: &[ServerSpec] = &[spec("bash-language-server", &["start"])];
const CLANGD: &[ServerSpec] = &[spec("clangd", &[])];
const CMAKE: &[ServerSpec] = &[
    spec("neocmakelsp", &["stdio"]),
    spec("cmake-language-server", &[]),
];
const CSHARP: &[ServerSpec] = &[spec("csharp-ls", &[])];
const CSS: &[ServerSpec] = &[spec("vscode-css-language-server", STDIO)];
const ELIXIR: &[ServerSpec] = &[spec("elixir-ls", &[]), spec("expert", STDIO)];
const GO: &[ServerSpec] = &[spec("gopls", &[])];
const GRAPHQL: &[ServerSpec] = &[spec("graphql-lsp", &["server", "-m", "stream"])];
const HTML: &[ServerSpec] = &[spec("vscode-html-language-server", STDIO)];
const JAVA: &[ServerSpec] = &[spec("jdtls", &[])];
const JSON: &[ServerSpec] = &[spec("vscode-json-language-server", STDIO)];
const KOTLIN: &[ServerSpec] = &[spec("kotlin-language-server", &[])];
const LUA: &[ServerSpec] = &[spec("lua-language-server", &[])];
const MARKDOWN: &[ServerSpec] = &[spec("marksman", &["server"])];
const PHP: &[ServerSpec] = &[
    spec("intelephense", STDIO),
    spec("phpactor", &["language-server"]),
];
const PROTO: &[ServerSpec] = &[spec("buf", &["lsp", "serve"]), spec("protols", &[])];
const PYTHON: &[ServerSpec] = &[
    spec("basedpyright-langserver", STDIO),
    spec("pyright-langserver", STDIO),
    spec("ty", &["server"]),
    spec("ruff", &["server"]),
    spec("pylsp", &[]),
];
const RUBY: &[ServerSpec] = &[spec("ruby-lsp", &[]), spec("solargraph", &["stdio"])];
const RUST: &[ServerSpec] = &[spec("rust-analyzer", &[])];
const SCALA: &[ServerSpec] = &[spec("metals", &[])];
const SQL: &[ServerSpec] = &[spec("sqls", &[])];
const SVELTE: &[ServerSpec] = &[spec("svelteserver", STDIO)];
const SWIFT: &[ServerSpec] = &[spec("sourcekit-lsp", &[])];
const TOML: &[ServerSpec] = &[spec("taplo", &["lsp", "stdio"]), spec("tombi", &["lsp"])];
const TYPESCRIPT: &[ServerSpec] = &[
    spec("typescript-language-server", STDIO),
    spec("vtsls", STDIO),
];
const YAML: &[ServerSpec] = &[spec("yaml-language-server", STDIO)];
const ZIG: &[ServerSpec] = &[spec("zls", &[])];

fn candidates(language: &str) -> &'static [ServerSpec] {
    match language {
        "astro" => ASTRO,
        "bash" => BASH,
        "c" | "cpp" => CLANGD,
        "cmake" => CMAKE,
        "csharp" => CSHARP,
        "css" => CSS,
        "elixir" => ELIXIR,
        "go" => GO,
        "graphql" => GRAPHQL,
        "html" => HTML,
        "java" => JAVA,
        "json" => JSON,
        "javascript" | "typescript" | "tsx" => TYPESCRIPT,
        "kotlin" => KOTLIN,
        "lua" => LUA,
        "markdown" => MARKDOWN,
        "php" => PHP,
        "proto" => PROTO,
        "python" => PYTHON,
        "ruby" => RUBY,
        "rust" => RUST,
        "scala" => SCALA,
        "sql" => SQL,
        "svelte" => SVELTE,
        "swift" => SWIFT,
        "toml" => TOML,
        "yaml" => YAML,
        "zig" => ZIG,
        _ => &[],
    }
}

/// The LSP `languageId` for a file.
pub(crate) fn language_id(language: &'static str, path: &str) -> &'static str {
    let lower = path.to_ascii_lowercase();
    match language {
        "bash" => "shellscript",
        "tsx" => "typescriptreact",
        "javascript" if lower.ends_with(".jsx") => "javascriptreact",
        "json" if lower.ends_with(".jsonc") => "jsonc",
        "css" if lower.ends_with(".scss") => "scss",
        "css" if lower.ends_with(".less") => "less",
        "proto" => "proto",
        other => other,
    }
}

/// The first installed server for `language` on `PATH` or in the Mancer data folder.
pub(crate) fn installed(language: &str, folder: &Path) -> Option<(&'static ServerSpec, PathBuf)> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    // Unit tests must not see the servers the user downloaded.
    let downloaded = if cfg!(test) { None } else { servers_dir() };
    find_in(language, &path, downloaded.as_deref(), folder)
}

/// The release to offer when `found` is missing or only lints.
pub(super) fn offer(language: &str, found: Option<&ServerSpec>) -> Option<&'static Release> {
    match found {
        Some(spec) if spec.program != "ruff" => None,
        _ => catalog::for_language(language),
    }
}

/// A rustup proxy fails when the folder's toolchain lacks the component.
/// Use the component from the folder's toolchain, or from another installed one.
pub(super) fn resolve_rustup(name: &str, program: PathBuf, folder: &Path) -> Option<PathBuf> {
    let real = program.canonicalize().ok()?;
    if real.file_name() != Some(OsStr::new("rustup")) {
        return Some(program);
    }
    let rustup = |args: &[&str]| -> Option<String> {
        let output = std::process::Command::new(&real)
            .args(args)
            .current_dir(folder)
            .env("RUSTUP_AUTO_INSTALL", "0")
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
    };
    if let Some(found) = rustup(&["which", name]) {
        return Some(PathBuf::from(found));
    }
    let toolchains = rustup(&["toolchain", "list"])?;
    toolchains
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .find_map(|toolchain| rustup(&["which", "--toolchain", toolchain, name]))
        .map(PathBuf::from)
}

/// Search absolute `PATH` entries and then `downloaded` outside `folder`,
/// so a project cannot supply its own server.
fn find_in(
    language: &str,
    search: &OsStr,
    downloaded: Option<&Path>,
    folder: &Path,
) -> Option<(&'static ServerSpec, PathBuf)> {
    let real_folder = folder
        .canonicalize()
        .unwrap_or_else(|_| folder.to_path_buf());
    let dirs: Vec<PathBuf> = std::env::split_paths(search)
        .filter(|dir| dir.is_absolute())
        .collect();
    let usable = |candidate: PathBuf| -> Option<PathBuf> {
        let meta = candidate.metadata().ok()?;
        if !meta.is_file() || meta.permissions().mode() & 0o111 == 0 {
            return None;
        }
        let real = candidate.canonicalize().ok()?;
        (!real.starts_with(&real_folder)).then_some(candidate)
    };
    candidates(language).iter().find_map(|spec| {
        let on_path = dirs
            .iter()
            .find_map(|dir| usable(dir.join(spec.program)))
            .and_then(|program| resolve_rustup(spec.program, program, folder));
        let program = on_path.or_else(|| {
            let release = catalog::release(spec.program)?;
            usable(release.dir(downloaded?).join(release.binary))
        })?;
        Some((spec, program))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn servers_inside_the_project_are_ignored() {
        let root = std::env::temp_dir().join(format!("mancer-lsp-{}", std::process::id()));
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let program = bin.join("gopls");
        std::fs::write(&program, "").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();

        let search = bin.as_os_str();
        assert!(find_in("go", search, None, &root).is_none());
        let found = find_in("go", search, None, Path::new("/nonexistent-project"));
        assert_eq!(found.map(|(_, path)| path), Some(program));
        assert!(
            find_in(
                "go",
                OsStr::new("bin"),
                None,
                Path::new("/nonexistent-project")
            )
            .is_none()
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    fn executable(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn a_downloaded_server_replaces_a_linter() {
        let Some(release) = catalog::release("ty") else {
            return;
        };
        let root = std::env::temp_dir().join(format!("mancer-offer-{}", std::process::id()));
        let bin = root.join("bin");
        let data = root.join("data");
        let project = Path::new("/nonexistent-project");
        executable(&bin.join("ruff"));

        let (spec, _) = find_in("python", bin.as_os_str(), Some(&data), project).unwrap();
        assert_eq!(spec.program, "ruff");
        assert_eq!(offer("python", Some(spec)), Some(release));
        assert_eq!(offer("python", None), Some(release));

        let downloaded = release.dir(&data).join(release.binary);
        executable(&downloaded);
        let (spec, program) = find_in("python", bin.as_os_str(), Some(&data), project).unwrap();
        assert_eq!((spec.program, program), ("ty", downloaded));
        assert_eq!(offer("python", Some(spec)), None);
        assert!(find_in("python", OsStr::new(""), Some(&data), &root).is_none());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_rustup_proxy_without_the_component_is_missing() {
        let root = std::env::temp_dir().join(format!("mancer-proxy-{}", std::process::id()));
        let bin = root.join("bin");
        let project = root.join("project");
        std::fs::create_dir_all(&project).unwrap();
        executable(&bin.join("rustup"));
        std::fs::write(bin.join("rustup"), "#!/bin/sh\nexit 1\n").unwrap();
        std::os::unix::fs::symlink(bin.join("rustup"), bin.join("rust-analyzer")).unwrap();
        let found = find_in("rust", bin.as_os_str(), None, &project);
        assert!(found.is_none());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn language_ids_follow_the_lsp_names() {
        assert_eq!(language_id("bash", "a.sh"), "shellscript");
        assert_eq!(language_id("tsx", "a.tsx"), "typescriptreact");
        assert_eq!(language_id("javascript", "a.jsx"), "javascriptreact");
        assert_eq!(language_id("rust", "a.rs"), "rust");
    }
}

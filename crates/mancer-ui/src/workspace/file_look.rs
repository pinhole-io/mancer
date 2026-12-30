//! Glyph and color for one file tree row.

use gpui_kit::assets::IconName;

/// A slot in the active theme ANSI palette.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Ansi {
    Red,
    Green,
    Yellow,
    Blue,
    Magenta,
    Cyan,
    BrightBlack,
}

impl Ansi {
    /// Index for [`crate::theme::ansi16`].
    pub(super) fn index(self) -> u8 {
        match self {
            Self::Red => 1,
            Self::Green => 2,
            Self::Yellow => 3,
            Self::Blue => 4,
            Self::Magenta => 5,
            Self::Cyan => 6,
            Self::BrightBlack => 8,
        }
    }
}

/// How the tree draws one row icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct FileLook {
    pub(super) icon: IconName,
    /// `None` keeps the muted row color.
    pub(super) color: Option<Ansi>,
}

impl FileLook {
    fn tinted(icon: IconName, color: Ansi) -> Self {
        Self {
            icon,
            color: Some(color),
        }
    }
}

/// Pick the glyph and color for `path`.
pub(super) fn file_look(path: &str, is_folder: bool, is_open: bool) -> FileLook {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    if is_folder {
        let icon = if name == ".git" {
            IconName::FolderGit
        } else if is_open {
            IconName::FolderOpen
        } else {
            IconName::Folder
        };
        return FileLook::tinted(icon, Ansi::Yellow);
    }
    if name == ".env" {
        return FileLook::tinted(IconName::FileCog, Ansi::BrightBlack);
    }
    let extension = name
        .rsplit_once('.')
        .filter(|(stem, _)| !stem.is_empty())
        .map_or("", |(_, extension)| extension);
    let (icon, color) = match extension {
        "rs" | "java" => (IconName::FileCode, Ansi::Red),
        "py" | "ts" | "tsx" => (IconName::FileCode, Ansi::Blue),
        "js" => (IconName::FileCode, Ansi::Yellow),
        "lua" => (IconName::FileCode, Ansi::Magenta),
        "go" => (IconName::FileCode, Ansi::Cyan),
        "c" | "h" | "cpp" => (IconName::FileCode, Ansi::Green),
        "md" | "txt" => (IconName::FileText, Ansi::Cyan),
        "json" | "toml" | "yaml" | "yml" | "xml" => (IconName::FileBraces, Ansi::Yellow),
        "sh" | "bash" | "zsh" => (IconName::FileTerminal, Ansi::Green),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" => (IconName::FileImage, Ansi::Magenta),
        "ini" | "cfg" | "conf" | "env" => (IconName::FileCog, Ansi::BrightBlack),
        "lock" => (IconName::FileLock, Ansi::BrightBlack),
        "sqlite" | "sqlite3" | "db" => (IconName::Database, Ansi::Cyan),
        "zip" | "tar" | "gz" | "tgz" => (IconName::Archive, Ansi::BrightBlack),
        _ => {
            return FileLook {
                icon: IconName::File,
                color: None,
            };
        }
    };
    FileLook::tinted(icon, color)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str) -> FileLook {
        file_look(path, false, false)
    }

    fn generic() -> FileLook {
        FileLook {
            icon: IconName::File,
            color: None,
        }
    }

    #[test]
    fn folders_show_open_and_closed_glyphs_in_yellow() {
        assert_eq!(
            file_look("src", true, false),
            FileLook::tinted(IconName::Folder, Ansi::Yellow)
        );
        assert_eq!(
            file_look("src", true, true),
            FileLook::tinted(IconName::FolderOpen, Ansi::Yellow)
        );
    }

    #[test]
    fn git_folder_uses_the_git_folder_glyph() {
        let expected = FileLook::tinted(IconName::FolderGit, Ansi::Yellow);
        assert_eq!(file_look(".git", true, false), expected);
        assert_eq!(file_look("repo/.GIT", true, true), expected);
    }

    #[test]
    fn known_extensions_pick_a_glyph_and_color() {
        let cases = [
            ("src/main.rs", IconName::FileCode, Ansi::Red),
            ("app.py", IconName::FileCode, Ansi::Blue),
            ("README.md", IconName::FileText, Ansi::Cyan),
            ("Cargo.toml", IconName::FileBraces, Ansi::Yellow),
            ("coverage.xml", IconName::FileBraces, Ansi::Yellow),
            ("run.sh", IconName::FileTerminal, Ansi::Green),
            ("icon.png", IconName::FileImage, Ansi::Magenta),
            ("tox.ini", IconName::FileCog, Ansi::BrightBlack),
            ("Cargo.lock", IconName::FileLock, Ansi::BrightBlack),
            ("db.sqlite3", IconName::Database, Ansi::Cyan),
            ("dist.tar.gz", IconName::Archive, Ansi::BrightBlack),
        ];
        for (path, icon, color) in cases {
            assert_eq!(file(path), FileLook::tinted(icon, color), "{path}");
        }
    }

    #[test]
    fn extension_matching_ignores_case() {
        assert_eq!(file("MAIN.RS"), file("main.rs"));
    }

    #[test]
    fn dot_env_is_a_config_file() {
        assert_eq!(
            file(".env"),
            FileLook::tinted(IconName::FileCog, Ansi::BrightBlack)
        );
    }

    #[test]
    fn unknown_extension_uses_the_generic_file_look() {
        assert_eq!(file("notes.unknown"), generic());
    }

    #[test]
    fn name_without_extension_uses_the_generic_file_look() {
        assert_eq!(file("Makefile"), generic());
        assert_eq!(file("dir.rs/Makefile"), generic());
    }

    #[test]
    fn leading_dot_name_is_not_an_extension() {
        assert_eq!(file(".json"), generic());
        assert_eq!(
            file(".eslintrc.json"),
            FileLook::tinted(IconName::FileBraces, Ansi::Yellow)
        );
    }
}

//! Pinned language server releases that Mancer can download.

use std::path::{Path, PathBuf};

/// How a release is packed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Format {
    Gz,
    TarGz,
    Zip,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Platform {
    LinuxX64,
    LinuxArm64,
    MacX64,
    MacArm64,
}

impl Platform {
    fn current() -> Option<Self> {
        match (std::env::consts::OS, std::env::consts::ARCH) {
            ("linux", "x86_64") => Some(Self::LinuxX64),
            ("linux", "aarch64") => Some(Self::LinuxArm64),
            ("macos", "x86_64") => Some(Self::MacX64),
            ("macos", "aarch64") => Some(Self::MacArm64),
            _ => None,
        }
    }
}

/// One downloadable build of a language server.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Release {
    pub(crate) program: &'static str,
    pub(super) version: &'static str,
    platform: Platform,
    pub(super) url: &'static str,
    pub(super) sha256: &'static str,
    pub(crate) size: u64,
    pub(super) format: Format,
    /// The program inside the unpacked release.
    pub(super) binary: &'static str,
}

impl Release {
    /// The folder that holds this release under `root`.
    pub(super) fn dir(&self, root: &Path) -> PathBuf {
        root.join(self.program).join(self.version)
    }
}

const TY: &[Release] = &[
    Release {
        program: "ty",
        version: "1.5.0",
        platform: Platform::LinuxX64,
        url: "https://github.com/astral-sh/ty/releases/download/1.5.0/ty-x86_64-unknown-linux-musl.tar.gz",
        sha256: "5e399a0d6299b2781657aa3fe1602d3ec18d47a39a262dd31f00be56be0a0023",
        size: 15_711_876,
        format: Format::TarGz,
        binary: "ty-x86_64-unknown-linux-musl/ty",
    },
    Release {
        program: "ty",
        version: "1.5.0",
        platform: Platform::LinuxArm64,
        url: "https://github.com/astral-sh/ty/releases/download/1.5.0/ty-aarch64-unknown-linux-musl.tar.gz",
        sha256: "d346323aa67b1d38c0f4479ba7d649058e3affa90287ea03a42788a93dc2e431",
        size: 14_515_889,
        format: Format::TarGz,
        binary: "ty-aarch64-unknown-linux-musl/ty",
    },
    Release {
        program: "ty",
        version: "1.5.0",
        platform: Platform::MacX64,
        url: "https://github.com/astral-sh/ty/releases/download/1.5.0/ty-x86_64-apple-darwin.tar.gz",
        sha256: "64919a4531c11e0af258d966fd0f87cb8e9db60d708885be50be695f2dce80ca",
        size: 15_171_226,
        format: Format::TarGz,
        binary: "ty-x86_64-apple-darwin/ty",
    },
    Release {
        program: "ty",
        version: "1.5.0",
        platform: Platform::MacArm64,
        url: "https://github.com/astral-sh/ty/releases/download/1.5.0/ty-aarch64-apple-darwin.tar.gz",
        sha256: "96d7d389ffea673a1e5e2c4123a47eb59ea5726af0ffa120f9f7e3925afc2d0b",
        size: 14_851_018,
        format: Format::TarGz,
        binary: "ty-aarch64-apple-darwin/ty",
    },
];

const RUST_ANALYZER: &[Release] = &[
    Release {
        program: "rust-analyzer",
        version: "2026-12-28",
        platform: Platform::LinuxX64,
        url: "https://github.com/rust-lang/rust-analyzer/releases/download/2026-12-28/rust-analyzer-x86_64-unknown-linux-gnu.gz",
        sha256: "2611c78a21cddfc3f7e8755783b1d984b81f4cf23f5cfec70a4f3a0378429578",
        size: 15_817_564,
        format: Format::Gz,
        binary: "rust-analyzer",
    },
    Release {
        program: "rust-analyzer",
        version: "2026-12-28",
        platform: Platform::LinuxArm64,
        url: "https://github.com/rust-lang/rust-analyzer/releases/download/2026-12-28/rust-analyzer-aarch64-unknown-linux-gnu.gz",
        sha256: "8c44f363581353a47fe8d8f200548ee98526015c9e0d9e40480ef83a434c4a77",
        size: 15_336_382,
        format: Format::Gz,
        binary: "rust-analyzer",
    },
    Release {
        program: "rust-analyzer",
        version: "2026-12-28",
        platform: Platform::MacX64,
        url: "https://github.com/rust-lang/rust-analyzer/releases/download/2026-12-28/rust-analyzer-x86_64-apple-darwin.gz",
        sha256: "5111c8b7c93dffe7e0f6243c8b20ce2991bca8eefd3f2991750be56729fb0444",
        size: 15_098_688,
        format: Format::Gz,
        binary: "rust-analyzer",
    },
    Release {
        program: "rust-analyzer",
        version: "2026-12-28",
        platform: Platform::MacArm64,
        url: "https://github.com/rust-lang/rust-analyzer/releases/download/2026-12-28/rust-analyzer-aarch64-apple-darwin.gz",
        sha256: "556215a084e400e6deb987b8709af36ccc06813c48188e417806e617a211eb44",
        size: 14_504_901,
        format: Format::Gz,
        binary: "rust-analyzer",
    },
];

const TOMBI: &[Release] = &[
    Release {
        program: "tombi",
        version: "1.12.11",
        platform: Platform::LinuxX64,
        url: "https://github.com/tombi-toml/tombi/releases/download/v1.12.11/tombi-cli-1.12.11-x86_64-unknown-linux-musl.tar.gz",
        sha256: "526c5f97d356a40d0d242b9c8c967065918f8a9d62a2a88285ca68052a51a2a3",
        size: 9_577_547,
        format: Format::TarGz,
        binary: "tombi-cli-1.12.11-x86_64-unknown-linux-musl/tombi",
    },
    Release {
        program: "tombi",
        version: "1.12.11",
        platform: Platform::LinuxArm64,
        url: "https://github.com/tombi-toml/tombi/releases/download/v1.12.11/tombi-cli-1.12.11-aarch64-unknown-linux-musl.tar.gz",
        sha256: "2fa68baebde8f731a87d0e897cb8fc305945674855adb41275a6f42c190ef639",
        size: 8_834_539,
        format: Format::TarGz,
        binary: "tombi-cli-1.12.11-aarch64-unknown-linux-musl/tombi",
    },
    Release {
        program: "tombi",
        version: "1.12.11",
        platform: Platform::MacX64,
        url: "https://github.com/tombi-toml/tombi/releases/download/v1.12.11/tombi-cli-1.12.11-x86_64-apple-darwin.tar.gz",
        sha256: "97cf0940c801c399e3419bae54c405037dac15c3d58f324e12c3796965fda986",
        size: 9_170_597,
        format: Format::TarGz,
        binary: "tombi-cli-1.12.11-x86_64-apple-darwin/tombi",
    },
    Release {
        program: "tombi",
        version: "1.12.11",
        platform: Platform::MacArm64,
        url: "https://github.com/tombi-toml/tombi/releases/download/v1.12.11/tombi-cli-1.12.11-aarch64-apple-darwin.tar.gz",
        sha256: "c18679afac44e373d49ba75b9d1cff0878f4b615866809ca9441a4314d59b654",
        size: 8_611_481,
        format: Format::TarGz,
        binary: "tombi-cli-1.12.11-aarch64-apple-darwin/tombi",
    },
];

const CLANGD: &[Release] = &[
    Release {
        program: "clangd",
        version: "23.1.0",
        platform: Platform::LinuxX64,
        url: "https://github.com/clangd/clangd/releases/download/23.1.0/clangd-linux-23.1.0.zip",
        sha256: "e53b1a96196095faedb7642cf64964f7fb9ad4a0c1f00dd2c172a3d9dcbafdfd",
        size: 117_949_007,
        format: Format::Zip,
        binary: "clangd_23.1.0/bin/clangd",
    },
    Release {
        program: "clangd",
        version: "23.1.0",
        platform: Platform::MacX64,
        url: "https://github.com/clangd/clangd/releases/download/23.1.0/clangd-mac-23.1.0.zip",
        sha256: "1082e6638223b785ca2daf0939f13afcd0bb95c84ee9a4bbaff4745365159253",
        size: 100_060_151,
        format: Format::Zip,
        binary: "clangd_23.1.0/bin/clangd",
    },
    Release {
        program: "clangd",
        version: "23.1.0",
        platform: Platform::MacArm64,
        url: "https://github.com/clangd/clangd/releases/download/23.1.0/clangd-mac-23.1.0.zip",
        sha256: "1082e6638223b785ca2daf0939f13afcd0bb95c84ee9a4bbaff4745365159253",
        size: 100_060_151,
        format: Format::Zip,
        binary: "clangd_23.1.0/bin/clangd",
    },
];

const ALL: [&[Release]; 4] = [TY, RUST_ANALYZER, TOMBI, CLANGD];

/// The release of `program` for this platform.
pub(super) fn release(program: &str) -> Option<&'static Release> {
    find(program, Platform::current()?)
}

fn find(program: &str, platform: Platform) -> Option<&'static Release> {
    ALL.into_iter()
        .flatten()
        .find(|release| release.program == program && release.platform == platform)
}

/// The release Mancer offers for `language` on this platform.
pub(crate) fn for_language(language: &str) -> Option<&'static Release> {
    let program = match language {
        "python" => "ty",
        "rust" => "rust-analyzer",
        "toml" => "tombi",
        "c" | "cpp" => "clangd",
        _ => return None,
    };
    release(program)
}

#[cfg(test)]
pub(super) fn sample(
    format: Format,
    size: u64,
    sha256: &'static str,
    binary: &'static str,
) -> Release {
    Release {
        program: "sample",
        version: "1",
        platform: Platform::LinuxX64,
        url: "https://example.invalid/sample",
        sha256,
        size,
        format,
        binary,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_release_is_pinned() {
        for release in ALL.into_iter().flatten() {
            assert!(release.url.starts_with("https://github.com/"));
            assert_eq!(release.sha256.len(), 64);
            assert!(release.sha256.bytes().all(|b| b.is_ascii_hexdigit()));
            assert!(release.size > 0);
        }
    }

    #[test]
    fn missing_builds_have_no_release() {
        assert!(find("clangd", Platform::LinuxArm64).is_none());
        assert!(find("clangd", Platform::MacArm64).is_some());
        assert!(for_language("go").is_none());
    }
}

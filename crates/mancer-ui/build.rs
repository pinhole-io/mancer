//! Link the local WPE WebKit build into `mancer-ui`.

use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let libs = find_wpe();
    println!("cargo:rerun-if-env-changed=MANCER_WPE_PREFIX");
    println!("cargo:rerun-if-env-changed=HOME");
    println!("cargo:rerun-if-changed=src/desk/page_glue.c");
    println!(
        "cargo:rustc-env=MANCER_WPE_LIBDIR={}",
        libs.lib_dir.display()
    );

    let out_dir = PathBuf::from(
        std::env::var("OUT_DIR").unwrap_or_else(|_| panic!("OUT_DIR is set by cargo")),
    );
    let object = out_dir.join("page_glue.o");
    let archive = out_dir.join("libmancer_page_glue.a");
    compile_glue(&libs, &object);
    archive_glue(&object, &archive);

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=mancer_page_glue");
    println!("cargo:rustc-link-search=native={}", libs.lib_dir.display());
    println!("cargo:rustc-link-arg=-Wl,-rpath,{}", libs.lib_dir.display());
    println!("cargo:rustc-link-lib=WPEWebKit-1.1");
    println!("cargo:rustc-link-lib=WPEBackend-fdo-1.0");
    println!("cargo:rustc-link-lib=wpe-1.0");

    let flags = pkg_config(&[
        "--libs",
        "glib-2.0",
        "gobject-2.0",
        "gio-2.0",
        "egl",
        "glesv2",
        "wayland-egl",
    ]);
    for flag in flags.split_whitespace() {
        if let Some(dir) = flag.strip_prefix("-L") {
            println!("cargo:rustc-link-search=native={dir}");
        } else if let Some(name) = flag.strip_prefix("-l") {
            println!("cargo:rustc-link-lib={name}");
        } else {
            println!("cargo:rustc-link-arg={flag}");
        }
    }
}

struct WpeLibs {
    lib_dir: PathBuf,
    include_webkit: PathBuf,
    include_wpe: PathBuf,
}

fn find_wpe() -> WpeLibs {
    let mut candidates = Vec::new();
    if let Some(prefix) = std::env::var_os("MANCER_WPE_PREFIX") {
        candidates.push(PathBuf::from(prefix).join("usr/lib/x86_64-linux-gnu"));
    }
    if let Some(home) = std::env::var_os("HOME") {
        candidates
            .push(PathBuf::from(home).join(".local/share/mancer/wpe/usr/lib/x86_64-linux-gnu"));
    }
    candidates.push(PathBuf::from("/usr/lib/x86_64-linux-gnu"));

    for lib_dir in candidates {
        let has_webkit = lib_dir.join("libWPEWebKit-1.1.so").exists()
            || lib_dir.join("libWPEWebKit-1.1.so.0").exists();
        let Some(usr) = lib_dir.parent().and_then(Path::parent) else {
            continue;
        };
        let include_webkit = usr.join("include/wpe-webkit-1.1");
        let include_wpe = usr.join("include/wpe-1.0");
        let has_headers = include_webkit.join("wpe/webkit.h").is_file()
            && include_wpe.join("wpe/wpe.h").is_file();
        if has_webkit && has_headers {
            return WpeLibs {
                lib_dir,
                include_webkit,
                include_wpe,
            };
        }
    }

    panic!(
        "WPE WebKit was not found. Install the WPE development package, or extract it and set MANCER_WPE_PREFIX."
    );
}

fn compile_glue(libs: &WpeLibs, object: &Path) {
    let cflags = pkg_config(&["--cflags", "glib-2.0", "gobject-2.0"]);
    let mut command = Command::new("cc");
    command
        .arg("-c")
        .arg("-fPIC")
        .arg("-o")
        .arg(object)
        .arg("src/desk/page_glue.c")
        .arg(format!("-I{}", libs.include_webkit.display()))
        .arg(format!("-I{}", libs.include_wpe.display()));
    for flag in cflags.split_whitespace() {
        command.arg(flag);
    }
    let status = command.status().unwrap_or_else(|err| {
        panic!("cc failed to start: {err}");
    });
    if !status.success() {
        panic!("cc failed to compile src/desk/page_glue.c");
    }
}

fn archive_glue(object: &Path, archive: &Path) {
    let status = Command::new("ar")
        .args(["rcs"])
        .arg(archive)
        .arg(object)
        .status()
        .unwrap_or_else(|err| panic!("ar failed to start: {err}"));
    if !status.success() {
        panic!("ar failed to archive {}", object.display());
    }
}

fn pkg_config(args: &[&str]) -> String {
    let output = Command::new("pkg-config")
        .args(args)
        .output()
        .unwrap_or_else(|err| panic!("pkg-config failed to start: {err}"));
    if !output.status.success() {
        panic!(
            "pkg-config {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    String::from_utf8_lossy(&output.stdout).into_owned()
}

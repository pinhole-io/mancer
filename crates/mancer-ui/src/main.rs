//! GPL desktop window. It speaks the public socket protocol only.

extern crate gpui_kit as gpui;

mod clipboard;
mod control;
mod desk;
mod guide;
mod mention;
mod prefs;
mod session;
mod theme;
mod vscode_colors;
mod vscode_theme;
mod workspace;

fn main() {
    desk::launch();
}

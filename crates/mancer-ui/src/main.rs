//! GPL desktop window. It speaks the public socket protocol only.

extern crate gpui_kit as gpui;

mod clipboard;
mod control;
mod desk;
mod guide;
mod image_http;
mod instance;
mod mention;
mod notify;
mod prefs;
mod session;
mod theme;
mod tray;
mod vscode_colors;
mod vscode_theme;
mod workspace;

fn main() {
    if std::env::args().any(|arg| arg == "--tray") {
        tray::run();
        return;
    }
    let _window = match instance::claim() {
        instance::Claim::Owner(claim) => claim,
        instance::Claim::AlreadyOpen => return,
    };
    tray::ensure();
    desk::launch();
}

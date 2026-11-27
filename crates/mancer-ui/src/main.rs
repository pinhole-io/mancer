//! GPL desktop window. It speaks the public socket protocol only.

extern crate gpui_kit as gpui;

mod clipboard;
mod desk;
mod guide;
mod mention;
mod session;
mod theme;
mod workspace;

fn main() {
    desk::launch();
}

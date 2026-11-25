//! GPL desktop window. It speaks the public socket protocol only.

mod composer;
mod desk;
mod guide;
mod markdown;
mod mention;
mod session;
mod style;
mod workspace;

fn main() {
    desk::launch();
}

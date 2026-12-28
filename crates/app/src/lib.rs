//! The interface of PDF Dragonfly. The website and the desktop app both show exactly this.

mod client;
mod details;
mod dialogs;
mod editor;
mod find;
mod home;
mod host;
mod icons;
mod palette;
mod shell;
mod state;
mod thumbs;
mod viewer;
pub mod worker;

pub fn start() {
    console_error_panic_hook::set_once();
    leptos::mount::mount_to_body(shell::Shell);
}

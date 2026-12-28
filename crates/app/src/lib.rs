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
    // Kept in the program, so that the desktop app has the same look without a copy of the file.
    let page = web_sys::window().unwrap().document().unwrap();
    let style = page.create_element("style").unwrap();
    style.set_text_content(Some(include_str!("../style.css")));
    page.head().unwrap().append_child(&style).unwrap();
    leptos::mount::mount_to_body(shell::Shell);
}

//! The first thing people see: drop a file, or say what you came to do.

use crate::host;
use crate::icons::{icon, logo};
use crate::state::{App, Dialog, PDF, PDF_AND_PICTURES, PICTURES, Panel, app};
use leptos::prelude::*;
use leptos::task::spawn_local;

#[derive(Clone, Copy, PartialEq)]
pub enum Goal {
    Edit,
    Merge,
    Split,
    Pictures,
    Sign,
    Shrink,
    Convert,
    Details,
}

/// Opens files with a purpose, and goes straight to the right place.
pub fn begin(a: App, g: Goal) {
    spawn_local(async move {
        let (kinds, many) = match g {
            Goal::Merge => (PDF_AND_PICTURES, true),
            Goal::Pictures => (PICTURES, true),
            Goal::Edit => (PDF_AND_PICTURES, true),
            _ => (PDF, false),
        };
        let mut files = host::pick(kinds, many).await;
        if files.is_empty() {
            return;
        }
        if g == Goal::Edit {
            return a.open_all(files).await;
        }
        let rest = files.split_off(1);
        if !a.open(files.remove(0), None).await {
            return;
        }
        match g {
            Goal::Merge | Goal::Pictures => {
                let more = !rest.is_empty();
                a.insert_files(rest, None).await;
                a.grid.set(true);
                if !more && g == Goal::Merge {
                    a.say("Now add the next file with the + button.");
                }
                if let Some(t) = a.tab_now() {
                    // A joined file is a new one, not a change to the first.
                    t.path.set(None);
                    if g == Goal::Merge && more {
                        t.name.update(|n| *n = format!("{n} merged"));
                    }
                }
            }
            Goal::Split => a.dialog.set(Some(Dialog::Split)),
            Goal::Shrink => a.dialog.set(Some(Dialog::Shrink)),
            Goal::Convert => a.dialog.set(Some(Dialog::Export)),
            Goal::Sign => a.dialog.set(Some(Dialog::Sign)),
            Goal::Details => a.panel.set(Some(Panel::Details)),
            Goal::Edit => {}
        }
    });
}

/// Where the installers are.
const DESKTOP: &str = "https://github.com/s-l-a-k-e-r/pdf-dragon-fly-desktop/releases";

fn example(a: App) {
    let data = js_sys::Uint8Array::from(include_bytes!("../example.pdf").as_slice());
    let f = host::Picked { name: "The dragonfly pond.pdf".into(), data, path: None };
    spawn_local(async move {
        a.open(f, None).await;
    });
}

#[component]
pub fn Home() -> impl IntoView {
    let a = app();
    let card = move |g: Goal, i: &'static str, name: &'static str, what: &'static str| {
        view! {
            <button class="card" on:click=move |_| begin(a, g)>
                <span class="card-icon">{icon(i)}</span>
                <b>{name}</b>
                <span>{what}</span>
            </button>
        }
    };
    view! {
        <div class="home-page">
            <div class="hero">
                <span class="hero-logo">{logo()}</span>
                <h1>"Change anything in a PDF."</h1>
                <p>"Click a word and type. The font, the spacing and the line breaks stay as they were."</p>
                <button class="open" on:click=move |_| begin(a, Goal::Edit)>
                    {icon("folder")}
                    "Open a PDF"
                </button>
                <span class="hint mouse">
                    {if host::is_desktop() { "or drop files anywhere in this window" } else { "or drop files anywhere on this page" }}
                </span>
                <button class="chip" on:click=move |_| example(a)>"Try it with an example"</button>
            </div>
            <Show when=move || a.tabs.with(|t| !t.is_empty())>
                <div class="open-now">
                    <h2>"Open now"</h2>
                    <For each=move || a.tabs.get() key=|t| t.id children=move |t| view! {
                        <button class="chip" on:click=move |_| a.show(t.id)>{icon("file")}{move || t.name.get()}</button>
                    }/>
                </div>
            </Show>
            <div class="cards">
                {card(Goal::Merge, "merge", "Merge", "Join PDFs and pictures")}
                {card(Goal::Split, "split", "Split", "Into parts or single pages")}
                {card(Goal::Sign, "sign", "Sign", "Draw, type or use a picture")}
                {card(Goal::Pictures, "picture", "Pictures to PDF", "One page for each")}
                {card(Goal::Convert, "share", "Convert", "Word, pictures, text, web")}
                {card(Goal::Shrink, "shrink", "Make smaller", "For email and uploads")}
                {card(Goal::Details, "info", "Inspect", "Author, fonts, hidden data")}
            </div>
            <footer>
                <span>{icon("lock")}"Your files stay on this device. Nothing is uploaded."</span>
                <span>"Free and open source, for everyone."</span>
                <Show when=|| !host::is_desktop()>
                    <a href=DESKTOP target="_blank" rel="noopener">{icon("save")}"Get the desktop app"</a>
                </Show>
            </footer>
        </div>
    }
}

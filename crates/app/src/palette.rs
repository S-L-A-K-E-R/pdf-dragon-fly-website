//! Every command in one searchable place, and the keyboard.

use crate::home::{Goal, begin};
use crate::icons::icon;
use crate::shell::{flip_theme, set_tool};
use crate::state::{App, Dialog, Panel, Shape, Tool, app};
use crate::{thumbs, viewer};
use dragonfly_engine::api::Req;
use leptos::html;
use leptos::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlElement, KeyboardEvent};

struct Command {
    name: &'static str,
    /// Other words people may look for.
    also: &'static str,
    icon: &'static str,
    key: &'static str,
    group: &'static str,
    /// Needs an open document.
    doc: bool,
    run: fn(App),
}

const fn c(
    group: &'static str,
    name: &'static str,
    icon: &'static str,
    key: &'static str,
    also: &'static str,
    doc: bool,
    run: fn(App),
) -> Command {
    Command { name, also, icon, key, group, doc, run }
}

const COMMANDS: &[Command] = &[
    c("Edit", "Edit text and pictures", "edit", "V", "change word font move", true, |a| {
        set_tool(a, Tool::Edit)
    }),
    c("Edit", "Select and copy text", "cursor", "R", "read", true, |a| set_tool(a, Tool::Read)),
    c("Edit", "Add text", "text", "T", "write type fill form", true, |a| set_tool(a, Tool::Text)),
    c("Edit", "Add a picture", "picture", "P", "image photo logo", true, viewer::add_picture),
    c("Edit", "Sign", "sign", "S", "signature initials", true, |a| a.dialog.set(Some(Dialog::Sign))),
    c("Edit", "Highlight", "highlight", "H", "mark yellow", true, |a| set_tool(a, Tool::Highlight)),
    c("Edit", "Draw", "draw", "D", "pen freehand ink", true, |a| set_tool(a, Tool::Draw)),
    c(
        "Edit",
        "Shapes, arrows and check marks",
        "shape",
        "U",
        "rectangle circle line tick cross",
        true,
        |a| {
            set_tool(a, Tool::Shape(Shape::Rect));
        },
    ),
    c("Edit", "Find and replace", "search", "Ctrl F", "search word", true, |a| {
        a.panel.set(Some(Panel::Find))
    }),
    c("Pages", "Organize pages", "pages", "G", "reorder sort move grid", true, |a| {
        a.grid.update(|g| *g = !*g)
    }),
    c("Pages", "Add files to this PDF", "merge", "", "merge join combine append insert", true, |a| {
        a.add_files(None)
    }),
    c("Pages", "Add an empty page after this one", "file", "", "blank insert new", true, |a| {
        let at = a.tab_now().map_or(0, |t| t.page.get_untracked() + 1);
        a.run(move |doc| Req::Blank { doc, at });
    }),
    c("Pages", "Turn right", "turn", "", "rotate", true, |a| thumbs::turn(a, 90)),
    c("Pages", "Turn left", "turn", "", "rotate", true, |a| thumbs::turn(a, 270)),
    c("Pages", "Duplicate page", "copy", "", "copy", true, thumbs::duplicate),
    c("Pages", "Open page as a new PDF", "split", "", "extract export", true, thumbs::extract),
    c("Pages", "Delete page", "trash", "", "remove", true, thumbs::delete),
    c("Pages", "Split into several PDFs", "split", "", "separate divide", true, |a| {
        a.dialog.set(Some(Dialog::Split))
    }),
    c("Pages", "Page numbers and watermark", "stamp", "", "header footer draft bates", true, |a| {
        a.dialog.set(Some(Dialog::Stamp));
    }),
    c("File", "Open", "folder", "Ctrl O", "load import", false, |a| a.pick_and_open()),
    c("File", "Merge PDFs into a new one", "merge", "", "join combine", false, |a| begin(a, Goal::Merge)),
    c("File", "Pictures to PDF", "picture", "", "jpg png convert images scan", false, |a| {
        begin(a, Goal::Pictures)
    }),
    c("File", "Save", "save", "Ctrl S", "download", true, |a| a.save(false)),
    c("File", "Save a copy", "save", "Ctrl Shift S", "as download", true, |a| a.save(true)),
    c("File", "Export", "share", "Ctrl E", "convert word docx png jpg svg text markdown html", true, |a| {
        a.dialog.set(Some(Dialog::Export));
    }),
    c(
        "File",
        "Details, author and hidden data",
        "info",
        "Ctrl I",
        "metadata properties title xmp fonts clean privacy",
        true,
        |a| {
            a.panel.set(Some(Panel::Details));
        },
    ),
    c("File", "Make smaller", "shrink", "", "compress reduce size", true, |a| {
        a.dialog.set(Some(Dialog::Shrink))
    }),
    c("File", "Protect with a password", "lock", "", "encrypt secure", true, |a| {
        a.dialog.set(Some(Dialog::Protect))
    }),
    c("App", "Add a font file", "font", "", "ttf otf typeface", false, |a| a.bring_font(None)),
    c("App", "Light or dark", "sun", "", "theme night", false, flip_theme),
    c("App", "Shortcuts", "command", "?", "keyboard keys help", false, |a| a.dialog.set(Some(Dialog::Keys))),
];

#[component]
pub fn Palette() -> impl IntoView {
    let a = app();
    let text = RwSignal::new(String::new());
    let at = RwSignal::new(0usize);
    let node = NodeRef::<html::Input>::new();
    Effect::new(move |_| {
        if let Some(n) = node.get() {
            n.focus().ok();
        }
    });
    let has = a.active.get_untracked().is_some();
    let list = Memo::new(move |_| {
        let t = text.get().to_lowercase();
        (0..COMMANDS.len())
            .filter(|i| {
                let c = &COMMANDS[*i];
                (has || !c.doc)
                    && t.split_whitespace().all(|w| c.name.to_lowercase().contains(w) || c.also.contains(w))
            })
            .collect::<Vec<_>>()
    });
    let run = move |i: usize| {
        a.dialog.set(None);
        (COMMANDS[i].run)(a);
    };
    view! {
        <div class="veil high" on:pointerdown=move |_| a.dialog.set(None)>
            <div class="palette" role="dialog" aria-modal="true" aria-label="All tools" on:pointerdown=|e| e.stop_propagation()>
                <div class="palette-top">
                    {icon("search")}
                    <input
                        placeholder="What do you want to do?"
                        aria-label="Search tools"
                        node_ref=node
                        prop:value=move || text.get()
                        on:input=move |e| {
                            text.set(event_target_value(&e));
                            at.set(0);
                        }
                        on:keydown=move |e| {
                            let n = list.with_untracked(Vec::len);
                            match e.key().as_str() {
                                "ArrowDown" if n > 0 => at.update(|a| *a = (*a + 1) % n),
                                "ArrowUp" if n > 0 => at.update(|a| *a = (*a + n - 1) % n),
                                "Enter" => {
                                    if let Some(i) = list.with_untracked(|l| l.get(at.get_untracked()).copied()) {
                                        run(i);
                                    }
                                }
                                _ => return,
                            }
                            e.prevent_default();
                        }
                    />
                </div>
                <div class="palette-list">
                    {move || {
                        let l = list.get();
                        if l.is_empty() {
                            return view! { <p class="fine">"Nothing by that name."</p> }.into_any();
                        }
                        let mut group = "";
                        l.into_iter().enumerate().map(|(n, i)| {
                            let c = &COMMANDS[i];
                            let head = (c.group != group).then_some(c.group);
                            group = c.group;
                            let node = NodeRef::<html::Button>::new();
                            Effect::new(move |_| {
                                if at.get() == n && n > 0 && let Some(b) = node.get() {
                                    let o = web_sys::ScrollIntoViewOptions::new();
                                    o.set_block(web_sys::ScrollLogicalPosition::Nearest);
                                    b.scroll_into_view_with_scroll_into_view_options(&o);
                                }
                            });
                            view! {
                                {head.map(|h| view! { <h3>{h}</h3> })}
                                <button class="command" class:on=move || at.get() == n node_ref=node on:click=move |_| run(i)>
                                    {icon(c.icon)}
                                    <span>{c.name}</span>
                                    {(!c.key.is_empty()).then(|| view! { <kbd>{c.key}</kbd> })}
                                </button>
                            }
                        }).collect_view().into_any()
                    }}
                </div>
            </div>
        </div>
    }
}

#[component]
pub fn Keys() -> impl IntoView {
    let more = [
        ("Everything", "Ctrl K"),
        ("Undo", "Ctrl Z"),
        ("Redo", "Ctrl Shift Z"),
        ("Stop typing, let go, close", "Esc"),
        ("Remove what is picked up", "Delete"),
        ("Zoom", "Ctrl + / Ctrl -"),
        ("Fit to width, whole page", "Ctrl 0, Ctrl 9"),
        ("Next and previous page", "Page Down, Page Up"),
    ];
    view! {
        <div class="keys">
            {COMMANDS.iter().filter(|c| !c.key.is_empty()).map(|c| (c.name, c.key)).chain(more).map(|(n, k)| view! {
                <div class="fact"><span>{n}</span><kbd>{k}</kbd></div>
            }).collect_view()}
        </div>
    }
}

pub fn shortcuts(a: App, e: &KeyboardEvent) {
    let on = e.target().and_then(|t| t.dyn_into::<Element>().ok());
    let typing = on.as_ref().is_some_and(|t| {
        let kind = t.get_attribute("type").unwrap_or_default();
        matches!(t.tag_name().as_str(), "TEXTAREA" | "SELECT")
            || t.tag_name() == "INPUT" && !matches!(kind.as_str(), "range" | "checkbox")
    });
    let key = e.key();
    let ctrl = e.ctrl_key() || e.meta_key();
    let doc = a.active.get_untracked().is_some();
    if key == "Escape" {
        if a.dialog.get_untracked().is_some() {
            a.dialog.set(None);
        } else if a.password.with_untracked(Option::is_some) {
            a.password.set(None);
        } else if a.item.get_untracked().is_some() || a.edit.with_untracked(Option::is_some) {
            a.leave();
        } else if a.grid.get_untracked() {
            a.grid.set(false);
        } else if typing {
            if let Some(t) = on.and_then(|t| t.dyn_into::<HtmlElement>().ok()) {
                t.blur().ok();
            }
        } else if a.panel.get_untracked().is_some() {
            a.panel.set(None);
        } else {
            a.tool.set(Tool::Edit);
        }
        return;
    }
    if ctrl {
        let tab = a.tab_now();
        let zoom = |k: f64| {
            if let Some(t) = tab {
                viewer::set_zoom(t, t.zoom.get_untracked() * k, None);
            }
        };
        match (key.to_lowercase().as_str(), e.shift_key()) {
            ("k", _) => a.dialog.update(|d| *d = if d.is_some() { None } else { Some(Dialog::Palette) }),
            ("o", _) => a.pick_and_open(),
            _ if !doc => return,
            ("s", more) => a.save(more),
            ("f" | "h", _) => a.panel.set(Some(Panel::Find)),
            ("i", false) => a.panel.set(Some(Panel::Details)),
            ("e", _) => a.dialog.set(Some(Dialog::Export)),
            ("=" | "+", _) => zoom(1.2),
            ("-", _) => zoom(1.0 / 1.2),
            ("0", _) => {
                if let Some(t) = tab {
                    viewer::fit(t, false);
                }
            }
            ("9", _) => {
                if let Some(t) = tab {
                    viewer::fit(t, true);
                }
            }
            _ if typing => return,
            ("z", false) => a.undo(),
            ("z", true) | ("y", _) => a.redo(),
            ("a", _) if a.grid.get_untracked() => {
                if let Some(t) = tab {
                    let n = t.state.with_untracked(|s| s.pages.len());
                    t.picked.set((0..n).collect());
                }
            }
            _ => return,
        }
        e.prevent_default();
        return;
    }
    if typing || e.alt_key() || a.dialog.get_untracked().is_some() {
        return;
    }
    if key == "?" {
        a.dialog.set(Some(Dialog::Keys));
        return;
    }
    let Some(tab) = a.tab_now() else { return };
    let may = tab.state.with_untracked(|s| s.rights.edit);
    match key.as_str() {
        "Delete" | "Backspace" => {
            if a.item.get_untracked().is_some() {
                viewer::remove_item(a);
            } else if a.grid.get_untracked() && tab.picked.with_untracked(|p| !p.is_empty()) {
                thumbs::delete(a);
            } else {
                return;
            }
        }
        "PageDown" | "PageUp" => {
            let n = tab.state.with_untracked(|s| s.pages.len());
            let p = tab.page.get_untracked();
            let to = if key == "PageDown" { (p + 1).min(n - 1) } else { p.saturating_sub(1) };
            viewer::go_to(tab, to, None);
        }
        "g" => a.grid.update(|g| *g = !*g),
        "r" => set_tool(a, Tool::Read),
        _ if !may => return,
        "v" => set_tool(a, Tool::Edit),
        "t" => set_tool(a, Tool::Text),
        "p" => viewer::add_picture(a),
        "s" => {
            a.leave();
            a.dialog.set(Some(Dialog::Sign));
        }
        "h" => set_tool(a, Tool::Highlight),
        "d" => set_tool(a, Tool::Draw),
        "u" => set_tool(a, Tool::Shape(Shape::Rect)),
        _ => return,
    }
    e.prevent_default();
}

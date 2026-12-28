//! The window around the document: tabs on top, tools at the bottom, pages on the left.

use crate::client;
use crate::details::Details;
use crate::dialogs::Dialogs;
use crate::editor::{Colors, FontNotes, Typist};
use crate::find::Find;
use crate::home::Home;
use crate::host;
use crate::icons::{icon, logo};
use crate::palette::shortcuts;
use crate::state::{App, Dialog, Panel, Shape, Tab, Tool, app};
use crate::thumbs::{Grid, Rail};
use crate::viewer::{self, Viewer};
use leptos::ev;
use leptos::prelude::*;
use leptos::task::spawn_local;
use std::collections::BTreeSet;
use web_sys::{DragEvent, window};

#[component]
pub fn Shell() -> impl IntoView {
    let a = App::new();
    provide_context(a);
    client::start(move |_| {
        a.busy.set(None);
        a.fail("Something went wrong with that. Your document is still here; try to save a copy.");
    });
    spawn_local(async move {
        a.load_fonts().await;
        a.open_all(host::startup_files().await).await;
    });
    let root = window().unwrap().document().unwrap().document_element().unwrap();
    Effect::new(move |_| {
        root.set_attribute("data-theme", if a.dark.get() { "dark" } else { "light" }).ok();
    });
    window_event_listener(ev::keydown, move |e| shortcuts(a, &e));
    window_event_listener(ev::beforeunload, move |e| {
        let open = a.edit.with_untracked(|e| e.as_ref().is_some_and(|e| e.view.changed));
        let dirty = open
            || a.tabs.with_untracked(|t| t.iter().any(|t| t.rev.get_untracked() != t.saved.get_untracked()));
        if dirty && !host::is_desktop() {
            e.prevent_default();
        }
    });
    // The desktop shell asks before it closes the window, and tells when files arrive later.
    let unsaved = Memo::new(move |_| {
        a.tabs.with(|t| t.iter().any(Tab::dirty))
            || a.edit.with(|e| e.as_ref().is_some_and(|e| e.view.changed))
    });
    Effect::new(move |_| {
        let yes = unsaved.get();
        spawn_local(host::unsaved(yes));
    });
    window_event_listener(ev::Custom::<web_sys::CustomEvent>::new("dragonfly-files"), move |_| {
        spawn_local(async move { a.open_all(host::startup_files().await).await });
    });
    let over = RwSignal::new(0i32);
    let files = |e: &DragEvent| {
        e.data_transfer().is_some_and(|d| d.types().iter().any(|t| t.as_string().as_deref() == Some("Files")))
    };
    window_event_listener(ev::dragenter, move |e| {
        if files(&e) {
            over.update(|n| *n += 1);
        }
    });
    window_event_listener(ev::dragleave, move |e| {
        if files(&e) {
            over.update(|n| *n = (*n - 1).max(0));
        }
    });
    window_event_listener(ev::dragover, |e| e.prevent_default());
    window_event_listener(ev::drop, move |e| {
        e.prevent_default();
        over.set(0);
        let add = e
            .target()
            .and_then(|t| wasm_bindgen::JsCast::dyn_into::<web_sys::Element>(t).ok())
            .and_then(|t| t.closest("[data-drop=add]").ok().flatten())
            .is_some();
        let Some(list) = e.data_transfer().and_then(|d| d.files()) else { return };
        let list: Vec<_> = (0..list.length()).filter_map(|i| list.get(i)).collect();
        spawn_local(async move {
            let mut all = vec![];
            for f in &list {
                all.extend(host::read(f).await);
            }
            if add {
                a.insert_files(all, None).await;
            } else {
                a.open_all(all).await;
            }
        });
    });
    let now = Memo::new(move |_| a.tab().map(|t| t.id));

    view! {
        <div class="app" class:home=move || now.get().is_none()>
            <TopBar/>
            {move || {
                now.get()?;
                let tab = a.tab_now()?;
                Some(view! { <Work tab/> })
            }}
            <div class="home-wrap" class:hidden=move || now.get().is_some()>
                <Home/>
            </div>
            <Typist/>
            <Dialogs/>
            <Show when=move || { over.get() > 0 }>
                <div class="dropzone">
                    <div class="drop">{icon("plus")}<b>"Open"</b><span>"in a new tab"</span></div>
                    <Show when=move || now.get().is_some()>
                        <div class="drop" data-drop="add">
                            {icon("merge")}<b>"Add to this PDF"</b><span>"at the end"</span>
                        </div>
                    </Show>
                </div>
            </Show>
            <div class="toasts" role="status" aria-live="polite">
                <For each=move || a.toasts.get() key=|t| t.id children=|t| view! {
                    <div class="toast" class:bad=t.bad>{t.text}</div>
                }/>
                {move || a.busy.get().map(|b| view! {
                    <div class="toast busy"><span class="spin"></span>{b}</div>
                })}
            </div>
        </div>
    }
}

#[component]
fn TopBar() -> impl IntoView {
    let a = app();
    let has = move || a.active.get().is_some();
    let undo = move || a.tab().and_then(|t| t.state.with(|s| s.undo.clone()));
    let redo = move || a.tab().and_then(|t| t.state.with(|s| s.redo.clone()));
    let toggle = move |p: Panel| a.panel.update(|x| *x = if *x == Some(p) { None } else { Some(p) });
    view! {
        <header class="top">
            <button
                class="brand"
                title="Home"
                on:click=move |_| {
                    a.leave();
                    a.active.set(None);
                }
            >
                {logo()}
                <span>"Dragonfly"</span>
            </button>
            <nav class="tabs" aria-label="Open documents">
                <For each=move || a.tabs.get() key=|t| t.id children=move |t| view! { <TabView t/> }/>
                <Show when=move || a.tabs.with(|t| !t.is_empty())>
                    <button class="btn" title="Open another file (Ctrl+O)" on:click=move |_| a.pick_and_open()>
                        {icon("plus")}
                    </button>
                </Show>
            </nav>
            <Show
                when=has
                fallback=move || view! { <ThemeButton/> }
            >
                <button
                    class="btn"
                    title=move || undo().map_or("Undo".into(), |u| format!("Undo: {u} (Ctrl+Z)"))
                    disabled=move || undo().is_none()
                    on:click=move |_| a.undo()
                >
                    {icon("undo")}
                </button>
                <button
                    class="btn"
                    title=move || redo().map_or("Redo".into(), |u| format!("Redo: {u} (Ctrl+Shift+Z)"))
                    disabled=move || redo().is_none()
                    on:click=move |_| a.redo()
                >
                    {icon("redo")}
                </button>
                <i class="sep wide"></i>
                <button
                    class="btn wide"
                    title="Find and replace (Ctrl+F)"
                    class:on=move || a.panel.get() == Some(Panel::Find)
                    on:click=move |_| toggle(Panel::Find)
                >
                    {icon("search")}
                </button>
                <button
                    class="btn wide"
                    title="Details of this PDF (Ctrl+I)"
                    class:on=move || a.panel.get() == Some(Panel::Details)
                    on:click=move |_| toggle(Panel::Details)
                >
                    {icon("info")}
                </button>
                <button class="btn all" title="Everything you can do (Ctrl+K)" on:click=move |_| a.dialog.set(Some(Dialog::Palette))>
                    {icon("command")}
                    <span class="wide">"All tools"</span>
                </button>
                <button class="btn wide" title="Export as Word, pictures, text…" on:click=move |_| a.dialog.set(Some(Dialog::Export))>
                    {icon("share")}
                    <span>"Export"</span>
                </button>
                <button class="save" title="Save (Ctrl+S)" on:click=move |_| a.save(false)>
                    {icon("save")}
                    <span>"Save"</span>
                </button>
            </Show>
        </header>
    }
}

#[component]
pub fn ThemeButton() -> impl IntoView {
    let a = app();
    view! {
        <button class="btn" title="Light or dark" on:click=move |_| flip_theme(a)>{icon("sun")}</button>
    }
}

pub fn flip_theme(a: App) {
    a.dark.update(|d| *d = !*d);
    host::remember("theme", if a.dark.get_untracked() { "dark" } else { "light" });
}

#[component]
fn TabView(t: Tab) -> impl IntoView {
    let a = app();
    let sure = RwSignal::new(false);
    let node = NodeRef::<leptos::html::Div>::new();
    Effect::new(move |_| {
        if a.active.get() == Some(t.id)
            && let Some(n) = node.get()
        {
            let o = web_sys::ScrollIntoViewOptions::new();
            o.set_inline(web_sys::ScrollLogicalPosition::Nearest);
            o.set_block(web_sys::ScrollLogicalPosition::Nearest);
            n.scroll_into_view_with_scroll_into_view_options(&o);
        }
    });
    view! {
        <div
            class="tab"
            class:on=move || a.active.get() == Some(t.id)
            node_ref=node
            on:auxclick=move |e| {
                if e.button() == 1 && !t.dirty() {
                    a.close(t.id);
                }
            }
        >
            <button class="tab-name" title=move || t.name.get() on:click=move |_| a.show(t.id)>
                <Show when=move || t.state.with(|s| s.protected)>
                    <span class="tiny">{icon("lock")}</span>
                </Show>
                {move || t.name.get()}
            </button>
            <button
                class="tab-x"
                class:dirty=move || t.dirty()
                class:sure=move || sure.get()
                aria-label="Close"
                title=move || if sure.get() { "Click again to close without saving" } else { "Close" }
                on:click=move |_| {
                    if t.dirty() && !sure.get_untracked() {
                        sure.set(true);
                        a.say("This PDF has unsaved changes. Click again to close it anyway.");
                        set_timeout(
                            move || {
                                sure.try_set(false);
                            },
                            std::time::Duration::from_secs(4),
                        );
                    } else {
                        a.close(t.id);
                    }
                }
            >
                {icon("cross")}
            </button>
        </div>
    }
}

#[component]
fn Work(tab: Tab) -> impl IntoView {
    let a = app();
    view! {
        <main class="work" class:railed=move || a.rail.get()>
            <Show when=move || a.rail.get()>
                <Rail tab/>
            </Show>
            <section class="middle">
                <Viewer tab/>
                <Show when=move || tab.state.with(|s| !s.rights.edit)>
                    <div class="banner">
                        {icon("lock")}
                        "The author of this PDF does not allow changes. You can read it"
                        {move || if tab.state.with(|s| s.rights.copy) { " and copy from it." } else { "." }}
                    </div>
                </Show>
                <FontNotes/>
                <Pager tab/>
                <Dock/>
                <Show when=move || a.grid.get()>
                    <Grid tab/>
                </Show>
            </section>
            {move || a.panel.get().map(|p| match p {
                Panel::Details => view! { <Details tab/> }.into_any(),
                Panel::Find => view! { <Find tab/> }.into_any(),
            })}
        </main>
    }
}

/// Page number and zoom.
#[component]
fn Pager(tab: Tab) -> impl IntoView {
    let a = app();
    let count = move || tab.state.with(|s| s.pages.len());
    view! {
        <div class="pager">
            <button
                class="btn"
                title="Show or hide the pages"
                class:on=move || a.rail.get()
                on:click=move |_| a.rail.update(|r| *r = !*r)
            >
                {icon("side")}
            </button>
            <input
                class="page-no"
                inputmode="numeric"
                aria-label="Page"
                prop:value=move || (tab.page.get() + 1).to_string()
                on:focus=|e| { event_target::<web_sys::HtmlInputElement>(&e).select() }
                on:change=move |e| {
                    if let Ok(n) = event_target_value(&e).trim().parse::<usize>() {
                        viewer::go_to(tab, n.clamp(1, count()) - 1, None);
                    }
                }
            />
            <span class="of">{move || format!("/ {}", count())}</span>
            <i class="sep zoomer"></i>
            <button class="btn zoomer" title="Smaller (Ctrl -)" on:click=move |_| viewer::set_zoom(tab, tab.zoom.get_untracked() / 1.2, None)>
                {icon("minus")}
            </button>
            <button class="btn zoomer pct" title="Fit to width" on:click=move |_| viewer::fit(tab, false)>
                {move || format!("{:.0}%", tab.zoom.get() * 75.0)}
            </button>
            <button class="btn zoomer" title="Larger (Ctrl +)" on:click=move |_| viewer::set_zoom(tab, tab.zoom.get_untracked() * 1.2, None)>
                {icon("plus")}
            </button>
        </div>
    }
}

pub fn set_tool(a: App, t: Tool) {
    a.leave();
    a.tool.set(t);
}

#[component]
fn Dock() -> impl IntoView {
    let a = app();
    let locked = move || a.tab().is_some_and(|t| t.state.with(|s| !s.rights.edit));
    let tool = move |t: Tool, name: &'static str, i: &'static str, key: &'static str| {
        view! {
            <button
                class="tool"
                class:on=move || match (a.tool.get(), t) {
                    (Tool::Shape(_), Tool::Shape(_)) => true,
                    (x, y) => x == y,
                }
                title=format!("{name} ({key})")
                disabled=move || t != Tool::Read && locked()
                on:click=move |_| set_tool(a, t)
            >
                {icon(i)}
                <span>{name}</span>
            </button>
        }
    };
    view! {
        <div class="dock-wrap">
            <Options/>
            <div class="dock" role="toolbar" aria-label="Tools">
                {tool(Tool::Edit, "Edit", "edit", "V")}
                {tool(Tool::Read, "Select", "cursor", "R")}
                <i class="sep"></i>
                {tool(Tool::Text, "Text", "text", "T")}
                <button class="tool" title="Add a picture (P)" disabled=locked on:click=move |_| viewer::add_picture(a)>
                    {icon("picture")}
                    <span>"Picture"</span>
                </button>
                <button class="tool" title="Sign (S)" disabled=locked on:click=move |_| a.dialog.set(Some(Dialog::Sign))>
                    {icon("sign")}
                    <span>"Sign"</span>
                </button>
                <i class="sep"></i>
                {tool(Tool::Highlight, "Highlight", "highlight", "H")}
                {tool(Tool::Draw, "Draw", "draw", "D")}
                {tool(Tool::Shape(Shape::Rect), "Shapes", "shape", "U")}
            </div>
        </div>
    }
}

/// The settings of the tool in hand.
#[component]
fn Options() -> impl IntoView {
    let a = app();
    let colors = move || {
        view! { <Colors value=a.color.into() set=Callback::new(move |c| a.color.set(c))/> }
    };
    let pen = move || {
        view! {
            <input
                class="slider"
                type="range"
                min="0.5"
                max="14"
                step="0.5"
                aria-label="Thickness"
                title="Thickness"
                prop:value=move || a.pen.get().to_string()
                on:input=move |e| a.pen.set(event_target_value(&e).parse().unwrap_or(2.0))
            />
        }
    };
    move || {
        let body = match a.tool.get() {
            Tool::Text => view! {
                <FontPick/>
                <input
                    class="field small"
                    type="number"
                    min="4"
                    max="300"
                    aria-label="Size"
                    title="Size"
                    prop:value=move || a.size.get().to_string()
                    on:change=move |e| {
                        if let Ok(v) = event_target_value(&e).parse::<f64>() {
                            a.size.set(v.clamp(2.0, 600.0));
                        }
                    }
                />
                {colors()}
            }
            .into_any(),
            Tool::Highlight => colors().into_any(),
            Tool::Draw => view! { {pen()} {colors()} }.into_any(),
            Tool::Shape(now) => view! {
                {[
                    (Shape::Rect, "rect", "Rectangle"),
                    (Shape::Ellipse, "ellipse", "Ellipse"),
                    (Shape::Line, "line", "Line"),
                    (Shape::Arrow, "arrow", "Arrow"),
                    (Shape::Check, "check", "Check mark"),
                    (Shape::Cross, "cross", "Cross"),
                ]
                    .map(|(s, i, n)| view! {
                        <button class="btn" class:on=s == now title=n on:click=move |_| a.tool.set(Tool::Shape(s))>
                            {icon(i)}
                        </button>
                    })
                    .collect_view()}
                <i class="sep"></i>
                {pen()}
                {colors()}
            }
            .into_any(),
            _ => return None,
        };
        Some(view! { <div class="options">{body}</div> })
    }
}

/// Makes a library font usable by the page itself, for previews.
pub fn show_font(file: &str, family: &str, bold: bool, italic: bool) {
    thread_local!(static DONE: std::cell::RefCell<BTreeSet<String>> = const { std::cell::RefCell::new(BTreeSet::new()) });
    if file.starts_with("added:") || !DONE.with_borrow_mut(|d| d.insert(file.into())) {
        return;
    }
    let d = window().unwrap().document().unwrap();
    if let Ok(s) = d.create_element("style") {
        s.set_text_content(Some(&format!(
            "@font-face{{font-family:'{family}';src:url('fonts/{file}');font-weight:{};font-style:{};font-display:swap}}",
            if bold { 700 } else { 400 },
            if italic { "italic" } else { "normal" },
        )));
        d.head().unwrap().append_child(&s).ok();
    }
}

/// Font family, bold and italic for new text.
#[component]
pub fn FontPick() -> impl IntoView {
    let a = app();
    let now = Memo::new(move |_| {
        let f = a.font.get();
        a.fonts
            .with(|l| l.iter().find(|e| e.file == f).map(|e| (e.family.clone(), e.bold, e.italic)))
            .unwrap_or_default()
    });
    Effect::new(move |_| {
        let (f, b, i) = now.get();
        show_font(&a.font.get_untracked(), &f, b, i);
    });
    let families =
        Memo::new(move |_| a.fonts.with(|l| l.iter().map(|e| e.family.clone()).collect::<BTreeSet<_>>()));
    // Takes the nearest style the family has.
    let choose = move |family: &str, bold: bool, italic: bool| {
        let f = a.fonts.with_untracked(|l| {
            l.iter()
                .filter(|e| e.family == family)
                .min_by_key(|e| u8::from(e.bold != bold) * 2 + u8::from(e.italic != italic))
                .map(|e| e.file.clone())
        });
        if let Some(f) = f {
            a.font.set(f);
        }
    };
    let has = move |bold: bool, italic: bool| {
        let f = now.get().0;
        a.fonts.with(|l| l.iter().any(|e| e.family == f && e.bold == bold && e.italic == italic))
    };
    view! {
        <select
            class="field"
            aria-label="Font"
            on:change=move |e| {
                let (_, b, i) = now.get_untracked();
                choose(&event_target_value(&e), b, i);
            }
        >
            {move || {
                families.get().into_iter().map(|f| {
                    let g = f.clone();
                    view! { <option value=f.clone() selected=move || now.get().0 == g>{f.clone()}</option> }
                }).collect_view()
            }}
        </select>
        <button
            class="btn letter"
            title="Bold"
            class:on=move || now.get().1
            disabled=move || { let n = now.get(); !has(!n.1, n.2) }
            on:click=move |_| { let n = now.get_untracked(); choose(&n.0, !n.1, n.2); }
        ><b>"B"</b></button>
        <button
            class="btn letter"
            title="Italic"
            class:on=move || now.get().2
            disabled=move || { let n = now.get(); !has(n.1, !n.2) }
            on:click=move |_| { let n = now.get_untracked(); choose(&n.0, n.1, !n.2); }
        ><i>"I"</i></button>
    }
}

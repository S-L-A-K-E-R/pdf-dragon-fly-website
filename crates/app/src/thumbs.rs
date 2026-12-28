//! Small pages: pick them, drag them into order, turn, copy or remove them.

use crate::client::ask_lazy;
use crate::host;
use crate::icons::icon;
use crate::state::{App, PDF_AND_PICTURES, Tab, app, dpr, narrow};
use crate::viewer::{go_to, paint};
use dragonfly_engine::api::{PageSize, Req, Resp};
use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local;
use std::cell::RefCell;
use std::collections::BTreeSet;
use wasm_bindgen::prelude::*;
use web_sys::{Element, HtmlElement, IntersectionObserver, IntersectionObserverEntry, PointerEvent};

/// Where a drag would drop the pages.
#[derive(Clone, Copy, Default)]
struct Drag {
    from: Option<(usize, f64, f64)>,
    moving: bool,
    to: Option<usize>,
    at: (f64, f64),
}

#[component]
pub fn Rail(tab: Tab) -> impl IntoView {
    let a = app();
    view! {
        <aside class="rail">
            <div class="rail-head">
                <button class="btn" title="All pages at once (G)" on:click=move |_| {
                    a.grid.update(|g| *g = !*g);
                    if narrow() {
                        a.rail.set(false);
                    }
                }>
                    {icon("pages")}
                    "Organize"
                </button>
                <button class="btn" title="Add pages from files" on:click=move |_| a.add_files(None)>
                    {icon("plus")}
                </button>
            </div>
            <Thumbs tab size=132.0 big=false/>
            <Show when=move || tab.picked.with(|p| p.len() > 1) && !a.grid.get()>
                <Actions tab/>
            </Show>
        </aside>
    }
}

/// All pages at once.
#[component]
pub fn Grid(tab: Tab) -> impl IntoView {
    let a = app();
    let all = move || tab.state.with(|s| s.pages.len());
    view! {
        <div class="grid">
            <div class="grid-head">
                <div>
                    <h2>"Organize pages"</h2>
                    <p class="mouse">"Drag to reorder. Pick several with Shift or Ctrl, or with the circles."</p>
                    <p class="touch">"Hold a page, then move it. Tap the circles to pick several."</p>
                </div>
                <button
                    class="btn"
                    on:click=move |_| {
                        let n = all();
                        tab.picked.update(|p| *p = if p.len() == n { BTreeSet::new() } else { (0..n).collect() });
                    }
                >
                    {move || if tab.picked.with(|p| p.len() == all()) { "Pick none" } else { "Pick all" }}
                </button>
                <button class="btn" on:click=move |_| a.add_files(None)>{icon("plus")}"Add files"</button>
                <button class="save" on:click=move |_| a.grid.set(false)>{icon("check")}<span>"Done"</span></button>
            </div>
            <Thumbs tab size=176.0 big=true/>
            <Actions tab/>
        </div>
    }
}

/// What can be done with the picked pages.
#[component]
fn Actions(tab: Tab) -> impl IntoView {
    let a = app();
    let n = move || tab.picked.with(BTreeSet::len);
    view! {
        <Show when=move || { n() > 0 }>
            <div class="actions" role="toolbar" aria-label="Pages">
                <b>{move || if n() == 1 { "1 page".into() } else { format!("{} pages", n()) }}</b>
                <button class="btn" title="Turn left" on:click=move |_| turn(a, 270)><span class="flip">{icon("turn")}</span></button>
                <button class="btn" title="Turn right" on:click=move |_| turn(a, 90)>{icon("turn")}</button>
                <button class="btn" title="Duplicate" on:click=move |_| duplicate(a)>{icon("copy")}</button>
                <button class="btn" title="Open as a new PDF" on:click=move |_| extract(a)>{icon("split")}</button>
                <button class="btn" title="Delete" on:click=move |_| delete(a)>{icon("trash")}</button>
                <button class="btn" title="Pick none" on:click=move |_| tab.picked.set(BTreeSet::new())>{icon("cross")}</button>
            </div>
        </Show>
    }
}

pub fn turn(a: App, degrees: i64) {
    let Some(t) = a.tab_now() else { return };
    let pages = a.chosen(t);
    a.run(move |doc| Req::Rotate { doc, pages, degrees });
}

pub fn duplicate(a: App) {
    let Some(t) = a.tab_now() else { return };
    let pages = a.chosen(t);
    a.run(move |doc| Req::Duplicate { doc, pages });
}

pub fn delete(a: App) {
    let Some(t) = a.tab_now() else { return };
    let pages = a.chosen(t);
    let n = pages.len();
    if n >= t.state.with_untracked(|s| s.pages.len()) {
        return a.fail("A PDF needs at least one page.");
    }
    a.leave();
    spawn_local(async move {
        if a.act(t, Req::Delete { doc: t.id, pages }, None).await.is_some() {
            t.picked.set(BTreeSet::new());
            a.say(if n == 1 {
                "Deleted 1 page. Undo brings it back.".into()
            } else {
                format!("Deleted {n} pages. Undo brings them back.")
            });
        }
    });
}

pub fn extract(a: App) {
    let Some(t) = a.tab_now() else { return };
    let pages = a.chosen(t);
    a.leave();
    spawn_local(async move {
        let name = match pages[..] {
            [one] => format!("{} page {}", t.name.get_untracked(), one + 1),
            _ => format!("{} pages", t.name.get_untracked()),
        };
        if let Resp::State(s) = crate::client::ask(Req::Extract { doc: t.id, pages }).await {
            a.grid.set(false);
            a.add_tab(s, name, None);
            // It exists nowhere else yet.
            if let Some(n) = a.tab_now() {
                n.rev.set(1);
            }
        }
    });
}

/// Page positions as they are on screen, for finding the drop place.
fn slots(list: &HtmlElement) -> Vec<(f64, f64, f64, f64)> {
    let all = list.query_selector_all(".thumb").unwrap();
    (0..all.length())
        .filter_map(|i| all.get(i)?.dyn_into::<Element>().ok())
        .map(|e| {
            let r = e.get_bounding_client_rect();
            (r.left(), r.top(), r.right(), r.bottom())
        })
        .collect()
}

fn drop_place(s: &[(f64, f64, f64, f64)], x: f64, y: f64, big: bool) -> usize {
    if big {
        let near = |i: &usize| {
            let r = s[*i];
            let (cx, cy) = ((r.0 + r.2) / 2.0, (r.1 + r.3) / 2.0);
            // The row counts first.
            (cx - x).abs() + (cy - y).abs() * 3.0
        };
        let i = (0..s.len()).min_by(|a, b| near(a).total_cmp(&near(b))).unwrap_or(0);
        i + usize::from(s.get(i).is_some_and(|r| x > (r.0 + r.2) / 2.0))
    } else {
        s.iter().filter(|r| y > (r.1 + r.3) / 2.0).count()
    }
}

#[component]
fn Thumbs(tab: Tab, size: f64, big: bool) -> impl IntoView {
    let a = app();
    let node = NodeRef::<html::Div>::new();
    let drag = RwSignal::new(Drag::default());
    let last = StoredValue::new(0usize);
    let hold = StoredValue::new(None::<TimeoutHandle>);

    let press = move |i: usize, e: PointerEvent| {
        if e.button() != 0 {
            return;
        }
        let at = (f64::from(e.client_x()), f64::from(e.client_y()));
        drag.set(Drag { from: Some((i, at.0, at.1)), at, ..Drag::default() });
        if e.pointer_type() == "touch" {
            // A finger scrolls; holding still picks the page up.
            let h = set_timeout_with_handle(
                move || {
                    drag.try_update(|d| d.moving = d.from.is_some());
                },
                std::time::Duration::from_millis(320),
            );
            hold.set_value(h.ok());
        }
    };
    let still = move || {
        if let Some(h) = hold.try_update_value(Option::take).flatten() {
            h.clear();
        }
    };
    let moved = move |e: &PointerEvent| {
        let mut d = drag.get_untracked();
        let Some((i, x0, y0)) = d.from else { return };
        let (x, y) = (f64::from(e.client_x()), f64::from(e.client_y()));
        if !d.moving {
            if (x - x0).hypot(y - y0) < 7.0 {
                return;
            }
            if e.pointer_type() == "touch" {
                still();
                drag.set(Drag::default());
                return;
            }
            d.moving = true;
        }
        let Some(list) = node.get_untracked() else { return };
        list.set_pointer_capture(e.pointer_id()).ok();
        if !tab.picked.with_untracked(|p| p.contains(&i)) {
            tab.picked.set([i].into());
        }
        let r = list.get_bounding_client_rect();
        for (edge, by) in [(y - r.top(), -14.0), (r.bottom() - y, 14.0)] {
            if edge < 46.0 {
                list.set_scroll_top((f64::from(list.scroll_top()) + by) as i32);
            }
        }
        d.at = (x, y);
        d.to = Some(drop_place(&slots(&list), x, y, big));
        drag.set(d);
    };
    let up = move |e: &PointerEvent| {
        still();
        let d = drag.get_untracked();
        drag.set(Drag::default());
        let Some((i, ..)) = d.from else { return };
        if d.moving {
            if let Some(to) = d.to {
                let pages = a.chosen(tab);
                let before = pages.iter().filter(|p| **p < to).count();
                // Dropping a run of pages where it already is changes nothing.
                let run = pages.windows(2).all(|w| w[1] == w[0] + 1);
                if run && to >= pages[0] && to <= pages[pages.len() - 1] + 1 {
                    return;
                }
                let n = pages.len();
                a.leave();
                spawn_local(async move {
                    if a.act(tab, Req::Relocate { doc: tab.id, pages, to }, None).await.is_some() {
                        let s = to - before;
                        tab.picked.set((s..s + n).collect());
                    }
                });
            }
            return;
        }
        let from = last.get_value();
        last.set_value(i);
        if e.shift_key() {
            tab.picked.update(|p| p.extend(from.min(i)..=from.max(i)));
        } else if e.ctrl_key() || e.meta_key() {
            flip(tab, i);
        } else {
            tab.picked.set([i].into());
            if !big {
                go_to(tab, i, None);
                if narrow() {
                    a.rail.set(false);
                }
            }
        }
    };
    // While a page is held, the finger must not scroll the list.
    Effect::new(move |_| {
        let Some(n) = node.get() else { return };
        let cb = Closure::<dyn FnMut(web_sys::Event)>::new(move |e: web_sys::Event| {
            if drag.try_with_untracked(|d| d.moving).unwrap_or(false) {
                e.prevent_default();
            }
        });
        let o = web_sys::AddEventListenerOptions::new();
        o.set_passive(false);
        n.add_event_listener_with_callback_and_add_event_listener_options(
            "touchmove",
            cb.as_ref().unchecked_ref(),
            &o,
        )
        .ok();
        cb.forget();
    });
    // The rail follows the page in view.
    Effect::new(move |_| {
        let p = tab.page.get();
        if big {
            return;
        }
        if let Some(n) = node.get_untracked()
            && let Ok(Some(t)) = n.query_selector(&format!("[data-thumb='{p}']"))
        {
            let (r, l) = (t.get_bounding_client_rect(), n.get_bounding_client_rect());
            if r.top() < l.top() || r.bottom() > l.bottom() {
                let y = f64::from(n.scroll_top()) + r.top() - l.top() - l.height() / 2.0 + r.height() / 2.0;
                n.set_scroll_top(y as i32);
            }
        }
    });
    let mark = move || {
        let d = drag.get();
        let to = d.to?;
        let list = node.get_untracked()?;
        let s = slots(&list);
        let o = list.get_bounding_client_rect();
        let end = to >= s.len();
        let r = s.get(to).or(s.last())?;
        let (sx, sy) = (f64::from(list.scroll_left()), f64::from(list.scroll_top()));
        Some(if big {
            let x = if end { r.2 + 8.0 } else { r.0 - 10.0 } - o.left() + sx;
            format!("left:{x}px;top:{}px;width:4px;height:{}px", r.1 - o.top() + sy, r.3 - r.1)
        } else {
            let y = if end { r.3 + 5.0 } else { r.1 - 9.0 } - o.top() + sy;
            format!("left:{}px;top:{y}px;width:{}px;height:4px", r.0 - o.left(), r.2 - r.0)
        })
    };
    view! {
        <div
            class="thumbs"
            class:big=big
            class:dragging=move || drag.with(|d| d.moving)
            node_ref=node
            on:pointermove=move |e| moved(&e)
            on:pointerup=move |e| up(&e)
            on:pointercancel=move |_| {
                still();
                drag.set(Drag::default());
            }
        >
            <ForEnumerate
                each=move || tab.state.with(|s| s.pages.clone())
                key=|p| (p.key, p.width.to_bits(), p.height.to_bits())
                children=move |i, p| {
                    let i: Signal<usize> = i.into();
                    view! {
                        <Thumb
                            tab
                            index=i
                            page=p
                            size
                            big
                            lifted=Signal::derive(move || {
                                drag.with(|d| d.moving) && tab.picked.with(|p| p.contains(&i.get()))
                            })
                            press=Callback::new(move |e| press(i.get_untracked(), e))
                        />
                    }
                }
            />
            <button
                class="thumb-add"
                title="Add pages at the end"
                on:click=move |_| {
                    spawn_local(async move {
                        let f = host::pick(PDF_AND_PICTURES, true).await;
                        a.insert_files(f, None).await;
                    });
                }
            >
                {icon("plus")}
            </button>
            {move || mark().map(|s| view! { <div class="drop-mark" style=s></div> })}
        </div>
    }
}

fn flip(tab: Tab, i: usize) {
    tab.picked.update(|p| {
        if !p.remove(&i) {
            p.insert(i);
        }
    });
}

thread_local! {
    static WATCH: RefCell<Option<IntersectionObserver>> = const { RefCell::new(None) };
}

/// Tells an element by event when it comes near the screen or leaves it.
fn watch(el: &Element) {
    WATCH.with_borrow_mut(|w| {
        w.get_or_insert_with(|| {
            let cb = Closure::<dyn FnMut(js_sys::Array)>::new(|list: js_sys::Array| {
                for e in list.iter() {
                    let e: IntersectionObserverEntry = e.unchecked_into();
                    let name = if e.is_intersecting() { "near" } else { "away" };
                    if let Ok(ev) = web_sys::CustomEvent::new(name) {
                        e.target().dispatch_event(&ev).ok();
                    }
                }
            });
            let o = web_sys::IntersectionObserverInit::new();
            o.set_root_margin("300px");
            let w = IntersectionObserver::new_with_options(cb.as_ref().unchecked_ref(), &o).unwrap();
            cb.forget();
            w
        })
        .observe(el);
    });
}

#[component]
fn Thumb(
    tab: Tab,
    index: Signal<usize>,
    page: PageSize,
    size: f64,
    big: bool,
    lifted: Signal<bool>,
    press: Callback<PointerEvent>,
) -> impl IntoView {
    let a = app();
    let node = NodeRef::<html::Div>::new();
    let canvas = NodeRef::<html::Canvas>::new();
    let near = RwSignal::new(false);
    let k = size / page.width.max(page.height * 0.72);
    let (w, h) = (page.width * k, page.height * k);
    Effect::new(move |_| {
        if let Some(n) = node.get() {
            watch(&n);
        }
    });
    on_cleanup(move || {
        if let Some(n) = node.try_get_untracked().flatten() {
            WATCH.with_borrow(|w| {
                if let Some(w) = w {
                    w.unobserve(&n);
                }
            });
        }
    });
    let stamp = StoredValue::new(0u32);
    Effect::new(move |_| {
        tab.rev.track();
        if !near.get() {
            return;
        }
        stamp.update_value(|s| *s += 1);
        let mine = stamp.get_value();
        let page = index.get_untracked();
        spawn_local(async move {
            let wanted =
                move || near.try_get_untracked() == Some(true) && stamp.try_get_value() == Some(mine);
            let req = Req::Render { doc: tab.id, page, scale: k * dpr().min(2.0), clip: None };
            if let Some((Resp::Picture { width, height }, Some(px))) = ask_lazy(req, wanted).await
                && stamp.try_get_value() == Some(mine)
                && let Some(Some(c)) = canvas.try_get_untracked()
            {
                paint(&c, width, height, &px);
            }
        });
    });
    let on = move || tab.picked.with(|p| p.contains(&index.get()));
    view! {
        <div
            class="thumb"
            class:on=on
            class:now=move || tab.page.get() == index.get()
            class:lifted=move || lifted.get()
            data-thumb=move || index.get()
            node_ref=node
            role="button"
            tabindex="0"
            aria-label=move || format!("Page {}", index.get() + 1)
            style=format!("width:{w}px")
            on:near=move |_: web_sys::CustomEvent| near.set(true)
            on:away=move |_: web_sys::CustomEvent| near.set(false)
            on:pointerdown=move |e| press.run(e)
            on:contextmenu=|e| e.prevent_default()
            on:dblclick=move |_| {
                if big {
                    a.grid.set(false);
                    go_to(tab, index.get_untracked(), None);
                }
            }
            on:keydown=move |e| {
                if e.key() == "Enter" {
                    go_to(tab, index.get_untracked(), None);
                } else if e.key() == " " {
                    e.prevent_default();
                    flip(tab, index.get_untracked());
                }
            }
        >
            <div class="thumb-page" style=format!("height:{h}px")>
                <canvas node_ref=canvas></canvas>
                <button
                    class="pick"
                    aria-label="Pick this page"
                    on:pointerdown=|e| e.stop_propagation()
                    on:click=move |_| flip(tab, index.get_untracked())
                >
                    {icon("check")}
                </button>
            </div>
            <span>{move || index.get() + 1}</span>
        </div>
    }
}

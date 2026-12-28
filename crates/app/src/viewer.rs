//! The pages of the open document, and what can be done directly on them.

use crate::client::{ask_lazy, ask_with};
use crate::editor::Editor;
use crate::host;
use crate::icons::icon;
use crate::state::{App, PICTURES, Shape, Tab, Tool, app, dpr};
use dragonfly_engine::api::{PageSize, PageView, Req, Resp};
use dragonfly_engine::geom::{Mat, Rect};
use dragonfly_engine::marks::{Drawing, NewText, Seg};
use js_sys::Uint8Array;
use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local;
use std::cell::Cell;
use std::rc::Rc;
use wasm_bindgen::{JsCast, prelude::*};
use web_sys::{
    CanvasRenderingContext2d, HtmlCanvasElement, HtmlElement, ImageData, PointerEvent, ResizeObserver,
    TouchEvent, WheelEvent, window,
};

pub const GAP: f64 = 22.0;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_name = ImageData)]
    type RawImage;
    #[wasm_bindgen(constructor, js_class = "ImageData")]
    fn new(data: &js_sys::Uint8ClampedArray, w: u32, h: u32) -> RawImage;
}

/// Puts drawn pixels on a canvas without copying them through this module.
pub fn paint(c: &HtmlCanvasElement, w: u32, h: u32, px: &Uint8Array) {
    let data = js_sys::Uint8ClampedArray::new_with_byte_offset_and_length(
        &px.buffer(),
        px.byte_offset(),
        px.length(),
    );
    let img: ImageData = RawImage::new(&data, w, h).unchecked_into();
    c.set_width(w);
    c.set_height(h);
    if let Ok(Some(ctx)) = c.get_context("2d") {
        ctx.unchecked_into::<CanvasRenderingContext2d>().put_image_data(&img, 0.0, 0.0).ok();
    }
}

/// Shows each drawn pixel as one pixel of the screen. The picture is a little larger than the page
/// because its size is rounded up; squeezing it would drop a column of pixels.
fn snug(c: &HtmlCanvasElement, w: u32, h: u32, drawn: (f64, f64)) {
    let s = HtmlElement::style(c);
    s.set_property("width", &format!("{}%", 100.0 * f64::from(w) / drawn.0)).ok();
    s.set_property("height", &format!("{}%", 100.0 * f64::from(h) / drawn.1)).ok();
}

fn desk() -> Option<HtmlElement> {
    window()?.document()?.get_element_by_id("desk")?.dyn_into().ok()
}

/// Top of each page in the scroll area.
fn offsets(sizes: &[PageSize], zoom: f64) -> Vec<f64> {
    let mut y = GAP;
    sizes
        .iter()
        .map(|s| {
            let top = y;
            y += s.height * zoom + GAP;
            top
        })
        .collect()
}

pub fn go_to(tab: Tab, page: usize, at: Option<f64>) {
    let Some(d) = desk() else { return };
    let z = tab.zoom.get_untracked();
    let tops = tab.state.with_untracked(|s| offsets(&s.pages, z));
    if let Some(t) = tops.get(page) {
        let y = match at {
            Some(y) => t + y * z - f64::from(d.client_height()) * 0.4,
            None => t - GAP / 2.0,
        };
        let o = web_sys::ScrollToOptions::new();
        o.set_top(y);
        d.scroll_to_with_scroll_to_options(&o);
    }
}

pub fn fit(tab: Tab, whole: bool) {
    let Some(d) = desk() else { return };
    let (w, h) = (f64::from(d.client_width()), f64::from(d.client_height()));
    if w < 10.0 {
        return;
    }
    let side = if w < 700.0 { 16.0 } else { 80.0 };
    let z = tab.state.with_untracked(|s| {
        let pw = s.pages.iter().map(|p| p.width).fold(1.0, f64::max);
        let ph = s.pages.iter().map(|p| p.height).fold(1.0, f64::max);
        let z = (w - side) / pw;
        if whole { z.min((h - 2.0 * GAP - 70.0) / ph) } else { z.min(1.5) }
    });
    set_zoom(tab, z, None);
    tab.fitted.set(Some(whole));
}

/// Changes the zoom and keeps the given point of the window (or the middle) in place.
pub fn set_zoom(tab: Tab, z: f64, around: Option<(f64, f64)>) {
    let z = z.clamp(0.1, 8.0);
    let old = tab.zoom.get_untracked();
    tab.fitted.set(None);
    let Some(d) = desk() else { return };
    if old <= 0.0 {
        tab.zoom.set(z);
        return;
    }
    let r = d.get_bounding_client_rect();
    let (ax, ay) = around.map_or((r.width() / 2.0, r.height() / 2.0), |p| (p.0 - r.left(), p.1 - r.top()));
    let k = z / old;
    let (x, y) = (f64::from(d.scroll_left()), f64::from(d.scroll_top()));
    tab.zoom.set(z);
    request_animation_frame(move || {
        d.set_scroll_left(((x + ax) * k - ax) as i32);
        d.set_scroll_top(((y + ay) * k - ay) as i32);
    });
}

#[component]
pub fn Viewer(tab: Tab) -> impl IntoView {
    let a = app();
    let node = NodeRef::<html::Div>::new();
    let seen = RwSignal::new((0usize, 0usize));
    let look = move || {
        // This also runs a moment later, when the tab may be gone.
        let Some(d) = node.try_get_untracked().flatten() else { return };
        let z = tab.zoom.get_untracked();
        if z <= 0.0 {
            return;
        }
        let (top, h) = (f64::from(d.scroll_top()), f64::from(d.client_height()));
        tab.state.with_untracked(|s| {
            let tops = offsets(&s.pages, z);
            let first = tops.partition_point(|t| *t < top).saturating_sub(1);
            let last = tops.partition_point(|t| *t < top + h).saturating_sub(1).max(first);
            let mid = tops.partition_point(|t| *t < top + h * 0.45).saturating_sub(1);
            if seen.get_untracked() != (first, last) {
                seen.set((first, last));
            }
            if tab.page.get_untracked() != mid {
                tab.page.set(mid);
            }
        });
    };
    Effect::new(move |_| {
        tab.zoom.track();
        tab.state.track();
        request_animation_frame(look);
    });
    // The first layout decides the zoom; later ones only recount what is visible.
    node.on_load(move |d| {
        request_animation_frame(move || {
            if node.try_get_untracked().flatten().is_none() {
                return;
            }
            if tab.zoom.get_untracked() <= 0.0 {
                fit(tab, false);
            } else {
                go_to(tab, tab.page.get_untracked(), None);
            }
            look();
        });
        let cb = Closure::<dyn FnMut()>::new(move || {
            if node.try_get_untracked().flatten().is_none() {
                return;
            }
            if let Some(whole) = tab.fitted.get_untracked()
                && tab.zoom.get_untracked() > 0.0
            {
                fit(tab, whole);
            }
            look();
        });
        if let Ok(o) = ResizeObserver::new(cb.as_ref().unchecked_ref()) {
            o.observe(&d);
            cb.forget();
            std::mem::forget(o);
        }
    });
    let pinch: StoredValue<Option<(f64, f64)>> = StoredValue::new(None);
    let spread = |e: &TouchEvent| {
        let t = e.touches();
        let (p, q) = (t.get(0)?, t.get(1)?);
        let (dx, dy) = (f64::from(p.client_x() - q.client_x()), f64::from(p.client_y() - q.client_y()));
        let mid =
            (f64::from(p.client_x() + q.client_x()) / 2.0, f64::from(p.client_y() + q.client_y()) / 2.0);
        Some((dx.hypot(dy), mid))
    };
    view! {
        <div
            id="desk"
            class="desk"
            node_ref=node
            on:scroll=move |_| look()
            on:wheel=move |e: WheelEvent| {
                if e.ctrl_key() || e.meta_key() {
                    e.prevent_default();
                    let k = (-e.delta_y() * 0.0022).clamp(-0.4, 0.4).exp();
                    let at = (f64::from(e.client_x()), f64::from(e.client_y()));
                    set_zoom(tab, tab.zoom.get_untracked() * k, Some(at));
                }
            }
            on:touchstart=move |e| {
                if let Some((d, _)) = spread(&e) {
                    pinch.set_value(Some((d, tab.zoom.get_untracked())));
                }
            }
            on:touchmove=move |e| {
                if let (Some((d0, z0)), Some((d, mid))) = (pinch.get_value(), spread(&e)) {
                    e.prevent_default();
                    set_zoom(tab, z0 * d / d0, Some(mid));
                }
            }
            on:touchend=move |_| pinch.set_value(None)
            on:pointerdown=move |_| {
                a.leave();
            }
        >
            <div class="sheet">
                <ForEnumerate
                    each=move || tab.state.with(|s| s.pages.clone())
                    key=|p| (p.key, p.width.to_bits(), p.height.to_bits())
                    children=move |index, size| view! { <Page tab index=index.into() size seen/> }
                />
            </div>
        </div>
    }
}

#[component]
fn Page(tab: Tab, index: Signal<usize>, size: PageSize, seen: RwSignal<(usize, usize)>) -> impl IntoView {
    let a = app();
    let canvas = NodeRef::<html::Canvas>::new();
    let near = Memo::new(move |_| {
        let (f, l) = seen.get();
        let i = index.get();
        i + 1 >= f && i <= l + 1
    });
    let far = Memo::new(move |_| {
        let (f, l) = seen.get();
        let i = index.get();
        i + 8 < f || i > l + 8
    });
    let view = RwSignal::new(None::<PageView>);
    let zoom: Signal<f64> = tab.zoom.into();
    let (w, h) = (size.width, size.height);
    let editing = Memo::new(move |_| a.edit.with(|e| e.as_ref().is_some_and(|e| e.page == index.get())));
    // Pixels per point, limited so that very deep zoom does not eat the memory.
    let scale = move || (zoom.get() * dpr()).min((16.0e6 / (w * h)).sqrt());

    let alive = Rc::new(Cell::new(true));
    on_cleanup({
        let alive = send_wrapper(alive.clone());
        move || alive.take_inner().set(false)
    });
    let stamp = StoredValue::new(0u32);
    Effect::new({
        let alive = alive.clone();
        move |_| {
            let (rev, s, show) = (tab.rev.get(), scale(), near.get());
            if !show || zoom.get() <= 0.0 {
                return;
            }
            let page = index.get();
            stamp.update_value(|v| *v += 1);
            let mine = stamp.get_value();
            let (alive, alive2) = (alive.clone(), alive.clone());
            spawn_local(async move {
                let wanted =
                    move || alive.get() && near.get_untracked() && stamp.try_get_value() == Some(mine);
                let req = Req::Render { doc: tab.id, page, scale: s, clip: None };
                let Some((r, px)) = ask_lazy(req, wanted).await else { return };
                if !alive2.get() || stamp.try_get_value() != Some(mine) {
                    return;
                }
                match (r, px, canvas.get_untracked()) {
                    (Resp::Picture { width, height }, Some(px), Some(c)) => {
                        paint(&c, width, height, &px);
                        snug(&c, width, height, (w * s, h * s));
                        c.set_class_name("ready");
                    }
                    (Resp::Failed(m), ..) => leptos::logging::warn!("page {page} rev {rev}: {m}"),
                    _ => {}
                }
            });
        }
    });
    // While typing, this page is drawn before anything else.
    let drawing = StoredValue::new((false, false));
    Effect::new(move |was: Option<u32>| {
        let l = a.live.get();
        if was.is_some_and(|w| w != l) && near.get_untracked() {
            let page = index.get_untracked();
            let mine = a.edit.with_untracked(|e| e.as_ref().is_none_or(|e| e.page == page));
            if !mine {
                return l;
            }
            if drawing.get_value().0 {
                drawing.set_value((true, true));
                return l;
            }
            drawing.set_value((true, false));
            spawn_local(async move {
                loop {
                    let s = untrack(scale);
                    let req = Req::Render { doc: tab.id, page, scale: s, clip: None };
                    if let (Resp::Picture { width, height }, Some(px)) = ask_with(req, None).await
                        && let Some(Some(c)) = canvas.try_get_untracked()
                    {
                        paint(&c, width, height, &px);
                        snug(&c, width, height, (w * s, h * s));
                    }
                    let Some((_, again)) = drawing.try_get_value() else { return };
                    drawing.set_value((again, false));
                    if !again {
                        break;
                    }
                }
            });
        }
        l
    });
    Effect::new(move |_| {
        if far.get()
            && let Some(c) = canvas.get_untracked()
        {
            c.set_width(1);
            c.set_height(1);
            c.set_class_name("");
        }
    });
    Effect::new({
        let alive = alive.clone();
        move |_| {
            tab.rev.track();
            if near.get() {
                let page = index.get();
                let alive = alive.clone();
                spawn_local(async move {
                    let v = a.page_view(tab.id, page).await;
                    if alive.get() {
                        view.set(v);
                    }
                });
            }
        }
    });

    view! {
        <div
            class="page"
            class:editing=move || editing.get()
            data-page=move || index.get()
            style:width=move || format!("{}px", w * zoom.get())
            style:height=move || format!("{}px", h * zoom.get())
        >
            <canvas node_ref=canvas></canvas>
            <Show when=move || near.get()>
                <Hits page=index zoom/>
                {move || match a.tool.get() {
                    Tool::Edit => view! { <Blocks tab index view zoom/> }.into_any(),
                    Tool::Read => view! { <Words view zoom/> }.into_any(),
                    Tool::Text => view! { <NewTextLayer tab index zoom/> }.into_any(),
                    t => view! { <Ink tab index view zoom tool=t size=(w, h)/> }.into_any(),
                }}
                <Show when=move || editing.get()>
                    <Editor zoom/>
                </Show>
            </Show>
        </div>
    }
}

/// Leptos wants cleanup code that could run on another thread; there is only one here.
fn send_wrapper<T>(v: T) -> StoredValue<Option<T>, LocalStorage>
where
    T: 'static,
{
    StoredValue::new_local(Some(v))
}

trait TakeInner<T> {
    fn take_inner(&self) -> T;
}

impl<T: 'static> TakeInner<T> for StoredValue<Option<T>, LocalStorage> {
    fn take_inner(&self) -> T {
        self.try_update_value(Option::take).flatten().expect("cleaned up once")
    }
}

fn bbox(c: &[(f64, f64); 4]) -> Rect {
    c.iter().fold(Rect::EMPTY, |r, p| r.add(p.0, p.1))
}

fn at(e: &PointerEvent, zoom: f64) -> (f64, f64) {
    let el: HtmlElement = e.current_target().unwrap().unchecked_into();
    let r = el.get_bounding_client_rect();
    ((f64::from(e.client_x()) - r.left()) / zoom, (f64::from(e.client_y()) - r.top()) / zoom)
}

fn grab(e: &PointerEvent) {
    let el: HtmlElement = e.current_target().unwrap().unchecked_into();
    el.set_pointer_capture(e.pointer_id()).ok();
}

#[component]
fn Hits(page: Signal<usize>, zoom: Signal<f64>) -> impl IntoView {
    let a = app();
    view! {
        <Show when=move || a.hits.with(|h| !h.is_empty())>
            <svg class="hits">
                {move || {
                    let (p, z, now) = (page.get(), zoom.get(), a.hit.get());
                    a.hits.with(|h| {
                        h.iter()
                            .enumerate()
                            .filter(|(_, h)| h.hit.page == p)
                            .flat_map(|(i, h)| h.areas.iter().map(move |q| (i, *q)))
                            .map(|(i, q)| {
                                let pts = q
                                    .iter()
                                    .map(|p| format!("{:.1},{:.1}", p.0 * z, p.1 * z))
                                    .collect::<Vec<_>>()
                                    .join(" ");
                                view! { <polygon class:now=i == now points=pts></polygon> }
                            })
                            .collect_view()
                    })
                }}
            </svg>
        </Show>
    }
}

/// Outlines of the paragraphs and pictures that can be clicked.
#[component]
fn Blocks(
    tab: Tab,
    index: Signal<usize>,
    view: RwSignal<Option<PageView>>,
    zoom: Signal<f64>,
) -> impl IntoView {
    let a = app();
    let locked = move || tab.state.with(|s| !s.rights.edit);
    view! {
        <div class="blocks" class:locked=locked>
            {move || {
                view.with(|v| {
                    let v = v.as_ref()?;
                    let mut items: Vec<_> = v.items.clone();
                    // Large pictures go underneath, so that what lies on them can be reached.
                    items.sort_by(|x, y| {
                        let s = |i: &dragonfly_engine::marks::Item| bbox(&i.corners).width() * bbox(&i.corners).height();
                        s(y).total_cmp(&s(x))
                    });
                    let things = items
                        .into_iter()
                        .map(|it| view! { <Thing tab index item=it zoom/> })
                        .collect_view();
                    let blocks = v
                        .blocks
                        .iter()
                        .map(|b| {
                            let r = bbox(&b.corners);
                            let n = b.index;
                            view! {
                                <div
                                    class="block"
                                    style=move || {
                                        let z = zoom.get();
                                        format!(
                                            "left:{}px;top:{}px;width:{}px;height:{}px",
                                            r.x0 * z - 3.0,
                                            r.y0 * z - 2.0,
                                            r.width() * z + 6.0,
                                            r.height() * z + 4.0,
                                        )
                                    }
                                    on:pointerdown=move |e| {
                                        if e.button() == 0 {
                                            e.stop_propagation();
                                        }
                                    }
                                    on:click=move |e| {
                                        let el: HtmlElement = e.current_target().unwrap().unchecked_into();
                                        let b = el.get_bounding_client_rect();
                                        let z = zoom.get_untracked();
                                        let p = (
                                            r.x0 + (f64::from(e.client_x()) - b.left() - 3.0) / z,
                                            r.y0 + (f64::from(e.client_y()) - b.top() - 2.0) / z,
                                        );
                                        a.start_edit(index.get_untracked(), n, p);
                                    }
                                ></div>
                            }
                        })
                        .collect_view();
                    Some((things, blocks))
                })
            }}
        </div>
    }
}

/// A picture or mark: click to pick up, drag to move, pull a corner to resize.
#[component]
fn Thing(
    tab: Tab,
    index: Signal<usize>,
    item: dragonfly_engine::marks::Item,
    zoom: Signal<f64>,
) -> impl IntoView {
    let a = app();
    let r = bbox(&item.corners);
    let n = item.index;
    let on = Memo::new(move |_| a.item.get() == Some((index.get(), n)));
    // Start of the drag, the corner being pulled, and the box as it is now.
    let drag = StoredValue::new(None::<((f64, f64), Option<usize>)>);
    let now = RwSignal::new(r);
    let ghost = NodeRef::<html::Canvas>::new();
    // Drawn once it is picked up, so that it is there when the drag starts.
    Effect::new(move |_| {
        if !on.get() {
            return;
        }
        spawn_local(async move {
            let scale = (tab.zoom.get_untracked() * dpr()).min(1500.0 / r.width().max(r.height()));
            let page = index.get_untracked();
            let req = Req::ShowItem { doc: tab.id, page, index: n, scale };
            if let (Resp::Picture { width, height }, Some(px)) = ask_with(req, None).await
                && let Some(Some(g)) = ghost.try_get_untracked()
            {
                paint(&g, width, height, &px);
            }
        });
    });
    let moved = move |p: (f64, f64)| {
        let Some((s, corner)) = drag.get_value() else { return };
        let (dx, dy) = (p.0 - s.0, p.1 - s.1);
        now.set(match corner {
            None => Rect { x0: r.x0 + dx, y0: r.y0 + dy, x1: r.x1 + dx, y1: r.y1 + dy },
            Some(c) => {
                // Keep the shape; the opposite corner stays.
                let (sx, sy) = (if c % 3 == 0 { -1.0 } else { 1.0 }, if c < 2 { -1.0 } else { 1.0 });
                let k = ((r.width() + sx * dx) / r.width())
                    .max((r.height() + sy * dy) / r.height())
                    .max(8.0 / r.width().max(r.height()));
                let (w, h) = (r.width() * k, r.height() * k);
                let x0 = if sx < 0.0 { r.x1 - w } else { r.x0 };
                let y0 = if sy < 0.0 { r.y1 - h } else { r.y0 };
                Rect { x0, y0, x1: x0 + w, y1: y0 + h }
            }
        });
    };
    let drop = move || {
        if drag.get_value().is_none() {
            return;
        }
        drag.set_value(None);
        let b = now.get_untracked();
        if (b.x0 - r.x0).abs() + (b.y0 - r.y0).abs() + (b.x1 - r.x1).abs() < 0.5 {
            now.set(r);
            return;
        }
        let k = b.width() / r.width();
        let by = Mat([k, 0.0, 0.0, k, b.x0 - r.x0 * k, b.y0 - r.y0 * k]);
        let page = index.get_untracked();
        spawn_local(async move {
            a.act(tab, Req::MoveItem { doc: tab.id, page, index: n, by }, None).await;
        });
    };
    let picture = item.kind == "picture";
    view! {
        <div
            class="thing"
            class:on=move || on.get()
            class:moving=move || now.get() != r
            style=move || {
                let (z, b) = (zoom.get(), now.get());
                format!("left:{}px;top:{}px;width:{}px;height:{}px", b.x0 * z, b.y0 * z, b.width() * z, b.height() * z)
            }
            on:pointerdown=move |e| {
                if e.button() != 0 || tab.state.with_untracked(|s| !s.rights.edit) {
                    return;
                }
                e.stop_propagation();
                // A finger on a picture that is not picked up yet scrolls the page.
                if !on.get_untracked() {
                    a.leave();
                    a.item.set(Some((index.get_untracked(), n)));
                    if e.pointer_type() == "touch" {
                        return;
                    }
                }
                e.prevent_default();
                grab(&e);
                let z = zoom.get_untracked();
                drag.set_value(Some(((f64::from(e.client_x()) / z, f64::from(e.client_y()) / z), None)));
            }
            on:pointermove=move |e| {
                let z = zoom.get_untracked();
                moved((f64::from(e.client_x()) / z, f64::from(e.client_y()) / z));
            }
            on:pointerup=move |_| drop()
        >
            <canvas node_ref=ghost></canvas>
            <Show when=move || on.get()>
                {(0..4)
                    .map(|c| {
                        view! {
                            <span
                                class=format!("corner c{c}")
                                on:pointerdown=move |e| {
                                    e.prevent_default();
                                    e.stop_propagation();
                                    grab(&e);
                                                        let z = zoom.get_untracked();
                                    let p = (f64::from(e.client_x()) / z, f64::from(e.client_y()) / z);
                                    drag.set_value(Some((p, Some(c))));
                                }
                            ></span>
                        }
                    })
                    .collect_view()}
                <div class="thingbar" on:pointerdown=|e| e.stop_propagation()>
                    {picture.then(|| view! {
                        <button
                            class="btn"
                            title="Use another picture here"
                            on:click=move |_| {
                                let page = index.get_untracked();
                                spawn_local(async move {
                                    if let Some(f) = host::pick(PICTURES, false).await.pop() {
                                        a.act(tab, Req::SwapPicture { doc: tab.id, page, index: n }, Some(f.data)).await;
                                    }
                                });
                            }
                        >
                            {icon("picture")}
                            "Replace"
                        </button>
                    })}
                    <button class="btn" title="Remove (Delete)" on:click=move |_| remove_item(a)>
                        {icon("trash")}
                        "Remove"
                    </button>
                </div>
            </Show>
        </div>
    }
}

pub fn remove_item(a: App) {
    if let (Some(tab), Some((page, index))) = (a.tab_now(), a.item.get_untracked()) {
        a.item.set(None);
        spawn_local(async move {
            a.act(tab, Req::RemoveItem { doc: tab.id, page, index }, None).await;
        });
    }
}

/// See-through text over the page, for selecting and copying.
#[component]
fn Words(view: RwSignal<Option<PageView>>, zoom: Signal<f64>) -> impl IntoView {
    let measure = {
        let c: HtmlCanvasElement =
            window().unwrap().document().unwrap().create_element("canvas").unwrap().unchecked_into();
        let ctx: CanvasRenderingContext2d = c.get_context("2d").unwrap().unwrap().unchecked_into();
        ctx.set_font("100px sans-serif");
        ctx
    };
    view! {
        <div class="words" on:pointerdown=|e| e.stop_propagation()>
            {move || {
                let z = zoom.get();
                view.with(|v| {
                    v.as_ref().map(|v| {
                        v.lines
                            .iter()
                            .map(|l| {
                                let natural = measure.measure_text(&l.text).map_or(1.0, |m| m.width()) / 100.0 * l.size;
                                let k = l.width / natural.max(0.01);
                                let s = format!(
                                    "left:{}px;top:{}px;font-size:{}px;transform:rotate({}rad) scaleX({k})",
                                    l.x * z,
                                    (l.y - l.size * 0.85) * z,
                                    l.size * z,
                                    l.angle,
                                );
                                view! { <span style=s>{format!("{}\n", l.text)}</span> }
                            })
                            .collect_view()
                    })
                })
            }}
        </div>
    }
}

/// Click anywhere and type.
#[component]
fn NewTextLayer(tab: Tab, index: Signal<usize>, zoom: Signal<f64>) -> impl IntoView {
    let a = app();
    let spot = RwSignal::new(None::<(f64, f64)>);
    let text = RwSignal::new(String::new());
    let node = NodeRef::<html::Textarea>::new();
    let family = Memo::new(move |_| {
        let f = a.font.get();
        a.fonts.with(|l| l.iter().find(|e| e.file == f).map(|e| (e.family.clone(), e.bold, e.italic)))
    });
    let place = move || {
        let (Some((x, y)), t) = (spot.get_untracked(), text.get_untracked()) else { return };
        spot.set(None);
        text.set(String::new());
        if t.trim().is_empty() {
            return;
        }
        let font = a.font.get_untracked();
        let size = a.size.get_untracked();
        let new = NewText { text: t, x, y, size, color: a.color.get_untracked(), angle: 0.0, opacity: 1.0 };
        let page = index.get_untracked();
        spawn_local(async move {
            if ensure_font(a, &font).await {
                a.act(tab, Req::AddText { doc: tab.id, page, font, text: new }, None).await;
            }
        });
    };
    Effect::new(move |_| {
        if spot.get().is_some()
            && let Some(n) = node.get()
        {
            n.focus().ok();
        }
    });
    view! {
        <div
            class="ink text"
            on:pointerdown=move |e| {
                e.stop_propagation();
                e.prevent_default();
                if spot.get_untracked().is_some() {
                    place();
                } else {
                    let (x, y) = at(&e, zoom.get_untracked());
                    spot.set(Some((x, y + a.size.get_untracked() * 0.35)));
                }
            }
        >
            <Show when=move || spot.get().is_some()>
                <textarea
                    class="new-text"
                    node_ref=node
                    placeholder="Type here"
                    rows=move || text.with(|t| t.split('\n').count().max(1))
                    prop:value=move || text.get()
                    style=move || {
                        let (x, y) = spot.get().unwrap_or_default();
                        let (z, s) = (zoom.get(), a.size.get());
                        let (f, b, i) = family.get().unwrap_or_default();
                        format!(
                            "left:{}px;top:{}px;font:{} {} {}px/1.25 '{f}',sans-serif;color:{}",
                            x * z,
                            (y - s * 0.97) * z,
                            if i { "italic" } else { "normal" },
                            if b { 700 } else { 400 },
                            s * z,
                            crate::state::css_color(a.color.get()),
                        )
                    }
                    on:pointerdown=|e| e.stop_propagation()
                    on:input=move |e| text.set(event_target_value(&e))
                    on:blur=move |_| place()
                    on:keydown=move |e| {
                        e.stop_propagation();
                        if e.key() == "Escape" {
                            text.set(String::new());
                            spot.set(None);
                        } else if e.key() == "Enter" && (e.ctrl_key() || e.meta_key()) {
                            place();
                        }
                    }
                ></textarea>
            </Show>
        </div>
    }
}

/// Makes sure the engine has a library font.
pub async fn ensure_font(a: App, file: &str) -> bool {
    thread_local!(static HAVE: std::cell::RefCell<std::collections::HashSet<String>> = Default::default());
    if file.starts_with("added:") || HAVE.with_borrow(|h| h.contains(file)) {
        return true;
    }
    let ok = a.fetch_font(file).await;
    if ok {
        HAVE.with_borrow_mut(|h| h.insert(file.into()));
    }
    ok
}

/// Turns the points of a stroke into a smooth curve.
pub fn smooth(p: &[(f64, f64)]) -> Vec<Seg> {
    let mut out = vec![];
    let Some(f) = p.first() else { return out };
    out.push(Seg::M(f.0, f.1));
    if p.len() == 1 {
        out.push(Seg::L(f.0 + 0.01, f.1));
    }
    for i in 0..p.len().saturating_sub(1) {
        let g = |k: isize| p[(i as isize + k).clamp(0, p.len() as isize - 1) as usize];
        let (a, b, c, d) = (g(-1), g(0), g(1), g(2));
        out.push(Seg::C(
            b.0 + (c.0 - a.0) / 6.0,
            b.1 + (c.1 - a.1) / 6.0,
            c.0 - (d.0 - b.0) / 6.0,
            c.1 - (d.1 - b.1) / 6.0,
            c.0,
            c.1,
        ));
    }
    out
}

/// Drops points that are too close to matter.
pub fn thin(p: &mut Vec<(f64, f64)>, new: (f64, f64), step: f64) {
    if p.last().is_none_or(|l| (l.0 - new.0).hypot(l.1 - new.1) >= step) {
        p.push(new);
    }
}

pub fn svg_path(s: &[Seg], z: f64) -> String {
    s.iter()
        .map(|s| match *s {
            Seg::M(x, y) => format!("M{:.2} {:.2}", x * z, y * z),
            Seg::L(x, y) => format!("L{:.2} {:.2}", x * z, y * z),
            Seg::C(a, b, c, d, x, y) => {
                format!("C{:.2} {:.2} {:.2} {:.2} {:.2} {:.2}", a * z, b * z, c * z, d * z, x * z, y * z)
            }
            Seg::Z => "Z".into(),
        })
        .collect()
}

pub fn shape_path(s: Shape, a: (f64, f64), b: (f64, f64), pen: f64) -> Vec<Seg> {
    let r = Rect::new(a.0, a.1, b.0, b.1);
    let (w, h) = (r.width(), r.height());
    match s {
        Shape::Rect => {
            vec![Seg::M(r.x0, r.y0), Seg::L(r.x1, r.y0), Seg::L(r.x1, r.y1), Seg::L(r.x0, r.y1), Seg::Z]
        }
        Shape::Ellipse => {
            let (cx, cy, rx, ry) = (r.x0 + w / 2.0, r.y0 + h / 2.0, w / 2.0, h / 2.0);
            let (kx, ky) = (rx * 0.5523, ry * 0.5523);
            vec![
                Seg::M(cx + rx, cy),
                Seg::C(cx + rx, cy + ky, cx + kx, cy + ry, cx, cy + ry),
                Seg::C(cx - kx, cy + ry, cx - rx, cy + ky, cx - rx, cy),
                Seg::C(cx - rx, cy - ky, cx - kx, cy - ry, cx, cy - ry),
                Seg::C(cx + kx, cy - ry, cx + rx, cy - ky, cx + rx, cy),
                Seg::Z,
            ]
        }
        Shape::Line => vec![Seg::M(a.0, a.1), Seg::L(b.0, b.1)],
        Shape::Arrow => {
            let t = (b.1 - a.1).atan2(b.0 - a.0);
            let n = (8.0 + pen * 3.0).min((b.0 - a.0).hypot(b.1 - a.1) * 0.6);
            let tip = |d: f64| (b.0 - n * (t + d).cos(), b.1 - n * (t + d).sin());
            let (p, q) = (tip(0.45), tip(-0.45));
            vec![Seg::M(a.0, a.1), Seg::L(b.0, b.1), Seg::M(p.0, p.1), Seg::L(b.0, b.1), Seg::L(q.0, q.1)]
        }
        Shape::Check => {
            vec![Seg::M(r.x0, r.y0 + h * 0.55), Seg::L(r.x0 + w * 0.36, r.y1), Seg::L(r.x1, r.y0)]
        }
        Shape::Cross => vec![Seg::M(r.x0, r.y0), Seg::L(r.x1, r.y1), Seg::M(r.x1, r.y0), Seg::L(r.x0, r.y1)],
    }
}

/// Highlighting follows the lines of text; where there is none it is a plain box.
fn highlight(v: &PageView, a: (f64, f64), b: (f64, f64)) -> Vec<Seg> {
    let mut boxes: Vec<Rect> = vec![];
    let (top, low) = if a.1 <= b.1 { (a, b) } else { (b, a) };
    let mut lines: Vec<Rect> = v
        .lines
        .iter()
        .filter(|l| l.angle.abs() < 0.02)
        .map(|l| Rect::new(l.x, l.y - l.size * 0.78, l.x + l.width, l.y + l.size * 0.24))
        .filter(|l| l.y1 > top.1 && l.y0 < low.1)
        .collect();
    let (left, right) = (a.0.min(b.0), a.0.max(b.0));
    let one = lines.iter().all(|l| l.y0 <= top.1 && l.y1 >= low.1);
    // Only the column the drag passes through.
    lines
        .retain(|l| l.x1 > left && l.x0 < right || !one && l.x1 > left.min(top.0) && l.x0 < right.max(low.0));
    for l in &lines {
        let first = l.y0 <= top.1;
        let last = l.y1 >= low.1;
        let (mut x0, mut x1) = (l.x0, l.x1);
        if first && last {
            (x0, x1) = (x0.max(left), x1.min(right));
        } else if first {
            x0 = x0.max(top.0);
        } else if last {
            x1 = x1.min(low.0);
        }
        if x1 > x0 {
            boxes.push(Rect::new(x0, l.y0, x1, l.y1));
        }
    }
    if boxes.is_empty() {
        boxes.push(Rect::new(a.0, a.1, b.0, b.1));
    }
    boxes
        .iter()
        .flat_map(|r| {
            [Seg::M(r.x0, r.y0), Seg::L(r.x1, r.y0), Seg::L(r.x1, r.y1), Seg::L(r.x0, r.y1), Seg::Z]
        })
        .collect()
}

/// Drawing, highlighting and shapes.
#[component]
fn Ink(
    tab: Tab,
    index: Signal<usize>,
    view: RwSignal<Option<PageView>>,
    zoom: Signal<f64>,
    tool: Tool,
    size: (f64, f64),
) -> impl IntoView {
    let a = app();
    let pts = RwSignal::new(Vec::<(f64, f64)>::new());
    let path = Memo::new(move |_| {
        pts.with(|p| {
            let (Some(s), Some(e)) = (p.first().copied(), p.last().copied()) else { return String::new() };
            svg_path(&make(tool, p, s, e, a, view), zoom.get())
        })
    });
    let done = move || {
        let p = pts.get_untracked();
        pts.set(vec![]);
        let (Some(mut s), Some(mut e)) = (p.first().copied(), p.last().copied()) else { return };
        let tiny = (s.0 - e.0).hypot(s.1 - e.1) < 3.0;
        if let Tool::Shape(sh) = tool
            && tiny
        {
            // A simple tap places a shape of a handy size.
            let r = if matches!(sh, Shape::Check | Shape::Cross) { 6.0 } else { 40.0 };
            (s, e) = ((s.0 - r, s.1 - r), (s.0 + r, s.1 + r));
        } else if tool == Tool::Highlight && tiny {
            return;
        }
        let clamp = |p: (f64, f64)| (p.0.clamp(0.0, size.0), p.1.clamp(0.0, size.1));
        let path = make(tool, &p, clamp(s), clamp(e), a, view);
        let high = tool == Tool::Highlight;
        let c = a.color.get_untracked();
        // Highlighters are bright whatever the pen colour is.
        let c = if high { bright(c) } else { c };
        let drawing = Drawing {
            kind: match tool {
                Tool::Highlight => "highlight",
                Tool::Draw => "drawing",
                _ => "shape",
            }
            .into(),
            path,
            fill: high.then_some(c),
            stroke: (!high).then_some(c),
            width: a.pen.get_untracked(),
            opacity: 1.0,
            multiply: high,
        };
        let page = index.get_untracked();
        spawn_local(async move {
            a.act(tab, Req::AddDrawing { doc: tab.id, page, drawing }, None).await;
        });
    };
    view! {
        <svg
            class="ink"
            class:high=tool == Tool::Highlight
            on:pointerdown=move |e| {
                if e.button() != 0 || !e.is_primary() {
                    return;
                }
                e.prevent_default();
                e.stop_propagation();
                grab(&e);
                pts.set(vec![at(&e, zoom.get_untracked())]);
            }
            on:pointermove=move |e| {
                if e.buttons() & 1 == 1 && pts.with_untracked(|p| !p.is_empty()) {
                    let p = at(&e, zoom.get_untracked());
                    pts.update(|l| thin(l, p, 1.2 / zoom.get_untracked().max(0.3)));
                }
            }
            on:pointerup=move |_| done()
            on:pointercancel=move |_| pts.set(vec![])
        >
            <path
                d=move || path.get()
                style=move || {
                    let c = a.color.get();
                    if tool == Tool::Highlight {
                        format!("fill:{};mix-blend-mode:multiply", crate::state::css_color(bright(c)))
                    } else {
                        format!(
                            "fill:none;stroke:{};stroke-width:{};stroke-linecap:round;stroke-linejoin:round",
                            crate::state::css_color(c),
                            a.pen.get() * zoom.get(),
                        )
                    }
                }
            ></path>
        </svg>
    }
}

/// A highlighter shade of a colour; yellow for greys and black.
fn bright(c: [f64; 3]) -> [f64; 3] {
    let (lo, hi) = (c.iter().copied().fold(1.0, f64::min), c.iter().copied().fold(0.0, f64::max));
    if hi - lo < 0.15 {
        return [1.0, 0.92, 0.35];
    }
    c.map(|v| 0.55 + 0.45 * (v - lo) / (hi - lo))
}

fn make(
    tool: Tool,
    p: &[(f64, f64)],
    s: (f64, f64),
    e: (f64, f64),
    a: App,
    view: RwSignal<Option<PageView>>,
) -> Vec<Seg> {
    match tool {
        Tool::Shape(k) => shape_path(k, s, e, a.pen.get_untracked()),
        Tool::Highlight => {
            view.with_untracked(|v| highlight(v.as_ref().unwrap_or(&PageView::default()), s, e))
        }
        _ => smooth(p),
    }
}

/// Puts a new mark in the middle of what is visible, and picks it up.
pub fn drop_in(a: App, w: f64, h: f64, make: impl FnOnce(usize, Rect) -> (Req, Option<Uint8Array>)) {
    let Some(tab) = a.tab_now() else { return };
    let page = tab.page.get_untracked();
    let Some(size) = tab.state.with_untracked(|s| s.pages.get(page).cloned()) else { return };
    let z = tab.zoom.get_untracked();
    let mut cy = size.height / 2.0;
    if let Some(d) = desk() {
        let top = tab.state.with_untracked(|s| offsets(&s.pages, z))[page];
        cy = (f64::from(d.scroll_top()) + f64::from(d.client_height()) * 0.42 - top) / z;
    }
    let k = (size.width * 0.8 / w).min(size.height * 0.8 / h).min(1.0);
    let (w, h) = (w * k, h * k);
    let x = (size.width - w) / 2.0;
    let y = (cy - h / 2.0).clamp(0.0, (size.height - h).max(0.0));
    let (req, blob) = make(page, Rect::new(x, y, x + w, y + h));
    a.leave();
    a.tool.set(Tool::Edit);
    spawn_local(async move {
        if a.act(tab, req, blob).await.is_some()
            && let Some(v) = a.page_view(tab.id, page).await
        {
            // The newest mark is the last one drawn.
            if let Some(i) = v.items.iter().map(|i| i.index).max() {
                a.item.set(Some((page, i)));
            }
        }
    });
}

/// Size of a picture in pixels.
pub async fn picture_size(b: &Uint8Array) -> Option<(f64, f64)> {
    let blob = web_sys::Blob::new_with_u8_array_sequence(&js_sys::Array::of1(b)).ok()?;
    let f: js_sys::Function =
        js_sys::Reflect::get(&JsValue::from(window()?), &"createImageBitmap".into()).ok()?.dyn_into().ok()?;
    let p: js_sys::Promise = f.call1(&JsValue::from(window()?), &blob).ok()?.dyn_into().ok()?;
    let m = wasm_bindgen_futures::JsFuture::from(p).await.ok()?;
    let get = |k: &str| js_sys::Reflect::get(&m, &k.into()).ok()?.as_f64();
    Some((get("width")?, get("height")?))
}

pub fn add_picture(a: App) {
    spawn_local(async move {
        let Some(f) = host::pick(PICTURES, false).await.pop() else { return };
        let Some((w, h)) = picture_size(&f.data).await else {
            return a.fail("This picture could not be read.");
        };
        let k = (240.0 / w.max(h)).min(0.75);
        let Some(doc) = a.active.get_untracked() else { return };
        drop_in(a, w * k, h * k, |page, rect| {
            (Req::AddPicture { doc, page, kind: "picture".into(), rect }, Some(f.data))
        });
    });
}

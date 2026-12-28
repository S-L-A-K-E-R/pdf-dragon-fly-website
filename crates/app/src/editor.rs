//! Typing straight into the page. The letters on screen are the real ones, drawn by the engine from
//! the changed PDF; a text box nobody sees only collects the keys.

use crate::host;
use crate::icons::icon;
use crate::state::{App, app, css_color, parse_color};
use dragonfly_engine::api::EditView;
use dragonfly_engine::library::Match;
use leptos::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{HtmlElement, HtmlTextAreaElement, KeyboardEvent, PointerEvent, window};

fn typist() -> Option<HtmlTextAreaElement> {
    window()?.document()?.get_element_by_id("typist")?.dyn_into().ok()
}

pub fn focus_typist(text: &str) {
    if let Some(t) = typist() {
        t.set_value(text);
        t.focus().ok();
    }
}

pub fn blur_typist() {
    if let Some(t) = typist() {
        t.blur().ok();
    }
}

fn to_units(s: &str, chars: usize) -> u32 {
    s.chars().take(chars).map(char::len_utf16).sum::<usize>() as u32
}

fn to_chars(s: &str, units: u32) -> usize {
    let mut u = 0;
    s.chars()
        .take_while(|c| {
            u += c.len_utf16() as u32;
            u <= units
        })
        .count()
}

/// Puts text and selection into the hidden box.
pub fn sync_typist(a: App) {
    let Some(t) = typist() else { return };
    a.edit.with_untracked(|e| {
        let Some(e) = e else { return };
        if t.value() != e.view.text {
            t.set_value(&e.view.text);
        }
        let (c, o) = a.sel.get_untracked();
        let (x, y) = (to_units(&e.view.text, c.min(o)), to_units(&e.view.text, c.max(o)));
        let dir = if c < o { "backward" } else { "forward" };
        t.set_selection_range_with_direction(x, y, dir).ok();
        t.focus().ok();
    });
}

/// The caret place closest to a point.
pub fn nearest(v: &EditView, at: (f64, f64)) -> usize {
    let h = v.up.0.hypot(v.up.1).max(0.1);
    let (ux, uy) = (v.up.0 / h, v.up.1 / h);
    let cost = |c: &(f64, f64)| {
        let (dx, dy) = (at.0 - c.0 - v.up.0 * 0.4, at.1 - c.1 - v.up.1 * 0.4);
        (dx * ux + dy * uy).abs() * 6.0 + (dx * uy - dy * ux).abs()
    };
    (0..v.carets.len()).min_by(|a, b| cost(&v.carets[*a]).total_cmp(&cost(&v.carets[*b]))).unwrap_or(0)
}

fn word_at(v: &EditView, at: usize) -> (usize, usize) {
    let t: Vec<char> = v.text.chars().collect();
    let is = |i: usize| t.get(i).is_some_and(|c| c.is_alphanumeric() || *c == '\'' || *c == '’');
    let (mut a, mut b) = (at, at);
    while a > 0 && is(a - 1) {
        a -= 1;
    }
    while is(b) {
        b += 1;
    }
    (b, a)
}

/// Up, down, home and end follow the lines of the page, which the hidden box does not know.
fn line_key(a: App, e: &KeyboardEvent) -> bool {
    let key = e.key();
    if !matches!(key.as_str(), "ArrowUp" | "ArrowDown" | "Home" | "End") || e.ctrl_key() || e.meta_key() {
        return false;
    }
    let to = a.edit.with_untracked(|ed| {
        let v = &ed.as_ref()?.view;
        let c = a.sel.get_untracked().0.min(v.rows.len() - 1);
        let row = v.rows[c];
        let on = |r: u32| (0..v.rows.len()).filter(move |i| v.rows[*i] == r);
        match key.as_str() {
            "Home" => on(row).next(),
            "End" => on(row).next_back(),
            _ => {
                let r = if key == "ArrowUp" { row.checked_sub(1) } else { Some(row + 1) };
                let place = v.carets[c];
                let d = |i: &usize| (v.carets[*i].0 - place.0).abs() + (v.carets[*i].1 - place.1).abs();
                r.and_then(|r| on(r).min_by(|x, y| d(x).total_cmp(&d(y)))).or(Some(if key == "ArrowUp" {
                    0
                } else {
                    v.rows.len() - 1
                }))
            }
        }
    });
    if let Some(to) = to {
        a.sel.update(|s| *s = (to, if e.shift_key() { s.1 } else { to }));
        sync_typist(a);
    }
    true
}

/// The hidden text box. It is always there, so that a tap can focus it at once.
#[component]
pub fn Typist() -> impl IntoView {
    let a = app();
    let on_sel = move || {
        let Some(t) = typist() else { return };
        let focused = window()
            .and_then(|w| w.document())
            .and_then(|d| d.active_element())
            .is_some_and(|e| e.id() == "typist");
        if !focused || a.edit.with_untracked(Option::is_none) {
            return;
        }
        let v = t.value();
        let x = to_chars(&v, t.selection_start().ok().flatten().unwrap_or(0));
        let y = to_chars(&v, t.selection_end().ok().flatten().unwrap_or(0));
        let back = t.selection_direction().ok().flatten().as_deref() == Some("backward");
        let s = if back { (x, y) } else { (y, x) };
        if a.sel.get_untracked() != s {
            a.sel.set(s);
        }
    };
    let doc = window().unwrap().document().unwrap();
    let cb = wasm_bindgen::closure::Closure::<dyn FnMut()>::new(on_sel);
    doc.add_event_listener_with_callback("selectionchange", cb.as_ref().unchecked_ref()).ok();
    cb.forget();
    view! {
        <textarea
            id="typist"
            aria-label="Text being edited"
            autocapitalize="off"
            autocomplete="off"
            spellcheck="false"
            tabindex="-1"
            on:input=move |e| {
                if a.edit.with_untracked(Option::is_some) {
                    a.type_text(event_target_value(&e));
                    on_sel();
                }
            }
            on:keydown=move |e| {
                if e.key() == "Escape" || e.key() == "Enter" && (e.ctrl_key() || e.meta_key()) {
                    e.prevent_default();
                    a.end_edit(false);
                } else if line_key(a, &e) {
                    e.prevent_default();
                }
                // Undo inside the paragraph belongs to the text box; the rest of the shortcuts wait.
                if !((e.ctrl_key() || e.meta_key()) && matches!(e.key().as_str(), "s" | "k")) {
                    e.stop_propagation();
                }
            }
        ></textarea>
    }
}

const SWATCHES: [[f64; 3]; 6] = [
    [0.0, 0.0, 0.0],
    [0.4, 0.42, 0.45],
    [0.78, 0.12, 0.16],
    [0.05, 0.36, 0.75],
    [0.04, 0.5, 0.35],
    [1.0, 1.0, 1.0],
];

#[component]
pub fn Colors(value: Signal<[f64; 3]>, set: Callback<[f64; 3]>) -> impl IntoView {
    view! {
        <div class="colors" role="group" aria-label="Colour">
            {SWATCHES
                .map(|c| {
                    view! {
                        <button
                            class="swatch"
                            class:on=move || css_color(value.get()) == css_color(c)
                            style:background=css_color(c)
                            aria-label=css_color(c)
                            on:click=move |_| set.run(c)
                        ></button>
                    }
                })
                .collect_view()}
            <label class="swatch any" title="Any colour">
                <input
                    type="color"
                    aria-label="Any colour"
                    prop:value=move || css_color(value.get())
                    on:input=move |e| {
                        if let Some(c) = parse_color(&event_target_value(&e)) {
                            set.run(c);
                        }
                    }
                />
            </label>
        </div>
    }
}

/// Height of the window that a phone's keyboard leaves free.
fn visible_height() -> f64 {
    let w = window().unwrap();
    let get = |o: &wasm_bindgen::JsValue, k: &str| js_sys::Reflect::get(o, &k.into()).ok();
    get(&w, "visualViewport")
        .and_then(|v| get(&v, "height"))
        .and_then(|h| h.as_f64())
        .unwrap_or_else(|| w.inner_height().unwrap().as_f64().unwrap())
}

/// Caret, selection and tools for the open paragraph. Lives inside its page.
#[component]
pub fn Editor(zoom: Signal<f64>) -> impl IntoView {
    let a = app();
    let view = Memo::new(move |_| {
        // Only what the overlay needs, so that it does not repaint without reason.
        a.edit.with(|e| e.as_ref().map(|e| (e.view.carets.clone(), e.view.rows.clone(), e.view.up)))
    });
    // Keep the caret clear of the bars and the keyboard, and the hidden box near it.
    Effect::new(move |last: Option<Option<(f64, f64)>>| {
        let (c, _) = a.sel.get();
        let z = zoom.get();
        let (carets, _, up) = view.get()?;
        let p = *carets.get(c.min(carets.len() - 1))?;
        let doc = window().unwrap().document().unwrap();
        let page = doc.query_selector(".page.editing").ok().flatten();
        if let (Some(t), Some(page)) = (typist(), page) {
            let h = visible_height();
            let at = |r: web_sys::DomRect| r.top() + (p.1 + up.1) * z;
            if let Some(desk) = doc.get_element_by_id("desk").filter(|_| last.flatten() != Some(p)) {
                let y = at(page.get_bounding_client_rect());
                let top = desk.get_bounding_client_rect().top() + 70.0;
                let docked = doc.query_selector(".dock").ok().flatten().map(|d| d.get_bounding_client_rect());
                let low = docked.filter(|d| d.height() > 0.0).map_or(h, |d| d.top()) - 24.0 - up.1.abs() * z;
                let by = if y > low { y - low } else { (y - top).min(0.0) };
                desk.set_scroll_top(desk.scroll_top() + by.round() as i32);
            }
            let r = page.get_bounding_client_rect();
            let s = HtmlElement::style(&t);
            let y = at(r.clone()).clamp(60.0, h - 60.0);
            s.set_property("left", &format!("{}px", r.left() + p.0 * z)).ok();
            s.set_property("top", &format!("{y}px")).ok();
        }
        Some(p)
    });
    let poly = move |pts: &[(f64, f64)]| {
        let z = zoom.get();
        pts.iter().map(|p| format!("{:.2},{:.2}", p.0 * z, p.1 * z)).collect::<Vec<_>>().join(" ")
    };
    let marks = move || {
        let (c, o) = a.sel.get();
        let (carets, rows, up) = view.get()?;
        let n = carets.len();
        let (x, y) = (c.min(o).min(n - 1), c.max(o).min(n - 1));
        let low = (-up.0 * 0.25, -up.1 * 0.25);
        let mut out = vec![];
        let mut k = x;
        while k < y {
            let mut e = k;
            while e < y && rows[e] == rows[k] {
                e += 1;
            }
            let end = if rows[e] == rows[k] { carets[e] } else { carets[e - 1] };
            let s = carets[k];
            let pts = [
                (s.0 + up.0, s.1 + up.1),
                (end.0 + up.0, end.1 + up.1),
                (end.0 + low.0, end.1 + low.1),
                (s.0 + low.0, s.1 + low.1),
            ];
            out.push(view! { <polygon class="sel" points=poly(&pts)></polygon> });
            k = e;
        }
        Some(out)
    };
    let caret = move || {
        let (c, _) = a.sel.get();
        let (carets, _, up) = view.get()?;
        let z = zoom.get();
        let p = carets[c.min(carets.len() - 1)];
        // A new key restarts the blinking whenever the caret moves.
        Some(view! {
            <line
                class="caret"
                x1=(p.0 - up.0 * 0.22) * z
                y1=(p.1 - up.1 * 0.22) * z
                x2=(p.0 + up.0) * z
                y2=(p.1 + up.1) * z
            ></line>
        })
    };
    let spot = move |e: &PointerEvent| {
        let el: HtmlElement = e.current_target().unwrap().unchecked_into();
        let r = el.get_bounding_client_rect();
        let z = zoom.get_untracked();
        ((f64::from(e.client_x()) - r.left()) / z, (f64::from(e.client_y()) - r.top()) / z)
    };
    let bounds = Memo::new(move |_| {
        let z = zoom.get();
        let (carets, _, up) = view.get()?;
        let f = |i: usize, p: &(f64, f64)| if i == 0 { p.0 } else { p.1 };
        let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
        for p in &carets {
            for q in [(p.0 + up.0, p.1 + up.1), (p.0 - up.0 * 0.3, p.1 - up.1 * 0.3)] {
                for i in 0..2 {
                    b[i] = b[i].min(f(i, &q) * z);
                    b[i + 2] = b[i + 2].max(f(i, &q) * z);
                }
            }
        }
        Some(b)
    });
    let dragging = RwSignal::new(None::<(f64, f64, f64, f64)>);
    let drag_shift = RwSignal::new((0.0, 0.0));
    let styled = move || a.edit.with(|e| e.as_ref().map(|e| (e.style, e.view.size, e.view.color)));
    let resize = move |by: f64| {
        a.restyle(|s| s.scale = (s.scale * by).clamp(0.2, 8.0));
    };
    view! {
        <svg
            class="edit-layer"
            on:pointerdown=move |e| {
                e.prevent_default();
                e.stop_propagation();
                let at = spot(&e);
                let el: HtmlElement = e.current_target().unwrap().unchecked_into();
                let out = bounds.get_untracked().is_none_or(|b| {
                    let z = zoom.get_untracked();
                    let (x, y) = (at.0 * z, at.1 * z);
                    x < b[0] - 24.0 || x > b[2] + 60.0 || y < b[1] - 12.0 || y > b[3] + 12.0
                });
                if out {
                    a.end_edit(false);
                    return;
                }
                el.set_pointer_capture(e.pointer_id()).ok();
                let hit = a.edit.with_untracked(|x| x.as_ref().map(|x| {
                    let c = nearest(&x.view, at);
                    (c, word_at(&x.view, c), x.view.text.chars().count())
                }));
                let Some((c, word, all)) = hit else { return };
                a.sel.update(|s| {
                    *s = match e.detail() {
                        2 => word,
                        n if n > 2 => (all, 0),
                        _ if e.shift_key() => (c, s.1),
                        _ => (c, c),
                    }
                });
                sync_typist(a);
            }
            on:pointermove=move |e| {
                if e.buttons() & 1 == 0 || e.detail() > 1 {
                    return;
                }
                let at = spot(&e);
                let c = a.edit.with_untracked(|x| x.as_ref().map(|x| nearest(&x.view, at)));
                if let Some(c) = c
                    && a.sel.get_untracked().0 != c
                {
                    a.sel.update(|s| s.0 = c);
                    sync_typist(a);
                }
            }
        >
            {move || {
                bounds.get().map(|b| {
                    let (dx, dy) = drag_shift.get();
                    view! {
                        <rect
                            class="frame"
                            x=b[0] - 6.0 + dx
                            y=b[1] - 4.0 + dy
                            width=b[2] - b[0] + 12.0
                            height=b[3] - b[1] + 8.0
                            rx="5"
                        ></rect>
                    }
                })
            }}
            {marks}
            {caret}
        </svg>
        {move || {
            bounds.get().map(|b| {
                let above = b[1] > 70.0;
                view! {
                    <div
                        class="edbar"
                        style:left=format!("min({}px, max(0px, 100% - 520px))", b[0].max(0.0) - 6.0)
                        style:top=format!("{}px", if above { b[1] - 58.0 } else { b[3] + 14.0 })
                        on:pointerdown=|e| {
                            // Keep the keyboard open while a button is used.
                            let on_input = e.target().and_then(|t| t.dyn_into::<web_sys::Element>().ok())
                                .is_some_and(|t| t.tag_name() == "INPUT");
                            if !on_input {
                                e.prevent_default();
                            }
                            e.stop_propagation();
                        }
                    >
                        <span
                            class="btn grab"
                            title="Drag to move this text"
                            on:pointerdown=move |e| {
                                let el: HtmlElement = e.current_target().unwrap().unchecked_into();
                                el.set_pointer_capture(e.pointer_id()).ok();
                                dragging.set(Some((
                                    f64::from(e.client_x()),
                                    f64::from(e.client_y()),
                                    0.0,
                                    0.0,
                                )));
                            }
                            on:pointermove=move |e| {
                                if let Some((x, y, ..)) = dragging.get_untracked() {
                                    drag_shift.set((
                                        f64::from(e.client_x()) - x,
                                        f64::from(e.client_y()) - y,
                                    ));
                                }
                            }
                            on:pointerup=move |_| {
                                if dragging.get_untracked().is_some() {
                                    dragging.set(None);
                                    let (dx, dy) = drag_shift.get_untracked();
                                    drag_shift.set((0.0, 0.0));
                                    let z = zoom.get_untracked();
                                    a.restyle(|s| {
                                        s.dx += dx / z;
                                        s.dy += dy / z;
                                    });
                                }
                            }
                        >
                            {icon("move")}
                        </span>
                        <span class="fontname" title="The font this text uses">
                            {move || a.edit.with(|e| e.as_ref().map(|e| e.view.font.clone()))}
                        </span>
                        <button class="btn" title="Smaller" on:click=move |_| resize(1.0 / 1.06)>
                            {icon("minus")}
                        </button>
                        <span class="num">
                            {move || styled().map(|s| format!("{:.1}", s.1))}
                        </span>
                        <button class="btn" title="Larger" on:click=move |_| resize(1.06)>
                            {icon("plus")}
                        </button>
                        <Colors
                            value=Signal::derive(move || styled().map_or([0.0; 3], |s| s.2))
                            set=Callback::new(move |c| a.restyle(|s| s.color = Some(c)))
                        />
                        <button class="btn" title="Put it back as it was" on:click=move |_| a.end_edit(true)>
                            {icon("undo")}
                        </button>
                        <button
                            class="btn"
                            title="Delete this text"
                            on:click=move |_| {
                                a.type_text(String::new());
                                a.end_edit(false);
                            }
                        >
                            {icon("trash")}
                        </button>
                        <button class="btn done" title="Done (Esc)" on:click=move |_| a.end_edit(false)>
                            {icon("check")}
                        </button>
                    </div>
                }
            })
        }}
    }
}

/// Tells about letters the PDF's font does not have, and what can be done.
#[component]
pub fn FontNotes() -> impl IntoView {
    let a = app();
    let notes = Memo::new(move |_| {
        a.edit.with(|e| {
            e.as_ref()
                .map(|e| {
                    e.view
                        .notes
                        .iter()
                        .filter(|n| n.fetch.is_none() && n.how != Some(Match::Same))
                        .cloned()
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        })
    });
    // Closed notes stay closed until another font or more letters are concerned.
    let closed = RwSignal::new(vec![]);
    let crowded = Memo::new(move |_| a.edit.with(|e| e.as_ref().is_some_and(|e| e.view.crowded)));
    view! {
        <div class="notes" on:pointerdown=|e| e.prevent_default()>
            <Show when=move || crowded.get()>
                <div class="note slim">"This text now runs into something next to it. Shorten it, make it smaller, or move it."</div>
            </Show>
            {move || {
                notes.get().into_iter().filter(|n| closed.with(|c| !c.contains(n))).map(|n| {
                    let this = n.clone();
                    let letters = n.letters.chars().map(|c| c.to_string()).collect::<Vec<_>>().join(" ");
                    let title = format!("{} has no “{letters}” in this PDF", n.font);
                    let text = match (&n.using, n.how) {
                        (Some(u), Some(Match::Twin)) => format!("I’m using {u}, a free font made to match it."),
                        (Some(u), _) => format!("I’m using {u}, the closest free font I have. It may look slightly different."),
                        _ => "None of my fonts has it either. Add a font that does.".into(),
                    };
                    let search = format!(
                        "https://www.google.com/search?q={}",
                        String::from(js_sys::encode_uri_component(&format!("{} font license", n.font)))
                    );
                    let exact = n.exact.clone();
                    let sold = n.commercial;
                    view! {
                        <div class="note">
                            <span class="note-icon">{icon("font")}</span>
                            <button class="btn note-x" title="Close" on:click=move |_| closed.update(|c| c.push(this.clone()))>
                                {icon("cross")}
                            </button>
                            <div>
                                <b>{title}</b>
                                <p>{text}</p>
                                <p>
                                    "For a perfect match, add the original font. "
                                    {if sold { "It is a commercial font, so it needs a license. " } else { "" }}
                                </p>
                                    <div class="row">
                                        <button class="chip" on:click=move |_| a.bring_font(None)>"Add font file"</button>
                                        {(host::has_local_fonts() && !host::is_desktop()).then(|| {
                                            let exact = exact.clone();
                                            view! {
                                                <button class="chip" on:click=move |_| a.bring_font(Some(exact.clone()))>
                                                    "Look on this computer"
                                                </button>
                                            }
                                        })}
                                        <button class="chip" on:click=move |_| host::visit(search.clone())>
                                            {if sold { "Find the license" } else { "Find the font" }}
                                        </button>
                                    </div>
                            </div>
                        </div>
                    }
                }).collect_view()
            }}
        </div>
    }
}

//! Sign, export, split, make smaller, protect, stamp and the password question.

use crate::client::ask;
use crate::details::bytes;
use crate::host;
use crate::icons::icon;
use crate::palette::{Keys, Palette};
use crate::shell::{FontPick, show_font};
use crate::state::{Dialog, PICTURES, app, css_color};
use crate::viewer::{drop_in, ensure_font, picture_size, smooth, svg_path, thin};
use dragonfly_engine::api::{Place, Req, Resp};
use dragonfly_engine::export::Format;
use dragonfly_engine::marks::{Drawing, NewText, Seg};
use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::{Deserialize, Serialize};
use wasm_bindgen::JsCast;
use web_sys::{HtmlElement, PointerEvent};

#[component]
pub fn Dialogs() -> impl IntoView {
    let a = app();
    let close = move || {
        a.dialog.set(None);
    };
    view! {
        {move || a.dialog.get().map(|d| {
            let (title, body) = match d {
                Dialog::Palette => return view! { <Palette/> }.into_any(),
                Dialog::Sign => ("Sign", view! { <Sign/> }.into_any()),
                Dialog::Export => ("Export", view! { <Export/> }.into_any()),
                Dialog::Split => ("Split", view! { <Split/> }.into_any()),
                Dialog::Shrink => ("Make smaller", view! { <Shrink/> }.into_any()),
                Dialog::Protect => ("Protect with a password", view! { <Protect/> }.into_any()),
                Dialog::Stamp => ("Page numbers and watermark", view! { <Stamp/> }.into_any()),
                Dialog::Keys => ("Shortcuts", view! { <Keys/> }.into_any()),
            };
            view! {
                <div class="veil" on:pointerdown=move |_| close()>
                    <div class="dialog" role="dialog" aria-modal="true" aria-label=title on:pointerdown=|e| e.stop_propagation()>
                        <div class="panel-head">
                            <h2>{title}</h2>
                            <button class="btn" title="Close (Esc)" on:click=move |_| close()>{icon("cross")}</button>
                        </div>
                        {body}
                    </div>
                </div>
            }.into_any()
        })}
        <Password/>
    }
}

#[component]
fn Password() -> impl IntoView {
    let a = app();
    let text = RwSignal::new(String::new());
    let node = NodeRef::<html::Input>::new();
    Effect::new(move |_| {
        if let Some(n) = node.get() {
            n.focus().ok();
        }
    });
    view! {
        {move || a.password.get().map(|p| {
            let name = p.file.name.clone();
            view! {
                <div class="veil">
                    <form
                        class="dialog"
                        role="dialog"
                        aria-modal="true"
                        on:submit=move |e| {
                            e.prevent_default();
                            let f = p.file.clone();
                            let pw = text.get_untracked();
                            text.set(String::new());
                            a.password.set(None);
                            spawn_local(async move {
                                a.open(f, Some(pw)).await;
                            });
                        }
                    >
                        <div class="panel-head"><h2>"This PDF has a password"</h2></div>
                        <p>{format!("Type it to open {name}. The PDF stays protected when you save it.")}</p>
                        <input
                            class="field"
                            type="password"
                            aria-label="Password"
                            autocomplete="off"
                            node_ref=node
                            prop:value=move || text.get()
                            on:input=move |e| text.set(event_target_value(&e))
                        />
                        {p.wrong.then(|| view! { <p class="wrong">"That is not the right password."</p> })}
                        <div class="row end">
                            <button type="button" class="chip" on:click=move |_| a.password.set(None)>"Cancel"</button>
                            <button class="save"><span>"Open"</span></button>
                        </div>
                    </form>
                </div>
            }
        })}
    }
}

// ---- signatures ----

#[derive(Clone, Serialize, Deserialize)]
struct Ink {
    path: Vec<Seg>,
    fill: bool,
    pen: f64,
    w: f64,
    h: f64,
    color: [f64; 3],
}

/// Shifts a path to the corner and measures it, with room for the pen.
fn trim(path: Vec<Seg>, pad: f64) -> (Vec<Seg>, f64, f64) {
    let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    let mut see = |x: f64, y: f64| {
        b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
    };
    for s in &path {
        match *s {
            Seg::M(x, y) | Seg::L(x, y) => see(x, y),
            Seg::C(a, b, c, d, x, y) => {
                see(a, b);
                see(c, d);
                see(x, y);
            }
            Seg::Z => {}
        }
    }
    let (dx, dy) = (pad - b[0], pad - b[1]);
    (shift(&path, 1.0, dx, dy), b[2] - b[0] + 2.0 * pad, b[3] - b[1] + 2.0 * pad)
}

fn shift(p: &[Seg], k: f64, dx: f64, dy: f64) -> Vec<Seg> {
    let (f, g) = (|x: f64| x * k + dx, |y: f64| y * k + dy);
    p.iter()
        .map(|s| match *s {
            Seg::M(x, y) => Seg::M(f(x), g(y)),
            Seg::L(x, y) => Seg::L(f(x), g(y)),
            Seg::C(a, b, c, d, x, y) => Seg::C(f(a), g(b), f(c), g(d), f(x), g(y)),
            Seg::Z => Seg::Z,
        })
        .collect()
}

const HANDS: [(&str, &str); 8] = [
    ("Mrs Saint Delafield", "mrs-saint-delafield-regular.ttf"),
    ("Herr Von Muellerhoff", "herr-von-muellerhoff-regular.ttf"),
    ("Homemade Apple", "homemade-apple-regular.ttf"),
    ("Sacramento", "sacramento-regular.ttf"),
    ("Great Vibes", "great-vibes-regular.ttf"),
    ("Dancing Script", "dancing-script-regular.ttf"),
    ("Caveat", "caveat-regular.ttf"),
    ("Allura", "allura-regular.ttf"),
];

const INKS: [[f64; 3]; 3] = [[0.05, 0.05, 0.1], [0.06, 0.16, 0.5], [0.1, 0.32, 0.75]];

fn kept() -> Vec<Ink> {
    host::recall("signatures").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

#[component]
fn Sign() -> impl IntoView {
    let a = app();
    let mine = RwSignal::new(kept());
    let way = RwSignal::new("draw");
    let color = RwSignal::new(INKS[1]);
    let keep = RwSignal::new(true);
    let lines = RwSignal::new(Vec::<Vec<(f64, f64)>>::new());
    let name = RwSignal::new(host::recall("name").unwrap_or_default());
    let hand = RwSignal::new(0usize);
    for (f, file) in HANDS {
        show_font(file, f, false, false);
    }
    let put = move |i: Ink| {
        a.dialog.set(None);
        let Some(doc) = a.active.get_untracked() else { return };
        // About as wide as a real signature.
        let k = (170.0 / i.w).min(64.0 / i.h);
        drop_in(a, i.w * k, i.h * k, |page, r| {
            let k = r.width() / i.w;
            let drawing = Drawing {
                kind: "signature".into(),
                path: shift(&i.path, k, r.x0, r.y0),
                fill: i.fill.then_some(i.color),
                stroke: (!i.fill).then_some(i.color),
                width: i.pen * k,
                opacity: 1.0,
                multiply: false,
            };
            (Req::AddDrawing { doc, page, drawing }, None)
        });
    };
    let finish = move |i: Ink| {
        if keep.get_untracked() {
            let mut l = kept();
            l.insert(0, i.clone());
            l.truncate(6);
            if let Ok(s) = serde_json::to_string(&l) {
                host::remember("signatures", &s);
            }
        }
        put(i);
    };
    let use_drawn = move || {
        let path: Vec<Seg> = lines.with_untracked(|l| l.iter().flat_map(|p| smooth(p)).collect());
        if path.is_empty() {
            return;
        }
        let (path, w, h) = trim(path, 2.0);
        finish(Ink { path, fill: false, pen: 2.6, w, h, color: color.get_untracked() });
    };
    let use_typed = move || {
        let text = name.get_untracked().trim().to_string();
        if text.is_empty() {
            return;
        }
        host::remember("name", &text);
        let font = HANDS[hand.get_untracked()].1.to_string();
        spawn_local(async move {
            if !ensure_font(a, &font).await {
                return;
            }
            match ask(Req::TextPath { font, text, size: 60.0 }).await {
                Resp::Path(p) if !p.is_empty() => {
                    let (path, w, h) = trim(p, 1.0);
                    finish(Ink { path, fill: true, pen: 0.0, w, h, color: color.get_untracked() });
                }
                _ => a.fail("This lettering does not have these letters. Pick another one."),
            }
        });
    };
    let upload = move |_| {
        spawn_local(async move {
            let Some(f) = host::pick(PICTURES, false).await.pop() else { return };
            let Some((w, h)) = picture_size(&f.data).await else {
                return a.fail("This picture could not be read.");
            };
            a.dialog.set(None);
            let Some(doc) = a.active.get_untracked() else { return };
            let k = (180.0 / w).min(90.0 / h);
            drop_in(a, w * k, h * k, |page, rect| {
                (Req::AddPicture { doc, page, kind: "signature".into(), rect }, Some(f.data))
            });
        });
    };
    let at = |e: &PointerEvent| {
        let el: HtmlElement = event_target_el(e);
        let r = el.get_bounding_client_rect();
        (f64::from(e.client_x()) - r.left(), f64::from(e.client_y()) - r.top())
    };
    view! {
        <Show when=move || mine.with(|m| !m.is_empty())>
            <div class="signs">
                {move || mine.get().into_iter().enumerate().map(|(n, i)| {
                    let j = i.clone();
                    view! {
                        <div class="kept">
                            <button class="kept-use" title="Use this signature" on:click=move |_| put(j.clone())>
                                <InkView i/>
                            </button>
                            <button
                                class="btn"
                                title="Forget it"
                                on:click=move |_| {
                                    mine.update(|m| {
                                        m.remove(n);
                                        host::remember("signatures", &serde_json::to_string(m).unwrap_or_default());
                                    });
                                }
                            >{icon("cross")}</button>
                        </div>
                    }
                }).collect_view()}
            </div>
        </Show>
        <div class="seg">
            <button class:on=move || way.get() == "draw" on:click=move |_| way.set("draw")>"Draw"</button>
            <button class:on=move || way.get() == "type" on:click=move |_| way.set("type")>"Type"</button>
            <button on:click=upload>"Use a picture"</button>
        </div>
        {move || if way.get() == "draw" {
            view! {
                <div class="pad">
                    <svg
                        on:pointerdown=move |e| {
                            e.prevent_default();
                            event_target_el::<HtmlElement>(&e).set_pointer_capture(e.pointer_id()).ok();
                            let p = at(&e);
                            lines.update(|l| l.push(vec![p]));
                        }
                        on:pointermove=move |e| {
                            if e.buttons() & 1 == 1 {
                                let p = at(&e);
                                lines.update(|l| if let Some(l) = l.last_mut() { thin(l, p, 1.6) });
                            }
                        }
                    >
                        <path
                            d=move || lines.with(|l| l.iter().map(|p| svg_path(&smooth(p), 1.0)).collect::<String>())
                            fill="none"
                            stroke=move || css_color(color.get())
                            stroke-width="2.6"
                            stroke-linecap="round"
                            stroke-linejoin="round"
                        ></path>
                    </svg>
                    <Show when=move || lines.with(Vec::is_empty)>
                        <span class="pad-hint">"Sign here with your finger, pen or mouse"</span>
                    </Show>
                    <Show when=move || lines.with(|l| !l.is_empty())>
                        <button class="chip pad-clear" on:click=move |_| lines.set(vec![])>"Start over"</button>
                    </Show>
                </div>
            }.into_any()
        } else {
            view! {
                <input
                    class="field"
                    placeholder="Your name"
                    aria-label="Your name"
                    prop:value=move || name.get()
                    on:input=move |e| name.set(event_target_value(&e))
                />
                <div class="hands">
                    {HANDS.into_iter().enumerate().map(|(i, (f, _))| view! {
                        <button
                            class="hand"
                            class:on=move || hand.get() == i
                            style=move || format!("font-family:'{f}',cursive;color:{}", if a.dark.get() { "inherit".into() } else { css_color(color.get()) })
                            on:click=move |_| hand.set(i)
                        >
                            {move || name.with(|n| if n.trim().is_empty() { "Your name".to_string() } else { n.clone() })}
                        </button>
                    }).collect_view()}
                </div>
            }.into_any()
        }}
        <div class="row">
            <div class="colors">
                {INKS.map(|c| view! {
                    <button
                        class="swatch"
                        aria-label=css_color(c)
                        class:on=move || color.get() == c
                        style:background=css_color(c)
                        on:click=move |_| color.set(c)
                    ></button>
                }).collect_view()}
            </div>
            <label class="tick">
                <input type="checkbox" prop:checked=move || keep.get() on:change=move |e| keep.set(event_target_checked(&e))/>
                "Remember on this device"
            </label>
            <span class="grow"></span>
            <button class="save" on:click=move |_| if way.get_untracked() == "draw" { use_drawn() } else { use_typed() }>
                <span>"Place it"</span>
            </button>
        </div>
    }
}

fn event_target_el<T: JsCast>(e: &PointerEvent) -> T {
    e.current_target().unwrap().unchecked_into()
}

#[component]
fn InkView(i: Ink) -> impl IntoView {
    let c = css_color(i.color);
    view! {
        <svg viewBox=format!("0 0 {} {}", i.w, i.h)>
            <path
                d=svg_path(&i.path, 1.0)
                fill=if i.fill { c.clone() } else { "none".into() }
                stroke=if i.fill { "none".into() } else { c }
                stroke-width=i.pen
                stroke-linecap="round"
                stroke-linejoin="round"
            ></path>
        </svg>
    }
}

// ---- pages by number ----

/// `1-3, 7, 9-` to page indexes.
pub fn parse_pages(s: &str, n: usize) -> Option<Vec<usize>> {
    let mut out = vec![];
    for part in s.split([',', ';']).map(str::trim).filter(|p| !p.is_empty()) {
        let num = |t: &str, d: usize| if t.trim().is_empty() { Some(d) } else { t.trim().parse().ok() };
        let (a, b) = match part.split_once(['-', '–']) {
            Some((a, b)) => (num(a, 1)?, num(b, n)?),
            None => (num(part, 0)?, num(part, 0)?),
        };
        if a == 0 || b == 0 || a > n || b > n {
            return None;
        }
        if a <= b {
            out.extend(a - 1..b);
        } else {
            out.extend((b - 1..a).rev());
        }
    }
    (!out.is_empty()).then_some(out)
}

/// All pages, the picked ones, or a typed list.
#[component]
fn Which(pages: RwSignal<Option<Vec<usize>>>) -> impl IntoView {
    let a = app();
    let tab = a.tab_now();
    let n = tab.map_or(0, |t| t.state.with_untracked(|s| s.pages.len()));
    let picked: Vec<usize> = tab.map_or(vec![], |t| t.picked.with_untracked(|p| p.iter().copied().collect()));
    let some = picked.len() > 1;
    let text = RwSignal::new(if some {
        picked.iter().map(|p| (p + 1).to_string()).collect::<Vec<_>>().join(", ")
    } else {
        String::new()
    });
    Effect::new(move |_| {
        let t = text.get();
        pages.set(if t.trim().is_empty() { Some((0..n).collect()) } else { parse_pages(&t, n) });
    });
    view! {
        <label class="kv">
            <span>"Pages"</span>
            <input
                class="field"
                class:bad=move || pages.with(Option::is_none)
                placeholder=format!("All {n}, or for example 1-3, 7")
                prop:value=move || text.get()
                on:input=move |e| text.set(event_target_value(&e))
            />
        </label>
    }
}

#[component]
fn Export() -> impl IntoView {
    let a = app();
    let pages = RwSignal::new(None);
    let kind = RwSignal::new(Format::Docx);
    let scale = RwSignal::new(2.0f64);
    let busy = RwSignal::new(false);
    let opt = move |f: Format, i: &'static str, n: &'static str, w: &'static str| {
        view! {
            <button class="pickone" class:on=move || kind.get() == f on:click=move |_| kind.set(f)>
                {icon(i)}<b>{n}</b><span>{w}</span>
            </button>
        }
    };
    let go = move |_| {
        let (Some(tab), Some(p)) = (a.tab_now(), pages.get_untracked()) else { return };
        a.leave();
        busy.set(true);
        spawn_local(async move {
            let req = Req::Export {
                doc: tab.id,
                pages: p,
                format: kind.get_untracked(),
                scale: scale.get_untracked(),
            };
            let ok = a.deliver(tab.name.get_untracked(), req).await;
            busy.try_set(false);
            if ok {
                a.dialog.set(None);
            }
        });
    };
    view! {
        <div class="picks">
            {opt(Format::Docx, "file", "Word", "Text you can keep editing")}
            {opt(Format::Png, "picture", "PNG", "Sharp pictures")}
            {opt(Format::Jpeg, "picture", "JPEG", "Smaller pictures")}
            {opt(Format::Svg, "shape", "SVG", "Drawings of any size")}
            {opt(Format::Text, "text", "Text", "Only the words")}
            {opt(Format::Markdown, "font", "Markdown", "Words with headings")}
            {opt(Format::Html, "command", "Web page", "For browsers")}
        </div>
        <Which pages/>
        <Show when=move || matches!(kind.get(), Format::Png | Format::Jpeg)>
            <label class="kv">
                <span>"Quality"</span>
                <select class="field" on:change=move |e| scale.set(event_target_value(&e).parse().unwrap_or(2.0))>
                    <option value="1">"Screen, 72 dpi"</option>
                    <option value="2" selected>"Good, 144 dpi"</option>
                    <option value="4.1667">"Print, 300 dpi"</option>
                </select>
            </label>
        </Show>
        <div class="row end">
            <button class="save" disabled=move || busy.get() || pages.with(Option::is_none) on:click=go>
                {move || if busy.get() { view! { <span class="spin"></span> }.into_any() } else { icon("share").into_any() }}
                <span>"Export"</span>
            </button>
        </div>
    }
}

#[component]
fn Split() -> impl IntoView {
    let a = app();
    let n = a.tab_now().map_or(0, |t| t.state.with_untracked(|s| s.pages.len()));
    let way = RwSignal::new("every");
    let every = RwSignal::new(1usize);
    let text = RwSignal::new(String::new());
    let groups = Memo::new(move |_| -> Option<Vec<Vec<usize>>> {
        if way.get() == "every" {
            let k = every.get().max(1);
            return Some((0..n).collect::<Vec<_>>().chunks(k).map(Into::into).collect());
        }
        let t = text.get();
        let g: Option<Vec<_>> =
            t.split([',', ';']).filter(|p| !p.trim().is_empty()).map(|p| parse_pages(p, n)).collect();
        g.filter(|g| !g.is_empty())
    });
    let go = move |_| {
        let (Some(tab), Some(groups)) = (a.tab_now(), groups.get_untracked()) else { return };
        a.leave();
        spawn_local(async move {
            let name = tab.name.get_untracked();
            if a.deliver(format!("{name} split"), Req::Split { doc: tab.id, groups, name }).await {
                a.dialog.set(None);
            }
        });
    };
    view! {
        <div class="seg">
            <button class:on=move || way.get() == "every" on:click=move |_| way.set("every")>"Every few pages"</button>
            <button class:on=move || way.get() == "parts" on:click=move |_| way.set("parts")>"Parts I choose"</button>
        </div>
        {move || if way.get() == "every" {
            view! {
                <label class="kv">
                    <span>"Pages in each"</span>
                    <input
                        class="field"
                        type="number"
                        min="1"
                        max=n
                        prop:value=move || every.get().to_string()
                        on:input=move |e| every.set(event_target_value(&e).parse().unwrap_or(1))
                    />
                </label>
            }.into_any()
        } else {
            view! {
                <label class="kv">
                    <span>"Parts"</span>
                    <input
                        class="field"
                        placeholder="1-3, 4-8, 9-"
                        prop:value=move || text.get()
                        on:input=move |e| text.set(event_target_value(&e))
                    />
                </label>
            }.into_any()
        }}
        <p class="fine">
            {move || match groups.get() {
                Some(g) if g.len() == 1 => "You get one PDF.".to_string(),
                Some(g) => format!("You get {} PDFs in one ZIP file.", g.len()),
                None => format!("Write the parts like 1-3, 4-8. This PDF has {n} pages."),
            }}
        </p>
        <div class="row end">
            <button class="save" disabled=move || groups.with(Option::is_none) on:click=go>
                {icon("split")}<span>"Split"</span>
            </button>
        </div>
    }
}

#[component]
fn Shrink() -> impl IntoView {
    let a = app();
    let level = RwSignal::new(1usize);
    let busy = RwSignal::new(false);
    const LEVELS: [(&str, &str, u32, u8); 3] = [
        ("Light", "Still good for print", 2400, 85),
        ("Medium", "Good on every screen", 1600, 75),
        ("Strong", "Smallest, for email", 1000, 60),
    ];
    let go = move |_| {
        let Some(tab) = a.tab_now() else { return };
        let (_, _, side, quality) = LEVELS[level.get_untracked()];
        a.leave();
        busy.set(true);
        spawn_local(async move {
            if let Some(Resp::Shrunk { saved, .. }) =
                a.act(tab, Req::Shrink { doc: tab.id, side, quality }, None).await
            {
                a.say(if saved == 0 {
                    "The pictures are already as small as they get.".into()
                } else {
                    format!("{} smaller. Save the PDF to keep it.", bytes(saved))
                });
                a.dialog.set(None);
            }
            busy.try_set(false);
        });
    };
    view! {
        <p>"Pictures take up most of the space in a PDF. Text and drawings stay perfectly sharp."</p>
        <div class="picks three">
            {LEVELS.into_iter().enumerate().map(|(i, l)| view! {
                <button class="pickone" class:on=move || level.get() == i on:click=move |_| level.set(i)>
                    <b>{l.0}</b><span>{l.1}</span>
                </button>
            }).collect_view()}
        </div>
        <div class="row end">
            <button class="save" disabled=move || busy.get() on:click=go>
                {move || if busy.get() { view! { <span class="spin"></span> }.into_any() } else { icon("shrink").into_any() }}
                <span>"Make smaller"</span>
            </button>
        </div>
    }
}

#[component]
fn Protect() -> impl IntoView {
    let a = app();
    let one = RwSignal::new(String::new());
    let two = RwSignal::new(String::new());
    let ok = move || one.with(|o| !o.is_empty()) && one.get() == two.get();
    let field = move |s: RwSignal<String>, n: &'static str| {
        view! {
            <label class="kv">
                <span>{n}</span>
                <input
                    class="field"
                    type="password"
                    autocomplete="new-password"
                    prop:value=move || s.get()
                    on:input=move |e| s.set(event_target_value(&e))
                />
            </label>
        }
    };
    view! {
        <form on:submit=move |e| {
            e.prevent_default();
            let Some(tab) = a.tab_now() else { return };
            if !ok() {
                return;
            }
            let password = one.get_untracked();
            a.leave();
            spawn_local(async move {
                if a.act(tab, Req::Protect { doc: tab.id, password }, None).await.is_some() {
                    a.say("Protected from the next time you save.");
                    a.dialog.set(None);
                }
            });
        }>
            <p>"Whoever opens the PDF has to type this password. Keep it safe: nobody can get it back, not even this app."</p>
            {field(one, "Password")}
            {field(two, "Once more")}
            <Show when=move || two.with(|t| !t.is_empty()) && !ok()>
                <p class="wrong">"The two are not the same yet."</p>
            </Show>
            <div class="row end">
                <button class="save" disabled=move || !ok()>{icon("lock")}<span>"Protect"</span></button>
            </div>
        </form>
    }
}

#[component]
fn Stamp() -> impl IntoView {
    let a = app();
    let pages = RwSignal::new(None);
    let mark = RwSignal::new(false);
    let text = RwSignal::new("{n} / {total}".to_string());
    let place = RwSignal::new(Place::Bottom);
    let size = RwSignal::new(10.0f64);
    let strength = RwSignal::new(0.15f64);
    let go = move |_| {
        let (Some(tab), Some(pages)) = (a.tab_now(), pages.get_untracked()) else { return };
        let font = a.font.get_untracked();
        let big = mark.get_untracked();
        let t = NewText {
            text: text.get_untracked(),
            x: 0.0,
            y: 0.0,
            size: size.get_untracked(),
            color: if big { [0.35, 0.38, 0.45] } else { [0.2, 0.2, 0.22] },
            angle: if big { 45.0 } else { 0.0 },
            opacity: if big { strength.get_untracked() } else { 1.0 },
        };
        let place = if big { Place::Middle } else { place.get_untracked() };
        a.leave();
        spawn_local(async move {
            if ensure_font(a, &font).await
                && a.act(tab, Req::Stamp { doc: tab.id, pages, font, text: t, place }, None).await.is_some()
            {
                a.dialog.set(None);
            }
        });
    };
    let choose = move |b: bool| {
        mark.set(b);
        text.set(if b { "DRAFT".into() } else { "{n} / {total}".into() });
        size.set(if b { 90.0 } else { 10.0 });
    };
    view! {
        <div class="seg">
            <button class:on=move || !mark.get() on:click=move |_| choose(false)>"Page numbers"</button>
            <button class:on=move || mark.get() on:click=move |_| choose(true)>"Watermark"</button>
        </div>
        <label class="kv">
            <span>"Text"</span>
            <input class="field" prop:value=move || text.get() on:input=move |e| text.set(event_target_value(&e))/>
        </label>
        <Show when=move || !mark.get()>
            <p class="fine">"{n} becomes the page number and {total} the number of pages."</p>
            <div class="places" role="group" aria-label="Where">
                {[
                    (Place::TopLeft, "Top left"),
                    (Place::Top, "Top"),
                    (Place::TopRight, "Top right"),
                    (Place::BottomLeft, "Bottom left"),
                    (Place::Bottom, "Bottom"),
                    (Place::BottomRight, "Bottom right"),
                ].map(|(p, n)| view! {
                    <button class="chip" class:on=move || place.get() == p on:click=move |_| place.set(p)>{n}</button>
                }).collect_view()}
            </div>
        </Show>
        <Show when=move || mark.get()>
            <label class="kv">
                <span>"Strength"</span>
                <input
                    class="slider"
                    type="range"
                    min="0.05"
                    max="0.6"
                    step="0.05"
                    prop:value=move || strength.get().to_string()
                    on:input=move |e| strength.set(event_target_value(&e).parse().unwrap_or(0.15))
                />
            </label>
        </Show>
        <div class="row">
            <FontPick/>
            <input
                class="field small"
                type="number"
                min="4"
                max="300"
                aria-label="Size"
                prop:value=move || size.get().to_string()
                on:change=move |e| size.set(event_target_value(&e).parse().unwrap_or(10.0))
            />
        </div>
        <Which pages/>
        <div class="row end">
            <button class="save" disabled=move || pages.with(Option::is_none) || text.with(|t| t.trim().is_empty()) on:click=go>
                {icon("stamp")}<span>"Add"</span>
            </button>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::parse_pages;

    #[test]
    fn page_lists() {
        assert_eq!(parse_pages("1-3, 7", 9), Some(vec![0, 1, 2, 6]));
        assert_eq!(parse_pages("8-", 9), Some(vec![7, 8]));
        assert_eq!(parse_pages("3-1", 9), Some(vec![2, 1, 0]));
        assert_eq!(parse_pages("12", 9), None);
        assert_eq!(parse_pages("x", 9), None);
        assert_eq!(parse_pages("", 9), None);
    }
}

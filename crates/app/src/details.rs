//! Everything a PDF says about itself, what it hides, and what of it can be changed.

use crate::client::ask;
use crate::icons::icon;
use crate::state::{Tab, app};
use dragonfly_engine::api::{Req, Resp};
use dragonfly_engine::meta::{Clean, Field, Report};
use leptos::prelude::*;
use leptos::task::spawn_local;

fn label(n: &str) -> String {
    match n {
        "Creator" => "Made with".into(),
        "Producer" => "PDF written by".into(),
        "CreationDate" => "Created".into(),
        "ModDate" => "Last changed".into(),
        _ => n.into(),
    }
}

pub fn bytes(n: usize) -> String {
    match n as f64 {
        n if n < 1000.0 => format!("{n} bytes"),
        n if n < 1.0e6 => format!("{:.0} KB", n / 1.0e3),
        n => format!("{:.1} MB", n / 1.0e6),
    }
}

/// Names the usual paper sizes.
fn paper(w: f64, h: f64) -> String {
    let (a, b) = (w.min(h), w.max(h));
    let known = [
        ("A3", 841.9, 1190.6),
        ("A4", 595.3, 841.9),
        ("A5", 419.5, 595.3),
        ("Letter", 612.0, 792.0),
        ("Legal", 612.0, 1008.0),
        ("Tabloid", 792.0, 1224.0),
    ];
    let mm = |v: f64| (v / 72.0 * 25.4).round();
    let size = format!("{} × {} mm", mm(w), mm(h));
    match known.iter().find(|k| (k.1 - a).abs() < 2.0 && (k.2 - b).abs() < 2.0) {
        Some(k) => format!("{}{}, {size}", k.0, if w > h { " landscape" } else { "" }),
        None => size,
    }
}

fn many(n: usize, one: &str, more: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {more}") }
}

#[component]
pub fn Details(tab: Tab) -> impl IntoView {
    let a = app();
    let report = RwSignal::new(None::<Report>);
    Effect::new(move |_| {
        tab.rev.track();
        spawn_local(async move {
            if let Resp::Report(r) = ask(Req::Report { doc: tab.id }).await {
                report.try_set(Some(r));
            }
        });
    });
    view! {
        <aside class="panel">
            <div class="panel-head">
                <h2>"Details"</h2>
                <button class="btn" title="Close" on:click=move |_| a.panel.set(None)>{icon("cross")}</button>
            </div>
            <div class="details">
                {move || report.get().map(|r| view! { <Shown tab r/> })}
            </div>
        </aside>
    }
}

#[component]
fn Shown(tab: Tab, r: Report) -> impl IntoView {
    let a = app();
    let can = r.can_edit;
    let set = move |name: String, value: String| {
        spawn_local(async move {
            a.act(tab, Req::SetInfo { doc: tab.id, fields: vec![Field { name, value }] }, None).await;
        });
    };
    let new_name = RwSignal::new(String::new());
    let fields = r
        .info
        .iter()
        .map(|f| {
            let (n, old) = (f.name.clone(), f.value.clone());
            let date = n == "CreationDate" || n == "ModDate";
            view! {
                <label class="kv">
                    <span>{label(&f.name)}</span>
                    <input
                        class="field"
                        disabled=!can
                        placeholder=if date { "2025-03-14 12:00" } else { "Empty" }
                        prop:value=f.value.clone()
                        on:keydown=|e| {
                            if e.key() == "Enter" {
                                event_target::<web_sys::HtmlElement>(&e).blur().ok();
                            }
                        }
                        on:change=move |e| {
                            let v = event_target_value(&e);
                            if v != old {
                                set(n.clone(), v);
                            }
                        }
                    />
                </label>
            }
        })
        .collect_view();

    let row = |k: &'static str, v: String| {
        (!v.is_empty()).then(|| view! { <div class="fact"><span>{k}</span><b>{v}</b></div> })
    };
    let sizes = r
        .sizes
        .iter()
        .take(4)
        .map(|s| {
            let p = paper(s.width, s.height);
            if r.sizes.len() > 1 { format!("{p} ({})", many(s.pages, "page", "pages")) } else { p }
        })
        .collect::<Vec<_>>()
        .join("; ");
    let text = if r.text_pages == r.pages {
        "On every page".to_string()
    } else {
        format!("On {} of {}", r.text_pages, many(r.pages, "page", "pages"))
    };
    let rights = match (r.protected, r.can_edit, r.can_copy) {
        (false, ..) => "Not protected".to_string(),
        (_, true, true) => "Password, everything allowed".into(),
        (_, false, true) => "Protected: no changes".into(),
        (_, true, false) => "Protected: no copying".into(),
        _ => "Protected: read only".into(),
    };

    // What the file gives away.
    let has = |n: &str| r.info.iter().any(|f| f.name == n && !f.value.is_empty());
    let named = has("Author") || has("Creator") || has("Producer") || !r.xmp.is_empty();
    let hidden: Vec<(&'static str, String, &'static str)> = [
        (named, "details", "Author, programs and dates".to_string(), "Who made it, with what and when"),
        (
            !r.comment_authors.is_empty(),
            "names",
            format!("Names on comments: {}", r.comment_authors.join(", ")),
            "The comments stay, without names",
        ),
        (
            r.photos_with_exif > 0,
            "photos",
            format!("Camera data in {}", many(r.photos_with_exif, "photo", "photos")),
            "Can include where a photo was taken",
        ),
        (
            r.scripts > 0,
            "scripts",
            many(r.scripts, "script", "scripts"),
            "Small programs that run when the PDF opens",
        ),
        (
            !r.attachments.is_empty(),
            "files",
            format!("Attached: {}", r.attachments.join(", ")),
            "Files inside the PDF",
        ),
    ]
    .into_iter()
    .filter(|x| x.0)
    .map(|x| (x.1, x.2, x.3))
    .collect();
    let off = RwSignal::new(Vec::<&'static str>::new());
    let keys: Vec<&'static str> = hidden.iter().map(|h| h.0).collect();
    let all = keys.clone();
    let clean = move |_| {
        let on = |k: &str| off.with_untracked(|o| all.contains(&k) && !o.contains(&k));
        let what = Clean {
            details: on("details"),
            comment_names: on("names"),
            photo_data: on("photos"),
            scripts: on("scripts"),
            attachments: on("files"),
        };
        spawn_local(async move {
            if a.act(tab, Req::Clean { doc: tab.id, what }, None).await.is_some() {
                a.say("Cleaned. Save the PDF to keep it that way.");
            }
        });
    };
    let fonts = r
        .fonts
        .iter()
        .map(|f| {
            let mut t = vec![f.kind.clone()];
            t.push(
                match (f.embedded, f.subset) {
                    (true, true) => "only the letters used",
                    (true, false) => "complete",
                    _ => "not in the file",
                }
                .into(),
            );
            if f.commercial {
                t.push("commercial".into());
            }
            t.push(many(f.pages, "page", "pages"));
            view! {
                <div class="font-row" class:gone=!f.embedded>
                    {icon("font")}
                    <div><b>{f.name.clone()}</b><span>{t.join(" · ")}</span></div>
                </div>
            }
        })
        .collect_view();
    let nothing = hidden.is_empty();

    view! {
        <section>
            <h3>"About"</h3>
            {fields}
            <Show when=move || can>
                <form
                    class="row"
                    on:submit=move |e| {
                        e.prevent_default();
                        let n: String = new_name.get_untracked().chars().filter(|c| c.is_ascii_alphanumeric()).collect();
                        if !n.is_empty() {
                            set(n, "…".into());
                        }
                    }
                >
                    <input
                        class="field"
                        placeholder="Add your own field, like Department"
                        aria-label="New field"
                        on:input=move |e| new_name.set(event_target_value(&e))
                    />
                    <button class="chip">"Add"</button>
                </form>
            </Show>
        </section>
        <section>
            <h3>"What it gives away"</h3>
            {if nothing {
                view! { <p class="fine">{icon("check")}"No personal data found."</p> }.into_any()
            } else {
                view! {
                    {hidden
                        .into_iter()
                        .map(|(k, t, w)| view! {
                            <label class="tick tall">
                                <input
                                    type="checkbox"
                                    disabled=!can
                                    checked=true
                                    on:change=move |e| off.update(|o| {
                                        o.retain(|x| *x != k);
                                        if !event_target_checked(&e) {
                                            o.push(k);
                                        }
                                    })
                                />
                                <span><b>{t}</b><small>{w}</small></span>
                            </label>
                        })
                        .collect_view()}
                    <button
                        class="chip strong"
                        disabled=move || !can || off.with(|o| o.len() == keys.len())
                        on:click=clean
                    >{icon("broom")}"Remove what is ticked"</button>
                }
                .into_any()
            }}
        </section>
        <section>
            <h3>"File"</h3>
            {row("PDF version", r.version.clone())}
            {row("Standard", r.standard.clone())}
            {row("Pages", r.pages.to_string())}
            {row("Size", sizes)}
            {row("Protection", rights)}
            {row("Text", text)}
            {row("Scanned", if r.scanned_pages > 0 { many(r.scanned_pages, "page", "pages") } else { String::new() })}
            {row("Pictures", if r.pictures > 0 { format!("{} ({})", r.pictures, bytes(r.picture_bytes)) } else { "None".into() })}
            {row("Language", r.language.clone())}
            {row("Screen readers", if r.tagged { "Prepared for them".into() } else { "Not prepared".into() })}
            {row("Digitally signed", if r.signed { "Yes. Changing the PDF breaks the signature".into() } else { "No".into() })}
            {row("Bookmarks", if r.bookmarks > 0 { r.bookmarks.to_string() } else { String::new() })}
            {row("Links", if r.links > 0 { r.links.to_string() } else { String::new() })}
            {row("Comments", if r.comments > 0 { r.comments.to_string() } else { String::new() })}
            {row("Form fields", if r.form_fields > 0 { r.form_fields.to_string() } else { String::new() })}
            {row("Layers", r.layers.join(", "))}
            {row("Objects", r.objects.to_string())}
            {row("File ID", r.file_id.clone())}
        </section>
        <section>
            <h3>{format!("Fonts ({})", r.fonts.len())}</h3>
            {fonts}
        </section>
        {(!r.xmp.is_empty()).then(|| view! {
            <section>
                <h3>"Second copy (XMP)"</h3>
                <p class="fine">"Many programs store the details twice. This copy follows when you change the fields above."</p>
                {r.xmp.iter().map(|f| view! {
                    <div class="fact"><span>{f.name.clone()}</span><b>{f.value.clone()}</b></div>
                }).collect_view()}
            </section>
        })}
    }
}

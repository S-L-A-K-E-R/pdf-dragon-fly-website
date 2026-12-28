//! Find words, and replace them in their own font.

use crate::client::ask;
use crate::icons::icon;
use crate::state::{App, Tab, app};
use crate::viewer::go_to;
use dragonfly_engine::api::{Hit, Req, Resp};
use dragonfly_engine::library::Match;
use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local;

fn look(a: App, tab: Tab, text: String, exact: bool, turn: StoredValue<u32>, jump: bool) {
    turn.update_value(|t| *t += 1);
    let mine = turn.get_value();
    if text.trim().is_empty() {
        a.hits.set(vec![]);
        return;
    }
    spawn_local(async move {
        let r = ask(Req::Find { doc: tab.id, text, exact_case: exact }).await;
        if turn.try_get_value() != Some(mine) {
            return;
        }
        if let Resp::Hits(h) = r {
            let now = tab.page.get_untracked();
            let n = if jump {
                h.iter().position(|h| h.hit.page >= now).unwrap_or(0)
            } else {
                a.hit.get_untracked().min(h.len().saturating_sub(1))
            };
            a.hits.set(h);
            a.hit.set(n);
            show(a, tab);
        }
    });
}

fn show(a: App, tab: Tab) {
    let i = a.hit.get_untracked();
    let at = a.hits.with_untracked(|h| h.get(i).map(|h| (h.hit.page, h.areas.first().map(|q| q[0].1))));
    if let Some((page, y)) = at {
        go_to(tab, page, y);
    }
}

fn step(a: App, tab: Tab, by: isize) {
    let n = a.hits.with_untracked(Vec::len) as isize;
    if n > 0 {
        a.hit.update(|h| *h = (*h as isize + by).rem_euclid(n) as usize);
        show(a, tab);
    }
}

#[component]
pub fn Find(tab: Tab) -> impl IntoView {
    let a = app();
    let text = RwSignal::new(String::new());
    let with = RwSignal::new(String::new());
    let exact = RwSignal::new(false);
    let turn = StoredValue::new(0u32);
    let busy = RwSignal::new(false);
    let node = NodeRef::<html::Input>::new();
    Effect::new(move |_| {
        if let Some(n) = node.get() {
            n.focus().ok();
        }
    });
    on_cleanup(move || a.hits.set(vec![]));
    // Search again when the words or the document change.
    Effect::new(move |was: Option<String>| {
        tab.rev.track();
        let t = text.get();
        look(a, tab, t.clone(), exact.get(), turn, was.as_ref() != Some(&t));
        t
    });
    let replace = move |only: Option<Hit>| {
        if busy.get_untracked() || text.with_untracked(String::is_empty) {
            return;
        }
        busy.set(true);
        a.leave();
        let one = only.is_some();
        spawn_local(async move {
            // A font may have to arrive first; then the same question is asked again.
            for _ in 0..5 {
                let r = ask(Req::Replace {
                    doc: tab.id,
                    text: text.get_untracked(),
                    with: with.get_untracked(),
                    exact_case: exact.get_untracked(),
                    only: only.clone(),
                })
                .await;
                match r {
                    Resp::Replaced { state, count, notes } => {
                        if notes.iter().any(|n| n.fetch.is_some()) && a.supply(&notes).await {
                            continue;
                        }
                        a.took(tab, state);
                        if !one {
                            a.say(format!(
                                "Replaced {count} {}",
                                if count == 1 { "place" } else { "places" }
                            ));
                        }
                        for n in notes {
                            if let Some(u) = n.using.filter(|_| n.how != Some(Match::Same)) {
                                a.say(format!("{} has no “{}”, so I used {u} for it.", n.font, n.letters));
                            }
                        }
                    }
                    Resp::Failed(m) => a.fail(m),
                    _ => {}
                }
                break;
            }
            busy.try_set(false);
        });
    };
    let can = move || tab.state.with(|s| s.rights.edit);
    view! {
        <aside class="panel">
            <div class="panel-head">
                <h2>"Find and replace"</h2>
                <button class="btn" title="Close" on:click=move |_| a.panel.set(None)>{icon("cross")}</button>
            </div>
            <div class="find">
                <input
                    class="field"
                    placeholder="Find"
                    aria-label="Find"
                    node_ref=node
                    prop:value=move || text.get()
                    on:input=move |e| text.set(event_target_value(&e))
                    on:keydown=move |e| {
                        if e.key() == "Enter" {
                            step(a, tab, if e.shift_key() { -1 } else { 1 });
                        }
                    }
                />
                <div class="row">
                    <label class="tick">
                        <input type="checkbox" prop:checked=move || exact.get() on:change=move |e| exact.set(event_target_checked(&e))/>
                        "Match case"
                    </label>
                    <span class="grow"></span>
                    <span class="count">
                        {move || {
                            let n = a.hits.with(Vec::len);
                            if n > 0 {
                                format!("{} of {n}", a.hit.get() + 1)
                            } else if text.with(|t| t.trim().is_empty()) {
                                String::new()
                            } else {
                                "Not found".into()
                            }
                        }}
                    </span>
                    <button class="btn" title="Previous (Shift+Enter)" on:click=move |_| step(a, tab, -1)>{icon("up")}</button>
                    <button class="btn" title="Next (Enter)" on:click=move |_| step(a, tab, 1)>{icon("down")}</button>
                </div>
                <Show when=can>
                    <input
                        class="field"
                        placeholder="Replace with"
                        aria-label="Replace with"
                        prop:value=move || with.get()
                        on:input=move |e| with.set(event_target_value(&e))
                    />
                    <div class="row">
                        <button
                            class="chip"
                            disabled=move || busy.get() || a.hits.with(Vec::is_empty)
                            on:click=move |_| {
                                let h = a.hits.with_untracked(|h| h.get(a.hit.get_untracked()).map(|h| h.hit.clone()));
                                if h.is_some() {
                                    replace(h);
                                }
                            }
                        >"Replace"</button>
                        <button
                            class="chip strong"
                            disabled=move || busy.get() || a.hits.with(Vec::is_empty)
                            on:click=move |_| replace(None)
                        >
                            {move || format!("Replace all {}", a.hits.with(|h| if h.is_empty() { String::new() } else { h.len().to_string() }))}
                        </button>
                    </div>
                </Show>
            </div>
            <div class="results">
                {move || {
                    a.hits.with(|h| {
                        // More than this is no longer a list to read.
                        h.iter()
                            .take(300)
                            .enumerate()
                            .map(|(i, h)| {
                                view! {
                                    <button
                                        class="result"
                                        class:on=move || a.hit.get() == i
                                        on:click=move |_| {
                                            a.hit.set(i);
                                            show(a, tab);
                                        }
                                    >
                                        <span class="where">{h.hit.page + 1}</span>
                                        <span>{h.before.clone()}<mark>{h.found.clone()}</mark>{h.after.clone()}</span>
                                    </button>
                                }
                            })
                            .collect_view()
                    })
                }}
            </div>
        </aside>
    }
}

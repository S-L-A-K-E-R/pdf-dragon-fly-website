//! Talks to the worker. One question is asked at a time; drawing pages waits behind everything else
//! and is skipped when the page is no longer on screen.

use dragonfly_engine::api::{Req, Resp};
use futures::channel::oneshot;
use js_sys::{Array, Uint8Array};
use std::cell::RefCell;
use std::collections::VecDeque;
use wasm_bindgen::prelude::*;
use web_sys::{MessageEvent, Worker};

type Answer = (Resp, Option<Uint8Array>);

struct Job {
    req: Req,
    blob: Option<Uint8Array>,
    to: oneshot::Sender<Answer>,
    wanted: Option<Box<dyn Fn() -> bool>>,
}

struct Client {
    worker: Worker,
    ready: bool,
    busy: Option<oneshot::Sender<Answer>>,
    urgent: VecDeque<Job>,
    lazy: VecDeque<Job>,
}

thread_local!(static CLIENT: RefCell<Option<Client>> = const { RefCell::new(None) });

pub fn start(on_crash: impl Fn(String) + 'static) {
    let worker = Worker::new("./worker_loader.js").expect("workers are supported");
    let on = Closure::<dyn FnMut(MessageEvent)>::new(|e: MessageEvent| {
        CLIENT.with_borrow_mut(|c| {
            let c = c.as_mut().unwrap();
            if e.data().is_string() {
                c.ready = true;
                return;
            }
            let m: Array = e.data().unchecked_into();
            let resp = serde_json::from_str(&m.get(1).as_string().unwrap_or_default())
                .unwrap_or_else(|e| Resp::Failed(e.to_string()));
            if let Some(to) = c.busy.take() {
                let _ = to.send((resp, m.get(2).dyn_into().ok()));
            }
        });
        pump();
    });
    worker.set_onmessage(Some(on.as_ref().unchecked_ref()));
    on.forget();
    let err = Closure::<dyn FnMut(web_sys::Event)>::new(move |e: web_sys::Event| {
        let m = js_sys::Reflect::get(&e, &"message".into()).ok().and_then(|m| m.as_string());
        // The question that broke it gets an answer, so nothing waits forever.
        CLIENT.with_borrow_mut(|c| {
            if let Some(to) = c.as_mut().and_then(|c| c.busy.take()) {
                let _ = to.send((Resp::Failed("Something went wrong with this file.".into()), None));
            }
        });
        on_crash(m.unwrap_or_default());
        pump();
    });
    worker.set_onerror(Some(err.as_ref().unchecked_ref()));
    err.forget();
    CLIENT.set(Some(Client {
        worker,
        ready: false,
        busy: None,
        urgent: VecDeque::new(),
        lazy: VecDeque::new(),
    }));
}

fn pump() {
    CLIENT.with_borrow_mut(|c| {
        let Some(c) = c else { return };
        if !c.ready || c.busy.is_some() {
            return;
        }
        let job = loop {
            let Some(j) = c.urgent.pop_front().or_else(|| c.lazy.pop_front()) else { return };
            if j.wanted.as_ref().is_none_or(|w| w()) {
                break j;
            }
        };
        let text = serde_json::to_string(&job.req).unwrap();
        let m = Array::of2(&0.into(), &text.into());
        let transfer = Array::new();
        if let Some(b) = &job.blob {
            transfer.push(&b.buffer());
            m.push(b);
        }
        let _ = c.worker.post_message_with_transfer(&m, &transfer);
        c.busy = Some(job.to);
    });
}

fn push(job: Job, lazy: bool) {
    CLIENT.with_borrow_mut(|c| {
        if let Some(c) = c {
            if lazy { c.lazy.push_back(job) } else { c.urgent.push_back(job) }
        }
    });
    pump();
}

pub async fn ask_with(req: Req, blob: Option<Uint8Array>) -> Answer {
    let (to, from) = oneshot::channel();
    push(Job { req, blob, to, wanted: None }, false);
    from.await.unwrap_or((Resp::Failed("Stopped.".into()), None))
}

pub async fn ask(req: Req) -> Resp {
    ask_with(req, None).await.0
}

/// For drawing. `None` when it was skipped.
pub async fn ask_lazy(req: Req, wanted: impl Fn() -> bool + 'static) -> Option<Answer> {
    let (to, from) = oneshot::channel();
    push(Job { req, blob: None, to, wanted: Some(Box::new(wanted)) }, true);
    from.await.ok()
}

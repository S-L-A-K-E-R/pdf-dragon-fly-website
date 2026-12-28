//! Runs the engine in a background worker, so that the interface never waits for it.

use dragonfly_engine::api::{Engine, Req, Resp};
use js_sys::{Array, Uint8Array};
use std::cell::RefCell;
use wasm_bindgen::prelude::*;
use web_sys::{DedicatedWorkerGlobalScope, MessageEvent};

pub fn start() {
    console_error_panic_hook::set_once();
    let scope: DedicatedWorkerGlobalScope = js_sys::global().unchecked_into();
    let engine = RefCell::new(Engine::default());
    let out = scope.clone();
    let on = Closure::<dyn FnMut(MessageEvent)>::new(move |e: MessageEvent| {
        let m: Array = e.data().unchecked_into();
        let text = m.get(1).as_string().unwrap_or_default();
        let blob = m.get(2).dyn_into::<Uint8Array>().ok().map(|b| b.to_vec());
        let (resp, data) = match serde_json::from_str::<Req>(&text) {
            Ok(r) => engine.borrow_mut().handle(r, blob),
            Err(e) => (Resp::Failed(e.to_string()), None),
        };
        let reply = Array::of2(&m.get(0), &serde_json::to_string(&resp).unwrap().into());
        let transfer = Array::new();
        if let Some(d) = data {
            let d = Uint8Array::from(d.as_slice());
            transfer.push(&d.buffer());
            reply.push(&d);
        }
        let _ = out.post_message_with_transfer(&reply, &transfer);
    });
    scope.set_onmessage(Some(on.as_ref().unchecked_ref()));
    on.forget();
    let _ = scope.post_message(&"ready".into());
}

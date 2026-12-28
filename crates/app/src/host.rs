//! What differs between the browser and the desktop app: files and fonts of the computer.

use js_sys::{Array, Function, Object, Promise, Reflect, Uint8Array};
use std::cell::Cell;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::{Blob, BlobPropertyBag, File, HtmlAnchorElement, HtmlInputElement, Url, window};

/// A file picked by the user.
#[derive(Clone)]
pub struct Picked {
    pub name: String,
    pub data: Uint8Array,
    /// Where it is on this computer, in the desktop app.
    pub path: Option<String>,
}

fn invoke_fn() -> Option<Function> {
    let t = Reflect::get(&JsValue::from(window()?), &"__TAURI_INTERNALS__".into()).ok()?;
    Reflect::get(&t, &"invoke".into()).ok()?.dyn_into().ok()
}

pub fn is_desktop() -> bool {
    thread_local!(static IS: Cell<Option<bool>> = const { Cell::new(None) });
    IS.get().unwrap_or_else(|| {
        let v = invoke_fn().is_some();
        IS.set(Some(v));
        v
    })
}

/// Calls the desktop shell.
async fn invoke(cmd: &str, args: &[(&str, JsValue)]) -> Result<JsValue, String> {
    let f = invoke_fn().ok_or("not the desktop app")?;
    let o = Object::new();
    for (k, v) in args {
        let _ = Reflect::set(&o, &(*k).into(), v);
    }
    let p = f.call2(&JsValue::NULL, &cmd.into(), &o).map_err(|e| format!("{e:?}"))?;
    JsFuture::from(p.unchecked_into::<Promise>())
        .await
        .map_err(|e| e.as_string().unwrap_or_else(|| "The computer refused.".into()))
}

/// Bytes travel as the body, since as an argument they would become a list of numbers.
async fn write(path: &str, data: &Uint8Array) -> Result<(), String> {
    let f = invoke_fn().ok_or("not the desktop app")?;
    let (options, headers) = (Object::new(), Object::new());
    let _ = Reflect::set(&headers, &"path".into(), &js_sys::encode_uri_component(path));
    let _ = Reflect::set(&options, &"headers".into(), &headers);
    let p = f.call3(&JsValue::NULL, &"write_file".into(), data, &options).map_err(|e| format!("{e:?}"))?;
    JsFuture::from(p.unchecked_into::<Promise>())
        .await
        .map_err(|e| e.as_string().unwrap_or_else(|| "The file could not be written.".into()))?;
    Ok(())
}

fn anchor() -> HtmlAnchorElement {
    let doc = window().unwrap().document().unwrap();
    let a: HtmlAnchorElement = doc.create_element("a").unwrap().unchecked_into();
    doc.body().unwrap().append_child(&a).ok();
    a
}

/// Tells the desktop shell whether closing the window would lose work.
pub async fn unsaved(yes: bool) {
    if is_desktop() {
        let _ = invoke("unsaved", &[("yes", yes.into())]).await;
    }
}

/// Opens a web page. The desktop window itself never leaves the app.
pub fn visit(url: String) {
    if is_desktop() {
        leptos::task::spawn_local(async move {
            let _ = invoke("visit", &[("url", url.into())]).await;
        });
    } else {
        let a = anchor();
        a.set_href(&url);
        a.set_target("_blank");
        a.set_rel("noopener noreferrer");
        a.click();
        a.remove();
    }
}

pub async fn read(f: &File) -> Option<Picked> {
    let b = JsFuture::from(f.array_buffer()).await.ok()?;
    Some(Picked { name: f.name(), data: Uint8Array::new(&b), path: None })
}

/// Asks for files. `accept` uses the notation of the HTML file input.
pub async fn pick(accept: &str, many: bool) -> Vec<Picked> {
    if is_desktop() {
        let exts: Array =
            accept.split(',').filter_map(|a| a.trim().strip_prefix('.')).map(JsValue::from).collect();
        let Ok(list) = invoke("pick", &[("extensions", exts.into()), ("many", many.into())]).await else {
            return vec![];
        };
        let mut out = vec![];
        for p in list.unchecked_into::<Array>().iter().filter_map(|p| p.as_string()) {
            out.extend(open_path(&p).await);
        }
        return out;
    }
    let doc = window().unwrap().document().unwrap();
    let input: HtmlInputElement = doc.create_element("input").unwrap().unchecked_into();
    input.set_type("file");
    input.set_accept(accept);
    input.set_multiple(many);
    input.style().set_property("display", "none").ok();
    doc.body().unwrap().append_child(&input).ok();
    let i = input.clone();
    let p = Promise::new(&mut |ok, _| {
        for e in ["change", "cancel"] {
            i.add_event_listener_with_callback(e, &ok).ok();
        }
    });
    input.click();
    JsFuture::from(p).await.ok();
    let mut out = vec![];
    if let Some(files) = input.files() {
        for k in 0..files.length() {
            if let Some(f) = files.get(k) {
                out.extend(read(&f).await);
            }
        }
    }
    input.remove();
    out
}

pub async fn open_path(path: &str) -> Option<Picked> {
    let b = invoke("read_file", &[("path", path.into())]).await.ok()?;
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path).to_string();
    Some(Picked { name, data: Uint8Array::new(&b), path: Some(path.into()) })
}

/// Files the desktop app was started with.
pub async fn startup_files() -> Vec<Picked> {
    let mut out = vec![];
    if let Ok(l) = invoke("startup_files", &[]).await {
        for p in l.unchecked_into::<Array>().iter().filter_map(|p| p.as_string()) {
            out.extend(open_path(&p).await);
        }
    }
    out
}

/// Saves a file. In the desktop app it writes to `path` or asks where; in the browser it downloads.
/// Returns where it went, or `None` when the user changed their mind.
pub async fn save(
    name: &str,
    mime: &str,
    data: &Uint8Array,
    path: Option<&str>,
) -> Result<Option<String>, String> {
    if is_desktop() {
        let path = match path {
            Some(p) => p.to_string(),
            None => match invoke("save_where", &[("name", name.into())]).await?.as_string() {
                Some(p) => p,
                None => return Ok(None),
            },
        };
        write(&path, data).await?;
        return Ok(Some(path));
    }
    // A page that shows the app in a frame may offer its own way to save.
    if let Some(f) = window()
        .and_then(|w| Reflect::get(&w, &"dragonflySave".into()).ok())
        .and_then(|f| f.dyn_into::<Function>().ok())
    {
        let p = f.call2(&JsValue::NULL, &name.into(), data).map_err(|_| "The file could not be saved.")?;
        let ok = JsFuture::from(Promise::resolve(&p)).await.map_err(|_| "The file could not be saved.")?;
        return Ok(ok.is_truthy().then(|| name.into()));
    }
    let bag = BlobPropertyBag::new();
    bag.set_type(mime);
    let blob = Blob::new_with_u8_array_sequence_and_options(&Array::of1(data), &bag)
        .map_err(|_| "The file is too large for this browser.")?;
    let url = Url::create_object_url_with_blob(&blob).map_err(|_| "The file could not be made.")?;
    let a = anchor();
    a.set_href(&url);
    a.set_download(name);
    a.click();
    a.remove();
    let later = Closure::once_into_js(move || {
        Url::revoke_object_url(&url).ok();
    });
    window()
        .unwrap()
        .set_timeout_with_callback_and_timeout_and_arguments_0(later.unchecked_ref(), 60_000)
        .ok();
    Ok(Some(name.into()))
}

/// Can this browser or computer hand over installed fonts?
pub fn has_local_fonts() -> bool {
    is_desktop() || window().is_some_and(|w| Reflect::has(&w, &"queryLocalFonts".into()).unwrap_or(false))
}

/// Looks for an installed font by its exact name. In the browser this asks the user first, so call
/// it from a click.
pub async fn local_font(exact: &str) -> Option<Uint8Array> {
    if is_desktop() {
        let b = invoke("system_font", &[("name", exact.into())]).await.ok()?;
        return (!b.is_null()).then(|| Uint8Array::new(&b)).filter(|b| b.length() > 0);
    }
    let w = window()?;
    let f: Function = Reflect::get(&w, &"queryLocalFonts".into()).ok()?.dyn_into().ok()?;
    let o = Object::new();
    Reflect::set(&o, &"postscriptNames".into(), &Array::of1(&exact.into())).ok()?;
    let list = JsFuture::from(f.call1(&w, &o).ok()?.unchecked_into::<Promise>()).await.ok()?;
    let first = list.unchecked_into::<Array>().get(0);
    if first.is_undefined() {
        return None;
    }
    let get: Function = Reflect::get(&first, &"blob".into()).ok()?.dyn_into().ok()?;
    let blob: Blob =
        JsFuture::from(get.call0(&first).ok()?.unchecked_into::<Promise>()).await.ok()?.unchecked_into();
    let b = JsFuture::from(blob.array_buffer()).await.ok()?;
    Some(Uint8Array::new(&b))
}

/// Reads a file that comes with the app.
pub async fn asset(path: &str) -> Option<Uint8Array> {
    let r = JsFuture::from(window()?.fetch_with_str(path)).await.ok()?;
    let r: web_sys::Response = r.unchecked_into();
    if !r.ok() {
        return None;
    }
    let b = JsFuture::from(r.array_buffer().ok()?).await.ok()?;
    Some(Uint8Array::new(&b))
}

pub fn recall(key: &str) -> Option<String> {
    window()?.local_storage().ok()??.get_item(key).ok()?
}

pub fn remember(key: &str, value: &str) {
    if let Some(Ok(Some(s))) = window().map(|w| w.local_storage()) {
        let _ = s.set_item(key, value);
    }
}

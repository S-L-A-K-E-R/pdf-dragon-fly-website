//! What the app knows, and the actions every part of the interface shares.

use crate::client::{ask, ask_with};
use crate::host::{self, Picked};
use dragonfly_engine::api::{DocId, EditView, HitView, PageView, Req, Resp, State};
use dragonfly_engine::edit::{BlockStyle, FontNote};
use dragonfly_engine::library::{Entry, Match, Origin};
use js_sys::Uint8Array;
use leptos::prelude::*;
use leptos::task::spawn_local;
use std::collections::{BTreeSet, HashSet};
use web_sys::window;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tool {
    /// Click words to change them, click pictures to move them.
    Edit,
    /// Select and copy.
    Read,
    Text,
    Highlight,
    Draw,
    Shape(Shape),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Shape {
    Rect,
    Ellipse,
    Line,
    Arrow,
    Check,
    Cross,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Panel {
    Details,
    Find,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Dialog {
    Sign,
    Export,
    Split,
    Shrink,
    Protect,
    Stamp,
    Palette,
    Keys,
}

/// One open document.
#[derive(Clone, Copy)]
pub struct Tab {
    pub id: DocId,
    pub name: RwSignal<String>,
    pub path: RwSignal<Option<String>>,
    pub state: RwSignal<State>,
    /// Goes up whenever the pages may look different.
    pub rev: RwSignal<u32>,
    pub saved: RwSignal<u32>,
    /// Screen pixels per point; 0 until the first layout decides.
    pub zoom: RwSignal<f64>,
    /// The zoom follows the size of the window: to the width, or to whole pages.
    pub fitted: RwSignal<Option<bool>>,
    pub page: RwSignal<usize>,
    pub picked: RwSignal<BTreeSet<usize>>,
}

impl Tab {
    pub fn dirty(&self) -> bool {
        self.rev.get() != self.saved.get()
    }
}

/// The paragraph being edited.
#[derive(Clone)]
pub struct Editing {
    pub page: usize,
    pub view: EditView,
    pub style: BlockStyle,
}

#[derive(Clone, PartialEq)]
pub struct Toast {
    pub id: u32,
    pub text: String,
    pub bad: bool,
}

#[derive(Clone)]
pub struct AskPassword {
    pub file: Picked,
    pub wrong: bool,
}

#[derive(Clone, Copy)]
pub struct App {
    pub tabs: RwSignal<Vec<Tab>>,
    pub active: RwSignal<Option<DocId>>,
    pub tool: RwSignal<Tool>,
    pub panel: RwSignal<Option<Panel>>,
    pub dialog: RwSignal<Option<Dialog>>,
    /// The page rail; `true` in the second makes it fill the window.
    pub rail: RwSignal<bool>,
    pub grid: RwSignal<bool>,
    pub toasts: RwSignal<Vec<Toast>>,
    pub busy: RwSignal<Option<String>>,
    pub password: RwSignal<Option<AskPassword>>,
    pub dark: RwSignal<bool>,

    pub edit: RwSignal<Option<Editing>>,
    /// Caret and the other end of the selection, in characters.
    pub sel: RwSignal<(usize, usize)>,
    /// Goes up when the paragraph being edited has to be drawn again.
    pub live: RwSignal<u32>,
    /// The picture or mark that is picked up: page and index.
    pub item: RwSignal<Option<(usize, usize)>>,

    pub color: RwSignal<[f64; 3]>,
    pub pen: RwSignal<f64>,
    pub font: RwSignal<String>,
    pub size: RwSignal<f64>,
    pub fonts: RwSignal<Vec<Entry>>,
    pub hits: RwSignal<Vec<HitView>>,
    pub hit: RwSignal<usize>,
    /// Font notes the user has already seen.
    noted: StoredValue<HashSet<String>>,
    counter: StoredValue<u32>,
    pending: StoredValue<Option<String>>,
    sending: StoredValue<bool>,
}

pub fn app() -> App {
    expect_context::<App>()
}

pub const PDF: &str = ".pdf,application/pdf";
pub const PICTURES: &str = ".png,.jpg,.jpeg,.webp,.gif,.bmp,.tif,.tiff,image/*";
pub const PDF_AND_PICTURES: &str = ".pdf,application/pdf,.png,.jpg,.jpeg,.webp,.gif,.bmp,.tif,.tiff,image/*";
pub const FONTS: &str = ".ttf,.otf,font/ttf,font/otf";

fn is_picture(name: &str) -> bool {
    let n = name.to_lowercase();
    PICTURES.split(',').any(|e| e.starts_with('.') && n.ends_with(e))
}

pub fn dpr() -> f64 {
    window().unwrap().device_pixel_ratio().clamp(1.0, 3.0)
}

/// Phones and small windows, where panels lie over the page.
pub fn narrow() -> bool {
    window().unwrap().inner_width().ok().and_then(|w| w.as_f64()).is_some_and(|w| w <= 760.0)
}

impl App {
    pub fn new() -> App {
        let dark = host::recall("theme").map_or_else(
            || {
                window()
                    .and_then(|w| w.match_media("(prefers-color-scheme: dark)").ok().flatten())
                    .is_some_and(|m| m.matches())
            },
            |t| t == "dark",
        );
        let wide = window().unwrap().inner_width().ok().and_then(|w| w.as_f64()).unwrap_or(0.0) > 900.0;
        App {
            tabs: RwSignal::new(vec![]),
            active: RwSignal::new(None),
            tool: RwSignal::new(Tool::Edit),
            panel: RwSignal::new(None),
            dialog: RwSignal::new(None),
            rail: RwSignal::new(wide),
            grid: RwSignal::new(false),
            toasts: RwSignal::new(vec![]),
            busy: RwSignal::new(None),
            password: RwSignal::new(None),
            dark: RwSignal::new(dark),
            edit: RwSignal::new(None),
            sel: RwSignal::new((0, 0)),
            live: RwSignal::new(0),
            item: RwSignal::new(None),
            color: RwSignal::new([0.1, 0.1, 0.12]),
            pen: RwSignal::new(2.0),
            font: RwSignal::new("arimo-regular.ttf".into()),
            size: RwSignal::new(14.0),
            fonts: RwSignal::new(vec![]),
            hits: RwSignal::new(vec![]),
            hit: RwSignal::new(0),
            noted: StoredValue::new(HashSet::new()),
            counter: StoredValue::new(0),
            pending: StoredValue::new(None),
            sending: StoredValue::new(false),
        }
    }

    pub fn tab(&self) -> Option<Tab> {
        let id = self.active.get()?;
        self.tabs.with(|t| t.iter().find(|t| t.id == id).copied())
    }

    pub fn tab_now(&self) -> Option<Tab> {
        let id = self.active.get_untracked()?;
        self.tabs.with_untracked(|t| t.iter().find(|t| t.id == id).copied())
    }

    pub fn say(&self, text: impl Into<String>) {
        self.toast(text.into(), false);
    }

    pub fn fail(&self, text: impl Into<String>) {
        self.toast(text.into(), true);
    }

    fn toast(&self, text: String, bad: bool) {
        self.counter.update_value(|c| *c += 1);
        let id = self.counter.get_value();
        let toasts = self.toasts;
        toasts.update(|t| {
            t.retain(|x| x.text != text);
            t.push(Toast { id, text, bad });
            if t.len() > 3 {
                t.remove(0);
            }
        });
        set_timeout(
            move || toasts.update(|t| t.retain(|x| x.id != id)),
            std::time::Duration::from_secs(if bad { 7 } else { 4 }),
        );
    }

    // ---- files ----

    pub async fn load_fonts(self) {
        let Some(b) = host::asset("fonts/catalog.json").await else { return };
        let Ok(entries) = serde_json::from_slice::<Vec<Entry>>(&b.to_vec()) else { return };
        self.fonts.set(entries.clone());
        ask(Req::Catalog { entries }).await;
    }

    pub fn pick_and_open(self) {
        spawn_local(async move {
            let files = host::pick(PDF_AND_PICTURES, true).await;
            self.open_all(files).await;
        });
    }

    pub async fn open_all(self, files: Vec<Picked>) {
        for f in files {
            self.open(f, None).await;
        }
    }

    /// Opens a file in a new tab. Returns `false` when it could not be opened (yet).
    pub async fn open(self, f: Picked, password: Option<String>) -> bool {
        self.busy.set(Some(format!("Opening {}", f.name)));
        let given = password.is_some();
        let req = if is_picture(&f.name) { Req::OpenPicture } else { Req::Open { password } };
        // The bytes move to the worker, so keep a copy in case a password is needed.
        let (r, _) = ask_with(req, Some(copy(&f.data))).await;
        self.busy.set(None);
        match r {
            Resp::State(s) => {
                let name = f.name.rsplit_once('.').map_or(f.name.as_str(), |n| n.0).to_string();
                self.add_tab(s, name, f.path.filter(|p| p.to_lowercase().ends_with(".pdf")));
                true
            }
            Resp::NeedPassword => {
                self.password.set(Some(AskPassword { file: f, wrong: given }));
                false
            }
            Resp::Failed(m) => {
                self.fail(m);
                false
            }
            _ => false,
        }
    }

    pub fn add_tab(&self, s: State, name: String, path: Option<String>) {
        let id = s.doc;
        let t = Tab {
            id,
            name: RwSignal::new(name),
            path: RwSignal::new(path),
            state: RwSignal::new(s),
            rev: RwSignal::new(0),
            saved: RwSignal::new(0),
            zoom: RwSignal::new(0.0),
            fitted: RwSignal::new(Some(false)),
            page: RwSignal::new(0),
            picked: RwSignal::new(BTreeSet::new()),
        };
        self.leave();
        self.tabs.update(|l| l.push(t));
        self.active.set(Some(id));
    }

    pub fn show(&self, id: DocId) {
        if self.active.get_untracked() != Some(id) {
            self.leave();
            self.hits.set(vec![]);
            self.active.set(Some(id));
        }
    }

    pub fn close(&self, id: DocId) {
        if self.active.get_untracked() == Some(id) {
            self.leave();
        }
        let mut next = None;
        self.tabs.update(|l| {
            if let Some(i) = l.iter().position(|t| t.id == id) {
                l.remove(i);
                next = l.get(i.min(l.len().saturating_sub(1))).map(|t| t.id);
            }
        });
        if self.active.get_untracked() == Some(id) {
            self.active.set(next);
            self.hits.set(vec![]);
            self.grid.set(false);
        }
        spawn_local(async move {
            ask(Req::Close { doc: id }).await;
        });
    }

    /// Ends whatever is half done: typing, a selected picture.
    pub fn leave(&self) {
        self.item.set(None);
        if self.edit.with_untracked(Option::is_some) {
            self.end_edit(false);
        }
    }

    // ---- changing ----

    /// Asks the engine for a change and shows the result.
    pub async fn act(self, tab: Tab, req: Req, blob: Option<Uint8Array>) -> Option<Resp> {
        let (r, _) = ask_with(req, blob).await;
        match &r {
            Resp::State(s) => self.took(tab, s.clone()),
            Resp::Replaced { state, .. } | Resp::Shrunk { state, .. } => self.took(tab, state.clone()),
            Resp::Failed(m) => {
                self.fail(m.clone());
                return None;
            }
            _ => {}
        }
        Some(r)
    }

    pub fn took(&self, tab: Tab, s: State) {
        let n = s.pages.len();
        tab.picked.update(|p| p.retain(|i| *i < n));
        tab.state.set(s);
        tab.rev.update(|r| *r += 1);
        self.hits.set(vec![]);
    }

    pub fn run(self, req: impl FnOnce(DocId) -> Req) {
        let Some(tab) = self.tab_now() else { return };
        self.leave();
        let req = req(tab.id);
        spawn_local(async move {
            self.act(tab, req, None).await;
        });
    }

    pub fn undo(self) {
        self.run(|doc| Req::Undo { doc });
    }

    pub fn redo(self) {
        self.run(|doc| Req::Redo { doc });
    }

    /// The pages an operation is about: the picked ones, or the one in view.
    pub fn chosen(&self, tab: Tab) -> Vec<usize> {
        let p: Vec<usize> = tab.picked.with_untracked(|p| p.iter().copied().collect());
        if p.is_empty() { vec![tab.page.get_untracked()] } else { p }
    }

    pub fn add_files(self, at: Option<usize>) {
        spawn_local(async move {
            let files = host::pick(PDF_AND_PICTURES, true).await;
            self.insert_files(files, at).await;
        });
    }

    /// Puts files into the open document, before page `at` or at the end.
    pub async fn insert_files(self, files: Vec<Picked>, at: Option<usize>) {
        let Some(tab) = self.tab_now() else {
            return self.open_all(files).await;
        };
        self.leave();
        let mut at = at.unwrap_or(tab.state.with_untracked(|s| s.pages.len()));
        let before = tab.state.with_untracked(|s| s.pages.len());
        for f in files {
            self.busy.set(Some(format!("Adding {}", f.name)));
            let n = tab.state.with_untracked(|s| s.pages.len());
            if is_picture(&f.name) {
                self.act(tab, Req::InsertPicture { doc: tab.id, at }, Some(f.data)).await;
            } else {
                match ask_with(Req::Open { password: None }, Some(f.data)).await.0 {
                    Resp::State(s) => {
                        let pages = (0..s.pages.len()).collect();
                        self.act(tab, Req::Insert { doc: tab.id, at, from: s.doc, pages }, None).await;
                        ask(Req::Close { doc: s.doc }).await;
                    }
                    Resp::NeedPassword => {
                        self.fail(format!("{} has a password. Open it on its own first.", f.name));
                    }
                    Resp::Failed(m) => self.fail(m),
                    _ => {}
                }
            }
            at += tab.state.with_untracked(|s| s.pages.len()) - n;
        }
        self.busy.set(None);
        let added = tab.state.with_untracked(|s| s.pages.len()) - before;
        if added > 0 {
            self.say(format!("Added {added} {}", if added == 1 { "page" } else { "pages" }));
        }
    }

    pub fn save(self, elsewhere: bool) {
        let Some(tab) = self.tab_now() else { return };
        self.leave();
        spawn_local(async move {
            let rev = tab.rev.get_untracked();
            let (r, data) = ask_with(Req::Save { doc: tab.id }, None).await;
            let (Resp::File { mime, .. }, Some(data)) = (&r, data) else {
                if let Resp::Failed(m) = r {
                    self.fail(m);
                }
                return;
            };
            let path = tab.path.get_untracked().filter(|_| !elsewhere);
            let name = format!("{}.pdf", tab.name.get_untracked());
            match host::save(&name, mime, &data, path.as_deref()).await {
                Ok(Some(to)) => {
                    tab.saved.set(rev);
                    if host::is_desktop() {
                        let file = to.rsplit(['/', '\\']).next().unwrap_or(&to);
                        tab.name.set(file.trim_end_matches(".pdf").into());
                        tab.path.set(Some(to));
                    }
                    self.say(format!("Saved {}.pdf", tab.name.get_untracked()));
                }
                Ok(None) => {}
                Err(m) => self.fail(m),
            }
        });
    }

    /// Makes a file with the engine and saves it.
    pub async fn deliver(self, name: String, req: Req) -> bool {
        let (r, data) = ask_with(req, None).await;
        match (r, data) {
            (Resp::File { ext, mime }, Some(d)) => {
                match host::save(&format!("{name}.{ext}"), &mime, &d, None).await {
                    Ok(Some(_)) => {
                        self.say(format!("Saved {name}.{ext}"));
                        true
                    }
                    Ok(None) => false,
                    Err(m) => {
                        self.fail(m);
                        false
                    }
                }
            }
            (Resp::Failed(m), _) => {
                self.fail(m);
                false
            }
            _ => false,
        }
    }

    // ---- editing text ----

    pub fn start_edit(self, page: usize, block: usize, at: (f64, f64)) {
        let Some(tab) = self.tab_now() else { return };
        self.item.set(None);
        // Phones only show the keyboard when focus moves during the tap itself.
        crate::editor::focus_typist("");
        let was = self.edit.with_untracked(Option::is_some);
        spawn_local(async move {
            if was {
                self.finish(tab).await;
            }
            match ask(Req::EditOpen { doc: tab.id, page, block }).await {
                Resp::Edit(view) => {
                    let c = crate::editor::nearest(&view, at);
                    let style = BlockStyle::default();
                    self.edit.set(Some(Editing { page, view, style }));
                    self.sel.set((c, c));
                    crate::editor::sync_typist(self);
                }
                Resp::Failed(m) => self.fail(m),
                _ => {}
            }
        });
    }

    async fn finish(self, tab: Tab) {
        let changed = self.edit.with_untracked(|e| e.as_ref().is_some_and(|e| e.view.changed));
        // Letters typed a moment ago may still be on their way.
        if let Some(text) = self.pending.try_update_value(Option::take).flatten() {
            ask(Req::EditText { text }).await;
        }
        self.edit.set(None);
        if let Resp::State(s) = ask(Req::EditDone).await {
            if changed {
                self.took(tab, s);
            }
        }
    }

    pub fn end_edit(self, cancel: bool) {
        let Some(tab) = self.tab_now() else { return };
        crate::editor::blur_typist();
        spawn_local(async move {
            if cancel {
                self.pending.set_value(None);
                let shown = self.edit.with_untracked(Option::is_some);
                self.edit.set(None);
                ask(Req::EditCancel).await;
                if shown {
                    self.live.update(|l| *l += 1);
                }
            } else {
                self.finish(tab).await;
            }
        });
    }

    /// Sends what was typed. While one change is being drawn, only the newest text is kept.
    pub fn type_text(self, text: String) {
        self.pending.set_value(Some(text));
        if self.sending.get_value() {
            return;
        }
        self.sending.set_value(true);
        spawn_local(async move {
            while let Some(text) = self.pending.try_update_value(Option::take).flatten() {
                let r = ask(Req::EditText { text }).await;
                self.edited(r).await;
            }
            self.sending.set_value(false);
        });
    }

    pub fn restyle(self, f: impl FnOnce(&mut BlockStyle)) {
        let mut style = None;
        self.edit.update(|e| {
            if let Some(e) = e {
                f(&mut e.style);
                style = Some(e.style);
            }
        });
        if let Some(style) = style {
            spawn_local(async move {
                let r = ask(Req::EditStyle { style }).await;
                self.edited(r).await;
            });
        }
    }

    async fn edited(self, mut r: Resp) {
        // Fetch fonts the new letters need, then lay out again.
        for _ in 0..4 {
            let Resp::Edit(v) = &r else { break };
            if !self.supply(&v.notes).await {
                break;
            }
            r = ask(Req::EditAgain).await;
        }
        match r {
            Resp::Edit(v) => {
                self.edit.update(|e| {
                    if let Some(e) = e {
                        e.view = v;
                    }
                });
                self.live.update(|l| *l += 1);
            }
            Resp::Failed(m) => self.fail(m),
            _ => {}
        }
    }

    /// Gets the fonts named in the notes. Returns whether there is something new to use.
    pub async fn supply(self, notes: &[FontNote]) -> bool {
        let mut new = false;
        for n in notes {
            // The real font may be installed on this computer; the desktop app can simply look.
            let first = self.noted.try_update_value(|s| s.insert(n.exact.clone())).unwrap_or(false);
            if first
                && host::is_desktop()
                && n.how != Some(Match::Same)
                && let Some(b) = host::local_font(&n.exact).await
            {
                new |= self.give_font(b, None, Origin::System).await.is_some();
                continue;
            }
            if let Some(f) = &n.fetch {
                new |= self.fetch_font(f).await;
            }
        }
        new
    }

    /// Loads a font of the library into the engine.
    pub async fn fetch_font(self, file: &str) -> bool {
        match host::asset(&format!("fonts/{file}")).await {
            Some(b) => self.give_font(b, Some(file.into()), Origin::Library).await.is_some(),
            None => {
                self.fail("A font could not be fetched. Check your connection.");
                false
            }
        }
    }

    pub async fn give_font(self, b: Uint8Array, file: Option<String>, origin: Origin) -> Option<Entry> {
        let new = file.is_none();
        match ask_with(Req::AddFont { file, origin }, Some(b)).await.0 {
            Resp::Font(e) => {
                if new {
                    self.fonts.update(|f| f.insert(0, e.clone()));
                }
                Some(e)
            }
            Resp::Failed(m) => {
                self.fail(m);
                None
            }
            _ => None,
        }
    }

    /// Lets the user hand over the exact font for a note, from a file or from this computer.
    pub fn bring_font(self, exact: Option<String>) {
        spawn_local(async move {
            let data = match exact {
                Some(name) => match host::local_font(&name).await {
                    Some(b) => b,
                    None => return self.fail("This font is not installed here, or the browser said no."),
                },
                None => match host::pick(FONTS, false).await.pop() {
                    Some(f) => f.data,
                    None => return,
                },
            };
            if let Some(e) = self.give_font(data, None, Origin::User).await {
                self.say(format!("Added {}", e.family));
                if self.edit.with_untracked(Option::is_some) {
                    let r = ask(Req::EditAgain).await;
                    self.edited(r).await;
                }
            }
        });
    }

    pub async fn page_view(self, doc: DocId, page: usize) -> Option<PageView> {
        match ask(Req::Page { doc, page }).await {
            Resp::Page(p) => Some(p),
            _ => None,
        }
    }
}

pub fn copy(b: &Uint8Array) -> Uint8Array {
    b.slice(0, b.length())
}

pub fn css_color(c: [f64; 3]) -> String {
    let [r, g, b] = c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    format!("#{r:02x}{g:02x}{b:02x}")
}

pub fn parse_color(s: &str) -> Option<[f64; 3]> {
    let v = u32::from_str_radix(s.strip_prefix('#')?, 16).ok()?;
    Some([16, 8, 0].map(|k| f64::from((v >> k) & 255) / 255.0))
}

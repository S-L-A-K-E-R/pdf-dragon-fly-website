//! The open document: loading, saving, undo, and the page list.

use lopdf::{Dictionary, Document, EncryptionState, LoadOptions, Object, ObjectId, Permissions, Stream};
use std::collections::{HashMap, HashSet};

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// The file is locked and the given password (if any) did not open it.
    Password,
    /// Not something we can read, with a reason meant for people.
    Bad(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Password => write!(f, "This PDF is protected by a password."),
            Error::Bad(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<lopdf::Error> for Error {
    fn from(e: lopdf::Error) -> Self {
        Error::Bad(e.to_string())
    }
}

pub fn bad<T>(m: impl Into<String>) -> Result<T> {
    Err(Error::Bad(m.into()))
}

/// Everything one user action changed, stored as the values from before it.
#[derive(Default)]
struct Step {
    label: String,
    before: HashMap<ObjectId, Option<Object>>,
    pages: Vec<ObjectId>,
}

/// Keys whose values lead away from a page to the rest of the document.
const UPLINKS: [&[u8]; 4] = [b"Parent", b"P", b"StructParent", b"IRT"];
const INHERITED: [&[u8]; 4] = [b"Resources", b"MediaBox", b"CropBox", b"Rotate"];

/// How a file is protected. Protection a file came with is always kept when saving.
#[derive(Default)]
pub(crate) enum Lock {
    #[default]
    Open,
    /// As it came: saved again with the same passwords and limits.
    Kept { state: Box<EncryptionState>, password: String },
    /// Added here.
    New(String),
}

/// What the author of the file allows.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Rights {
    pub edit: bool,
    pub copy: bool,
}

pub struct Doc {
    pub(crate) pdf: Document,
    pages: Vec<ObjectId>,
    undo: Vec<Step>,
    redo: Vec<Step>,
    open: Option<Step>,
    /// Bumped on every change, for caches.
    pub(crate) rev: u64,
    pub(crate) lock: Lock,
    pub rights: Rights,
}

impl Doc {
    pub fn open(bytes: &[u8], password: Option<&str>) -> Result<Doc> {
        // Some files carry a mail header or other junk before the PDF starts.
        let window = &bytes[..bytes.len().min(4096)];
        let Some(skip) = window.windows(5).position(|w| w == b"%PDF-") else {
            return bad("This file does not look like a PDF.");
        };
        let bytes = &bytes[skip..];
        let pdf = match password {
            Some(p) => Document::load_mem_with_options(bytes, LoadOptions::with_password(p)),
            None => Document::load_mem(bytes),
        };
        let mut pdf = match pdf {
            Ok(d) => d,
            Err(
                lopdf::Error::InvalidPassword
                | lopdf::Error::Decryption(_)
                | lopdf::Error::Unimplemented(_),
            ) => return Err(Error::Password),
            Err(e) => return bad(format!("This PDF is damaged and could not be read ({e}).")),
        };
        if pdf.is_encrypted() {
            return Err(Error::Password);
        }
        let mut rights = Rights { edit: true, copy: true };
        let mut lock = Lock::Open;
        if let Some(state) = pdf.encryption_state.take() {
            let password = password.unwrap_or_default().to_string();
            if !is_owner(&pdf, &state, &password) {
                let p = state.permissions();
                rights.edit = p.contains(Permissions::MODIFIABLE);
                rights.copy = p.contains(Permissions::COPYABLE);
            }
            lock = Lock::Kept { state: Box::new(state), password };
        }
        pdf.trailer.remove(b"Encrypt");
        let mut doc = Doc {
            pdf,
            pages: vec![],
            undo: vec![],
            redo: vec![],
            open: None,
            rev: 0,
            lock,
            rights,
        };
        doc.flatten_pages();
        if doc.pages.is_empty() {
            return bad("This PDF has no pages we can read.");
        }
        doc.name_inline_fonts();
        doc.ensure_info();
        Ok(doc)
    }

    /// An empty document, to be filled with pages.
    pub fn empty() -> Doc {
        let mut pdf = Document::new();
        pdf.version = "1.7".into();
        let pages = pdf.new_object_id();
        pdf.objects.insert(
            pages,
            Object::Dictionary(Dictionary::from_iter([
                ("Type", Object::Name(b"Pages".to_vec())),
                ("Kids", Object::Array(vec![])),
                ("Count", Object::Integer(0)),
            ])),
        );
        let root = pdf.add_object(Dictionary::from_iter([
            ("Type", Object::Name(b"Catalog".to_vec())),
            ("Pages", Object::Reference(pages)),
        ]));
        pdf.trailer.set("Root", Object::Reference(root));
        let mut doc = Doc {
            pdf,
            pages: vec![],
            undo: vec![],
            redo: vec![],
            open: None,
            rev: 0,
            lock: Lock::Open,
            rights: Rights { edit: true, copy: true },
        };
        doc.ensure_info();
        doc
    }

    /// Turns the page tree into a flat list, copying inherited settings onto each page.
    fn flatten_pages(&mut self) {
        let mut out = vec![];
        let mut seen = HashSet::new();
        let root = self.pdf.catalog().ok().and_then(|c| c.get(b"Pages").ok()).and_then(id_of);
        if let Some(root) = root {
            self.walk_pages(root, &Dictionary::new(), &mut seen, &mut out);
        }
        if out.is_empty() {
            // The tree is broken; take every page object in the file.
            out = self
                .pdf
                .objects
                .iter()
                .filter(|(_, o)| o.as_dict().is_ok_and(|d| d.has_type(b"Page")))
                .map(|(id, _)| *id)
                .collect();
        }
        self.pages = out;
    }

    fn walk_pages(
        &mut self,
        node: ObjectId,
        inherited: &Dictionary,
        seen: &mut HashSet<ObjectId>,
        out: &mut Vec<ObjectId>,
    ) {
        if !seen.insert(node) || seen.len() > 200_000 {
            return;
        }
        let Ok(dict) = self.pdf.get_dictionary(node) else { return };
        let mut down = inherited.clone();
        for k in INHERITED {
            if let Ok(v) = dict.get(k) {
                down.set(k, v.clone());
            }
        }
        if let Some(kids) = self.arr(dict, b"Kids") {
            let kids: Vec<_> = kids.iter().filter_map(id_of).collect();
            for k in kids {
                self.walk_pages(k, &down, seen, out);
            }
        } else if let Ok(Object::Dictionary(d)) = self.pdf.get_object_mut(node) {
            for (k, v) in down.iter() {
                d.set(k.clone(), v.clone());
            }
            out.push(node);
        }
    }

    /// Gives the document details an object of their own, so that changes to them can be undone.
    fn ensure_info(&mut self) {
        let now = self.pdf.trailer.get(b"Info").ok().cloned().unwrap_or(Object::Null);
        if let Object::Reference(id) = now
            && self.pdf.get_dictionary(id).is_ok()
        {
            return;
        }
        let d = now.as_dict().cloned().unwrap_or_default();
        let id = self.pdf.add_object(d);
        self.pdf.trailer.set("Info", Object::Reference(id));
    }

    /// Fonts written directly inside a resource dictionary get an object of their own, so that every
    /// font can be named by its object id.
    fn name_inline_fonts(&mut self) {
        let ids: Vec<_> = self.pdf.objects.keys().copied().collect();
        for id in ids {
            let mut found = vec![];
            let Some(dict) = self.pdf.objects.get_mut(&id).and_then(dict_mut) else { continue };
            for res in [None, Some(b"Resources".as_slice())] {
                let holder = match res {
                    None => &mut *dict,
                    Some(k) => match dict.get_mut(k).and_then(Object::as_dict_mut) {
                        Ok(d) => d,
                        Err(_) => continue,
                    },
                };
                let Ok(fonts) = holder.get_mut(b"Font").and_then(Object::as_dict_mut) else {
                    continue;
                };
                for (name, f) in fonts.iter_mut() {
                    if matches!(f, Object::Dictionary(_)) {
                        let taken = std::mem::replace(f, Object::Null);
                        found.push((res, name.clone(), taken));
                    }
                }
            }
            for (res, name, font) in found {
                let new = self.pdf.add_object(font);
                let dict = self.pdf.objects.get_mut(&id).and_then(dict_mut).unwrap();
                let holder = match res {
                    None => dict,
                    Some(k) => dict.get_mut(k).unwrap().as_dict_mut().unwrap(),
                };
                holder
                    .get_mut(b"Font")
                    .unwrap()
                    .as_dict_mut()
                    .unwrap()
                    .set(name, Object::Reference(new));
            }
        }
    }

    pub fn is_protected(&self) -> bool {
        !matches!(self.lock, Lock::Open)
    }

    /// Protects the file with a password from the next save on.
    pub fn protect(&mut self, password: &str) -> Result<()> {
        if self.is_protected() {
            return bad("This PDF is already protected by a password.");
        }
        if password.is_empty() {
            return bad("Choose a password first.");
        }
        self.lock = Lock::New(password.into());
        self.rev += 1;
        Ok(())
    }

    // ---- reading ----

    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    pub(crate) fn page_id(&self, i: usize) -> Result<ObjectId> {
        self.pages.get(i).copied().ok_or(Error::Bad(format!("There is no page {}.", i + 1)))
    }

    /// The object of a page, for the lower-level parts of this crate.
    pub fn page_object(&self, i: usize) -> Result<ObjectId> {
        self.page_id(i)
    }

    pub(crate) fn pages(&self) -> &[ObjectId] {
        &self.pages
    }

    /// Follows references until a direct object is reached.
    pub(crate) fn deref<'a>(&'a self, o: &'a Object) -> &'a Object {
        self.pdf.dereference(o).map_or(&Object::Null, |x| x.1)
    }

    pub(crate) fn dict<'a>(&'a self, d: &'a Dictionary, k: &[u8]) -> Option<&'a Dictionary> {
        match self.deref(d.get(k).ok()?) {
            Object::Dictionary(d) => Some(d),
            Object::Stream(s) => Some(&s.dict),
            _ => None,
        }
    }

    pub(crate) fn arr<'a>(&'a self, d: &'a Dictionary, k: &[u8]) -> Option<&'a Vec<Object>> {
        self.deref(d.get(k).ok()?).as_array().ok()
    }

    pub(crate) fn nums(&self, d: &Dictionary, k: &[u8]) -> Option<Vec<f64>> {
        Some(self.arr(d, k)?.iter().map(|o| f64::from(self.deref(o).as_float().unwrap_or(0.0))).collect())
    }

    pub(crate) fn int(&self, d: &Dictionary, k: &[u8]) -> Option<i64> {
        match self.deref(d.get(k).ok()?) {
            Object::Integer(i) => Some(*i),
            Object::Real(r) => Some(*r as i64),
            _ => None,
        }
    }

    pub(crate) fn page_dict(&self, id: ObjectId) -> Result<&Dictionary> {
        Ok(self.pdf.get_dictionary(id)?)
    }

    pub(crate) fn resources(&self, d: &Dictionary) -> Dictionary {
        self.dict(d, b"Resources").cloned().unwrap_or_default()
    }

    /// The content of a page as one piece.
    pub(crate) fn page_content(&self, id: ObjectId) -> Vec<u8> {
        let Ok(page) = self.page_dict(id) else { return vec![] };
        let Ok(c) = page.get(b"Contents") else { return vec![] };
        let mut out = vec![];
        let mut add = |o: &Object| {
            if let Object::Stream(s) = self.deref(o) {
                out.extend(stream_data(s));
                out.push(b'\n');
            }
        };
        match self.deref(c) {
            Object::Array(a) => a.iter().for_each(&mut add),
            o => add(o),
        }
        out
    }

    // ---- changing ----

    fn note(&mut self, id: ObjectId) {
        self.rev += 1;
        if let Some(s) = &mut self.open {
            s.before.entry(id).or_insert_with(|| self.pdf.objects.get(&id).cloned());
        }
    }

    pub(crate) fn put(&mut self, id: ObjectId, o: impl Into<Object>) {
        self.note(id);
        self.pdf.objects.insert(id, o.into());
    }

    pub(crate) fn add(&mut self, o: impl Into<Object>) -> ObjectId {
        let id = self.pdf.new_object_id();
        self.put(id, o);
        id
    }

    pub(crate) fn add_stream(&mut self, dict: Dictionary, data: &[u8]) -> ObjectId {
        self.add(packed(dict, data))
    }

    pub(crate) fn edit_dict(&mut self, id: ObjectId, f: impl FnOnce(&mut Dictionary)) -> Result<()> {
        self.note(id);
        match self.pdf.objects.get_mut(&id).and_then(dict_mut) {
            Some(d) => {
                f(d);
                Ok(())
            }
            None => bad("Part of this PDF is missing."),
        }
    }

    pub(crate) fn set_pages(&mut self, pages: Vec<ObjectId>) {
        self.rev += 1;
        self.pages = pages;
    }

    pub(crate) fn set_page_content(&mut self, page: ObjectId, data: &[u8]) -> Result<()> {
        let id = self.add_stream(Dictionary::new(), data);
        self.edit_dict(page, |d| d.set("Contents", Object::Reference(id)))
    }

    /// Adds `value` to one of the page's resource groups under a fresh name, and returns the name.
    pub(crate) fn add_resource(
        &mut self,
        page: ObjectId,
        group: &str,
        prefix: &str,
        value: ObjectId,
    ) -> Result<Vec<u8>> {
        let mut res = self.resources(self.page_dict(page)?);
        let name = self.add_to_resources(&mut res, group, prefix, value);
        self.edit_dict(page, |d| d.set("Resources", Object::Dictionary(res)))?;
        Ok(name)
    }

    pub(crate) fn add_to_resources(
        &self,
        res: &mut Dictionary,
        group: &str,
        prefix: &str,
        value: ObjectId,
    ) -> Vec<u8> {
        let mut g = self.dict(res, group.as_bytes()).cloned().unwrap_or_default();
        if let Some((k, _)) = g.iter().find(|(_, v)| id_of(v) == Some(value)) {
            return k.clone();
        }
        let name = (0..)
            .map(|i| format!("{prefix}{i}").into_bytes())
            .find(|n| !g.has(n))
            .unwrap();
        g.set(name.clone(), Object::Reference(value));
        res.set(group, Object::Dictionary(g));
        name
    }

    // ---- undo ----

    /// For the corpus check: try something, then put everything back.
    pub fn check_begin(&mut self) {
        self.begin("check");
    }

    pub fn check_undo(&mut self) {
        self.rollback();
    }

    pub(crate) fn begin(&mut self, label: &str) {
        debug_assert!(self.open.is_none());
        self.open =
            Some(Step { label: label.into(), before: HashMap::new(), pages: self.pages.clone() });
    }

    pub(crate) fn commit(&mut self) {
        if let Some(s) = self.open.take()
            && (!s.before.is_empty() || s.pages != self.pages)
        {
            self.undo.push(s);
            self.redo.clear();
        }
    }

    /// Puts back everything changed since `begin`.
    pub(crate) fn rollback(&mut self) {
        if let Some(s) = self.open.take() {
            self.swap(s);
        }
    }

    /// Runs one user action; if it fails, nothing changes.
    pub(crate) fn action<T>(
        &mut self,
        label: &str,
        f: impl FnOnce(&mut Doc) -> Result<T>,
    ) -> Result<T> {
        self.begin(label);
        let r = f(self);
        if r.is_ok() { self.commit() } else { self.rollback() }
        r
    }

    fn swap(&mut self, s: Step) -> Step {
        self.rev += 1;
        let mut back = Step { label: s.label, before: HashMap::new(), pages: self.pages.clone() };
        for (id, old) in s.before {
            let now = match old {
                Some(o) => self.pdf.objects.insert(id, o),
                None => self.pdf.objects.remove(&id),
            };
            back.before.insert(id, now);
        }
        self.pages = s.pages;
        back
    }

    pub fn undo(&mut self) -> Option<String> {
        let s = self.undo.pop()?;
        let back = self.swap(s);
        let label = back.label.clone();
        self.redo.push(back);
        Some(label)
    }

    pub fn redo(&mut self) -> Option<String> {
        let s = self.redo.pop()?;
        let back = self.swap(s);
        let label = back.label.clone();
        self.undo.push(back);
        Some(label)
    }

    pub fn history(&self) -> (Option<&str>, Option<&str>) {
        (self.undo.last().map(|s| s.label.as_str()), self.redo.last().map(|s| s.label.as_str()))
    }

    // ---- writing ----

    /// Every object needed to show the given starting points, leaving other pages behind.
    pub(crate) fn reachable(&self, start: &[ObjectId]) -> HashSet<ObjectId> {
        let is_page: HashSet<_> = self.pages.iter().copied().collect();
        let mut seen: HashSet<ObjectId> = start.iter().copied().collect();
        let mut todo: Vec<ObjectId> = start.to_vec();
        while let Some(id) = todo.pop() {
            let Some(o) = self.pdf.objects.get(&id) else { continue };
            walk_refs(o, &mut |r| {
                if !is_page.contains(&r) && seen.insert(r) {
                    todo.push(r);
                }
            });
        }
        seen
    }

    /// A small stand-alone PDF with the given pages and extra objects. Object ids are kept.
    pub(crate) fn excerpt(&self, pages: &[ObjectId], extra: &[ObjectId]) -> Result<Vec<u8>> {
        let mut start = pages.to_vec();
        start.extend(extra);
        let mut keep = self.reachable(&start);
        let mut out = Document::new();
        out.version = "1.7".into();
        out.max_id = self.pdf.max_id;
        let mut catalog = Dictionary::from_iter([("Type", Object::Name(b"Catalog".to_vec()))]);
        if let Ok(c) = self.pdf.catalog() {
            for k in [b"OCProperties".as_slice(), b"AcroForm"] {
                if let Ok(v) = c.get(k) {
                    // Form fields reach every page; only the shared settings are wanted here.
                    let v = match self.deref(v) {
                        Object::Dictionary(d) => {
                            let mut d = d.clone();
                            d.remove(b"Fields");
                            d.remove(b"XFA");
                            Object::Dictionary(d)
                        }
                        o => o.clone(),
                    };
                    let mut more = vec![];
                    walk_refs(&v, &mut |r| more.push(r));
                    keep.extend(self.reachable(&more));
                    catalog.set(k, v);
                }
            }
        }
        for id in &keep {
            if let Some(o) = self.pdf.objects.get(id) {
                out.objects.insert(*id, o.clone());
            }
        }
        let tree = out.new_object_id();
        for p in pages {
            if let Some(d) = out.objects.get_mut(p).and_then(dict_mut) {
                d.set("Parent", Object::Reference(tree));
            }
        }
        out.objects.insert(tree, page_tree(pages));
        catalog.set("Pages", Object::Reference(tree));
        let root = out.add_object(catalog);
        out.trailer.set("Root", Object::Reference(root));
        let mut bytes = vec![];
        out.save_to(&mut bytes).map_err(|e| Error::Bad(e.to_string()))?;
        Ok(bytes)
    }

    pub fn save(&self) -> Result<Vec<u8>> {
        let mut out = self.pdf.clone();
        let tree = out
            .catalog()
            .ok()
            .and_then(|c| c.get(b"Pages").ok())
            .and_then(id_of)
            .unwrap_or_else(|| out.new_object_id());
        for p in &self.pages {
            if let Some(d) = out.objects.get_mut(p).and_then(dict_mut) {
                d.set("Parent", Object::Reference(tree));
            }
        }
        out.objects.insert(tree, page_tree(&self.pages));
        match out.catalog_mut() {
            Ok(c) => c.set("Pages", Object::Reference(tree)),
            Err(_) => {
                let root = out.add_object(Dictionary::from_iter([
                    ("Type", Object::Name(b"Catalog".to_vec())),
                    ("Pages", Object::Reference(tree)),
                ]));
                out.trailer.set("Root", Object::Reference(root));
            }
        }
        for k in [b"Prev".as_slice(), b"XRefStm", b"Encrypt"] {
            out.trailer.remove(k);
        }
        let info = out.trailer.get(b"Info").ok().and_then(id_of);
        if info.is_some_and(|i| out.get_dictionary(i).is_ok_and(Dictionary::is_empty)) {
            out.trailer.remove(b"Info");
        }
        drop_unused(&mut out);
        match &self.lock {
            Lock::Open => {}
            Lock::Kept { state, .. } => out.encrypt(state)?,
            Lock::New(pw) => protect(&mut out, pw)?,
        }
        let mut bytes = vec![];
        if !matches!(self.lock, Lock::Open) {
            out.save_to(&mut bytes).map_err(|e| Error::Bad(e.to_string()))?;
        } else {
            out.save_modern(&mut bytes).map_err(|e| Error::Bad(e.to_string()))?;
        }
        Ok(bytes)
    }
}

/// Removes objects nothing points to, such as deleted pages and replaced content.
fn drop_unused(out: &mut Document) {
    let mut seen = HashSet::new();
    let mut todo = vec![];
    walk_refs_all(&Object::Dictionary(out.trailer.clone()), &mut |r| todo.push(r));
    while let Some(id) = todo.pop() {
        if seen.insert(id)
            && let Some(o) = out.objects.get(&id)
        {
            walk_refs_all(o, &mut |r| todo.push(r));
        }
    }
    // A deleted page can still be reached from bookmarks and form fields; drop its weight.
    let live: HashSet<ObjectId> = out.page_iter().collect();
    for (id, o) in out.objects.iter_mut() {
        if !live.contains(id)
            && let Object::Dictionary(d) = o
            && d.has_type(b"Page")
        {
            *o = Object::Null;
            seen.remove(id);
        }
    }
    out.objects.retain(|id, _| seen.contains(id));
}

/// Whether `password` is the owner's, which lifts all limits.
fn is_owner(pdf: &Document, state: &EncryptionState, password: &str) -> bool {
    let mut probe = Document::new();
    if let Ok(id) = pdf.trailer.get(b"ID") {
        probe.trailer.set("ID", id.clone());
    }
    probe.encrypt(state).is_ok() && probe.authenticate_owner_password(password).is_ok()
}

fn protect(out: &mut Document, password: &str) -> Result<()> {
    use lopdf::encryption::crypt_filters::{Aes256CryptFilter, CryptFilter};
    use lopdf::EncryptionVersion;
    use std::collections::BTreeMap;
    use std::sync::Arc;
    let mut key = [0u8; 32];
    getrandom::fill(&mut key).map_err(|e| Error::Bad(e.to_string()))?;
    let aes: Arc<dyn CryptFilter> = Arc::new(Aes256CryptFilter);
    let version = EncryptionVersion::V5 {
        encrypt_metadata: true,
        crypt_filters: BTreeMap::from([(b"StdCF".to_vec(), aes)]),
        file_encryption_key: &key,
        stream_filter: b"StdCF".to_vec(),
        string_filter: b"StdCF".to_vec(),
        owner_password: password,
        user_password: password,
        permissions: Permissions::all(),
    };
    let state = EncryptionState::try_from(version)?;
    out.version = "2.0".into();
    out.encrypt(&state)?;
    Ok(())
}

pub(crate) fn page_tree(pages: &[ObjectId]) -> Object {
    Object::Dictionary(Dictionary::from_iter([
        ("Type", Object::Name(b"Pages".to_vec())),
        ("Kids", Object::Array(pages.iter().map(|p| Object::Reference(*p)).collect())),
        ("Count", Object::Integer(pages.len() as i64)),
    ]))
}

pub(crate) fn id_of(o: &Object) -> Option<ObjectId> {
    o.as_reference().ok()
}

pub(crate) fn dict_mut(o: &mut Object) -> Option<&mut Dictionary> {
    match o {
        Object::Dictionary(d) => Some(d),
        Object::Stream(s) => Some(&mut s.dict),
        _ => None,
    }
}

pub(crate) fn stream_data(s: &Stream) -> Vec<u8> {
    if s.dict.has(b"Filter") {
        s.decompressed_content().unwrap_or_default()
    } else {
        s.content.clone()
    }
}

pub(crate) fn packed(dict: Dictionary, data: &[u8]) -> Stream {
    let mut s = Stream::new(dict, data.to_vec());
    let _ = s.compress();
    s
}

pub(crate) fn walk_refs(o: &Object, f: &mut impl FnMut(ObjectId)) {
    match o {
        Object::Reference(r) => f(*r),
        Object::Array(a) => a.iter().for_each(|o| walk_refs(o, f)),
        Object::Dictionary(d) => {
            // Form fields need their parent, which holds the name and value.
            let field = d.has(b"T") || d.has(b"FT") || d.get(b"Subtype").and_then(Object::as_name).is_ok_and(|n| n == b"Widget");
            for (k, v) in d.iter() {
                if !UPLINKS.contains(&k.as_slice()) || field && k == b"Parent" {
                    walk_refs(v, f);
                }
            }
        }
        Object::Stream(s) => {
            for (_, v) in s.dict.iter() {
                walk_refs(v, f);
            }
        }
        _ => {}
    }
}

fn walk_refs_all(o: &Object, f: &mut impl FnMut(ObjectId)) {
    match o {
        Object::Reference(r) => f(*r),
        Object::Array(a) => a.iter().for_each(|o| walk_refs_all(o, f)),
        Object::Dictionary(d) => d.iter().for_each(|(_, v)| walk_refs_all(v, f)),
        Object::Stream(s) => s.dict.iter().for_each(|(_, v)| walk_refs_all(v, f)),
        _ => {}
    }
}

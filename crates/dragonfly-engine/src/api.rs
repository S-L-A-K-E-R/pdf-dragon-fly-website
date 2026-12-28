//! The one door into the engine. The website runs it in a background worker and the desktop app does
//! the same, so both have exactly the same features.

use crate::doc::{Doc, Error, Result, Rights, bad};
use crate::edit::{BlockStyle, FontNote, Session};
use crate::export::{self, Format};
use crate::fonts::FontBank;
use crate::geom::{Mat, Rect};
use crate::library::{Entry, Library, Origin, spoken_name};
use crate::marks::{self, Drawing, Item, NewText};
use crate::meta::{self, Clean, Field, Report};
use crate::render::{display, render};
use crate::text::{PageText, read_page};
use crate::{images, pages};
use lopdf::ObjectId;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

pub type DocId = u32;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Req {
    /// Opens the attached PDF.
    Open {
        password: Option<String>,
    },
    /// Starts a new document from the attached picture.
    OpenPicture,
    Close {
        doc: DocId,
    },
    State {
        doc: DocId,
    },
    Render {
        doc: DocId,
        page: usize,
        scale: f64,
        clip: Option<Rect>,
    },
    Page {
        doc: DocId,
        page: usize,
    },

    EditOpen {
        doc: DocId,
        page: usize,
        block: usize,
    },
    EditText {
        text: String,
    },
    /// The movement is in screen points.
    EditStyle {
        style: BlockStyle,
    },
    /// Lays out again, after a font has arrived.
    EditAgain,
    EditDone,
    EditCancel,

    /// The list of fonts the app can fetch.
    Catalog {
        entries: Vec<Entry>,
    },
    /// The attached font file. `file` names a catalog font, otherwise it is a new one.
    AddFont {
        file: Option<String>,
        origin: Origin,
    },
    Fonts,

    AddPicture {
        doc: DocId,
        page: usize,
        kind: String,
        rect: Rect,
    },
    AddDrawing {
        doc: DocId,
        page: usize,
        drawing: Drawing,
    },
    /// The outline of some text, for signatures.
    TextPath {
        font: String,
        text: String,
        size: f64,
    },
    AddText {
        doc: DocId,
        page: usize,
        font: String,
        text: NewText,
    },
    /// Writes on many pages. `{n}` and `{total}` become page numbers.
    Stamp {
        doc: DocId,
        pages: Vec<usize>,
        font: String,
        text: NewText,
        place: Place,
    },
    /// The item without the page around it.
    ShowItem {
        doc: DocId,
        page: usize,
        index: usize,
        scale: f64,
    },
    MoveItem {
        doc: DocId,
        page: usize,
        index: usize,
        by: Mat,
    },
    RemoveItem {
        doc: DocId,
        page: usize,
        index: usize,
    },
    /// Shows the attached picture in place of another.
    SwapPicture {
        doc: DocId,
        page: usize,
        index: usize,
    },

    /// Copies pages from one open document into another.
    Insert {
        doc: DocId,
        at: usize,
        from: DocId,
        pages: Vec<usize>,
    },
    InsertPicture {
        doc: DocId,
        at: usize,
    },
    Blank {
        doc: DocId,
        at: usize,
    },
    Delete {
        doc: DocId,
        pages: Vec<usize>,
    },
    Relocate {
        doc: DocId,
        pages: Vec<usize>,
        to: usize,
    },
    Rotate {
        doc: DocId,
        pages: Vec<usize>,
        degrees: i64,
    },
    Duplicate {
        doc: DocId,
        pages: Vec<usize>,
    },
    /// Opens a new document with the given pages.
    Extract {
        doc: DocId,
        pages: Vec<usize>,
    },
    /// One PDF per group of pages, packed in a ZIP file.
    Split {
        doc: DocId,
        groups: Vec<Vec<usize>>,
        name: String,
    },

    Find {
        doc: DocId,
        text: String,
        exact_case: bool,
    },
    /// Replaces one hit, or all of them.
    Replace {
        doc: DocId,
        text: String,
        with: String,
        exact_case: bool,
        only: Option<Hit>,
    },

    Report {
        doc: DocId,
    },
    SetInfo {
        doc: DocId,
        fields: Vec<Field>,
    },
    Clean {
        doc: DocId,
        what: Clean,
    },
    Shrink {
        doc: DocId,
        side: u32,
        quality: u8,
    },
    Protect {
        doc: DocId,
        password: String,
    },

    Undo {
        doc: DocId,
    },
    Redo {
        doc: DocId,
    },
    Save {
        doc: DocId,
    },
    Export {
        doc: DocId,
        pages: Vec<usize>,
        format: Format,
        scale: f64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Place {
    TopLeft,
    Top,
    TopRight,
    Middle,
    BottomLeft,
    Bottom,
    BottomRight,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PageSize {
    /// Stays the same when pages move.
    pub key: u32,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub doc: DocId,
    pub pages: Vec<PageSize>,
    pub undo: Option<String>,
    pub redo: Option<String>,
    pub rights: Rights,
    pub protected: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BlockView {
    pub index: usize,
    pub corners: [(f64, f64); 4],
    pub text: String,
    pub font: String,
    pub size: f64,
    pub color: [f64; 3],
    pub embedded: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LineView {
    pub text: String,
    /// Left end of the baseline.
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub size: f64,
    /// Clockwise on screen, in radians.
    pub angle: f64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PageView {
    pub blocks: Vec<BlockView>,
    pub lines: Vec<LineView>,
    pub items: Vec<Item>,
    /// The text on this page is an invisible layer over a scan.
    pub scan: bool,
}

/// The paragraph being edited, in screen points.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct EditView {
    pub text: String,
    pub carets: Vec<(f64, f64)>,
    pub rows: Vec<u32>,
    /// From the baseline to the top of the letters.
    pub up: (f64, f64),
    pub size: f64,
    pub font: String,
    pub color: [f64; 3],
    pub notes: Vec<FontNote>,
    pub crowded: bool,
    pub changed: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hit {
    pub page: usize,
    pub block: usize,
    /// Characters from the start of the block.
    pub at: usize,
    pub len: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HitView {
    pub hit: Hit,
    pub before: String,
    pub found: String,
    pub after: String,
    pub areas: Vec<[(f64, f64); 4]>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Resp {
    Done,
    State(State),
    /// Pixels are attached.
    Picture {
        width: u32,
        height: u32,
    },
    Page(PageView),
    Edit(EditView),
    Path(Vec<marks::Seg>),
    Font(Entry),
    Fonts(Vec<Entry>),
    Hits(Vec<HitView>),
    /// How many places changed, and fonts that had to be replaced.
    Replaced {
        state: State,
        count: usize,
        notes: Vec<FontNote>,
    },
    Report(Report),
    Shrunk {
        state: State,
        saved: usize,
    },
    /// The file is attached.
    File {
        ext: String,
        mime: String,
    },
    NeedPassword,
    Failed(String),
}

struct Open {
    doc: Doc,
    bank: FontBank,
    pages: HashMap<ObjectId, (u64, Rc<PageText>)>,
}

impl Open {
    fn new(doc: Doc) -> Open {
        Open { doc, bank: FontBank::default(), pages: HashMap::new() }
    }

    fn text(&mut self, page: usize) -> Result<Rc<PageText>> {
        let id = self.doc.page_id(page)?;
        if let Some((rev, t)) = self.pages.get(&id)
            && *rev == self.doc.rev
        {
            return Ok(t.clone());
        }
        let t = Rc::new(read_page(&self.doc, &mut self.bank, id));
        if self.pages.len() > 200 {
            self.pages.clear();
        }
        self.pages.insert(id, (self.doc.rev, t.clone()));
        Ok(t)
    }

    /// Runs a change and forgets what was known about fonts, which it may have altered.
    fn change<T>(&mut self, label: &str, f: impl FnOnce(&mut Doc) -> Result<T>) -> Result<T> {
        self.may_edit()?;
        let r = self.doc.action(label, f);
        self.bank.clear();
        r
    }

    fn may_edit(&self) -> Result<()> {
        if self.doc.rights.edit {
            Ok(())
        } else {
            bad("The author of this PDF does not allow changes. You can still read it.")
        }
    }
}

struct Editing {
    doc: DocId,
    page: usize,
    session: Session,
}

#[derive(Default)]
pub struct Engine {
    docs: BTreeMap<DocId, Open>,
    next: DocId,
    lib: Library,
    edit: Option<Editing>,
}

type Reply = (Resp, Option<Vec<u8>>);

impl Engine {
    pub fn handle(&mut self, req: Req, blob: Option<Vec<u8>>) -> Reply {
        match self.run(req, blob) {
            Ok(r) => r,
            Err(Error::Password) => (Resp::NeedPassword, None),
            Err(Error::Bad(m)) => (Resp::Failed(m), None),
        }
    }

    fn get(&mut self, doc: DocId) -> Result<&mut Open> {
        self.docs.get_mut(&doc).ok_or(Error::Bad("This document is closed.".into()))
    }

    fn state(&mut self, id: DocId) -> Result<State> {
        let o = self.get(id)?;
        let mut list = vec![];
        for i in 0..o.doc.page_count() {
            let (_, width, height) = display(&o.doc, i)?;
            list.push(PageSize { key: o.doc.page_id(i)?.0, width, height });
        }
        let (undo, redo) = o.doc.history();
        Ok(State {
            doc: id,
            pages: list,
            undo: undo.map(Into::into),
            redo: redo.map(Into::into),
            rights: o.doc.rights,
            protected: o.doc.is_protected(),
        })
    }

    fn keep(&mut self, doc: Doc) -> Result<Reply> {
        self.next += 1;
        self.docs.insert(self.next, Open::new(doc));
        Ok((Resp::State(self.state(self.next)?), None))
    }

    fn change(&mut self, id: DocId, label: &str, f: impl FnOnce(&mut Doc) -> Result<()>) -> Result<Reply> {
        self.finish_edit()?;
        self.get(id)?.change(label, f)?;
        Ok((Resp::State(self.state(id)?), None))
    }

    fn run(&mut self, req: Req, blob: Option<Vec<u8>>) -> Result<Reply> {
        let data = blob.unwrap_or_default();
        match req {
            Req::Open { password } => self.keep(Doc::open(&data, password.as_deref())?),
            Req::OpenPicture => {
                let mut d = Doc::empty();
                pages::picture_page(&mut d, 0, &data)?;
                self.keep(d)
            }
            Req::Close { doc } => {
                if self.edit.as_ref().is_some_and(|e| e.doc == doc) {
                    self.edit = None;
                }
                self.docs.remove(&doc);
                Ok((Resp::Done, None))
            }
            Req::State { doc } => Ok((Resp::State(self.state(doc)?), None)),
            Req::Render { doc, page, scale, clip } => {
                let p = render(&self.get(doc)?.doc, page, scale, clip)?;
                Ok((Resp::Picture { width: p.width, height: p.height }, Some(p.rgba)))
            }
            Req::Page { doc, page } => Ok((Resp::Page(self.page(doc, page)?), None)),

            Req::EditOpen { doc, page, block } => {
                self.finish_edit()?;
                let o = self.get(doc)?;
                o.may_edit()?;
                let id = o.doc.page_id(page)?;
                let session = Session::open(id, o.text(page)?, block)?;
                if session.hidden() {
                    return bad(
                        "This page is a scan, so its words are part of a picture. Editing scans will come later.",
                    );
                }
                o.doc.begin("Edit text");
                self.edit = Some(Editing { doc, page, session });
                self.edit_again()
            }
            Req::EditText { text } => {
                self.editing()?.session.set_text(&text);
                self.edit_again()
            }
            Req::EditStyle { style } => {
                let e = self.edit.as_ref().ok_or(Error::Bad("No text is open for editing.".into()))?;
                let (m, _, _) = display(&self.docs[&e.doc].doc, e.page)?;
                let back = m.inverse().ok_or(Error::Bad("This page cannot be edited.".into()))?;
                let (a, b) = (back.apply(style.dx, style.dy), back.apply(0.0, 0.0));
                let style = BlockStyle { dx: a.0 - b.0, dy: a.1 - b.1, ..style };
                self.editing()?.session.style = style;
                self.edit_again()
            }
            Req::EditAgain => self.edit_again(),
            Req::EditDone => {
                let id = self.editing()?.doc;
                self.finish_edit()?;
                Ok((Resp::State(self.state(id)?), None))
            }
            Req::EditCancel => {
                let Some(e) = self.edit.take() else { return Ok((Resp::Done, None)) };
                let o = self.get(e.doc)?;
                o.doc.rollback();
                Ok((Resp::State(self.state(e.doc)?), None))
            }

            Req::Catalog { entries } => {
                self.lib.set_catalog(entries);
                Ok((Resp::Done, None))
            }
            Req::AddFont { file, origin } => {
                Ok((Resp::Font(self.lib.add(file.as_deref(), data, origin)?), None))
            }
            Req::Fonts => Ok((Resp::Fonts(self.lib.entries.clone()), None)),

            Req::AddPicture { doc, page, kind, rect } => {
                self.change(doc, "Add picture", |d| marks::add_picture(d, page, &kind, rect, &data))
            }
            Req::AddDrawing { doc, page, drawing } => {
                let label = format!("Add {}", drawing.kind);
                self.change(doc, &label, |d| marks::add_drawing(d, page, &drawing))
            }
            Req::TextPath { font, text, size } => {
                let face = self.lib.face(&font).ok_or(Error::Bad("This font is not loaded yet.".into()))?;
                Ok((Resp::Path(face.path(&text, size)), None))
            }
            Req::AddText { doc, page, font, text } => {
                let face = self.lib.face(&font).ok_or(Error::Bad("This font is not loaded yet.".into()))?;
                self.change(doc, "Add text", |d| marks::add_text(d, page, &face, &text))
            }
            Req::Stamp { doc, pages, font, text, place } => {
                let face = self.lib.face(&font).ok_or(Error::Bad("This font is not loaded yet.".into()))?;
                self.change(doc, "Stamp pages", |d| {
                    let total = d.page_count();
                    for p in &pages {
                        let mut t = text.clone();
                        t.text = t
                            .text
                            .replace("{n}", &(p + 1).to_string())
                            .replace("{total}", &total.to_string());
                        let (_, w, h) = display(d, *p)?;
                        let tw = marks::text_width(&face, &t.text, t.size);
                        put(&mut t, place, tw, w, h);
                        marks::add_text(d, *p, &face, &t)?;
                    }
                    Ok(())
                })
            }
            Req::ShowItem { doc, page, index, scale } => {
                self.finish_edit()?;
                let o = self.get(doc)?;
                let t = o.text(page)?;
                let p = marks::alone(&mut o.doc, page, &t, index, scale)?;
                Ok((Resp::Picture { width: p.width, height: p.height }, Some(p.rgba)))
            }
            Req::MoveItem { doc, page, index, by } => {
                self.finish_edit()?;
                let t = self.get(doc)?.text(page)?;
                self.change(doc, "Move", |d| marks::transform(d, page, &t, index, by))
            }
            Req::RemoveItem { doc, page, index } => {
                self.finish_edit()?;
                let t = self.get(doc)?.text(page)?;
                self.change(doc, "Remove", |d| marks::remove(d, page, &t, index))
            }
            Req::SwapPicture { doc, page, index } => {
                self.finish_edit()?;
                let t = self.get(doc)?.text(page)?;
                self.change(doc, "Replace picture", |d| marks::swap_picture(d, page, &t, index, &data))
            }

            Req::Insert { doc, at, from, pages: picks } => {
                self.finish_edit()?;
                if doc == from {
                    return bad("Choose another document.");
                }
                self.get(doc)?.may_edit()?;
                let src = self.docs.remove(&from).ok_or(Error::Bad("This document is closed.".into()))?;
                let r = self.change(doc, "Add pages", |d| pages::insert(d, at, &src.doc, &picks));
                self.docs.insert(from, src);
                r
            }
            Req::InsertPicture { doc, at } => {
                self.change(doc, "Add picture page", |d| pages::picture_page(d, at, &data))
            }
            Req::Blank { doc, at } => self.change(doc, "Add blank page", |d| pages::blank(d, at)),
            Req::Delete { doc, pages: p } => self.change(doc, "Delete pages", |d| pages::delete(d, &p)),
            Req::Relocate { doc, pages: p, to } => {
                self.change(doc, "Move pages", |d| pages::relocate(d, &p, to))
            }
            Req::Rotate { doc, pages: p, degrees } => {
                self.change(doc, "Turn pages", |d| pages::rotate(d, &p, degrees))
            }
            Req::Duplicate { doc, pages: p } => {
                self.change(doc, "Duplicate pages", |d| pages::duplicate(d, &p))
            }
            Req::Extract { doc, pages: p } => {
                self.finish_edit()?;
                let new = pages::extract(&self.get(doc)?.doc, &p)?;
                self.keep(new)
            }

            Req::Split { doc, groups, name } => {
                self.finish_edit()?;
                let o = self.get(doc)?;
                let mut files = vec![];
                for g in &groups {
                    let part = pages::extract(&o.doc, g)?;
                    let label = match g[..] {
                        [] => continue,
                        [one] => format!("{}", one + 1),
                        [a, .., b] => format!("{}-{}", a + 1, b + 1),
                    };
                    files.push((format!("{name} {label}.pdf"), part.save()?));
                }
                let b = export::pack(&files)?;
                Ok((Resp::File { ext: "zip".into(), mime: "application/zip".into() }, Some(b)))
            }

            Req::Find { doc, text, exact_case } => Ok((Resp::Hits(self.find(doc, &text, exact_case)?), None)),
            Req::Replace { doc, text, with, exact_case, only } => {
                self.replace(doc, &text, &with, exact_case, only)
            }

            Req::Report { doc } => {
                self.finish_edit()?;
                Ok((Resp::Report(meta::report(&self.get(doc)?.doc)), None))
            }
            Req::SetInfo { doc, fields } => self.change(doc, "Edit details", |d| meta::set_info(d, &fields)),
            Req::Clean { doc, what } => self.change(doc, "Remove hidden data", |d| meta::clean(d, what)),
            Req::Shrink { doc, side, quality } => {
                self.finish_edit()?;
                let saved = self.get(doc)?.change("Make smaller", |d| images::shrink(d, side, quality))?;
                Ok((Resp::Shrunk { state: self.state(doc)?, saved }, None))
            }
            Req::Protect { doc, password } => {
                let o = self.get(doc)?;
                o.may_edit()?;
                o.doc.protect(&password)?;
                Ok((Resp::State(self.state(doc)?), None))
            }

            Req::Undo { doc } => {
                self.finish_edit()?;
                let o = self.get(doc)?;
                o.doc.undo();
                o.bank.clear();
                Ok((Resp::State(self.state(doc)?), None))
            }
            Req::Redo { doc } => {
                self.finish_edit()?;
                let o = self.get(doc)?;
                o.doc.redo();
                o.bank.clear();
                Ok((Resp::State(self.state(doc)?), None))
            }
            Req::Save { doc } => {
                self.finish_edit()?;
                let b = self.get(doc)?.doc.save()?;
                Ok((Resp::File { ext: "pdf".into(), mime: "application/pdf".into() }, Some(b)))
            }
            Req::Export { doc, pages: p, format, scale } => {
                self.finish_edit()?;
                let o = self.get(doc)?;
                let f = export::export(&o.doc, &mut o.bank, &p, format, scale)?;
                Ok((Resp::File { ext: f.ext.into(), mime: f.mime.into() }, Some(f.bytes)))
            }
        }
    }

    fn page(&mut self, id: DocId, page: usize) -> Result<PageView> {
        let o = self.get(id)?;
        let t = o.text(page)?;
        let (m, _, _) = display(&o.doc, page)?;
        let mut v = PageView { items: marks::items(&o.doc, page, &t)?, ..Default::default() };
        let mut hidden = 0;
        for (index, b) in t.blocks.iter().enumerate() {
            let text = t.block_text(b);
            let g = &t.glyphs[t.lines[b.lines[0]].glyphs[0]];
            if text.trim().is_empty() {
                continue;
            }
            hidden += usize::from(g.hidden);
            let st = &t.shows[g.show].st;
            v.blocks.push(BlockView {
                index,
                corners: t.block_corners(b).map(|c| m.apply(c.0, c.1)),
                text,
                font: st.font.as_ref().map(|f| spoken_name(&f.name)).unwrap_or_default(),
                size: g.size,
                color: st.rgb,
                embedded: st.font.as_ref().is_some_and(|f| f.embedded),
            });
            for l in &b.lines {
                let l = &t.lines[*l];
                let (x, y) = crate::text::from_frame(l.angle, l.s0, l.t);
                let (x2, y2) = crate::text::from_frame(l.angle, l.s1, l.t);
                let (x, y) = m.apply(x, y);
                let (x2, y2) = m.apply(x2, y2);
                v.lines.push(LineView {
                    text: t.line_text(l),
                    x,
                    y,
                    width: (x2 - x).hypot(y2 - y),
                    size: l.size,
                    angle: (y2 - y).atan2(x2 - x),
                });
            }
        }
        v.scan = hidden > 0 && hidden * 2 > v.blocks.len();
        Ok(v)
    }

    fn editing(&mut self) -> Result<&mut Editing> {
        self.edit.as_mut().ok_or(Error::Bad("No text is open for editing.".into()))
    }

    fn edit_again(&mut self) -> Result<Reply> {
        let Some(e) = &mut self.edit else { return bad("No text is open for editing.") };
        let o = self.docs.get_mut(&e.doc).ok_or(Error::Bad("This document is closed.".into()))?;
        o.doc.rollback();
        o.doc.begin("Edit text");
        let l = match e.session.apply(&mut o.doc, &mut o.bank, &self.lib) {
            Ok(l) => l,
            Err(x) => {
                o.doc.rollback();
                o.doc.begin("Edit text");
                return Err(x);
            }
        };
        let (m, _, _) = display(&o.doc, e.page)?;
        let (font, _, rgb) = e.session.look();
        let (sin, cos) = l.angle.sin_cos();
        let (ux, uy) = (m.apply(-sin, cos), m.apply(0.0, 0.0));
        let v = EditView {
            text: l.text,
            carets: l.carets.iter().map(|c| m.apply(c.0, c.1)).collect(),
            rows: l.rows,
            up: ((ux.0 - uy.0) * l.size * 0.78, (ux.1 - uy.1) * l.size * 0.78),
            size: l.size,
            font: font.map(|f| spoken_name(&f.name)).unwrap_or_default(),
            color: e.session.style.color.unwrap_or(rgb),
            notes: l.notes,
            crowded: l.crowded,
            changed: l.changed,
        };
        Ok((Resp::Edit(v), None))
    }

    fn finish_edit(&mut self) -> Result<()> {
        if let Some(e) = self.edit.take()
            && let Some(o) = self.docs.get_mut(&e.doc)
        {
            if e.session.is_applied() {
                o.doc.commit()
            } else {
                o.doc.rollback()
            }
            o.bank.clear();
        }
        Ok(())
    }

    fn find(&mut self, id: DocId, needle: &str, exact: bool) -> Result<Vec<HitView>> {
        self.finish_edit()?;
        let o = self.get(id)?;
        let mut out = vec![];
        for page in 0..o.doc.page_count() {
            let t = o.text(page)?;
            let (m, _, _) = display(&o.doc, page)?;
            for block in export::order(&t) {
                let text: Vec<char> = t.block_text(&t.blocks[block]).chars().collect();
                let hits = places(&text, needle, exact);
                if hits.is_empty() {
                    continue;
                }
                // Lay the block out once to know where each character is.
                let mut s = Session::open(o.doc.page_id(page)?, t.clone(), block)?;
                let l = s.apply(&mut o.doc, &mut o.bank, &Library::default())?;
                let (sin, cos) = l.angle.sin_cos();
                for (at, len) in hits {
                    let mut areas = vec![];
                    let mut k = at;
                    while k < at + len {
                        let mut e = k;
                        while e < at + len && l.rows[e] == l.rows[k] {
                            e += 1;
                        }
                        let a = l.carets[k];
                        // At a line's end the next caret is on the next line.
                        let b = if l.rows[e] == l.rows[k] { l.carets[e] } else { l.carets[e - 1] };
                        let (up, down) = (0.85 * l.size, -0.22 * l.size);
                        let p = |c: (f64, f64), h: f64| m.apply(c.0 - sin * h, c.1 + cos * h);
                        areas.push([p(a, up), p(b, up), p(b, down), p(a, down)]);
                        k = e;
                    }
                    let cut = |r: std::ops::Range<usize>| {
                        text[r].iter().map(|c| if *c == '\n' { ' ' } else { *c }).collect::<String>()
                    };
                    out.push(HitView {
                        hit: Hit { page, block, at, len },
                        before: cut(at.saturating_sub(24)..at),
                        found: cut(at..at + len),
                        after: cut(at + len..(at + len + 32).min(text.len())),
                        areas,
                    });
                    if out.len() >= 2000 {
                        return Ok(out);
                    }
                }
            }
        }
        Ok(out)
    }

    fn replace(
        &mut self,
        id: DocId,
        needle: &str,
        with: &str,
        exact: bool,
        only: Option<Hit>,
    ) -> Result<Reply> {
        self.finish_edit()?;
        let Engine { docs, lib, .. } = self;
        let o = docs.get_mut(&id).ok_or(Error::Bad("This document is closed.".into()))?;
        o.may_edit()?;
        o.doc.begin("Replace text");
        let r = replace_all(o, lib, needle, with, exact, only.as_ref());
        match &r {
            // With a font still to be fetched, the app fetches it and asks again.
            Ok((_, notes)) if notes.iter().all(|n| n.fetch.is_none()) => o.doc.commit(),
            _ => o.doc.rollback(),
        }
        o.bank.clear();
        let (count, notes) = r?;
        Ok((Resp::Replaced { state: self.state(id)?, count, notes }, None))
    }
}

fn replace_all(
    o: &mut Open,
    lib: &Library,
    needle: &str,
    with: &str,
    exact: bool,
    only: Option<&Hit>,
) -> Result<(usize, Vec<FontNote>)> {
    let mut count = 0;
    let mut notes: Vec<FontNote> = vec![];
    let range = match only {
        Some(h) => h.page..h.page + 1,
        None => 0..o.doc.page_count(),
    };
    for page in range {
        // Blocks are found again after each change, since the page's stream is then a new one.
        let mut from = 0;
        while from < o.text(page)?.blocks.len() {
            let block = from;
            from += 1;
            if only.is_some_and(|h| h.block != block) {
                continue;
            }
            let t = o.text(page)?;
            let text: Vec<char> = t.block_text(&t.blocks[block]).chars().collect();
            let mut hits = places(&text, needle, exact);
            if let Some(h) = only {
                hits.retain(|x| x.0 == h.at);
            }
            if hits.is_empty() {
                continue;
            }
            let mut s = Session::open(o.doc.page_id(page)?, t, block)?;
            if s.hidden() {
                continue;
            }
            let mut now = text;
            for (at, len) in hits.iter().rev() {
                now.splice(at..&(at + len), with.chars());
                s.set_text(&now.iter().collect::<String>());
            }
            let l = s.apply(&mut o.doc, &mut o.bank, lib)?;
            count += hits.len();
            for n in l.notes {
                if !notes.contains(&n) {
                    notes.push(n);
                }
            }
        }
    }
    Ok((count, notes))
}

fn places(text: &[char], needle: &str, exact: bool) -> Vec<(usize, usize)> {
    let fold = |c: char| {
        let c = if c.is_whitespace() { ' ' } else { c };
        if exact { c } else { c.to_lowercase().next().unwrap_or(c) }
    };
    let n: Vec<char> = needle.chars().map(fold).collect();
    if n.is_empty() {
        return vec![];
    }
    let mut out = vec![];
    let mut i = 0;
    while i + n.len() <= text.len() {
        if n.iter().zip(&text[i..]).all(|(a, b)| *a == fold(*b)) {
            out.push((i, n.len()));
            i += n.len();
        } else {
            i += 1;
        }
    }
    out
}

fn put(t: &mut NewText, place: Place, tw: f64, w: f64, h: f64) {
    let gap = (w.min(h) * 0.05).clamp(18.0, 40.0);
    use Place::*;
    if place == Middle {
        // Centre the slanted line on the page.
        let (sin, cos) = t.angle.to_radians().sin_cos();
        t.x = w / 2.0 - cos * tw / 2.0 + sin * t.size * 0.35;
        t.y = h / 2.0 + sin * tw / 2.0 + cos * t.size * 0.35;
        return;
    }
    t.x = match place {
        TopLeft | BottomLeft => gap,
        Top | Bottom => (w - tw) / 2.0,
        _ => w - gap - tw,
    };
    t.y = match place {
        TopLeft | Top | TopRight => gap + t.size * 0.75,
        _ => h - gap,
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finding() {
        let t: Vec<char> = "The cat\nthe CAT".chars().collect();
        assert_eq!(places(&t, "cat", false), [(4, 3), (12, 3)]);
        assert_eq!(places(&t, "cat the", false), [(4, 7)]);
        assert_eq!(places(&t, "CAT", true), [(12, 3)]);
    }
}

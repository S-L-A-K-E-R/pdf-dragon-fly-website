//! Things placed on a page: pictures, signatures, drawings, highlights and new text.
//!
//! Each is an ordinary part of the page, wrapped in a small mark, so any viewer shows it and
//! Dragonfly can still move or remove it after the file is saved and opened again.

use crate::content::{parse, write_name};
use crate::doc::{Doc, Error, Result, bad};
use crate::edit::store;
use crate::geom::{Mat, Rect, num, write_mat};
use crate::images;
use crate::library::{self, Face};
use crate::render::{Picture, display, draw};
use crate::text::{PageText, Placed};
use lopdf::{Dictionary, Object, ObjectId};
use serde::{Deserialize, Serialize};

/// Something on the page that can be picked up. Coordinates are screen points.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Item {
    pub index: usize,
    pub corners: [(f64, f64); 4],
    /// `picture` for images of the file, otherwise what it was added as.
    pub kind: String,
}

fn item_rank(p: &Placed) -> bool {
    p.image || p.ours.is_some()
}

fn corners(p: &Placed, m: &Mat) -> [(f64, f64); 4] {
    let u = p.unit;
    let at = p.ctm.then(m);
    [(u.x0, u.y1), (u.x1, u.y1), (u.x1, u.y0), (u.x0, u.y0)].map(|c| at.apply(c.0, c.1))
}

pub fn items(doc: &Doc, page: usize, t: &PageText) -> Result<Vec<Item>> {
    let (m, w, h) = display(doc, page)?;
    let mut out = vec![];
    for (index, p) in t.placed.iter().enumerate().filter(|(_, p)| item_rank(p)) {
        let corners = corners(p, &m);
        let b = corners.iter().fold(Rect::EMPTY, |r, c| r.add(c.0, c.1));
        // Leave out slivers and things off the page.
        if b.width() < 2.0 && b.height() < 2.0 || !b.overlaps(&Rect::new(0.0, 0.0, w, h)) {
            continue;
        }
        out.push(Item { index, corners, kind: p.ours.clone().unwrap_or_else(|| "picture".into()) });
    }
    Ok(out)
}

/// Applies a movement given in screen points.
pub fn transform(doc: &mut Doc, page: usize, t: &PageText, index: usize, by: Mat) -> Result<()> {
    let Some(p) = t.placed.get(index) else { return bad("That item is gone.") };
    let (m, _, _) = display(doc, page)?;
    let back = m.inverse().ok_or(Error::Bad("This page cannot be edited.".into()))?;
    let on_page = m.then(&by).then(&back);
    let inv = p.at.inverse().ok_or(Error::Bad("This item cannot be moved.".into()))?;
    let local = p.at.then(&on_page).then(&inv);
    let mut b = b"q ".to_vec();
    write_mat(&mut b, &local);
    b.extend(b"cm ");
    write_name(&mut b, &p.name);
    b.extend(b" Do Q");
    replace(doc, page, t, p, b)
}

pub fn remove(doc: &mut Doc, page: usize, t: &PageText, index: usize) -> Result<()> {
    let Some(p) = t.placed.get(index) else { return bad("That item is gone.") };
    replace(doc, page, t, p, vec![b' '])
}

/// Draws one item without the page around it, for dragging.
pub fn alone(doc: &mut Doc, page: usize, t: &PageText, index: usize, scale: f64) -> Result<Picture> {
    let Some(p) = t.placed.get(index) else { return bad("That item is gone.") };
    let (m, _, _) = display(doc, page)?;
    let area = corners(p, &m).iter().fold(Rect::EMPTY, |r, c| r.add(c.0, c.1));
    let mut b = vec![];
    write_mat(&mut b, &p.at);
    b.extend(b"cm ");
    write_name(&mut b, &p.name);
    b.extend(b" Do");
    let resources = t.sources[p.source].resources.clone();
    let id = doc.page_id(page)?;
    doc.begin("");
    let stream = doc.add_stream(Dictionary::new(), &b);
    let r = doc
        .edit_dict(id, |d| {
            d.set("Contents", stream);
            d.set("Resources", resources);
            d.remove(b"Annots");
        })
        .and_then(|()| draw(doc, page, scale, Some(area), false));
    doc.rollback();
    r
}

/// Shows another picture in the same place, keeping the new one's shape.
pub fn swap_picture(doc: &mut Doc, page: usize, t: &PageText, index: usize, data: &[u8]) -> Result<()> {
    let Some(p) = t.placed.get(index).filter(|p| p.image) else { return bad("That picture is gone.") };
    let (id, w, h) = images::embed(doc, data)?;
    let mut res = vec![None; t.sources.len()];
    let mut r = t.sources[p.source].resources.clone();
    let name = doc.add_to_resources(&mut r, "XObject", "DFX", id);
    res[p.source] = Some(r);
    let c = p.at.0;
    let have = c[0].hypot(c[1]) / c[2].hypot(c[3]).max(1e-9);
    let want = f64::from(w) / f64::from(h);
    let (sx, sy) = if want > have { (1.0, have / want) } else { (want / have, 1.0) };
    let mut b = b"q ".to_vec();
    write_mat(&mut b, &Mat([sx, 0.0, 0.0, sy, (1.0 - sx) / 2.0, (1.0 - sy) / 2.0]));
    b.extend(b"cm ");
    write_name(&mut b, &name);
    b.extend(b" Do Q");
    let mut cuts = vec![vec![]; t.sources.len()];
    cuts[p.source].push((p.range.clone(), b));
    let id = doc.page_id(page)?;
    store(doc, id, t, cuts, res)
}

fn replace(doc: &mut Doc, page: usize, t: &PageText, p: &Placed, b: Vec<u8>) -> Result<()> {
    let mut cuts = vec![vec![]; t.sources.len()];
    cuts[p.source].push((p.range.clone(), b));
    let id = doc.page_id(page)?;
    store(doc, id, t, cuts, vec![None; t.sources.len()])
}

const WRAP: &[u8] = b"q\n%dragonfly\n";

/// Draws `new` on top of the page. What the page leaves behind in the graphics state is undone first.
fn append(doc: &mut Doc, page: ObjectId, new: &[u8]) -> Result<()> {
    let old = doc.page_content(page);
    let mut out = vec![];
    if old.starts_with(WRAP) {
        out.extend(&old);
    } else {
        let depth = parse(&old).iter().fold(0i32, |d, o| match o.name.as_slice() {
            b"q" => d + 1,
            b"Q" => (d - 1).max(0),
            _ => d,
        });
        out.extend(WRAP);
        out.extend(&old);
        for _ in 0..=depth {
            out.extend(b"\nQ");
        }
        out.push(b'\n');
    }
    out.extend(new);
    out.push(b'\n');
    doc.set_page_content(page, &out)
}

fn place_form(doc: &mut Doc, page: ObjectId, kind: &str, id: ObjectId, m: Mat) -> Result<()> {
    let name = doc.add_resource(page, "XObject", "DFX", id)?;
    let mut b = format!("/Dragonfly <</Kind /{kind}>> BDC q ").into_bytes();
    write_mat(&mut b, &m);
    b.extend(b"cm ");
    write_name(&mut b, &name);
    b.extend(b" Do Q EMC");
    append(doc, page, &b)
}

/// Puts a picture in the given rectangle (screen points).
pub fn add_picture(doc: &mut Doc, page: usize, kind: &str, r: Rect, data: &[u8]) -> Result<()> {
    let (id, _, _) = images::embed(doc, data)?;
    let (m, _, _) = display(doc, page)?;
    let back = m.inverse().ok_or(Error::Bad("This page cannot be edited.".into()))?;
    let unit = Mat([r.width(), 0.0, 0.0, -r.height(), r.x0, r.y1]).then(&back);
    let page = doc.page_id(page)?;
    place_form(doc, page, clean(kind), id, unit)
}

fn clean(kind: &str) -> &str {
    if !kind.is_empty() && kind.chars().all(|c| c.is_ascii_alphanumeric()) { kind } else { "item" }
}

/// One piece of a drawing, in screen points: `M`ove, `L`ine, `C`urve, `Z` close.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Seg {
    M(f64, f64),
    L(f64, f64),
    C(f64, f64, f64, f64, f64, f64),
    Z,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Drawing {
    pub kind: String,
    pub path: Vec<Seg>,
    pub fill: Option<[f64; 3]>,
    pub stroke: Option<[f64; 3]>,
    pub width: f64,
    pub opacity: f64,
    /// Let what is under it show through, as a highlighter does.
    pub multiply: bool,
}

pub fn add_drawing(doc: &mut Doc, page: usize, d: &Drawing) -> Result<()> {
    let mut b = Rect::EMPTY;
    for s in &d.path {
        b = match *s {
            Seg::M(x, y) | Seg::L(x, y) => b.add(x, y),
            Seg::C(x1, y1, x2, y2, x, y) => b.add(x1, y1).add(x2, y2).add(x, y),
            Seg::Z => b,
        };
    }
    if !(b.width() >= 0.0) {
        return bad("There is nothing to draw.");
    }
    let pad = if d.stroke.is_some() { d.width.max(0.5) } else { 0.0 };
    let b = Rect::new(b.x0 - pad, b.y0 - pad, b.x1 + pad, b.y1 + pad);
    let mut c = vec![];
    let nums = |c: &mut Vec<u8>, v: &[f64], op: &str| {
        for n in v {
            num(c, *n, 3);
            c.push(b' ');
        }
        c.extend(op.as_bytes());
        c.push(b'\n');
    };
    c.extend(b"/G gs 1 J 1 j\n");
    if let Some(f) = d.fill {
        nums(&mut c, &f, "rg");
    }
    if let Some(s) = d.stroke {
        nums(&mut c, &s, "RG");
        nums(&mut c, &[d.width], "w");
    }
    for s in &d.path {
        match *s {
            Seg::M(x, y) => nums(&mut c, &[x - b.x0, b.y1 - y], "m"),
            Seg::L(x, y) => nums(&mut c, &[x - b.x0, b.y1 - y], "l"),
            Seg::C(x1, y1, x2, y2, x, y) => nums(
                &mut c,
                &[x1 - b.x0, b.y1 - y1, x2 - b.x0, b.y1 - y2, x - b.x0, b.y1 - y],
                "c",
            ),
            Seg::Z => c.extend(b"h\n"),
        }
    }
    c.extend(match (d.fill.is_some(), d.stroke.is_some()) {
        (true, true) => b"B".as_slice(),
        (true, false) => b"f",
        _ => b"S",
    });
    let gs = Dictionary::from_iter([
        ("ca", Object::Real(d.opacity)),
        ("CA", Object::Real(d.opacity)),
        ("BM", Object::Name(if d.multiply { b"Multiply".to_vec() } else { b"Normal".to_vec() })),
    ]);
    let res = Dictionary::from_iter([(
        "ExtGState",
        Object::Dictionary(Dictionary::from_iter([("G", Object::Dictionary(gs))])),
    )]);
    let form = Dictionary::from_iter([
        ("Type", Object::Name(b"XObject".to_vec())),
        ("Subtype", Object::Name(b"Form".to_vec())),
        (
            "BBox",
            Object::Array(vec![0.into(), 0.into(), Object::Real(b.width()), Object::Real(b.height())]),
        ),
        ("Resources", Object::Dictionary(res)),
    ]);
    let id = doc.add_stream(form, &c);
    let (m, _, _) = display(doc, page)?;
    let back = m.inverse().ok_or(Error::Bad("This page cannot be edited.".into()))?;
    let at = Mat([1.0, 0.0, 0.0, -1.0, b.x0, b.y1]).then(&back);
    let page = doc.page_id(page)?;
    place_form(doc, page, clean(&d.kind), id, at)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NewText {
    pub text: String,
    /// Left end of the first baseline, in screen points.
    pub x: f64,
    pub y: f64,
    pub size: f64,
    pub color: [f64; 3],
    /// Counter-clockwise, in degrees.
    pub angle: f64,
    pub opacity: f64,
}

pub fn text_width(face: &Face, text: &str, size: f64) -> f64 {
    text.chars().map(|c| face.glyph(c).map_or(500.0, |g| g.1)).sum::<f64>() * size / 1000.0
}

/// Writes new text on the page as real text, which can then be edited like any other.
pub fn add_text(doc: &mut Doc, page: usize, face: &Face, t: &NewText) -> Result<()> {
    let mut chars: Vec<char> = t.text.chars().filter(|c| *c != '\n').collect();
    chars.sort_unstable();
    chars.dedup();
    if chars.iter().all(|c| c.is_whitespace()) {
        return bad("There is no text to add.");
    }
    let missing: String = chars.iter().filter(|c| face.glyph(**c).is_none()).collect();
    if !missing.is_empty() {
        return bad(format!("{} does not have these characters: {missing}", face.entry.family));
    }
    let font = library::embed(doc, face, &chars)?;
    let codes = library::codes(face, &chars);
    let id = doc.page_id(page)?;
    let name = doc.add_resource(id, "Font", "DF", font)?;
    let (m, _, _) = display(doc, page)?;
    let back = m.inverse().ok_or(Error::Bad("This page cannot be edited.".into()))?;
    let (sin, cos) = t.angle.to_radians().sin_cos();
    let at = Mat([cos, -sin, -sin, -cos, t.x, t.y]).then(&back);
    let mut b = b"q ".to_vec();
    if t.opacity < 1.0 {
        let gs = doc.add(Dictionary::from_iter([
            ("ca", Object::Real(t.opacity)),
            ("CA", Object::Real(t.opacity)),
        ]));
        let g = doc.add_resource(id, "ExtGState", "DFG", gs)?;
        write_name(&mut b, &g);
        b.extend(b" gs ");
    }
    b.extend(b"BT ");
    for v in t.color {
        num(&mut b, v, 4);
        b.push(b' ');
    }
    b.extend(b"rg ");
    write_name(&mut b, &name);
    b.push(b' ');
    num(&mut b, t.size, 3);
    b.extend(b" Tf ");
    num(&mut b, t.size * 1.25, 3);
    b.extend(b" TL ");
    write_mat(&mut b, &at);
    b.extend(b"Tm");
    for (i, line) in t.text.split('\n').enumerate() {
        b.extend(if i == 0 { b" <".as_slice() } else { b" T* <" });
        for c in line.chars() {
            let k = chars.binary_search(&c).unwrap();
            b.extend(format!("{:04X}", codes[k]).as_bytes());
        }
        b.extend(b"> Tj");
    }
    b.extend(b" ET Q");
    append(doc, id, &b)
}

//! Whole-page operations: combine, split, order, turn, and make pages from pictures.

use crate::doc::{Doc, Lock, Result, bad, dict_mut, id_of};
use crate::images;
use lopdf::{Dictionary, Object, ObjectId};
use std::collections::{HashMap, HashSet};

fn all(doc: &Doc, picks: &[usize]) -> Result<Vec<ObjectId>> {
    picks.iter().map(|p| doc.page_id(*p)).collect()
}

/// Copies pages of `from` into `to`, before position `at`.
pub fn insert(to: &mut Doc, at: usize, from: &Doc, picks: &[usize]) -> Result<()> {
    if !(from.rights.edit && from.rights.copy) {
        return bad("The author of this PDF does not allow its pages to be reused.");
    }
    let pages = all(from, picks)?;
    let chosen: HashSet<ObjectId> = pages.iter().copied().collect();
    let keep = from.reachable(&pages);
    let map: HashMap<ObjectId, ObjectId> =
        keep.iter().filter(|id| from.pdf.objects.contains_key(id)).map(|id| (*id, to.pdf.new_object_id())).collect();
    for (old, new) in &map {
        let mut o = from.pdf.objects[old].clone();
        remap(&mut o, &map);
        if chosen.contains(old)
            && let Some(d) = dict_mut(&mut o)
        {
            d.remove(b"StructParents");
            d.remove(b"B");
        }
        to.put(*new, o);
    }
    merge_forms(to, from, &map)?;
    let mut list = to.pages().to_vec();
    let at = at.min(list.len());
    // The same page picked twice needs a second object.
    let mut used = HashSet::new();
    let mut fresh = vec![];
    for p in &pages {
        let id = map[p];
        fresh.push(if used.insert(id) { id } else { copy_page(to, id)? });
    }
    list.splice(at..at, fresh);
    to.set_pages(list);
    // Pages of a protected file stay protected in their new home.
    if !to.is_protected() {
        match &from.lock {
            Lock::Kept { password, .. } | Lock::New(password) if !password.is_empty() => {
                to.lock = Lock::New(password.clone());
            }
            _ => {}
        }
    }
    Ok(())
}

fn remap(o: &mut Object, map: &HashMap<ObjectId, ObjectId>) {
    match o {
        Object::Reference(r) => match map.get(r) {
            Some(n) => *r = *n,
            None => *o = Object::Null,
        },
        Object::Array(a) => a.iter_mut().for_each(|o| remap(o, map)),
        Object::Dictionary(d) => d.iter_mut().for_each(|(_, v)| remap(v, map)),
        Object::Stream(s) => s.dict.iter_mut().for_each(|(_, v)| remap(v, map)),
        _ => {}
    }
}

fn merge_forms(to: &mut Doc, from: &Doc, map: &HashMap<ObjectId, ObjectId>) -> Result<()> {
    let Some(src) = from.pdf.catalog().ok().and_then(|c| from.dict(c, b"AcroForm")).cloned() else {
        return Ok(());
    };
    let fields: Vec<Object> = from
        .arr(&src, b"Fields")
        .into_iter()
        .flatten()
        .filter_map(id_of)
        .filter_map(|id| map.get(&id))
        .map(|id| Object::Reference(*id))
        .collect();
    if fields.is_empty() {
        return Ok(());
    }
    let root = to.pdf.trailer.get(b"Root").ok().and_then(id_of);
    let Some(root) = root else { return Ok(()) };
    let mut form = to.pdf.catalog().ok().and_then(|c| to.dict(c, b"AcroForm")).cloned().unwrap_or_default();
    let mut mine = to.arr(&form, b"Fields").cloned().unwrap_or_default();
    mine.extend(fields);
    form.set("Fields", Object::Array(mine));
    form.set("NeedAppearances", Object::Boolean(true));
    if !form.has(b"DA") {
        form.set("DA", Object::string_literal("/Helv 0 Tf 0 g"));
    }
    to.edit_dict(root, |c| c.set("AcroForm", Object::Dictionary(form)))
}

fn copy_page(doc: &mut Doc, id: ObjectId) -> Result<ObjectId> {
    let mut d = doc.page_dict(id)?.clone();
    // Notes and fields belong to one page, so the copy gets its own.
    if let Some(a) = doc.arr(&d, b"Annots").cloned() {
        let mine = a
            .iter()
            .map(|x| doc.deref(x).clone())
            .filter(|x| x.as_dict().is_ok())
            .collect::<Vec<_>>()
            .into_iter()
            .map(|x| Object::Reference(doc.add(x)))
            .collect();
        d.set("Annots", Object::Array(mine));
    }
    Ok(doc.add(d))
}

pub fn delete(doc: &mut Doc, picks: &[usize]) -> Result<()> {
    let gone: HashSet<usize> = picks.iter().copied().collect();
    let left: Vec<_> =
        doc.pages().iter().enumerate().filter(|(i, _)| !gone.contains(i)).map(|(_, p)| *p).collect();
    if left.is_empty() {
        return bad("A PDF needs at least one page.");
    }
    doc.set_pages(left);
    Ok(())
}

/// Moves pages so that they sit, in their current order, before the page now at `to`.
pub fn relocate(doc: &mut Doc, picks: &[usize], to: usize) -> Result<()> {
    let chosen: HashSet<usize> = picks.iter().copied().collect();
    let pages = doc.pages().to_vec();
    let (mut before, mut moved, mut after) = (vec![], vec![], vec![]);
    for (i, p) in pages.iter().enumerate() {
        if chosen.contains(&i) {
            moved.push(*p);
        } else if i < to {
            before.push(*p);
        } else {
            after.push(*p);
        }
    }
    before.append(&mut moved);
    before.append(&mut after);
    doc.set_pages(before);
    Ok(())
}

pub fn rotate(doc: &mut Doc, picks: &[usize], degrees: i64) -> Result<()> {
    for id in all(doc, picks)? {
        let now = doc.int(doc.page_dict(id)?, b"Rotate").unwrap_or(0);
        doc.edit_dict(id, |d| d.set("Rotate", Object::Integer((now + degrees).rem_euclid(360))))?;
    }
    Ok(())
}

pub fn duplicate(doc: &mut Doc, picks: &[usize]) -> Result<()> {
    let mut out = vec![];
    for (i, p) in doc.pages().to_vec().into_iter().enumerate() {
        out.push(p);
        if picks.contains(&i) {
            out.push(copy_page(doc, p)?);
        }
    }
    doc.set_pages(out);
    Ok(())
}

/// Adds an empty page before `at`, the size of its neighbour.
pub fn blank(doc: &mut Doc, at: usize) -> Result<()> {
    let near = at.saturating_sub(1).min(doc.page_count().saturating_sub(1));
    let (b, turn) = crate::render::page_box(doc, near)
        .unwrap_or((crate::geom::Rect::new(0.0, 0.0, 595.28, 841.89), 0));
    let (w, h) = if turn % 180 == 90 { (b.height(), b.width()) } else { (b.width(), b.height()) };
    let id = add_page(doc, w, h, Dictionary::new(), b"");
    let mut list = doc.pages().to_vec();
    list.insert(at.min(list.len()), id);
    doc.set_pages(list);
    Ok(())
}

fn add_page(doc: &mut Doc, w: f64, h: f64, res: Dictionary, content: &[u8]) -> ObjectId {
    let c = doc.add_stream(Dictionary::new(), content);
    doc.add(Dictionary::from_iter([
        ("Type", Object::Name(b"Page".to_vec())),
        (
            "MediaBox",
            Object::Array(vec![0.into(), 0.into(), Object::Real(w), Object::Real(h)]),
        ),
        ("Resources", Object::Dictionary(res)),
        ("Contents", Object::Reference(c)),
    ]))
}

/// A page showing a picture, no larger than A4 but keeping the picture's shape.
pub fn picture_page(doc: &mut Doc, at: usize, data: &[u8]) -> Result<()> {
    let (id, w, h) = images::embed(doc, data)?;
    let (w, h) = (f64::from(w), f64::from(h));
    let (mw, mh) = if w > h { (841.89, 595.28) } else { (595.28, 841.89) };
    let k = (mw / w).min(mh / h).min(0.75);
    let (w, h) = (w * k, h * k);
    let mut res = Dictionary::new();
    let name = doc.add_to_resources(&mut res, "XObject", "DFX", id);
    let c = format!("q {w:.3} 0 0 {h:.3} 0 0 cm /{} Do Q\n", String::from_utf8_lossy(&name));
    let page = add_page(doc, w, h, res, c.as_bytes());
    let mut list = doc.pages().to_vec();
    list.insert(at.min(list.len()), page);
    doc.set_pages(list);
    Ok(())
}

/// A new file with only the given pages.
pub fn extract(doc: &Doc, picks: &[usize]) -> Result<Doc> {
    let mut out = Doc::empty();
    insert(&mut out, 0, doc, picks)?;
    Ok(out)
}

//! Everything a PDF says about itself: its details, how it was made, and what is hidden in it.

use crate::doc::{Doc, Result, dict_mut, id_of, stream_data, walk_refs};
use crate::fonts::strip_subset;
use crate::library;
use crate::render::page_box;
use lopdf::{Dictionary, Object, ObjectId, StringFormat};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Field {
    pub name: String,
    pub value: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FontUse {
    pub name: String,
    pub kind: String,
    pub embedded: bool,
    pub subset: bool,
    pub commercial: bool,
    pub pages: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SizeUse {
    pub width: f64,
    pub height: f64,
    pub pages: usize,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Report {
    /// Title, author and so on, including fields other programs made up.
    pub info: Vec<Field>,
    /// The second, XML-based copy of the details that many programs add.
    pub xmp: Vec<Field>,
    pub version: String,
    pub pages: usize,
    pub sizes: Vec<SizeUse>,
    pub fonts: Vec<FontUse>,
    pub pictures: usize,
    pub picture_bytes: usize,
    /// Photos that still carry camera data, which can include the place they were taken.
    pub photos_with_exif: usize,
    pub text_pages: usize,
    /// Pages that are only a picture, such as scans.
    pub scanned_pages: usize,
    pub protected: bool,
    pub can_edit: bool,
    pub can_copy: bool,
    pub tagged: bool,
    pub language: String,
    pub standard: String,
    pub attachments: Vec<String>,
    pub scripts: usize,
    pub links: usize,
    pub comments: usize,
    pub comment_authors: Vec<String>,
    pub form_fields: usize,
    pub signed: bool,
    pub bookmarks: usize,
    pub layers: Vec<String>,
    pub file_id: String,
    pub objects: usize,
}

/// What `clean` should take out.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct Clean {
    pub details: bool,
    pub comment_names: bool,
    pub photo_data: bool,
    pub scripts: bool,
    pub attachments: bool,
}

const DATES: [&str; 2] = ["CreationDate", "ModDate"];

pub fn text_of(b: &[u8]) -> String {
    match b {
        [0xFE, 0xFF, rest @ ..] => {
            let u: Vec<u16> = rest.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes(*c)).collect();
            String::from_utf16_lossy(&u)
        }
        [0xFF, 0xFE, rest @ ..] => {
            let u: Vec<u16> = rest.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
            String::from_utf16_lossy(&u)
        }
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => b
            .iter()
            .map(|c| match c {
                0x80 => '•',
                0x84 => '—',
                0x85 => '–',
                0x8D => '“',
                0x8E => '”',
                0x8F => '‘',
                0x90 => '’',
                0x92 => '™',
                0xA0 => '€',
                c => *c as char,
            })
            .collect(),
    }
}

pub fn text_object(s: &str) -> Object {
    if s.bytes().all(|b| (32..127).contains(&b)) {
        return Object::String(s.as_bytes().to_vec(), StringFormat::Literal);
    }
    let mut b = vec![0xFE, 0xFF];
    b.extend(s.encode_utf16().flat_map(u16::to_be_bytes));
    Object::String(b, StringFormat::Hexadecimal)
}

/// `D:20250314120000+01'00'` to `2025-03-14 12:00:00 +01:00`.
pub fn read_date(s: &str) -> String {
    let t = s.trim().trim_start_matches("D:");
    let digits: String = t.chars().take_while(char::is_ascii_digit).collect();
    if digits.len() < 4 {
        return s.into();
    }
    let part = |a: usize, b: usize, d: &str| digits.get(a..b).unwrap_or(d).to_string();
    let mut out = format!("{}-{}-{}", part(0, 4, ""), part(4, 6, "01"), part(6, 8, "01"));
    if digits.len() >= 10 {
        out += &format!(" {}:{}:{}", part(8, 10, "00"), part(10, 12, "00"), part(12, 14, "00"));
        let zone = &t[digits.len()..];
        if zone.starts_with('Z') {
            out += " UTC";
        } else if zone.starts_with(['+', '-']) {
            let z: String = zone.chars().filter(char::is_ascii_digit).collect();
            out += &format!(" {}{}:{}", &zone[..1], z.get(0..2).unwrap_or("00"), z.get(2..4).unwrap_or("00"));
        }
    }
    out
}

/// The reverse of `read_date`. `None` when it is not a date.
pub fn write_date(s: &str) -> Option<String> {
    let s = s.trim();
    let mut it = s.splitn(2, [' ', 'T']);
    let day = it.next()?;
    let d: Vec<&str> = day.split('-').collect();
    let [y, m, dd] = d[..] else { return None };
    let ok = |v: &str, n: usize, max: u32| {
        v.len() == n
            && v.parse::<u32>().is_ok_and(|x| x <= max && (n == 4 || max == 59 || max == 23 || x > 0))
    };
    if !(ok(y, 4, 9999) && ok(m, 2, 12) && ok(dd, 2, 31)) {
        return None;
    }
    let rest = it.next().unwrap_or("").replace(' ', "");
    let mut out = format!("D:{y}{m}{dd}");
    if rest.is_empty() {
        return Some(out);
    }
    let cut = rest.find(['+', '-', 'Z', 'U']).unwrap_or(rest.len());
    let (time, zone) = rest.split_at(cut);
    let mut t: Vec<&str> = time.split(':').collect();
    t.resize(3, "00");
    if !(ok(t[0], 2, 23) && ok(t[1], 2, 59) && ok(t[2], 2, 59)) {
        return None;
    }
    out += &t.concat();
    let z: String = zone.chars().filter(char::is_ascii_digit).collect();
    match zone.chars().next() {
        Some(c @ ('+' | '-')) if z.len() == 4 => out += &format!("{c}{}'{}'", &z[..2], &z[2..]),
        Some('Z' | 'U') => out.push('Z'),
        None => {}
        _ => return None,
    }
    Some(out)
}

fn iso(pdf_date: &str) -> String {
    read_date(pdf_date).replacen(' ', "T", 1).replace(" UTC", "Z").replace(' ', "")
}

fn info_id(doc: &Doc) -> Option<ObjectId> {
    doc.pdf.trailer.get(b"Info").ok().and_then(id_of)
}

pub fn info(doc: &Doc) -> Vec<Field> {
    let mut out: Vec<Field> =
        ["Title", "Author", "Subject", "Keywords", "Creator", "Producer", "CreationDate", "ModDate"]
            .map(|n| Field { name: n.into(), value: String::new() })
            .into();
    let Some(d) = info_id(doc).and_then(|id| doc.pdf.get_dictionary(id).ok()) else { return out };
    for (k, v) in d.iter() {
        let name = String::from_utf8_lossy(k).into_owned();
        let mut value = match doc.deref(v) {
            Object::String(s, _) => text_of(s),
            Object::Name(n) => String::from_utf8_lossy(n).into_owned(),
            Object::Integer(i) => i.to_string(),
            Object::Real(r) => r.to_string(),
            Object::Boolean(b) => b.to_string(),
            _ => continue,
        };
        if DATES.contains(&name.as_str()) {
            value = read_date(&value);
        }
        match out.iter_mut().find(|f| f.name == name) {
            Some(f) => f.value = value,
            None => out.push(Field { name, value }),
        }
    }
    out
}

/// Changes details; an empty value removes the field. The XML copy is brought in line.
pub fn set_info(doc: &mut Doc, changes: &[Field]) -> Result<()> {
    let id = info_id(doc).ok_or(crate::Error::Bad("This PDF has no place for details.".into()))?;
    let mut list = vec![];
    for f in changes {
        let value = f.value.trim();
        if f.name.is_empty() {
            continue;
        }
        let o = if value.is_empty() {
            None
        } else if DATES.contains(&f.name.as_str()) {
            let Some(d) = write_date(value) else {
                return crate::doc::bad(format!("“{value}” is not a date. Write it like 2025-03-14 12:00."));
            };
            Some(text_object(&d))
        } else if f.name == "Trapped" {
            Some(Object::Name(value.as_bytes().to_vec()))
        } else {
            Some(text_object(value))
        };
        list.push((f.name.clone(), o));
    }
    doc.edit_dict(id, |d| {
        for (k, v) in list {
            match v {
                Some(v) => d.set(k, v),
                None => {
                    d.remove(k.as_bytes());
                }
            }
        }
    })?;
    if xmp_text(doc).is_some() {
        write_xmp(doc)?;
    }
    Ok(())
}

fn root_id(doc: &Doc) -> Option<ObjectId> {
    doc.pdf.trailer.get(b"Root").ok().and_then(id_of)
}

pub fn xmp_text(doc: &Doc) -> Option<String> {
    let c = doc.pdf.catalog().ok()?;
    let Object::Stream(s) = doc.deref(c.get(b"Metadata").ok()?) else { return None };
    let b = stream_data(s);
    Some(match b.as_slice() {
        [0xFE, 0xFF, ..] | [0xFF, 0xFE, ..] => text_of(&b),
        _ => String::from_utf8_lossy(&b).into_owned(),
    })
}

fn write_xmp(doc: &mut Doc) -> Result<()> {
    let info = info(doc);
    let raw = |k: &str| {
        info_id(doc)
            .and_then(|id| doc.pdf.get_dictionary(id).ok())
            .and_then(|d| d.get(k.as_bytes()).ok())
            .and_then(|o| doc.deref(o).as_str().ok())
            .map(text_of)
            .unwrap_or_default()
    };
    let get =
        |k: &str| escape(&info.iter().find(|f| f.name == k).map(|f| f.value.clone()).unwrap_or_default());
    // Marks such as PDF/A are promises about the file and are kept.
    let kept: Vec<Field> = xmp_fields(&xmp_text(doc).unwrap_or_default())
        .into_iter()
        .filter(|f| f.name.starts_with("pdfaid:") || f.name.starts_with("pdfuaid:"))
        .collect();
    let mut x = String::from(
        "<?xpacket begin=\"\u{FEFF}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n<rdf:Description rdf:about=\"\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:pdf=\"http://ns.adobe.com/pdf/1.3/\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" xmlns:pdfaid=\"http://www.aiim.org/pdfa/ns/id/\" xmlns:pdfuaid=\"http://www.aiim.org/pdfua/ns/id/\">\n",
    );
    let mut add = |open: &str, v: String, close: &str| {
        if !v.is_empty() {
            x.push_str(&format!("{open}{v}{close}\n"));
        }
    };
    add("<dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">", get("Title"), "</rdf:li></rdf:Alt></dc:title>");
    add("<dc:creator><rdf:Seq><rdf:li>", get("Author"), "</rdf:li></rdf:Seq></dc:creator>");
    add(
        "<dc:description><rdf:Alt><rdf:li xml:lang=\"x-default\">",
        get("Subject"),
        "</rdf:li></rdf:Alt></dc:description>",
    );
    add("<pdf:Keywords>", get("Keywords"), "</pdf:Keywords>");
    add("<pdf:Producer>", get("Producer"), "</pdf:Producer>");
    add("<xmp:CreatorTool>", get("Creator"), "</xmp:CreatorTool>");
    for (k, tag) in [("CreationDate", "xmp:CreateDate"), ("ModDate", "xmp:ModifyDate")] {
        let v = raw(k);
        if !v.is_empty() {
            add(&format!("<{tag}>"), escape(&iso(&v)), &format!("</{tag}>"));
        }
    }
    for f in &kept {
        add(&format!("<{}>", f.name), escape(&f.value), &format!("</{}>", f.name));
    }
    x.push_str("</rdf:Description>\n</rdf:RDF>\n</x:xmpmeta>\n<?xpacket end=\"w\"?>");
    let d = Dictionary::from_iter([
        ("Type", Object::Name(b"Metadata".to_vec())),
        ("Subtype", Object::Name(b"XML".to_vec())),
    ]);
    let id = doc.add(lopdf::Stream::new(d, x.into_bytes()));
    match root_id(doc) {
        Some(root) => doc.edit_dict(root, |c| c.set("Metadata", Object::Reference(id))),
        None => Ok(()),
    }
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Lists the properties of an XMP packet without caring about its exact structure.
fn xmp_fields(x: &str) -> Vec<Field> {
    let mut out: Vec<Field> = vec![];
    let mut stack: Vec<String> = vec![];
    let mut push = |name: &str, value: String| {
        let value = unescape(value.trim());
        if value.is_empty() {
            return;
        }
        match out.iter_mut().find(|f| f.name == name) {
            Some(f) => {
                f.value.push_str("; ");
                f.value.push_str(&value);
            }
            None => out.push(Field { name: name.into(), value }),
        }
    };
    let mut rest = x;
    while let Some(a) = rest.find('<') {
        let text = &rest[..a];
        let owner = stack.iter().rev().find(|t| !t.starts_with("rdf:") && !t.starts_with("x:"));
        if let Some(o) = owner {
            push(o, text.into());
        }
        let Some(b) = rest[a..].find('>') else { break };
        let tag = &rest[a + 1..a + b];
        rest = &rest[a + b + 1..];
        if tag.starts_with(['?', '!']) {
            continue;
        }
        if let Some(t) = tag.strip_prefix('/') {
            while let Some(top) = stack.pop() {
                if top == t.trim() {
                    break;
                }
            }
            continue;
        }
        let name = tag.split([' ', '\n', '\t', '\r', '/']).next().unwrap_or("").to_string();
        // Simple properties are often written as attributes.
        let mut attrs = &tag[name.len()..];
        while let Some(eq) = attrs.find('=') {
            let key = attrs[..eq].trim().to_string();
            let tail = attrs[eq + 1..].trim_start();
            let Some(q) = tail.chars().next().filter(|c| matches!(c, '"' | '\'')) else { break };
            let Some(end) = tail[1..].find(q) else { break };
            let skip = ["xmlns", "rdf:", "xml:", "x:"];
            if key.contains(':') && !skip.iter().any(|s| key.starts_with(s)) {
                push(&key, tail[1..1 + end].into());
            }
            attrs = &tail[end + 2..];
        }
        if !tag.ends_with('/') {
            stack.push(name);
        }
    }
    out
}

fn page_resources(doc: &Doc, page: ObjectId) -> (HashSet<ObjectId>, bool) {
    // Everything the page draws with, without following its notes.
    let Ok(d) = doc.page_dict(page) else { return Default::default() };
    let res = doc.resources(d);
    let mut start = vec![];
    walk_refs(&Object::Dictionary(res), &mut |r| start.push(r));
    let seen = doc.reachable(&start);
    let has_text = seen.iter().any(|id| is_type(doc, *id, b"Font"));
    (seen, has_text)
}

fn is_type(doc: &Doc, id: ObjectId, t: &[u8]) -> bool {
    doc.pdf.objects.get(&id).is_some_and(|o| match o {
        Object::Dictionary(d) => d.has_type(t),
        Object::Stream(s) => s.dict.get(b"Subtype").and_then(Object::as_name).is_ok_and(|n| n == t),
        _ => false,
    })
}

pub fn report(doc: &Doc) -> Report {
    let mut r = Report {
        info: info(doc),
        xmp: xmp_text(doc).map(|x| xmp_fields(&x)).unwrap_or_default(),
        version: doc.pdf.version.clone(),
        pages: doc.page_count(),
        protected: doc.is_protected(),
        can_edit: doc.rights.edit,
        can_copy: doc.rights.copy,
        objects: doc.pdf.objects.len(),
        ..Default::default()
    };
    if let Some(p) = r.xmp.iter().find(|f| f.name == "pdfaid:part") {
        let level = r.xmp.iter().find(|f| f.name == "pdfaid:conformance").map_or("", |f| &f.value);
        r.standard = format!("PDF/A-{}{}", p.value, level.to_lowercase());
    }
    let name = |d: &Dictionary, k: &[u8]| {
        d.get(k)
            .ok()
            .and_then(|o| doc.deref(o).as_name().ok())
            .map(|n| String::from_utf8_lossy(n).into_owned())
    };
    let string =
        |d: &Dictionary, k: &[u8]| d.get(k).ok().and_then(|o| doc.deref(o).as_str().ok()).map(text_of);
    let mut fonts: BTreeMap<(String, String), FontUse> = BTreeMap::new();
    let mut authors: BTreeSet<String> = BTreeSet::new();
    let mut pictures: HashSet<ObjectId> = HashSet::new();
    for (i, page) in doc.pages().iter().enumerate() {
        if let Ok((b, turn)) = page_box(doc, i) {
            let (w, h) = if turn % 180 == 90 { (b.height(), b.width()) } else { (b.width(), b.height()) };
            match r.sizes.iter_mut().find(|s| (s.width - w).abs() < 1.0 && (s.height - h).abs() < 1.0) {
                Some(s) => s.pages += 1,
                None => r.sizes.push(SizeUse { width: w, height: h, pages: 1 }),
            }
        }
        let (used, has_text) = page_resources(doc, *page);
        let mut here = HashSet::new();
        let mut picture = false;
        for id in &used {
            if is_type(doc, *id, b"Image") {
                pictures.insert(*id);
                picture = true;
            }
            let Some(d) = doc.pdf.objects.get(id).and_then(|o| o.as_dict().ok()) else { continue };
            if !d.has_type(b"Font") || d.has(b"CIDSystemInfo") {
                continue;
            }
            let base = name(d, b"BaseFont").unwrap_or_else(|| "Unnamed".into());
            let (subset, plain) = strip_subset(&base);
            let kind = name(d, b"Subtype").unwrap_or_default();
            let inner = doc
                .arr(d, b"DescendantFonts")
                .and_then(|a| a.first())
                .and_then(|o| doc.deref(o).as_dict().ok())
                .unwrap_or(d);
            let embedded = kind == "Type3"
                || doc
                    .dict(inner, b"FontDescriptor")
                    .is_some_and(|f| f.has(b"FontFile") || f.has(b"FontFile2") || f.has(b"FontFile3"));
            let key = (plain.clone(), kind.clone());
            let first = here.insert(key.clone());
            let e = fonts.entry(key).or_insert(FontUse {
                commercial: library::is_commercial(&plain),
                name: library::spoken_name(&plain),
                kind: if kind == "Type0" { "Unicode (CID)".into() } else { kind },
                embedded,
                subset,
                pages: 0,
            });
            e.pages += usize::from(first);
            e.embedded &= embedded;
        }
        if has_text {
            r.text_pages += 1;
        } else if picture {
            r.scanned_pages += 1;
        }
        let Ok(d) = doc.page_dict(*page) else { continue };
        for a in doc.arr(d, b"Annots").into_iter().flatten() {
            let Ok(a) = doc.deref(a).as_dict() else { continue };
            match name(a, b"Subtype").as_deref() {
                Some("Link") => r.links += 1,
                Some("Widget" | "Popup") | None => {}
                Some(_) => {
                    r.comments += 1;
                    authors.extend(string(a, b"T").filter(|s| !s.trim().is_empty()));
                }
            }
        }
    }
    r.fonts = fonts.into_values().collect();
    r.comment_authors = authors.into_iter().collect();
    r.pictures = pictures.len();
    for id in pictures {
        if let Some(Object::Stream(s)) = doc.pdf.objects.get(&id) {
            r.picture_bytes += s.content.len();
            r.photos_with_exif += usize::from(exif_at(&s.content).is_some());
        }
    }
    for o in doc.pdf.objects.values() {
        let d = match o {
            Object::Dictionary(d) => d,
            Object::Stream(s) => &s.dict,
            _ => continue,
        };
        if d.get(b"S").and_then(Object::as_name).is_ok_and(|n| n == b"JavaScript") || d.has(b"JS") {
            r.scripts += 1;
        }
        if d.has(b"EF") {
            r.attachments.extend(string(d, b"UF").or_else(|| string(d, b"F")));
        }
        if d.has(b"FT") {
            r.form_fields += 1;
            r.signed |= name(d, b"FT").as_deref() == Some("Sig") && d.has(b"V");
        }
        if d.has(b"Title") && (d.has(b"Dest") || d.has(b"A")) && d.has(b"Parent") {
            r.bookmarks += 1;
        }
        if d.has_type(b"OCG") {
            r.layers.extend(string(d, b"Name"));
        }
    }
    if let Ok(c) = doc.pdf.catalog() {
        r.tagged = doc
            .dict(c, b"MarkInfo")
            .is_some_and(|m| m.get(b"Marked").is_ok_and(|v| matches!(doc.deref(v), Object::Boolean(true))));
        r.language = string(c, b"Lang").unwrap_or_default();
    }
    if let Some(Object::String(b, _)) = doc.arr(&doc.pdf.trailer, b"ID").and_then(|a| a.first()) {
        r.file_id = b.iter().map(|b| format!("{b:02x}")).collect();
    }
    r
}

/// The part of a JPEG that holds camera data.
fn exif_at(d: &[u8]) -> Option<(usize, usize)> {
    if !d.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut i = 2;
    while i + 10 < d.len() && d[i] == 0xFF {
        let n = 2 + usize::from(u16::from_be_bytes([d[i + 2], d[i + 3]]));
        if d[i + 1] == 0xE1 {
            return Some((i, (i + n).min(d.len())));
        }
        if d[i + 1] == 0xDA {
            break;
        }
        i += n;
    }
    None
}

/// Takes out what a reader does not see but can find out.
pub fn clean(doc: &mut Doc, what: Clean) -> Result<()> {
    let ids: Vec<ObjectId> = doc.pdf.objects.keys().copied().collect();
    if what.details {
        if let Some(id) = info_id(doc) {
            doc.put(id, Dictionary::new());
        }
        for id in &ids {
            let has = doc.pdf.objects.get(id).is_some_and(|o| {
                let d = match o {
                    Object::Dictionary(d) => d,
                    Object::Stream(s) => &s.dict,
                    _ => return false,
                };
                d.has(b"Metadata") || d.has(b"PieceInfo") || d.has(b"LastModified")
            });
            if has {
                doc.edit_dict(*id, |d| {
                    for k in [b"Metadata".as_slice(), b"PieceInfo", b"LastModified"] {
                        d.remove(k);
                    }
                })?;
            }
        }
    }
    if what.comment_names {
        for page in doc.pages().to_vec() {
            let notes: Vec<ObjectId> = doc
                .arr(doc.page_dict(page)?, b"Annots")
                .into_iter()
                .flatten()
                .filter_map(id_of)
                .filter(|id| {
                    doc.pdf.get_dictionary(*id).is_ok_and(|d| {
                        !d.get(b"Subtype").and_then(Object::as_name).is_ok_and(|n| n == b"Widget")
                    })
                })
                .collect();
            for id in notes {
                doc.edit_dict(id, |d| {
                    d.remove(b"T");
                    d.remove(b"M");
                    d.remove(b"CreationDate");
                })?;
            }
        }
    }
    if what.photo_data {
        for id in &ids {
            let Some(Object::Stream(s)) = doc.pdf.objects.get(id) else { continue };
            let mut data = s.content.clone();
            let mut hit = false;
            while let Some((a, b)) = exif_at(&data) {
                data.drain(a..b);
                hit = true;
            }
            if hit {
                doc.put(*id, lopdf::Stream::new(s.dict.clone(), data));
            }
        }
    }
    if what.scripts || what.attachments {
        for id in &ids {
            let Some(o) = doc.pdf.objects.get(id) else { continue };
            let mut o = o.clone();
            let Some(d) = dict_mut(&mut o) else { continue };
            let mut hit = false;
            if what.scripts {
                hit |=
                    d.remove(b"JS").is_some() | d.remove(b"JavaScript").is_some() | d.remove(b"AA").is_some();
            }
            if what.attachments {
                hit |= d.remove(b"EF").is_some()
                    | d.remove(b"EmbeddedFiles").is_some()
                    | d.remove(b"AF").is_some();
            }
            if hit {
                doc.put(*id, o);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_round_trip() {
        for d in ["D:20250314120506+01'00'", "D:20250314120506Z", "D:20250314", "D:20250314120506-05'30'"] {
            assert_eq!(write_date(&read_date(d)).as_deref(), Some(d));
        }
        assert_eq!(write_date("2025-03-14 09:30").as_deref(), Some("D:20250314093000"));
        assert_eq!(write_date("tomorrow"), None);
        assert_eq!(write_date("2025-13-01"), None);
    }

    #[test]
    fn xmp_values() {
        let x = "<x:xmpmeta><rdf:RDF><rdf:Description pdf:Producer=\"A &amp; B\"><dc:creator><rdf:Seq><rdf:li>Ann</rdf:li><rdf:li>Bo</rdf:li></rdf:Seq></dc:creator></rdf:Description></rdf:RDF></x:xmpmeta>";
        let f = xmp_fields(x);
        assert_eq!(f[0], Field { name: "pdf:Producer".into(), value: "A & B".into() });
        assert_eq!(f[1], Field { name: "dc:creator".into(), value: "Ann; Bo".into() });
    }
}

//! Fonts found inside a PDF: what each code means, how wide it is, and which characters can be
//! typed with the letters the file actually carries.

use crate::doc::{Doc, id_of};
use hayro::hayro_syntax::Pdf;
use hayro::hayro_syntax::object::{Dict, ObjectIdentifier};
use hayro::kurbo::{Rect as KRect, Shape};
use hayro_font::{CharCode, Font, FontCache, FontGlyph, GlyphId};
use lopdf::{Object, ObjectId};
use self_cell::self_cell;
use skrifa::{FontRef, MetadataProvider};
use std::cell::OnceCell;
use std::collections::HashMap;
use std::rc::Rc;

type OptFont<'a> = Option<Font<'a>>;

self_cell!(
    struct Held {
        owner: Pdf,
        #[not_covariant]
        dependent: OptFont,
    }
);

/// A way to write one character with a font of the PDF.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Coded {
    pub code: u32,
    pub len: u8,
    /// Advance in thousandths of the font size.
    pub adv: f64,
    /// The letter is in the font program, but the font dictionary does not mention it yet.
    pub unlisted: bool,
}

pub struct PdfFont {
    held: Held,
    pub id: ObjectId,
    /// Name without the subset prefix, e.g. `Arial-BoldMT`.
    pub name: String,
    pub embedded: bool,
    pub subset: bool,
    pub type3: bool,
    pub composite: bool,
    pub bold: bool,
    pub italic: bool,
    pub serif: bool,
    pub mono: bool,
    typeable: OnceCell<HashMap<String, Coded>>,
}

impl PdfFont {
    pub fn load(doc: &Doc, id: ObjectId) -> Option<PdfFont> {
        let bytes = doc.excerpt(&[], &[id]).ok()?;
        let dict = doc.pdf.get_dictionary(id).ok()?;
        let sub = |k: &[u8]| {
            dict.get(k).ok().map(|o| doc.deref(o)).and_then(|o| o.as_name().ok()).map(<[u8]>::to_vec)
        };
        let subtype = sub(b"Subtype").unwrap_or_default();
        let composite = subtype == b"Type0";
        let inner = if composite {
            doc.arr(dict, b"DescendantFonts")
                .and_then(|a| a.first())
                .and_then(|o| doc.deref(o).as_dict().ok())
                .unwrap_or(dict)
        } else {
            dict
        };
        let raw = sub(b"BaseFont")
            .or_else(|| sub(b"Name"))
            .map(|n| String::from_utf8_lossy(&n).into_owned())
            .unwrap_or_default();
        let (subset, name) = strip_subset(&raw);
        let desc = doc.dict(inner, b"FontDescriptor");
        let type3 = subtype == b"Type3";
        let embedded = type3
            || desc.is_some_and(|d| {
                [b"FontFile".as_slice(), b"FontFile2", b"FontFile3"].iter().any(|k| d.has(k))
            });
        let flags = desc.and_then(|d| doc.int(d, b"Flags")).unwrap_or(0);
        let low = name.to_lowercase();
        let has = |w: &[&str]| w.iter().any(|w| low.contains(w));
        let held = Held::new(Pdf::new(bytes).ok()?, |pdf| {
            let id = ObjectIdentifier::new(id.0, i32::from(id.1));
            let dict = pdf.xref().get::<Dict<'_>>(id)?;
            let s = hayro::hayro_interpret::InterpreterSettings::default();
            FontCache::new().font(&dict, &s.font_resolver, &s.cmap_resolver)
        });
        if !held.with_dependent(|_, f| f.is_some()) {
            return None;
        }
        Some(PdfFont {
            held,
            id,
            embedded,
            subset,
            type3,
            composite,
            bold: has(&["bold", "black", "heavy", "semibold", "demi"])
                || flags & (1 << 18) != 0
                || tex_style(&low).0,
            italic: has(&["italic", "oblique", "slanted"]) || flags & (1 << 6) != 0 || tex_style(&low).1,
            serif: flags & 2 != 0
                || has(&["times", "serif", "roman", "georgia", "garamond", "cambria", "minion", "book"])
                    && !has(&["sans"])
                || low.starts_with("cmr")
                || low.starts_with("cmb")
                || low.starts_with("cmti"),
            mono: flags & 1 != 0 || has(&["courier", "mono", "consol", "cmtt", "typewriter"]),
            name,
            typeable: OnceCell::new(),
        })
    }

    fn with<R>(&self, f: impl FnOnce(&Font<'_>) -> R) -> R {
        self.held.with_dependent(|_, d| f(d.as_ref().unwrap()))
    }

    pub fn horizontal(&self) -> bool {
        self.with(|f| f.is_horizontal())
    }

    pub fn read(&self, s: &[u8], at: usize) -> CharCode {
        self.with(|f| f.read_code(s, at))
    }

    pub fn advance(&self, c: CharCode) -> f64 {
        self.with(|f| f.code_advance(c).x)
    }

    /// The text a code stands for. Ligatures come back as their letters.
    pub fn text(&self, c: CharCode) -> Option<String> {
        self.with(|f| {
            let u = match f.glyph(f.map_code(c), c) {
                FontGlyph::Outline(g) => g.as_unicode(),
                FontGlyph::Type3(g) => g.as_unicode(),
            }?;
            Some(plain(match u {
                hayro_cmap::BfString::Char(c) => c.to_string(),
                hayro_cmap::BfString::String(s) => s,
            }))
        })
        .filter(|s| !s.is_empty() && !s.chars().all(|c| c.is_control()))
    }

    fn ink(&self, c: CharCode) -> Option<KRect> {
        self.with(|f| match f.glyph(f.map_code(c), c) {
            FontGlyph::Outline(g) => {
                let p = g.outline();
                (!p.elements().is_empty()).then(|| p.bounding_box())
            }
            FontGlyph::Type3(_) => {
                (f.code_advance(c).x > 0.0).then_some(KRect::new(0.0, 0.0, 500.0, 500.0))
            }
        })
    }

    /// Every character this font can write in this file, without adding anything to it.
    fn typeable(&self) -> &HashMap<String, Coded> {
        self.typeable.get_or_init(|| {
            let mut map: HashMap<String, Coded> = HashMap::new();
            let codes: Box<dyn Iterator<Item = CharCode>> = if self.composite {
                Box::new((0..=0xFFFFu32).map(|v| CharCode { value: v, len: 2 }))
            } else {
                Box::new((0..=255u32).map(|v| CharCode { value: v, len: 1 }))
            };
            for c in codes {
                let Some(t) = self.text(c) else { continue };
                if map.contains_key(&t) || self.composite && self.read(&c.value.to_be_bytes()[2..], 0) != c
                {
                    continue;
                }
                let adv = self.advance(c);
                let blank = t.chars().all(char::is_whitespace);
                // Glyph 0 is the "missing" box, and a blank outline is a letter that was cut away.
                let real = !self.composite || self.with(|f| f.map_code(c)) != GlyphId::NOTDEF;
                if adv > 0.0 && real && (blank || self.ink(c).is_some()) {
                    map.insert(t, Coded { code: c.value, len: c.len, adv, unlisted: false });
                }
            }
            if self.composite && self.embedded {
                self.add_unlisted(&mut map);
            }
            map
        })
    }

    /// Some files embed the whole font but only describe the letters they use. The font's own
    /// character table then tells where the others are.
    fn add_unlisted(&self, map: &mut HashMap<String, Coded>) {
        let probe = CharCode { value: 1, len: 2 };
        let data = self.with(|f| match f.glyph(GlyphId::new(1), probe) {
            FontGlyph::Outline(g) => g.font_data(),
            FontGlyph::Type3(_) => None,
        });
        let Some(data) = data else { return };
        let Ok(font) = FontRef::new((*data.data).as_ref()) else { return };
        let size = skrifa::instance::Size::new(1000.0);
        let advances = font.glyph_metrics(size, skrifa::instance::LocationRef::default());
        for (ch, gid) in font.charmap().mappings() {
            let Some(ch) = char::from_u32(ch) else { continue };
            let g = gid.to_u32();
            let code = CharCode { value: g, len: 2 };
            let key = plain(ch.to_string());
            if g == 0 || g > 0xFFFF || key.chars().count() != 1 || map.contains_key(&key) {
                continue;
            }
            let same = self.with(|f| f.map_code(code)) == GlyphId::new(g)
                && self.read(&(g as u16).to_be_bytes(), 0) == code;
            let free = self.text(code).is_none();
            if same && free && (ch.is_whitespace() || self.ink(code).is_some()) {
                let adv = advances.advance_width(gid).unwrap_or(0.0) as f64;
                if adv > 0.0 {
                    map.insert(key, Coded { code: g, len: 2, adv, unlisted: true });
                }
            }
        }
    }

    pub fn find(&self, text: &str) -> Option<Coded> {
        self.typeable().get(text).copied()
    }

    /// Advance widths of the plain letters it has, and its x-height and capital height.
    pub fn shape(&self) -> Shape1 {
        let mut s = Shape1::default();
        for (i, ch) in PROBE.chars().enumerate() {
            if let Some(c) = self.find(ch.encode_utf8(&mut [0; 4])) {
                s.widths[i] = Some(c.adv);
            }
        }
        if self.type3 {
            return s;
        }
        let top = |set: &str| {
            set.chars().find_map(|ch| {
                let c = self.find(ch.encode_utf8(&mut [0; 4]))?;
                Some(self.ink(CharCode { value: c.code, len: c.len })?.y1)
            })
        };
        s.x_height = top("xzvwu");
        s.cap_height = top("HEITLXZ");
        s
    }
}

pub const PROBE: &str = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";

/// The measurements used to compare two fonts.
#[derive(Clone, Debug)]
pub struct Shape1 {
    pub widths: [Option<f64>; 62],
    pub x_height: Option<f64>,
    pub cap_height: Option<f64>,
}

impl Default for Shape1 {
    fn default() -> Self {
        Shape1 { widths: [None; 62], x_height: None, cap_height: None }
    }
}

fn tex_style(low: &str) -> (bool, bool) {
    let b = ["cmb", "cmssbx", "sfbx", "sfsx", "lmbx", "lmssbx"].iter().any(|p| low.starts_with(p));
    let i = ["cmti", "cmsl", "cmmi", "cmbxti", "cmssi", "sfti", "sfsl"].iter().any(|p| low.starts_with(p));
    (b, i)
}

/// `ABCDEF+Name` is how PDF marks a font with only some of its letters.
pub fn strip_subset(name: &str) -> (bool, String) {
    match name.split_once('+') {
        Some((p, rest)) if p.len() == 6 && p.bytes().all(|b| b.is_ascii_uppercase()) => {
            (true, rest.to_string())
        }
        _ => (false, name.to_string()),
    }
}

fn plain(s: String) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\u{FB00}' => out.push_str("ff"),
            '\u{FB01}' => out.push_str("fi"),
            '\u{FB02}' => out.push_str("fl"),
            '\u{FB03}' => out.push_str("ffi"),
            '\u{FB04}' => out.push_str("ffl"),
            '\u{FB05}' | '\u{FB06}' => out.push_str("st"),
            '\u{A0}' | '\t' | '\n' | '\r' => out.push(' '),
            '\u{AD}' | '\u{2010}' | '\u{2011}' => out.push('-'),
            '\u{0}' | '\u{200B}' | '\u{FEFF}' => {}
            c => out.push(c),
        }
    }
    out
}

/// Fonts already read, by object. Cleared when the font object changes.
#[derive(Default)]
pub struct FontBank {
    fonts: HashMap<ObjectId, Option<Rc<PdfFont>>>,
}

impl FontBank {
    pub fn get(&mut self, doc: &Doc, id: ObjectId) -> Option<Rc<PdfFont>> {
        self.fonts.entry(id).or_insert_with(|| PdfFont::load(doc, id).map(Rc::new)).clone()
    }

    pub fn forget(&mut self, id: ObjectId) {
        self.fonts.remove(&id);
    }

    pub fn clear(&mut self) {
        self.fonts.clear();
    }

    /// Other fonts in the file with the same name. Producers often cut one font into several pieces,
    /// and another piece may hold the letter this one lacks.
    pub fn siblings(&mut self, doc: &Doc, of: &PdfFont) -> Vec<Rc<PdfFont>> {
        if of.name.is_empty() || of.type3 {
            return vec![];
        }
        let ids: Vec<ObjectId> = doc
            .pdf
            .objects
            .iter()
            .filter(|(id, o)| {
                **id != of.id
                    && o.as_dict().is_ok_and(|d| {
                        d.has_type(b"Font")
                            && !d.has(b"CIDSystemInfo")
                            && d.get(b"BaseFont").and_then(Object::as_name).is_ok_and(|n| {
                                strip_subset(&String::from_utf8_lossy(n)).1 == of.name
                            })
                    })
            })
            .map(|(id, _)| *id)
            .collect();
        ids.into_iter().filter_map(|id| self.get(doc, id)).filter(|f| f.embedded).collect()
    }
}

/// Tells the font dictionary about letters that were in the font program all along: their widths,
/// and what they mean, so that the new text can be searched and copied.
pub fn list_codes(doc: &mut Doc, font: ObjectId, add: &[(Coded, char)]) -> crate::Result<()> {
    let dict = doc.pdf.get_dictionary(font)?.clone();
    let inner = doc.arr(&dict, b"DescendantFonts").and_then(|a| a.first()).cloned();
    if let Some(inner) = inner {
        let mut cid = doc.deref(&inner).as_dict().cloned().unwrap_or_default();
        let mut w = doc.arr(&cid, b"W").cloned().unwrap_or_default();
        for (c, _) in add {
            w.push(Object::Integer(i64::from(c.code)));
            w.push(Object::Array(vec![Object::Real(c.adv)]));
        }
        cid.set("W", Object::Array(w));
        match id_of(&inner) {
            Some(id) => doc.put(id, cid),
            None => doc.edit_dict(font, |d| {
                d.set("DescendantFonts", Object::Array(vec![Object::Dictionary(cid)]));
            })?,
        }
    }
    let map = dict.get(b"ToUnicode").ok().map(|o| doc.deref(o)).and_then(|o| o.as_stream().ok());
    if let Some(map) = map {
        let text = crate::doc::stream_data(map);
        let mut extra = format!("{} beginbfchar\n", add.len());
        for (c, ch) in add {
            extra.push_str(&format!("<{:04X}> <{}>\n", c.code, utf16_hex(*ch)));
        }
        extra.push_str("endbfchar\n");
        let at = text.windows(7).rposition(|w| w == b"endcmap").unwrap_or(text.len());
        let mut new = text[..at].to_vec();
        new.extend(extra.as_bytes());
        new.extend(&text[at..]);
        let id = doc.add_stream(lopdf::Dictionary::new(), &new);
        doc.edit_dict(font, |d| d.set("ToUnicode", Object::Reference(id)))?;
    }
    Ok(())
}

pub fn utf16_hex(c: char) -> String {
    c.encode_utf16(&mut [0; 2]).iter().map(|u| format!("{u:04X}")).collect()
}

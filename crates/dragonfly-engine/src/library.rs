//! Fonts from outside the PDF: the open font library, fonts of the computer, and files people add.
//! Used when a PDF lacks a letter, and for new text.

use crate::doc::{Doc, Result, bad};
use crate::fonts::{PROBE, PdfFont, Shape1, utf16_hex};
use crate::marks::Seg;
use lopdf::{Dictionary, Object, ObjectId};
use serde::{Deserialize, Serialize};
use skrifa::outline::OutlinePen;
use skrifa::raw::TableProvider;
use skrifa::{FontRef, MetadataProvider};
use std::collections::BTreeMap;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    /// The open font library that comes with the app.
    Library,
    /// Installed on this computer.
    System,
    /// A file the user added.
    User,
}

/// How near a stand-in is to the font of the PDF.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Match {
    /// The same typeface.
    Same,
    /// Made to have the same widths, such as Arimo for Arial.
    Twin,
    /// The nearest shape we could find.
    Close,
}

/// What we know about a font without loading it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    /// Where to fetch it, relative to the font folder. For added fonts, a made-up unique name.
    pub file: String,
    pub family: String,
    pub bold: bool,
    pub italic: bool,
    pub serif: bool,
    pub mono: bool,
    /// Widths of `PROBE` in thousandths, 0 when missing.
    pub widths: Vec<u16>,
    pub x_height: u16,
    pub cap_height: u16,
    /// Pairs of first and last code point.
    pub covers: Vec<(u32, u32)>,
    #[serde(default)]
    pub names: Vec<String>,
    #[serde(default = "library_origin")]
    pub origin: Origin,
}

fn library_origin() -> Origin {
    Origin::Library
}

impl Entry {
    pub fn has(&self, c: char) -> bool {
        let c = c as u32;
        self.covers.iter().any(|(a, b)| (*a..=*b).contains(&c))
    }
}

pub struct Face {
    pub entry: Entry,
    pub data: Vec<u8>,
    upem: f64,
}

impl Face {
    fn font(&self) -> FontRef<'_> {
        FontRef::new(&self.data).expect("checked when added")
    }

    pub fn glyph(&self, c: char) -> Option<(u16, f64)> {
        let f = self.font();
        let g = f.charmap().map(c).filter(|g| g.to_u32() != 0)?;
        let m = f.glyph_metrics(skrifa::instance::Size::unscaled(), skrifa::instance::LocationRef::default());
        Some((g.to_u32() as u16, f64::from(m.advance_width(g)?) / self.upem * 1000.0))
    }

    /// The outline of a line of text, starting at the origin, y down.
    pub fn path(&self, text: &str, size: f64) -> Vec<Seg> {
        let f = self.font();
        let outlines = f.outline_glyphs();
        let mut t = Tracer { out: vec![], k: size / self.upem, x: 0.0, last: (0.0, 0.0) };
        for c in text.chars() {
            let Some((g, w)) = self.glyph(c) else { continue };
            if let Some(o) = outlines.get(skrifa::GlyphId::new(g.into())) {
                let set = skrifa::outline::DrawSettings::unhinted(
                    skrifa::instance::Size::unscaled(),
                    skrifa::instance::LocationRef::default(),
                );
                let _ = o.draw(set, &mut t);
            }
            t.x += w * size / 1000.0;
        }
        t.out
    }
}

struct Tracer {
    out: Vec<Seg>,
    k: f64,
    x: f64,
    last: (f64, f64),
}

impl Tracer {
    fn at(&self, x: f32, y: f32) -> (f64, f64) {
        (self.x + f64::from(x) * self.k, -f64::from(y) * self.k)
    }
}

impl OutlinePen for Tracer {
    fn move_to(&mut self, x: f32, y: f32) {
        self.last = self.at(x, y);
        self.out.push(Seg::M(self.last.0, self.last.1));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.last = self.at(x, y);
        self.out.push(Seg::L(self.last.0, self.last.1));
    }
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        let (a, c, b) = (self.last, self.at(cx, cy), self.at(x, y));
        let near = |p: (f64, f64)| (p.0 + (c.0 - p.0) * 2.0 / 3.0, p.1 + (c.1 - p.1) * 2.0 / 3.0);
        let (p, q) = (near(a), near(b));
        self.out.push(Seg::C(p.0, p.1, q.0, q.1, b.0, b.1));
        self.last = b;
    }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
        let (p, q, e) = (self.at(a, b), self.at(c, d), self.at(x, y));
        self.out.push(Seg::C(p.0, p.1, q.0, q.1, e.0, e.1));
        self.last = e;
    }
    fn close(&mut self) {
        self.out.push(Seg::Z);
    }
}

#[derive(Default)]
struct Top(f32);
impl OutlinePen for Top {
    fn move_to(&mut self, _: f32, y: f32) {
        self.0 = self.0.max(y);
    }
    fn line_to(&mut self, _: f32, y: f32) {
        self.0 = self.0.max(y);
    }
    fn quad_to(&mut self, _: f32, _: f32, _: f32, y: f32) {
        self.0 = self.0.max(y);
    }
    fn curve_to(&mut self, _: f32, _: f32, _: f32, _: f32, _: f32, y: f32) {
        self.0 = self.0.max(y);
    }
    fn close(&mut self) {}
}

/// Measures a font file.
pub fn describe(data: &[u8], file: &str, origin: Origin) -> Result<Entry> {
    let Ok(f) = FontRef::new(data) else {
        return bad("This is not a TrueType or OpenType font file.");
    };
    let size = skrifa::instance::Size::unscaled();
    let loc = skrifa::instance::LocationRef::default();
    let k = 1000.0 / f64::from(f.head().map_or(1000, |h| h.units_per_em()));
    let cm = f.charmap();
    let gm = f.glyph_metrics(size, loc);
    let widths: Vec<u16> = PROBE
        .chars()
        .map(|c| {
            let w = cm.map(c).and_then(|g| gm.advance_width(g)).unwrap_or(0.0);
            (f64::from(w) * k).round() as u16
        })
        .collect();
    let outlines = f.outline_glyphs();
    let top = |c: char| {
        let mut p = Top::default();
        if let Some(o) = cm.map(c).and_then(|g| outlines.get(g)) {
            let _ = o.draw(skrifa::outline::DrawSettings::unhinted(size, loc), &mut p);
        }
        (f64::from(p.0) * k).round() as u16
    };
    let mut covers: Vec<(u32, u32)> = vec![];
    let mut all: Vec<u32> = cm.mappings().filter(|(_, g)| g.to_u32() != 0).map(|(c, _)| c).collect();
    all.sort_unstable();
    all.dedup();
    for c in all {
        match covers.last_mut() {
            Some(l) if l.1 + 1 == c => l.1 = c,
            _ => covers.push((c, c)),
        }
    }
    let text = |id| f.localized_strings(id).english_or_first().map(|s| s.chars().collect::<String>());
    use skrifa::string::StringId as S;
    let family = text(S::TYPOGRAPHIC_FAMILY_NAME).or_else(|| text(S::FAMILY_NAME)).unwrap_or_default();
    let attrs = f.attributes();
    let names: Vec<String> = [text(S::POSTSCRIPT_NAME), text(S::FULL_NAME)].into_iter().flatten().collect();
    let low = format!("{family} {}", names.join(" ")).to_lowercase();
    Ok(Entry {
        file: file.into(),
        bold: attrs.weight.value() >= 600.0,
        italic: attrs.style != skrifa::attribute::Style::Normal,
        serif: !low.contains("sans")
            && (f.os2().is_ok_and(|o| o.panose_10()[0] == 2 && (2..=10).contains(&o.panose_10()[1]))
                || low.contains("serif")),
        mono: f.post().is_ok_and(|p| p.is_fixed_pitch() != 0) || low.contains("mono"),
        family,
        widths,
        x_height: top('x'),
        cap_height: top('H'),
        covers,
        names,
        origin,
    })
}

#[derive(Default)]
pub struct Library {
    pub entries: Vec<Entry>,
    faces: BTreeMap<String, Rc<Face>>,
    added: usize,
}

pub struct Pick {
    pub entry: Entry,
    pub how: Match,
    /// Size factor that makes its letters as tall as the PDF's.
    pub scale: f64,
    /// `None` until the app has fetched the file.
    pub face: Option<Rc<Face>>,
}

impl Library {
    pub fn set_catalog(&mut self, entries: Vec<Entry>) {
        self.entries.retain(|e| e.origin != Origin::Library);
        self.entries.extend(entries);
    }

    /// Gives the bytes of a catalog font, or adds a new font.
    pub fn add(&mut self, file: Option<&str>, data: Vec<u8>, origin: Origin) -> Result<Entry> {
        let (entry, known) = match file.and_then(|f| self.entries.iter().find(|e| e.file == f)) {
            Some(e) => (e.clone(), true),
            None => {
                self.added += 1;
                (describe(&data, &format!("added:{}", self.added), origin)?, false)
            }
        };
        let upem = match FontRef::new(&data) {
            Ok(f) => f64::from(f.head().map_or(1000, |h| h.units_per_em())),
            Err(_) => return bad("This is not a TrueType or OpenType font file."),
        };
        if !known {
            self.entries.insert(0, entry.clone());
        }
        self.faces.insert(entry.file.clone(), Rc::new(Face { entry: entry.clone(), data, upem }));
        Ok(entry)
    }

    pub fn face(&self, file: &str) -> Option<Rc<Face>> {
        self.faces.get(file).cloned()
    }

    /// The best font for writing `c` next to text set in `font`.
    pub fn pick(&self, font: &PdfFont, c: char) -> Option<Pick> {
        let (family, bold, italic) = split_name(&font.name);
        let (bold, italic) = (bold || font.bold, italic || font.italic);
        let shape = font.shape();
        let mut best: Option<(f64, &Entry, Match)> = None;
        for e in self.entries.iter().filter(|e| e.has(c)) {
            let fam = squash(&e.family);
            let exact = e.names.iter().any(|n| squash(n) == squash(&font.name));
            let twin = twin_rank(&family, &fam);
            let how = if exact || fam == family {
                Match::Same
            } else if twin.is_some() {
                Match::Twin
            } else {
                Match::Close
            };
            let style =
                f64::from(u8::from(e.bold != bold)) * 60.0 + f64::from(u8::from(e.italic != italic)) * 80.0;
            let base = match how {
                Match::Same if exact => 0.0,
                Match::Same => 1.0 + style,
                Match::Twin => 5.0 + twin.unwrap_or(0) as f64 + style,
                Match::Close => {
                    20.0 + style
                        + distance(&shape, e)
                        + if e.serif != font.serif { 40.0 } else { 0.0 }
                        + if e.mono != font.mono { 120.0 } else { 0.0 }
                }
            };
            if best.is_none_or(|b| base < b.0) {
                best = Some((base, e, how));
            }
        }
        let (_, e, how) = best?;
        let scale = if how == Match::Close { fit(&shape, e, c) } else { 1.0 };
        Some(Pick { entry: e.clone(), how, scale, face: self.face(&e.file) })
    }
}

fn fit(s: &Shape1, e: &Entry, c: char) -> f64 {
    let x = s.x_height.filter(|_| e.x_height > 0).map(|h| h / f64::from(e.x_height));
    let cap = s.cap_height.filter(|_| e.cap_height > 0).map(|h| h / f64::from(e.cap_height));
    let k = if c.is_lowercase() { x.or(cap) } else { cap.or(x) };
    k.unwrap_or(1.0).clamp(0.75, 1.35)
}

/// Mean difference in letter widths, after making the two the same height.
fn distance(s: &Shape1, e: &Entry) -> f64 {
    let k = fit(s, e, 'x');
    let mut n = 0.0;
    let mut sum = 0.0;
    for (a, b) in s.widths.iter().zip(&e.widths) {
        if let Some(a) = a
            && *b > 0
        {
            sum += (a - f64::from(*b) * k).abs();
            n += 1.0;
        }
    }
    if n < 3.0 { 50.0 } else { sum / n + (k - 1.0).abs() * 40.0 }
}

pub fn squash(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Family (squashed), bold, italic from a PostScript name.
pub fn split_name(name: &str) -> (String, bool, bool) {
    let low = name.to_lowercase();
    let bold = ["bold", "black", "heavy", "demi"].iter().any(|w| low.contains(w));
    let italic = ["italic", "oblique", "slanted"].iter().any(|w| low.contains(w))
        || low.ends_with("-it")
        || low.ends_with("-bi");
    let mut fam = squash(name.split(['-', ',']).next().unwrap_or(name));
    for w in ["bolditalic", "boldoblique", "bold", "italic", "oblique", "regular", "psmt", "mt", "ps"] {
        if fam.len() > w.len() + 2 && fam.ends_with(w) {
            fam.truncate(fam.len() - w.len());
        }
    }
    (fam, bold, italic)
}

/// LaTeX fonts have short names with the design size at the end, such as CMR10 or SFRM1095.
fn tex_family(family: &str) -> Option<&'static str> {
    let stem = family.trim_end_matches(|c: char| c.is_ascii_digit());
    Some(match stem {
        "cmr" | "cmbx" | "cmb" | "cmti" | "cmbxti" | "cmsl" | "cmmi" | "sfrm" | "sfbx" | "sfti" | "sfsl"
        | "sfbi" | "cmcsc" => "cmuserif",
        "cmss" | "cmssbx" | "cmssi" | "sfss" | "sfsx" | "sfsi" | "cmssdc" => "cmusansserif",
        "cmtt" | "cmitt" | "cmsltt" | "sftt" | "sfit" | "sfst" => "cmutypewritertext",
        s if s.starts_with("lmroman") => "cmuserif",
        s if s.starts_with("lmsans") => "cmusansserif",
        s if s.starts_with("lmmono") => "cmutypewritertext",
        _ => return None,
    })
}

/// Open fonts designed to replace a commercial one, or that are the same design under another name.
fn twin_rank(family: &str, other: &str) -> Option<usize> {
    const TWINS: &[(&str, &str)] = &[
        ("arial", "arimo"),
        ("helvetica", "texgyreheros"),
        ("helvetica", "arimo"),
        ("nimbussans", "texgyreheros"),
        ("nimbussanl", "texgyreheros"),
        ("helveticacondensed", "texgyreheroscn"),
        ("liberationsans", "arimo"),
        ("timesnewroman", "tinos"),
        ("times", "texgyretermes"),
        ("times", "tinos"),
        ("timesroman", "texgyretermes"),
        ("nimbusroman", "texgyretermes"),
        ("nimbusromno9l", "texgyretermes"),
        ("liberationserif", "tinos"),
        ("couriernew", "cousine"),
        ("courier", "texgyrecursor"),
        ("courier", "cousine"),
        ("nimbusmono", "texgyrecursor"),
        ("nimbusmonl", "texgyrecursor"),
        ("palatino", "texgyrepagella"),
        ("palatinolinotype", "texgyrepagella"),
        ("urwpalladiol", "texgyrepagella"),
        ("bookman", "texgyrebonum"),
        ("itcbookman", "texgyrebonum"),
        ("bookmanoldstyle", "texgyrebonum"),
        ("newcenturyschlbk", "texgyreschola"),
        ("centuryschoolbook", "texgyreschola"),
        ("centuryschl", "texgyreschola"),
        ("avantgarde", "texgyreadventor"),
        ("itcavantgardegothic", "texgyreadventor"),
        ("centurygothic", "texgyreadventor"),
        ("urwgothicl", "texgyreadventor"),
        ("zapfchancery", "texgyrechorus"),
        ("liberationmono", "cousine"),
        ("calibri", "carlito"),
        ("cambria", "caladea"),
        ("georgia", "gelasio"),
        ("garamond", "ebgaramond"),
        ("adobegaramondpro", "ebgaramond"),
        ("baskerville", "librebaskerville"),
        ("bodoni", "bodonimoda"),
        ("sourcesanspro", "sourcesans3"),
        ("sourceserifpro", "sourceserif4"),
        ("sourcecodepro", "sourcecodepro"),
        ("futura", "jost"),
        ("bookantiqua", "texgyrepagella"),
        ("gillsans", "cabin"),
        ("comicsansms", "comicneue"),
    ];
    if let Some(t) = tex_family(family) {
        return (t == other).then_some(0);
    }
    TWINS.iter().filter(|(a, _)| *a == family).position(|(_, b)| *b == other)
}

/// `HelveticaNeue-BoldItalic` as a person would say it: `Helvetica Neue Bold Italic`.
pub fn spoken_name(ps: &str) -> String {
    let mut s = String::new();
    let mut prev = ' ';
    for c in ps.chars() {
        if matches!(c, '-' | ',' | '_') {
            s.push(' ');
            prev = ' ';
            continue;
        }
        if c.is_uppercase() && prev.is_lowercase() {
            s.push(' ');
        }
        s.push(c);
        prev = c;
    }
    let words: Vec<&str> = s
        .split_whitespace()
        .map(|w| w.strip_suffix("PSMT").or(w.strip_suffix("MT")).or(w.strip_suffix("PS")).unwrap_or(w))
        .filter(|w| {
            !w.is_empty() && *w != "Regular" && *w != "Roman"
                || ps.starts_with("TimesNewRoman") && *w == "Roman"
        })
        .collect();
    words.join(" ")
}

/// Fonts that are sold or licensed, so that we can point to them by name.
pub fn is_commercial(ps: &str) -> bool {
    const NAMES: &[&str] = &[
        "helvetica",
        "arial",
        "timesnewroman",
        "times",
        "calibri",
        "cambria",
        "candara",
        "consolas",
        "constantia",
        "corbel",
        "georgia",
        "verdana",
        "tahoma",
        "trebuchet",
        "segoe",
        "futura",
        "garamond",
        "frutiger",
        "univers",
        "avenir",
        "gillsans",
        "optima",
        "palatino",
        "bookantiqua",
        "myriad",
        "minion",
        "akzidenz",
        "gotham",
        "proximanova",
        "din",
        "rockwell",
        "bodoni",
        "didot",
        "centurygothic",
        "franklingothic",
        "couriernew",
        "aptos",
        "sfpro",
        "neuehaas",
        "impact",
        "comicsans",
        "lucida",
        "bookman",
        "avantgarde",
        "newcentury",
        "zapf",
    ];
    let f = squash(ps);
    NAMES.iter().any(|n| f.starts_with(n))
}

/// Puts the needed letters of a font into the PDF and returns the font object. `codes` tells which
/// code each letter got.
pub fn embed(doc: &mut Doc, face: &Face, chars: &[char]) -> Result<ObjectId> {
    let mut map = subsetter::GlyphRemapper::new();
    let mut rows = vec![];
    for c in chars {
        let (g, w) = face.glyph(*c).unwrap_or((0, 500.0));
        // Two characters can share a glyph; the code is then shared too.
        rows.push((map.remap(g), w, *c));
    }
    let data = subsetter::subset(&face.data, 0, &map)
        .map_err(|e| crate::Error::Bad(format!("This font cannot be added to a PDF ({e}).")))?;
    let f = face.font();
    let k = 1000.0 / face.upem;
    let m = f.metrics(skrifa::instance::Size::unscaled(), skrifa::instance::LocationRef::default());
    let ps = face.entry.names.first().cloned().unwrap_or_else(|| face.entry.family.clone());
    let ps: String = ps.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
    let seed = chars.iter().fold(7u32, |h, c| h.wrapping_mul(31).wrapping_add(*c as u32));
    let tag: String = (0..6).map(|i| (b'A' + (seed >> (i * 4)) as u8 % 26) as char).collect();
    let base = Object::Name(format!("{tag}+{ps}").into_bytes());
    let sub = FontRef::new(&data).ok();
    let cff = sub.as_ref().and_then(|s| s.table_data(skrifa::Tag::new(b"CFF ")));
    let (key, file) = match cff {
        Some(c) => {
            let d = Dictionary::from_iter([("Subtype", Object::Name(b"CIDFontType0C".to_vec()))]);
            ("FontFile3", doc.add_stream(d, c.as_bytes()))
        }
        None => {
            let d = Dictionary::from_iter([("Length1", Object::Integer(data.len() as i64))]);
            ("FontFile2", doc.add_stream(d, &data))
        }
    };
    let r = |v: f32| Object::Integer((f64::from(v) * k).round() as i64);
    let bb = m.bounds.unwrap_or_default();
    let e = &face.entry;
    let flags =
        4 | i64::from(e.mono) | i64::from(e.serif) << 1 | i64::from(e.italic) << 6 | i64::from(e.bold) << 18;
    let desc = doc.add(Dictionary::from_iter([
        ("Type", Object::Name(b"FontDescriptor".to_vec())),
        ("FontName", base.clone()),
        ("Flags", Object::Integer(flags)),
        ("FontBBox", Object::Array(vec![r(bb.x_min), r(bb.y_min), r(bb.x_max), r(bb.y_max)])),
        ("ItalicAngle", Object::Real(m.italic_angle.into())),
        ("Ascent", r(m.ascent)),
        ("Descent", r(m.descent)),
        ("CapHeight", Object::Integer(i64::from(e.cap_height))),
        ("StemV", Object::Integer(if e.bold { 140 } else { 80 })),
        (key, Object::Reference(file)),
    ]));
    let mut w = vec![];
    for (g, adv, _) in &rows {
        w.push(Object::Integer(i64::from(*g)));
        w.push(Object::Array(vec![Object::Real(*adv)]));
    }
    let info = Dictionary::from_iter([
        ("Registry", Object::string_literal("Adobe")),
        ("Ordering", Object::string_literal("Identity")),
        ("Supplement", Object::Integer(0)),
    ]);
    let mut cid = Dictionary::from_iter([
        ("Type", Object::Name(b"Font".to_vec())),
        (
            "Subtype",
            Object::Name(if cff.is_some() { b"CIDFontType0".to_vec() } else { b"CIDFontType2".to_vec() }),
        ),
        ("BaseFont", base.clone()),
        ("CIDSystemInfo", Object::Dictionary(info)),
        ("FontDescriptor", Object::Reference(desc)),
        ("DW", Object::Integer(500)),
        ("W", Object::Array(w)),
    ]);
    if cff.is_none() {
        cid.set("CIDToGIDMap", Object::Name(b"Identity".to_vec()));
    }
    let cid = doc.add(cid);
    let mut cmap = String::from(
        "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n/CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n",
    );
    for part in rows.chunks(100) {
        cmap.push_str(&format!("{} beginbfchar\n", part.len()));
        for (g, _, c) in part {
            cmap.push_str(&format!("<{g:04X}> <{}>\n", utf16_hex(*c)));
        }
        cmap.push_str("endbfchar\n");
    }
    cmap.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
    let cmap = doc.add_stream(Dictionary::new(), cmap.as_bytes());
    Ok(doc.add(Dictionary::from_iter([
        ("Type", Object::Name(b"Font".to_vec())),
        ("Subtype", Object::Name(b"Type0".to_vec())),
        ("BaseFont", base),
        ("Encoding", Object::Name(b"Identity-H".to_vec())),
        ("DescendantFonts", Object::Array(vec![Object::Reference(cid)])),
        ("ToUnicode", Object::Reference(cmap)),
    ])))
}

/// The codes `embed` gives to `chars`.
pub fn codes(face: &Face, chars: &[char]) -> Vec<u16> {
    let mut map = subsetter::GlyphRemapper::new();
    chars.iter().map(|c| map.remap(face.glyph(*c).map_or(0, |g| g.0))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(split_name("Arial-BoldMT"), ("arial".into(), true, false));
        assert_eq!(split_name("ArialMT"), ("arial".into(), false, false));
        assert_eq!(split_name("TimesNewRomanPS-BoldItalicMT"), ("timesnewroman".into(), true, true));
        assert_eq!(split_name("Calibri,Bold"), ("calibri".into(), true, false));
        assert_eq!(spoken_name("HelveticaNeue-BoldItalic"), "Helvetica Neue Bold Italic");
        assert_eq!(spoken_name("TimesNewRomanPSMT"), "Times New Roman");
        assert_eq!(spoken_name("ArialMT"), "Arial");
    }
}

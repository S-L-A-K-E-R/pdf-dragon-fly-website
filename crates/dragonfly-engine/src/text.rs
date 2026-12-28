//! Finds the text on a page: every glyph with its exact place, grouped into lines and paragraphs,
//! and tied to the operation in the file that draws it.

use crate::content::{self, Operand};
use crate::doc::{Doc, id_of};
use crate::fonts::{FontBank, PdfFont};
use crate::geom::{Mat, Rect};
use lopdf::{Dictionary, Object, ObjectId};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

/// One content stream: the page itself, or a form drawn on it.
pub struct Source {
    pub data: Vec<u8>,
    /// `None` for the page itself, else the form's object and how it was reached: the parent source
    /// and the name used there.
    pub form: Option<(ObjectId, usize, Vec<u8>)>,
    pub resources: Dictionary,
}

#[derive(Clone)]
pub struct TextState {
    pub font: Option<Rc<PdfFont>>,
    pub font_name: Vec<u8>,
    pub size: f64,
    pub tc: f64,
    pub tw: f64,
    pub tz: f64,
    pub tl: f64,
    pub rise: f64,
    pub mode: i64,
    /// The operations that set the current fill colour, as written.
    pub fill: Vec<u8>,
    pub rgb: [f64; 3],
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ShowKind {
    Plain,
    NextLine,
    NextLineSpaced,
}

/// An operation that shows text.
pub struct Show {
    pub source: usize,
    pub range: Range<usize>,
    pub kind: ShowKind,
    /// Text matrix at the first glyph, after any line move the operation itself makes.
    pub tm: Mat,
    /// Line matrix, likewise.
    pub tlm: Mat,
    /// Total movement along the line, in text space.
    pub moved: f64,
    pub ctm: Mat,
    pub st: TextState,
    pub glyphs: Range<usize>,
    /// The marked content around it that carries a replacement text, which an edit makes stale.
    pub actual_text: Option<Range<usize>>,
}

#[derive(Clone, Debug)]
pub struct Glyph {
    pub show: usize,
    pub code: u32,
    pub len: u8,
    pub text: String,
    /// Glyph advance in thousandths of the font size.
    pub w: f64,
    /// Origin in page space, without text rise.
    pub x: f64,
    pub y: f64,
    /// Position in the reading frame: along the line, and up from the frame's origin (with rise).
    pub s: f64,
    pub t: f64,
    /// Width in the reading frame, without letter spacing, and the space added after the glyph.
    pub sw: f64,
    pub extra: f64,
    /// Height of the font in page space.
    pub size: f64,
    pub angle: f64,
    pub hidden: bool,
}

impl Glyph {
    pub fn end(&self) -> f64 {
        self.s + self.sw
    }

    pub fn blank(&self) -> bool {
        self.text.chars().all(char::is_whitespace)
    }
}

#[derive(Clone, Debug)]
pub struct Line {
    pub glyphs: Vec<usize>,
    pub angle: f64,
    pub s0: f64,
    /// End of the last visible glyph.
    pub s1: f64,
    pub t: f64,
    pub size: f64,
    /// Uses space characters, not just gaps.
    pub spaced: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Align {
    Left,
    Right,
    Center,
    Justify,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Break {
    /// The line was full: a space sits between it and the next one.
    Soft,
    /// The line was full, and nothing sits between (after a hyphen or a real space).
    Join,
    Hard,
}

#[derive(Clone, Debug)]
pub struct Block {
    pub lines: Vec<usize>,
    /// How each line ends; one fewer than `lines`.
    pub breaks: Vec<Break>,
    pub align: Align,
    pub leading: f64,
    /// Reading-frame edges.
    pub left: f64,
    pub right: f64,
}

/// A picture or form placed on the page.
pub struct Placed {
    pub source: usize,
    pub range: Range<usize>,
    pub name: Vec<u8>,
    pub id: ObjectId,
    /// Matrix when it is drawn, before the form's own matrix.
    pub at: Mat,
    pub ctm: Mat,
    /// The unit square for pictures, the form's own box for forms.
    pub unit: Rect,
    pub image: bool,
    pub ours: Option<String>,
}

#[derive(Default)]
pub struct PageText {
    pub sources: Vec<Source>,
    pub shows: Vec<Show>,
    pub glyphs: Vec<Glyph>,
    pub lines: Vec<Line>,
    pub blocks: Vec<Block>,
    pub placed: Vec<Placed>,
    /// Matrix left over at the end of the page content; new content must undo it.
    pub end_ctm: Option<Mat>,
}

/// Turns page space into the frame in which a line of this angle runs left to right.
pub fn to_frame(angle: f64, x: f64, y: f64) -> (f64, f64) {
    let (sin, cos) = angle.sin_cos();
    (x * cos + y * sin, y * cos - x * sin)
}

pub fn from_frame(angle: f64, s: f64, t: f64) -> (f64, f64) {
    let (sin, cos) = angle.sin_cos();
    (s * cos - t * sin, s * sin + t * cos)
}

struct Walker<'a> {
    doc: &'a Doc,
    bank: &'a mut FontBank,
    out: PageText,
    depth: usize,
    ops_left: usize,
}

pub fn read_page(doc: &Doc, bank: &mut FontBank, page: ObjectId) -> PageText {
    let mut w =
        Walker { doc, bank, out: PageText::default(), depth: 0, ops_left: 3_000_000 };
    if let Ok(d) = doc.page_dict(page) {
        let source =
            Source { data: doc.page_content(page), form: None, resources: doc.resources(d) };
        let start = TextState {
            font: None,
            font_name: vec![],
            size: 0.0,
            tc: 0.0,
            tw: 0.0,
            tz: 1.0,
            tl: 0.0,
            rise: 0.0,
            mode: 0,
            fill: b"0 g".to_vec(),
            rgb: [0.0; 3],
        };
        let end = w.stream(source, Mat::ID, start);
        w.out.end_ctm = (!end.is_identity()).then_some(end);
    }
    let mut out = w.out;
    lines(&mut out);
    blocks(&mut out);
    out
}

impl Walker<'_> {
    fn stream(&mut self, source: Source, base: Mat, start: TextState) -> Mat {
        let ops = content::parse(&source.data);
        let si = self.out.sources.len();
        self.out.sources.push(source);
        let mut ctm = base;
        let mut st = start;
        let mut stack: Vec<(Mat, TextState)> = vec![];
        let (mut tm, mut tlm) = (Mat::ID, Mat::ID);
        let mut marks: Vec<Option<Range<usize>>> = vec![];
        let mut ours: Vec<Option<String>> = vec![];
        for op in &ops {
            if self.ops_left == 0 {
                break;
            }
            self.ops_left -= 1;
            let raw = |s: &Self| s.out.sources[si].data[op.range.clone()].to_vec();
            match op.name.as_slice() {
                b"q" => stack.push((ctm, st.clone())),
                b"Q" => {
                    if let Some(s) = stack.pop() {
                        (ctm, st) = s;
                    }
                }
                b"cm" => ctm = mat_of(&op.args).then(&ctm),
                b"BT" => (tm, tlm) = (Mat::ID, Mat::ID),
                b"Tc" => st.tc = op.arg(0),
                b"Tw" => st.tw = op.arg(0),
                b"Tz" => st.tz = op.arg(0) / 100.0,
                b"TL" => st.tl = op.arg(0),
                b"Ts" => st.rise = op.arg(0),
                b"Tr" => st.mode = op.arg(0) as i64,
                b"Tf" => {
                    if let Some(n) = op.args.first().and_then(Operand::name) {
                        st.font = self.font(si, n);
                        st.font_name = n.to_vec();
                    }
                    st.size = op.arg(1);
                }
                b"gs" => {
                    if let Some(n) = op.args.first().and_then(Operand::name) {
                        self.ext_state(si, n, &mut st);
                    }
                }
                b"g" => (st.fill, st.rgb) = (raw(self), [op.arg(0); 3]),
                b"rg" => (st.fill, st.rgb) = (raw(self), [op.arg(0), op.arg(1), op.arg(2)]),
                b"k" => {
                    let k = 1.0 - op.arg(3);
                    st.fill = raw(self);
                    st.rgb = [0, 1, 2].map(|i| (1.0 - op.arg(i)) * k);
                }
                b"cs" => (st.fill, st.rgb) = (raw(self), [0.0; 3]),
                b"sc" | b"scn" => {
                    // Keep the colour space that came before, drop an older colour.
                    let cs = content::parse(&st.fill)
                        .into_iter()
                        .find(|o| o.name == b"cs")
                        .map(|o| st.fill[o.range].to_vec());
                    let mut f = cs.unwrap_or_default();
                    if !f.is_empty() {
                        f.push(b' ');
                    }
                    f.extend(raw(self));
                    st.fill = f;
                    let n: Vec<f64> =
                        op.args.iter().filter(|a| matches!(a, Operand::Num(_))).map(Operand::num).collect();
                    st.rgb = match n.as_slice() {
                        [g] => [*g; 3],
                        [r, g, b] => [*r, *g, *b],
                        [c, m, y, k] => [c, m, y].map(|v| (1.0 - v) * (1.0 - k)),
                        _ => st.rgb,
                    };
                }
                b"Td" => {
                    tlm = Mat::translate(op.arg(0), op.arg(1)).then(&tlm);
                    tm = tlm;
                }
                b"TD" => {
                    st.tl = -op.arg(1);
                    tlm = Mat::translate(op.arg(0), op.arg(1)).then(&tlm);
                    tm = tlm;
                }
                b"Tm" => {
                    tlm = mat_of(&op.args);
                    tm = tlm;
                }
                b"T*" => {
                    tlm = Mat::translate(0.0, -st.tl).then(&tlm);
                    tm = tlm;
                }
                b"Tj" | b"TJ" | b"'" | b"\"" => {
                    let kind = match op.name.as_slice() {
                        b"'" => ShowKind::NextLine,
                        b"\"" => ShowKind::NextLineSpaced,
                        _ => ShowKind::Plain,
                    };
                    if kind == ShowKind::NextLineSpaced {
                        st.tw = op.arg(0);
                        st.tc = op.arg(1);
                    }
                    if kind != ShowKind::Plain {
                        tlm = Mat::translate(0.0, -st.tl).then(&tlm);
                        tm = tlm;
                    }
                    let Some(last) = op.args.last() else { continue };
                    let actual = marks.iter().rev().flatten().next().cloned();
                    let one;
                    let items = match last {
                        Operand::Arr(a) => a.as_slice(),
                        o => {
                            one = [o.clone()];
                            &one
                        }
                    };
                    tm = self.show(si, op.range.clone(), kind, items, tm, tlm, ctm, &st, actual);
                }
                b"BDC" | b"BMC" => {
                    let props = match op.args.get(1) {
                        Some(Operand::Dict(d)) => Some(d),
                        _ => None,
                    };
                    let has = props.is_some_and(|d| d.iter().any(|(k, _)| k == b"ActualText"));
                    marks.push(has.then(|| op.range.clone()));
                    let tag = op.args.first().and_then(Operand::name);
                    ours.push((tag == Some(b"Dragonfly")).then(|| {
                        props
                            .and_then(|d| d.iter().find(|(k, _)| k == b"Kind"))
                            .and_then(|(_, v)| v.name())
                            .map(|n| String::from_utf8_lossy(n).into_owned())
                            .unwrap_or_default()
                    }));
                }
                b"EMC" => {
                    marks.pop();
                    ours.pop();
                }
                b"Do" => {
                    if let Some(n) = op.args.first().and_then(Operand::name) {
                        let mark = ours.iter().rev().flatten().next().cloned();
                        self.place(si, op.range.clone(), n, ctm, &st, mark);
                    }
                }
                _ => {}
            }
        }
        // Unbalanced saves are closed by the end of the stream.
        stack.first().map_or(ctm, |s| s.0)
    }

    fn font(&mut self, si: usize, name: &[u8]) -> Option<Rc<PdfFont>> {
        let doc = self.doc;
        let id = {
            let fonts = doc.dict(&self.out.sources[si].resources, b"Font")?;
            id_of(fonts.get(name).ok()?)?
        };
        self.bank.get(doc, id)
    }

    fn ext_state(&mut self, si: usize, name: &[u8], st: &mut TextState) {
        let doc = self.doc;
        let found = (|| {
            let g = doc.dict(&self.out.sources[si].resources, b"ExtGState")?;
            let f = doc.arr(doc.dict(g, name)?, b"Font")?;
            Some((id_of(f.first()?)?, f64::from(doc.deref(f.get(1)?).as_float().ok()?)))
        })();
        if let Some((id, size)) = found {
            st.font = self.bank.get(doc, id);
            st.size = size;
        }
    }

    fn place(
        &mut self,
        si: usize,
        range: Range<usize>,
        name: &[u8],
        ctm: Mat,
        st: &TextState,
        ours: Option<String>,
    ) {
        let doc = self.doc;
        let Some(id) = doc
            .dict(&self.out.sources[si].resources, b"XObject")
            .and_then(|x| x.get(name).ok())
            .and_then(id_of)
        else {
            return;
        };
        let Some(Object::Stream(s)) = doc.pdf.objects.get(&id) else { return };
        let image = s.dict.get(b"Subtype").and_then(Object::as_name).is_ok_and(|n| n == b"Image");
        if image {
            let unit = Rect::new(0.0, 0.0, 1.0, 1.0);
            self.out.placed.push(Placed {
                source: si,
                range,
                name: name.to_vec(),
                id,
                at: ctm,
                ctm,
                unit,
                image,
                ours,
            });
            return;
        }
        let m = doc
            .nums(&s.dict, b"Matrix")
            .and_then(|m| <[f64; 6]>::try_from(m).ok())
            .map_or(Mat::ID, Mat)
            .then(&ctm);
        let unit = doc
            .nums(&s.dict, b"BBox")
            .filter(|b| b.len() == 4)
            .map_or(Rect::new(0.0, 0.0, 1.0, 1.0), |b| Rect::new(b[0], b[1], b[2], b[3]));
        let mine = ours.is_some();
        self.out.placed.push(Placed {
            source: si,
            range,
            name: name.to_vec(),
            id,
            at: ctm,
            ctm: m,
            unit,
            image,
            ours,
        });
        if mine || self.depth > 12 {
            return;
        }
        self.depth += 1;
        let resources = match doc.dict(&s.dict, b"Resources") {
            Some(r) => r.clone(),
            None => self.out.sources[si].resources.clone(),
        };
        let source = Source {
            data: crate::doc::stream_data(s),
            form: Some((id, si, name.to_vec())),
            resources,
        };
        self.stream(source, m, st.clone());
        self.depth -= 1;
    }

    #[allow(clippy::too_many_arguments)]
    fn show(
        &mut self,
        source: usize,
        range: Range<usize>,
        kind: ShowKind,
        items: &[Operand],
        start: Mat,
        tlm: Mat,
        ctm: Mat,
        st: &TextState,
        actual_text: Option<Range<usize>>,
    ) -> Mat {
        let Some(font) = st.font.clone() else { return start };
        if !font.horizontal() {
            return start;
        }
        let show = self.out.shows.len();
        let first = self.out.glyphs.len();
        let mut tx = 0.0;
        let linear = start.then(&ctm);
        // Direction and scale of the text on the page.
        let dir = (linear.0[0] * st.size.signum(), linear.0[1] * st.size.signum());
        let angle = dir.1.atan2(dir.0);
        let along = linear.0[0].hypot(linear.0[1]) * st.size.signum();
        let size = (linear.det().abs() / along.abs().max(1e-9)) * st.size.abs();
        for it in items {
            match it {
                Operand::Num(n) => tx -= n / 1000.0 * st.size * st.tz,
                Operand::Str(s) => {
                    let mut p = 0;
                    while p < s.len() {
                        let c = font.read(s, p);
                        p += usize::from(c.len.max(1));
                        let w = font.advance(c);
                        let own = w / 1000.0 * st.size * st.tz;
                        let space = c.len == 1 && c.value == 32;
                        let gap = (st.tc + if space { st.tw } else { 0.0 }) * st.tz;
                        let (x, y) = linear.apply(tx, 0.0);
                        let (rx, ry) = linear.apply(tx, st.rise);
                        let (sx, ty) = to_frame(angle, rx, ry);
                        self.out.glyphs.push(Glyph {
                            show,
                            code: c.value,
                            len: c.len,
                            text: font.text(c).unwrap_or_else(|| "\u{FFFD}".into()),
                            w,
                            x,
                            y,
                            s: sx,
                            t: ty,
                            sw: own * along,
                            extra: gap * along,
                            size,
                            angle,
                            hidden: st.mode == 3 || st.mode == 7,
                        });
                        tx += own + gap;
                    }
                }
                _ => {}
            }
        }
        let glyphs = first..self.out.glyphs.len();
        self.out.shows.push(Show {
            source,
            range,
            kind,
            tm: start,
            tlm,
            moved: tx,
            ctm,
            st: st.clone(),
            glyphs,
            actual_text,
        });
        Mat::translate(tx, 0.0).then(&start)
    }
}

fn mat_of(args: &[Operand]) -> Mat {
    let mut m = [0.0; 6];
    for (i, v) in m.iter_mut().enumerate() {
        *v = args.get(i).map_or(0.0, Operand::num);
    }
    Mat(m)
}

/// A gap this wide (in font sizes) with no space character still reads as a space.
pub const SPACE_GAP: f64 = 0.16;

fn lines(p: &mut PageText) {
    // First, runs of glyphs in drawing order.
    let mut runs: Vec<Line> = vec![];
    for (i, g) in p.glyphs.iter().enumerate() {
        if g.size < 0.1 || !g.s.is_finite() || !g.t.is_finite() {
            continue;
        }
        if let Some(r) = runs.last_mut() {
            let big = r.size.max(g.size);
            let small = r.size.min(g.size);
            let gap = g.s - r.s1.max(p.glyphs[*r.glyphs.last().unwrap()].end());
            let near = if g.size == r.size { 0.02 * big } else { 0.55 * big };
            // A raised or lowered small glyph belongs to the line, a new line of full size does not.
            let dt = (g.t - r.t).abs();
            // (The lowered E in the TeX logo is of full size, but it is tucked into its neighbours.)
            let level = dt <= near.max(0.05 * big)
                || dt < 0.6 * big && small < 0.85 * big && gap.abs() < 0.3 * big
                || dt < 0.3 * big && gap.abs() < 0.3 * big;
            // Where spaces are written as characters, a wide gap means another column.
            let wide = if r.spaced { 0.6 } else { 1.1 };
            if same_angle(g.angle, r.angle) && level && gap > -0.6 * big && gap < wide * big {
                r.glyphs.push(i);
                r.spaced |= g.blank();
                if !g.blank() {
                    r.s1 = r.s1.max(g.end());
                }
                if g.size > r.size && !g.blank() {
                    (r.size, r.t) = (g.size, g.t);
                }
                continue;
            }
        }
        runs.push(Line {
            glyphs: vec![i],
            angle: g.angle,
            s0: g.s,
            s1: if g.blank() { g.s } else { g.end() },
            t: g.t,
            size: g.size,
            spaced: g.blank(),
        });
    }
    // Then join runs that sit on one baseline, whatever order they were drawn in.
    runs.sort_by(|a, b| {
        a.angle.total_cmp(&b.angle).then(b.t.total_cmp(&a.t)).then(a.s0.total_cmp(&b.s0))
    });
    let mut out: Vec<Line> = vec![];
    for r in runs {
        let found = out.iter_mut().rev().take(60).find(|l| {
            let big = l.size.max(r.size);
            let small = l.size.min(r.size);
            let dt = (l.t - r.t).abs();
            let gap = (r.s0 - l.s1).max(l.s0 - r.s1);
            let level = dt < 0.04 * big || small < 0.85 * big && dt < 0.5 * big && gap.abs() < 0.25 * big;
            let wide = if l.spaced || r.spaced { 0.6 } else { 0.95 };
            same_angle(l.angle, r.angle)
                && level
                && gap > -0.3 * small
                && gap < wide * small.max(0.7 * big)
        });
        match found {
            Some(l) => {
                l.glyphs.extend(r.glyphs);
                l.spaced |= r.spaced;
                l.s0 = l.s0.min(r.s0);
                l.s1 = l.s1.max(r.s1);
                if r.size > l.size {
                    (l.size, l.t) = (r.size, r.t);
                }
            }
            None => out.push(r),
        }
    }
    for l in &mut out {
        l.glyphs.sort_by(|a, b| p.glyphs[*a].s.total_cmp(&p.glyphs[*b].s));
        while l.glyphs.first().is_some_and(|g| p.glyphs[*g].blank()) {
            l.glyphs.remove(0);
        }
        if let Some(g) = l.glyphs.first() {
            l.s0 = p.glyphs[*g].s;
        }
    }
    out.retain(|l| !l.glyphs.is_empty());
    p.lines = out;
}

pub fn same_angle(a: f64, b: f64) -> bool {
    let d = (a - b).abs();
    d < 0.01 || (d - std::f64::consts::TAU).abs() < 0.01
}

/// The font and size most of a line is set in.
fn dominant(p: &PageText, l: &Line) -> (String, f64) {
    let mut n: HashMap<(&str, i64), (usize, f64)> = HashMap::new();
    for g in &l.glyphs {
        let g = &p.glyphs[*g];
        let name = p.shows[g.show].st.font.as_ref().map_or("", |f| f.name.as_str());
        n.entry((name, (g.size * 10.0).round() as i64)).or_insert((0, g.size)).0 += 1;
    }
    n.into_iter()
        .max_by_key(|((name, s), (n, _))| (*n, *s, name.len()))
        .map(|((f, _), (_, s))| (f.to_string(), s))
        .unwrap_or_default()
}

fn has_row_mate(p: &PageText, i: usize) -> bool {
    let l = &p.lines[i];
    p.lines.iter().enumerate().any(|(k, o)| {
        k != i
            && same_angle(o.angle, l.angle)
            && (o.t - l.t).abs() < 0.1 * l.size
            && (o.s0 > l.s1 || o.s1 < l.s0)
    })
}

fn first_word_width(p: &PageText, l: &Line) -> f64 {
    let mut end = l.s0;
    for (k, g) in l.glyphs.iter().enumerate() {
        let g = &p.glyphs[*g];
        if g.blank() || k > 0 && g.s - end > SPACE_GAP * g.size {
            break;
        }
        end = g.end();
    }
    end - l.s0
}

fn blocks(p: &mut PageText) {
    let info: Vec<(String, f64)> = p.lines.iter().map(|l| dominant(p, l)).collect();
    let mut order: Vec<usize> = (0..p.lines.len()).collect();
    order.sort_by(|a, b| {
        let (a, b) = (&p.lines[*a], &p.lines[*b]);
        a.angle.total_cmp(&b.angle).then(b.t.total_cmp(&a.t)).then(a.s0.total_cmp(&b.s0))
    });
    let fonts: Vec<HashSet<ObjectId>> = p
        .lines
        .iter()
        .map(|l| l.glyphs.iter().filter_map(|g| Some(p.shows[p.glyphs[*g].show].st.font.as_ref()?.id)).collect())
        .collect();
    let mated: Vec<bool> = (0..p.lines.len()).map(|i| has_row_mate(p, i)).collect();
    let mut groups: Vec<Vec<usize>> = vec![];
    for &i in &order {
        let l = &p.lines[i];
        let (font, size) = &info[i];
        let mut best: Option<(f64, usize)> = None;
        for (gi, g) in groups.iter().enumerate().rev().take(80) {
            let prev = *g.last().unwrap();
            let q = &p.lines[prev];
            let (qf, qs) = &info[prev];
            let gap = q.t - l.t;
            if !same_angle(q.angle, l.angle) || gap <= 0.5 * size || gap > 2.1 * size {
                continue;
            }
            if (size - qs).abs() > 0.12 * size.max(*qs) {
                continue;
            }
            if g.len() > 1 {
                let lead = p.lines[g[g.len() - 2]].t - q.t;
                if (lead - gap).abs() > 0.13 * lead {
                    continue;
                }
            } else if gap > 1.75 * size {
                continue;
            }
            let left = g.iter().map(|k| p.lines[*k].s0).fold(f64::INFINITY, f64::min);
            let right = g.iter().map(|k| p.lines[*k].s1).fold(f64::NEG_INFINITY, f64::max);
            let em = *size;
            // Narrow pieces of text side by side are table cells; rows do not flow into each other.
            if mated[i] && mated[prev] && right.max(l.s1) - left.min(l.s0) < 15.0 * em {
                continue;
            }
            let full = q.s1 + first_word_width(p, l) + 0.2 * em > right.max(l.s1) - 0.1 * em;
            let same_left = (l.s0 - left).abs() < 0.3 * em
                || g.len() > 1 && (l.s0 - q.s0).abs() < 0.05 * em
                || g.len() == 1 && (q.s0 - l.s0).abs() < 4.0 * em && full;
            let centered = ((l.s0 + l.s1) - (q.s0 + q.s1)).abs() < 0.3 * em;
            let same_right = (l.s1 - q.s1).abs() < 0.1 * em;
            if !(same_left || centered || same_right && !same_left && g.len() > 1) {
                continue;
            }
            if l.s0 > right || l.s1 < left {
                continue;
            }
            // A heading over body text of the same size, or code between paragraphs.
            if font != qf && (!full || g.iter().all(|k| fonts[*k].is_disjoint(&fonts[i]))) {
                continue;
            }
            let score = gap + (l.s0 - q.s0).abs() * 0.1;
            if best.is_none_or(|b| score < b.0) {
                best = Some((score, gi));
            }
        }
        match best {
            Some((_, gi)) => groups[gi].push(i),
            None => groups.push(vec![i]),
        }
    }
    let made: Vec<Block> = groups.into_iter().map(|g| describe(p, g)).collect();
    p.blocks = made;
}

fn describe(p: &PageText, g: Vec<usize>) -> Block {
    let l = |k: usize| &p.lines[g[k]];
    let em = l(0).size;
    let left = g.iter().map(|k| p.lines[*k].s0).fold(f64::INFINITY, f64::min);
    let right = g.iter().map(|k| p.lines[*k].s1).fold(f64::NEG_INFINITY, f64::max);
    let mut breaks = vec![];
    for k in 0..g.len().saturating_sub(1) {
        let next = first_word_width(p, l(k + 1));
        // Full enough that the next word would not have fitted.
        let used = l(k).s1 - left.min(l(k).s0);
        let full = used + 0.2 * em + next > (right - left) - 0.05 * em;
        let last = &p.glyphs[*l(k).glyphs.last().unwrap()];
        breaks.push(if !full {
            Break::Hard
        } else if last.blank() || last.text.ends_with('-') {
            Break::Join
        } else {
            Break::Soft
        });
    }
    let leading = if g.len() > 1 {
        (l(0).t - l(g.len() - 1).t) / (g.len() - 1) as f64
    } else {
        em * 1.2
    };
    let align = if g.len() > 1 {
        let body = if g.len() > 2 { 1 } else { 0 };
        let spread = |f: &dyn Fn(usize) -> f64, r: Range<usize>| {
            let v: Vec<f64> = r.map(f).collect();
            v.iter().fold(f64::MIN, |a, b| a.max(*b)) - v.iter().fold(f64::MAX, |a, b| a.min(*b))
        };
        let lefts = spread(&|k| l(k).s0, body..g.len());
        // Only lines that were wrapped say something about the right edge.
        let wrapped: Vec<usize> =
            (0..breaks.len()).filter(|k| breaks[*k] != Break::Hard).collect();
        let edge = wrapped.iter().map(|k| (right - l(*k).s1).abs()).fold(0.0, f64::max);
        let rights = spread(&|k| l(k).s1, 0..g.len());
        let mids = spread(&|k| (l(k).s0 + l(k).s1) / 2.0, 0..g.len());
        if lefts < 0.3 * em {
            if wrapped.len() >= 2 && edge < 0.12 * em { Align::Justify } else { Align::Left }
        } else if rights < 0.1 * em {
            Align::Right
        } else if mids < 0.3 * em {
            Align::Center
        } else if wrapped.len() >= 2 && edge < 0.12 * em {
            Align::Justify
        } else {
            Align::Left
        }
    } else {
        lone_align(p, g[0])
    };
    Block { lines: g, breaks, align, leading, left, right }
}

/// A single line gives no hint by itself, so look at its neighbours: amounts in a column share their
/// right edge, and titles sit in the middle of the text.
fn lone_align(p: &PageText, i: usize) -> Align {
    let l = &p.lines[i];
    let em = l.size;
    let (mut lefts, mut rights, mut mids) = (0, 0, 0);
    let (mut s0, mut s1) = (l.s0, l.s1);
    for (k, o) in p.lines.iter().enumerate() {
        if k == i || !same_angle(o.angle, l.angle) {
            continue;
        }
        (s0, s1) = (s0.min(o.s0), s1.max(o.s1));
        if (o.t - l.t).abs() > 12.0 * em || (o.t - l.t).abs() < 0.3 * em {
            continue;
        }
        let same_left = (o.s0 - l.s0).abs() < 0.06 * em;
        let same_right = (o.s1 - l.s1).abs() < 0.06 * em;
        let same_mid = ((o.s0 + o.s1) - (l.s0 + l.s1)).abs() < 0.12 * em;
        lefts += i32::from(same_left);
        rights += i32::from(same_right && !same_left);
        mids += i32::from(same_mid && !same_left);
    }
    // Amounts of equal length share both edges, but it is the right one that counts.
    let amount = p.line_text(l).chars().all(|c| c.is_ascii_digit() || " .,-+$€£%()".contains(c));
    if amount && rights > 0 {
        return Align::Right;
    }
    if lefts > 0 {
        return Align::Left;
    }
    if rights > 0 && rights >= mids {
        return Align::Right;
    }
    let centered = ((l.s0 + l.s1) - (s0 + s1)).abs() < 0.6 * em && l.s0 - s0 > 2.0 * em;
    if mids > 0 || centered { Align::Center } else { Align::Left }
}

impl PageText {
    /// The text of a line, with spaces where the gaps are.
    pub fn line_text(&self, l: &Line) -> String {
        let mut out = String::new();
        let mut end: Option<f64> = None;
        for g in &l.glyphs {
            let g = &self.glyphs[*g];
            if let Some(e) = end
                && g.s - e > SPACE_GAP * g.size
                && !g.blank()
                && !out.ends_with(' ')
            {
                out.push(' ');
            }
            out.push_str(&g.text);
            end = Some(g.end());
        }
        out
    }

    pub fn block_text(&self, b: &Block) -> String {
        let mut out = String::new();
        for (k, l) in b.lines.iter().enumerate() {
            let t = self.line_text(&self.lines[*l]);
            match b.breaks.get(k) {
                Some(Break::Hard) => {
                    out.push_str(t.trim_end());
                    out.push('\n');
                }
                Some(Break::Soft) => {
                    out.push_str(&t);
                    out.push(' ');
                }
                Some(Break::Join) => out.push_str(&t),
                None => out.push_str(t.trim_end()),
            }
        }
        out
    }

    /// The area of a block in page space, with room for tall and hanging letters.
    pub fn block_corners(&self, b: &Block) -> [(f64, f64); 4] {
        let angle = self.lines[b.lines[0]].angle;
        let first = &self.lines[b.lines[0]];
        let last = &self.lines[*b.lines.last().unwrap()];
        let (top, bottom) = (first.t + 0.86 * first.size, last.t - 0.26 * last.size);
        [(b.left, top), (b.right, top), (b.right, bottom), (b.left, bottom)]
            .map(|(s, t)| from_frame(angle, s, t))
    }
}

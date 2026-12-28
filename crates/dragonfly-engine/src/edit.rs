//! Changes text that is already in a PDF.
//!
//! A paragraph is opened as a list of items: the glyphs of the file, plus whatever is typed. After each
//! change the lines that are affected are laid out again, and the drawing operations those glyphs came
//! from are rewritten. Glyphs that did not move are not touched, and new letters are drawn by the same
//! operation as their neighbours, so they inherit font, size, colour and everything else.

use crate::content::{write_name, write_str};
use crate::doc::{Doc, Error, Result, bad};
use crate::fonts::{Coded, FontBank, PdfFont, list_codes};
use crate::geom::{Mat, num, write_mat};
use crate::library::{self, Face, Library, Match, Origin};
use crate::text::{Align, Block, Break, Glyph, PageText, SPACE_GAP, ShowKind, from_frame, same_angle};
use lopdf::{Dictionary, Object, ObjectId};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

#[derive(Clone, Debug, PartialEq)]
enum Kind {
    /// A glyph of the file.
    Old(usize),
    New,
    /// A space that is only a distance in the file.
    Gap(f64),
    Soft,
    Join,
    Hard,
}

#[derive(Clone, Debug, PartialEq)]
struct Item {
    text: String,
    kind: Kind,
    /// The glyph whose look a new letter takes.
    like: usize,
}

/// Changes to the paragraph as a whole.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BlockStyle {
    pub dx: f64,
    pub dy: f64,
    pub scale: f64,
    pub color: Option<[f64; 3]>,
}

impl Default for BlockStyle {
    fn default() -> Self {
        BlockStyle { dx: 0.0, dy: 0.0, scale: 1.0, color: None }
    }
}

impl BlockStyle {
    fn is_plain(&self) -> bool {
        *self == BlockStyle::default()
    }
}

pub struct Session {
    page: ObjectId,
    pub text: Rc<PageText>,
    pub block: Block,
    items: Vec<Item>,
    first: Vec<Item>,
    /// Item range of each original line, with the break that ends it.
    old_lines: Vec<Range<usize>>,
    pub style: BlockStyle,
    real_spaces: bool,
    space: f64,
    kerns: HashMap<(ObjectId, u32, u32), f64>,
    wrap: f64,
    applied: bool,
}

/// What the user should know about a font that did not have all the letters.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct FontNote {
    /// The font of the PDF, in readable form.
    pub font: String,
    /// Its exact name in the file, for looking it up on the computer.
    pub exact: String,
    pub letters: String,
    /// The stand-in, if any.
    pub using: Option<String>,
    pub how: Option<Match>,
    pub origin: Option<Origin>,
    /// The PDF's font is sold, so an exact match needs a license.
    pub commercial: bool,
    /// A file the app must fetch before the letters can be drawn.
    pub fetch: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Layout {
    pub text: String,
    /// Caret places before each character and after the last: x, y of the baseline in page space.
    pub carets: Vec<(f64, f64)>,
    /// Which line each caret is on.
    pub rows: Vec<u32>,
    pub size: f64,
    pub angle: f64,
    pub notes: Vec<FontNote>,
    /// New lines or longer lines now touch other text.
    pub crowded: bool,
    pub changed: bool,
}

#[derive(Clone)]
enum Way {
    /// A code of the font the paragraph already uses.
    Own(Coded),
    /// Another piece of the same font elsewhere in the file.
    Sibling(Rc<PdfFont>, Coded),
    Outside { face: Rc<Face>, scale: f64, adv: f64 },
    /// Drawn as part of the ligature before it.
    Merged,
    /// Just distance.
    Space,
    Nothing,
}

struct Spot {
    item: usize,
    s: f64,
    /// Baseline of the line, plus the glyph's own shift.
    t: f64,
}

struct Row {
    items: Range<usize>,
    s0: f64,
    t: f64,
    /// Where each item starts, and the end of the last.
    at: Vec<f64>,
}

impl Session {
    pub fn open(page: ObjectId, text: Rc<PageText>, block: usize) -> Result<Session> {
        let Some(b) = text.blocks.get(block).cloned() else { return bad("That text is gone.") };
        let mut items = vec![];
        let mut old_lines = vec![];
        let mut gaps = vec![];
        let mut real_spaces = false;
        for (k, l) in b.lines.iter().enumerate() {
            let line = &text.lines[*l];
            let start = items.len();
            let mut end: Option<f64> = None;
            for gi in &line.glyphs {
                let g = &text.glyphs[*gi];
                if let Some(e) = end {
                    let gap = g.s - e;
                    let after_blank = items.last().is_some_and(|i: &Item| i.text.ends_with(' '));
                    if gap > SPACE_GAP * g.size && !g.blank() && !after_blank {
                        gaps.push(gap);
                        items.push(Item { text: " ".into(), kind: Kind::Gap(gap), like: *gi });
                    }
                }
                real_spaces |= g.blank();
                items.push(Item { text: g.text.clone(), kind: Kind::Old(*gi), like: *gi });
                end = Some(g.end());
            }
            // The distance between words, for real space characters.
            for w in line.glyphs.windows(3) {
                let [a, m, z] = [0, 1, 2].map(|i| &text.glyphs[w[i]]);
                if m.blank() && !a.blank() && !z.blank() {
                    gaps.push(z.s - a.end());
                }
            }
            let like = *line.glyphs.last().unwrap();
            if let Some(br) = b.breaks.get(k) {
                let (t, kind) = match br {
                    Break::Soft => (" ", Kind::Soft),
                    Break::Join => ("", Kind::Join),
                    Break::Hard => ("\n", Kind::Hard),
                };
                items.push(Item { text: t.into(), kind, like });
            }
            old_lines.push(start..items.len());
        }
        gaps.sort_by(f64::total_cmp);
        let em = text.lines[b.lines[0]].size;
        let g0 = &text.glyphs[items[0].like];
        let space = gaps.get(gaps.len() / 2).copied().unwrap_or_else(|| {
            let own = text.shows[g0.show].st.font.as_ref().and_then(|f| f.find(" "));
            own.map_or(0.26 * em, |c| c.adv * unit(g0))
        });
        // How far a line may run before it wraps: the paragraph's own edge, or for a lone line the
        // edge of the text on this page.
        let wrap = if b.breaks.iter().any(|k| *k != Break::Hard) {
            b.right
        } else {
            text.lines
                .iter()
                .filter(|l| same_angle(l.angle, g0.angle))
                .map(|l| l.s1)
                .fold(b.right, f64::max)
        };
        let mut s = Session {
            page,
            first: items.clone(),
            items,
            old_lines,
            block: b,
            style: BlockStyle::default(),
            real_spaces,
            space,
            kerns: learn_kerns(&text),
            wrap,
            text,
            applied: false,
        };
        s.items.shrink_to_fit();
        Ok(s)
    }

    pub fn text(&self) -> String {
        self.items.iter().map(|i| i.text.as_str()).collect()
    }

    /// Text drawn invisibly, as scanners do over a picture of the page.
    pub fn hidden(&self) -> bool {
        self.first.iter().all(|i| self.text.glyphs[i.like].hidden)
    }

    pub fn look(&self) -> (Option<Rc<PdfFont>>, f64, [f64; 3]) {
        let g = &self.text.glyphs[self.first[0].like];
        let st = &self.text.shows[g.show].st;
        (st.font.clone(), g.size, st.rgb)
    }

    /// Changes the text to `new`, treating it as one replacement in the middle.
    pub fn set_text(&mut self, new: &str) {
        let old: Vec<char> = self.text().chars().collect();
        let new: Vec<char> = new.replace("\r\n", "\n").replace('\t', " ").chars().collect();
        if old == new {
            return;
        }
        let pre = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
        let post = old[pre..]
            .iter()
            .rev()
            .zip(new[pre..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        self.splice(pre, old.len() - post, &new[pre..new.len() - post]);
    }

    fn splice(&mut self, from: usize, to: usize, add: &[char]) {
        let mut out: Vec<Item> = vec![];
        let mut tail: Vec<Item> = vec![];
        let mut gone: Option<Item> = None;
        let mut at = 0;
        for it in self.items.drain(..) {
            let n = it.text.chars().count();
            let (a, b) = (at, at + n);
            at = b;
            if n == 0 {
                // A silent break right at the edit goes with the text before it.
                if a > from && a < to {
                    continue;
                }
                if a <= from && tail.is_empty() && gone.is_none() { out.push(it) } else { tail.push(it) }
            } else if b <= from {
                out.push(it);
            } else if a >= to {
                tail.push(it);
            } else {
                // Cut, maybe in the middle of a ligature: the letters left over become new ones.
                for (k, c) in it.text.chars().enumerate() {
                    let new = Item { text: c.into(), kind: Kind::New, like: it.like };
                    if a + k < from {
                        out.push(new);
                    } else if a + k >= to {
                        tail.push(new);
                    }
                }
                if gone.as_ref().is_none_or(|g: &Item| g.text.trim().is_empty()) {
                    gone = Some(it);
                }
            }
        }
        let solid = |i: &&Item| !i.text.trim().is_empty();
        let like = gone
            .filter(|g| !g.text.trim().is_empty())
            .or_else(|| out.last().filter(solid).cloned())
            .or_else(|| tail.first().filter(solid).cloned())
            .or_else(|| out.iter().rev().find(solid).cloned())
            .or_else(|| tail.iter().find(solid).cloned())
            .map_or(self.first[0].like, |i| i.like);
        for c in add {
            let kind = match c {
                '\n' => Kind::Hard,
                ' ' if !self.real_spaces => Kind::Gap(self.space),
                _ => Kind::New,
            };
            out.push(Item { text: (*c).into(), kind, like });
        }
        out.extend(tail);
        self.items = out;
    }

    fn glyph(&self, i: &Item) -> &Glyph {
        &self.text.glyphs[i.like]
    }

    fn font_of(&self, i: &Item) -> Rc<PdfFont> {
        self.text.shows[self.glyph(i).show].st.font.clone().unwrap()
    }

    /// Decides how each new letter will be drawn.
    fn ways(&self, doc: &Doc, bank: &mut FontBank, lib: &Library) -> (Vec<Way>, Vec<FontNote>) {
        let mut ways = vec![Way::Nothing; self.items.len()];
        let mut notes: Vec<FontNote> = vec![];
        let mut i = 0;
        while i < self.items.len() {
            let it = &self.items[i];
            match it.kind {
                Kind::New => {}
                Kind::Old(_) => {
                    i += 1;
                    continue;
                }
                _ => {
                    ways[i] = Way::Space;
                    i += 1;
                    continue;
                }
            }
            let font = self.font_of(it);
            // Use the ligatures this text already uses.
            let lig = ["ffi", "ffl", "fi", "fl", "ff"].iter().find(|l| {
                let n = l.len();
                self.items.get(i..i + n).is_some_and(|w| {
                    w.iter().zip(l.chars()).all(|(x, c)| {
                        x.kind == Kind::New && x.text.chars().eq([c]) && self.font_of(x).id == font.id
                    })
                }) && self.uses(&font, l)
            });
            if let Some(l) = lig
                && let Some(c) = font.find(l)
            {
                ways[i] = Way::Own(c);
                for w in &mut ways[i + 1..i + l.len()] {
                    *w = Way::Merged;
                }
                i += l.len();
                continue;
            }
            let ch = it.text.chars().next().unwrap_or(' ');
            ways[i] = if let Some(c) = font.find(&it.text) {
                Way::Own(c)
            } else if ch == ' ' {
                Way::Space
            } else if let Some((f, c)) = bank
                .siblings(doc, &font)
                .into_iter()
                .find_map(|f| f.find(&it.text).filter(|c| !c.unlisted).map(|c| (f, c)))
            {
                Way::Sibling(f, c)
            } else {
                let pick = lib.pick(&font, ch);
                let (way, note) = match pick {
                    Some(p) => {
                        let note = FontNote {
                            font: library::spoken_name(&font.name),
                            exact: font.name.clone(),
                            letters: ch.into(),
                            using: Some(p.entry.family.clone()),
                            how: Some(p.how),
                            origin: Some(p.entry.origin),
                            commercial: library::is_commercial(&font.name),
                            fetch: p.face.is_none().then(|| p.entry.file.clone()),
                        };
                        let way = match p.face {
                            Some(face) => {
                                let adv = face.glyph(ch).map_or(500.0, |g| g.1) * p.scale;
                                Way::Outside { face, scale: p.scale, adv }
                            }
                            None => Way::Nothing,
                        };
                        (way, note)
                    }
                    None => (
                        Way::Nothing,
                        FontNote {
                            font: library::spoken_name(&font.name),
                            exact: font.name.clone(),
                            letters: ch.into(),
                            using: None,
                            how: None,
                            origin: None,
                            commercial: library::is_commercial(&font.name),
                            fetch: None,
                        },
                    ),
                };
                match notes.iter_mut().find(|n| n.font == note.font && n.using == note.using) {
                    Some(n) => {
                        if !n.letters.contains(ch) {
                            n.letters.push(ch);
                        }
                    }
                    None => notes.push(note),
                }
                way
            };
            i += 1;
        }
        (ways, notes)
    }

    fn uses(&self, font: &PdfFont, lig: &str) -> bool {
        self.text.glyphs.iter().any(|g| {
            g.text == lig && self.text.shows[g.show].st.font.as_ref().is_some_and(|f| f.id == font.id)
        })
    }

    /// Width of an item, and the letter spacing after it.
    fn width(&self, i: usize, ways: &[Way]) -> f64 {
        let it = &self.items[i];
        let g = self.glyph(it);
        match &it.kind {
            Kind::Old(_) => g.sw + g.extra,
            Kind::Gap(w) => *w,
            Kind::Soft => self.space,
            Kind::Join | Kind::Hard => 0.0,
            Kind::New => match &ways[i] {
                _ if it.text == " " => self.space,
                Way::Own(c) | Way::Sibling(_, c) => c.adv * unit(g) + letter_space(g, &self.text),
                Way::Outside { adv, .. } => adv * unit(g) + letter_space(g, &self.text),
                Way::Merged => 0.0,
                Way::Space => self.space,
                Way::Nothing => 0.5 * g.size,
            },
        }
    }

    fn code_of(&self, i: usize, ways: &[Way]) -> Option<(ObjectId, u32)> {
        let it = &self.items[i];
        match (&it.kind, &ways[i]) {
            (Kind::Old(g), _) => Some((self.font_of(it).id, self.text.glyphs[*g].code)),
            (Kind::New, Way::Own(c)) => Some((self.font_of(it).id, c.code)),
            _ => None,
        }
    }

    /// Distance from the start of item `i` to the start of item `i + 1`.
    fn step(&self, i: usize, ways: &[Way]) -> f64 {
        let (Some(a), Some(b)) = (self.items.get(i), self.items.get(i + 1)) else {
            return self.width(i, ways);
        };
        if let (Kind::Old(x), Kind::Old(y)) = (&a.kind, &b.kind) {
            let (x, y) = (&self.text.glyphs[*x], &self.text.glyphs[*y]);
            let were_next = self.next_old(a.like) == Some(b.like);
            if were_next && !x.blank() && !y.blank() {
                return y.s - x.s;
            }
        }
        let kern = match (self.code_of(i, ways), self.code_of(i + 1, ways)) {
            (Some((f, x)), Some((g, y))) if f == g => {
                self.kerns.get(&(f, x, y)).copied().unwrap_or(0.0) * unit(self.glyph(a))
            }
            _ => 0.0,
        };
        self.width(i, ways) + kern
    }

    fn next_old(&self, g: usize) -> Option<usize> {
        self.block.lines.iter().find_map(|l| {
            let gl = &self.text.lines[*l].glyphs;
            gl.iter().position(|x| *x == g).map(|p| gl.get(p + 1).copied())
        })?
    }

    fn spacer(&self, i: usize) -> bool {
        let it = &self.items[i];
        matches!(it.kind, Kind::Gap(_) | Kind::Soft) || it.text == " "
    }

    /// May the line end after item `i`?
    fn can_break(&self, i: usize) -> bool {
        self.spacer(i)
            || self.items[i].kind == Kind::Join
                && i > 0
                && (self.items[i - 1].text.ends_with('-') || self.items[i - 1].text.ends_with(' '))
    }

    fn row_t(&self, n: usize) -> f64 {
        let lines = &self.block.lines;
        match lines.get(n) {
            Some(l) => self.text.lines[*l].t,
            None => {
                let last = self.text.lines[*lines.last().unwrap()].t;
                last - self.block.leading * (n + 1 - lines.len()) as f64
            }
        }
    }

    fn rows(&self, ways: &[Way]) -> Vec<Row> {
        let n = self.items.len();
        let old_line = |k: usize| &self.text.lines[self.block.lines[k]];
        let em = old_line(0).size;
        let justify = self.block.align == Align::Justify;
        let mut rows: Vec<Row> = vec![];
        let mut i = 0;
        let mut fresh = true; // at the start of a paragraph
        loop {
            let t = self.row_t(rows.len());
            // An original line that is still complete stays exactly as it was.
            if let Some(k) = self.old_lines.iter().enumerate().position(|(k, r)| {
                let len = r.len();
                // The last one has no break of its own, so words added to its end belong to it.
                let whole = k + 1 < self.old_lines.len() || i + len == n;
                whole && len > 0 && self.items.get(i..i + len) == Some(&self.first[r.clone()])
            }) {
                let r = &self.old_lines[k];
                let l = old_line(k);
                let mut at: Vec<f64> = vec![];
                let mut end = l.s0;
                for it in &self.items[i..i + r.len()] {
                    if let Kind::Old(g) = it.kind {
                        at.push(self.text.glyphs[g].s);
                        end = self.text.glyphs[g].end();
                    } else {
                        at.push(end);
                    }
                }
                at.push(end);
                rows.push(Row { items: i..i + r.len(), s0: l.s0, t, at });
                i += r.len();
                fresh = self.items[i - 1].kind == Kind::Hard;
                if i >= n && !fresh {
                    break;
                }
                if i >= n {
                    // Ends with a line break: an empty last line for the caret.
                    let s0 = self.start(i, rows.len(), true);
                    rows.push(Row { items: n..n, s0, t: self.row_t(rows.len()), at: vec![s0] });
                    break;
                }
                continue;
            }
            let s0 = self.start(i, rows.len(), fresh);
            let limit = (self.wrap - s0).max(2.0 * em);
            // Take words while they fit.
            let (mut j, mut x, mut ended) = (i, 0.0, false);
            let mut spaces = 0;
            let mut good: Option<(usize, f64)> = None; // break after this item, visible width there
            let mut ink = 0.0;
            while j < n {
                if self.items[j].kind == Kind::Hard {
                    j += 1;
                    ended = true;
                    break;
                }
                if self.spacer(j) {
                    spaces += 1;
                } else if self.items[j].kind != Kind::Join {
                    ink = x + self.width(j, ways) - self.trail(j);
                    let slack = if justify { 0.2 * self.space * f64::from(spaces) } else { 0.0 };
                    if ink > limit + slack + 0.03 * em
                        && let Some((g, w)) = good
                    {
                        j = g + 1;
                        let _ = w;
                        break;
                    }
                }
                x += if self.soft_hyphen(j) { 0.0 } else { self.step(j, ways) };
                if self.can_break(j) {
                    good = Some((j, ink));
                }
                j += 1;
            }
            if j >= n {
                ended = true;
            }
            let row = i..j;
            // Place them.
            let last_ink = row.clone().rev().find(|k| {
                !self.spacer(*k) && !matches!(self.items[*k].kind, Kind::Join | Kind::Hard)
            });
            let inner: Vec<usize> =
                row.clone().filter(|k| self.spacer(*k) && last_ink.is_some_and(|l| *k < l)).collect();
            let mut natural: f64 = 0.0;
            if let Some(l) = last_ink {
                natural = (i..l).map(|k| self.lay_step(k, j, ways, justify)).sum::<f64>()
                    + self.width(l, ways)
                    - self.trail(l);
            }
            let stretch = if justify && !inner.is_empty() && (!ended || natural > limit) {
                (limit - natural) / inner.len() as f64
            } else {
                0.0
            };
            let total = natural + stretch * inner.len() as f64;
            let begin = match self.block.align {
                Align::Right => self.edge(rows.len()).1 - total,
                Align::Center => {
                    let (a, b) = self.edge(rows.len());
                    (a + b - total) / 2.0
                }
                _ => s0,
            };
            let mut at = vec![];
            let mut x = begin;
            for k in row.clone() {
                at.push(x);
                x += self.lay_step(k, j, ways, justify);
                if inner.contains(&k) {
                    x += stretch;
                }
            }
            at.push(x);
            rows.push(Row { items: row.clone(), s0: begin, t, at });
            i = j;
            fresh = ended;
            if i >= n {
                if row.end > row.start && self.items[row.end - 1].kind == Kind::Hard {
                    let s0 = self.start(i, rows.len(), true);
                    rows.push(Row { items: n..n, s0, t: self.row_t(rows.len()), at: vec![s0] });
                }
                break;
            }
        }
        rows
    }

    fn trail(&self, i: usize) -> f64 {
        letter_space(self.glyph(&self.items[i]), &self.text)
    }

    /// A hyphen that only marked where a word was broken over two lines. It goes away when the word
    /// is whole again. Files without justified text rarely break words, so there it is a real hyphen.
    fn soft_hyphen(&self, i: usize) -> bool {
        let lower = |k: usize| {
            self.items.get(k).and_then(|x| x.text.chars().next()).is_some_and(char::is_lowercase)
        };
        self.block.align == Align::Justify
            && self.items[i].text == "-"
            && matches!(self.items[i].kind, Kind::Old(_))
            && self.items.get(i + 1).is_some_and(|x| x.kind == Kind::Join)
            && i > 0
            && lower(i - 1)
            && lower(i + 2)
    }

    fn lay_step(&self, k: usize, row_end: usize, ways: &[Way], justify: bool) -> f64 {
        if self.soft_hyphen(k) && row_end > k + 2 {
            0.0
        } else if justify && self.spacer(k) { self.space } else { self.step(k, ways) }
    }

    fn edge(&self, row: usize) -> (f64, f64) {
        let l = &self.block.lines;
        let l = &self.text.lines[l[row.min(l.len() - 1)]];
        (l.s0, l.s1)
    }

    fn start(&self, i: usize, row: usize, fresh: bool) -> f64 {
        let lines = &self.block.lines;
        let s0 = |k: usize| self.text.lines[lines[k.min(lines.len() - 1)]].s0;
        if fresh {
            // The line this paragraph started on in the file, if its beginning is still there.
            let near = self.items[i.min(self.items.len() - 1)..].iter().take(12).find_map(|it| {
                self.old_lines.iter().position(|r| self.first[r.clone()].iter().any(|o| o.like == it.like))
            });
            return s0(near.unwrap_or(row));
        }
        // Continuation lines share the body edge, which an indented first line does not show.
        let body = self.old_lines.iter().enumerate().skip(1).find(|(k, _)| {
            self.block.breaks[k - 1] != Break::Hard
        });
        body.map_or(s0(row), |(k, _)| s0(k))
    }

    /// Lays the text out and writes it into the document. Call `revert` before calling again.
    pub fn apply(
        &mut self,
        doc: &mut Doc,
        bank: &mut FontBank,
        lib: &Library,
    ) -> Result<Layout> {
        let (ways, notes) = self.ways(doc, bank, lib);
        let rows = self.rows(&ways);
        let changed = self.items != self.first || !self.style.is_plain();
        let layout = self.report(&rows, &ways, notes, changed);
        if changed {
            self.write(doc, &rows, &ways)?;
        }
        self.applied = changed;
        Ok(layout)
    }

    pub fn is_applied(&self) -> bool {
        self.applied
    }

    /// Reading frame to page space, with the paragraph's move and scale.
    fn out(&self, s: f64, t: f64) -> (f64, f64) {
        let l = &self.text.lines[self.block.lines[0]];
        let k = self.style.scale;
        let s = self.block.left + (s - self.block.left) * k;
        let t = l.t + (t - l.t) * k;
        let (x, y) = from_frame(l.angle, s, t);
        (x + self.style.dx, y + self.style.dy)
    }

    fn report(&self, rows: &[Row], ways: &[Way], notes: Vec<FontNote>, changed: bool) -> Layout {
        let mut out = Layout { notes, changed, text: self.text(), ..Default::default() };
        let l0 = &self.text.lines[self.block.lines[0]];
        out.size = l0.size * self.style.scale;
        out.angle = l0.angle;
        for (n, r) in rows.iter().enumerate() {
            for (k, i) in r.items.clone().enumerate() {
                let chars = self.items[i].text.chars().count();
                // Letters inside a ligature share its width.
                let mut span = chars.max(1);
                if self.items[i].kind == Kind::New {
                    span += ways[i + 1..].iter().take_while(|w| matches!(w, Way::Merged)).count();
                }
                let (a, b) = (r.at[k], r.at[k + 1]);
                let (a, part) = if matches!(ways[i], Way::Merged) {
                    let back = (0..i).rev().take_while(|j| matches!(ways[j + 1], Way::Merged)).count();
                    let whole = back + ways[i..].iter().take_while(|w| matches!(w, Way::Merged)).count();
                    let s = r.at[k - back.min(k)];
                    let e = r.at[k + 1];
                    (s + (e - s) * back as f64 / whole as f64, 0.0)
                } else {
                    (a, (b - a) / span as f64)
                };
                for c in 0..chars {
                    out.carets.push(self.out(a + part * c as f64, r.t));
                    out.rows.push(n as u32);
                }
            }
        }
        let last = rows.last().unwrap();
        out.carets.push(self.out(*last.at.last().unwrap(), last.t));
        out.rows.push(rows.len() as u32 - 1);
        out.crowded = changed && self.crowded(rows);
        out
    }

    fn crowded(&self, rows: &[Row]) -> bool {
        let em = self.text.lines[self.block.lines[0]].size;
        let mine: HashSet<usize> = self.block.lines.iter().copied().collect();
        let angle = self.text.lines[self.block.lines[0]].angle;
        rows.iter().enumerate().any(|(n, r)| {
            let (a, b) = (r.s0, *r.at.last().unwrap());
            let old = self.block.lines.get(n).map(|l| &self.text.lines[*l]);
            let grew = old.is_none_or(|o| a < o.s0 - 0.5 || b > o.s1 + 0.6 * em);
            grew && self.text.lines.iter().enumerate().any(|(k, l)| {
                !mine.contains(&k)
                    && same_angle(l.angle, angle)
                    && (l.t - r.t).abs() < 0.7 * em.max(l.size)
                    && l.s0 < b - 0.1 * em
                    && l.s1 > a + 0.1 * em
            })
        })
    }

    fn write(&self, doc: &mut Doc, rows: &[Row], ways: &[Way]) -> Result<()> {
        let p = &*self.text;
        let mut spots: Vec<Spot> = vec![];
        for r in rows {
            for (k, i) in r.items.clone().enumerate() {
                let it = &self.items[i];
                let draws = match (&it.kind, &ways[i]) {
                    (Kind::Old(_), _) => true,
                    (Kind::New, Way::Merged | Way::Nothing) => false,
                    (Kind::New, Way::Space) => false,
                    (Kind::New, _) => true,
                    _ => false,
                };
                if !draws {
                    continue;
                }
                if self.soft_hyphen(i) && r.items.end > i + 2 {
                    continue;
                }
                let g = self.glyph(it);
                let base = self.line_of(it.like).map_or(g.t, |l| p.lines[l].t);
                spots.push(Spot { item: i, s: r.at[k], t: r.t + (g.t - base) });
            }
        }
        // Group by the operation that draws them.
        let mut by_show: BTreeMap<usize, Vec<&Spot>> = BTreeMap::new();
        let mine: HashSet<usize> =
            self.block.lines.iter().flat_map(|l| p.lines[*l].glyphs.iter().copied()).collect();
        for g in &mine {
            by_show.entry(p.glyphs[*g].show).or_default();
        }
        for s in &spots {
            by_show.entry(self.glyph(&self.items[s.item]).show).or_default().push(s);
        }

        // Fonts that have to be added.
        let mut faces: BTreeMap<String, (Rc<Face>, Vec<char>)> = BTreeMap::new();
        let mut unlisted: BTreeMap<ObjectId, Vec<(Coded, char)>> = BTreeMap::new();
        for s in &spots {
            let it = &self.items[s.item];
            let Kind::New = it.kind else { continue };
            let ch = it.text.chars().next().unwrap();
            match &ways[s.item] {
                Way::Outside { face, .. } => {
                    let e = faces
                        .entry(face.entry.file.clone())
                        .or_insert_with(|| (face.clone(), vec![]));
                    if !e.1.contains(&ch) {
                        e.1.push(ch);
                    }
                }
                Way::Own(c) if c.unlisted => {
                    let v = unlisted.entry(self.font_of(it).id).or_default();
                    if !v.iter().any(|x| x.0.code == c.code) {
                        v.push((*c, ch));
                    }
                }
                _ => {}
            }
        }
        for (font, add) in &unlisted {
            list_codes(doc, *font, add)?;
        }
        let mut embedded: HashMap<String, (ObjectId, HashMap<char, u16>)> = HashMap::new();
        for (file, (face, chars)) in &faces {
            let id = library::embed(doc, face, chars)?;
            let codes = library::codes(face, chars);
            embedded.insert(file.clone(), (id, chars.iter().copied().zip(codes).collect()));
        }

        let mut res: Vec<Option<Dictionary>> = vec![None; p.sources.len()];
        let mut cuts: Vec<Vec<(Range<usize>, Vec<u8>)>> = vec![vec![]; p.sources.len()];
        for (si, list) in &by_show {
            let show = &p.shows[*si];
            let still = self.style.is_plain()
                && show.glyphs.clone().filter(|g| mine.contains(g)).count() == list.len()
                && list.iter().all(|s| match self.items[s.item].kind {
                    Kind::Old(g) => {
                        (p.glyphs[g].s - s.s).abs() < 1e-6 && (p.glyphs[g].t - s.t).abs() < 1e-6
                    }
                    _ => false,
                });
            if still {
                continue;
            }
            let bytes = self.rewrite(doc, *si, list, &mine, ways, &embedded, &mut res)?;
            cuts[show.source].push((show.range.clone(), bytes));
            // A stored replacement text would now be wrong.
            if let Some(r) = &show.actual_text
                && !cuts[show.source].iter().any(|c| c.0 == *r)
            {
                cuts[show.source].push((r.clone(), b"/Span BMC".to_vec()));
            }
        }
        store(doc, self.page, p, cuts, res)
    }

    fn line_of(&self, g: usize) -> Option<usize> {
        self.block.lines.iter().copied().find(|l| self.text.lines[*l].glyphs.contains(&g))
    }

    #[allow(clippy::too_many_arguments)]
    fn rewrite(
        &self,
        doc: &Doc,
        si: usize,
        list: &[&Spot],
        mine: &HashSet<usize>,
        ways: &[Way],
        embedded: &HashMap<String, (ObjectId, HashMap<char, u16>)>,
        res: &mut [Option<Dictionary>],
    ) -> Result<Vec<u8>> {
        let p = &*self.text;
        let show = &p.shows[si];
        let st = &show.st;
        let to_text = show
            .tm
            .then(&show.ctm)
            .inverse()
            .ok_or(Error::Bad("This text is drawn in a way that cannot be edited.".into()))?;
        let mut o: Vec<u8> = vec![];
        match show.kind {
            ShowKind::Plain => {}
            ShowKind::NextLine => o.extend(b"T* "),
            ShowKind::NextLineSpaced => {
                num(&mut o, st.tw, 5);
                o.extend(b" Tw ");
                num(&mut o, st.tc, 5);
                o.extend(b" Tc T* ");
            }
        }
        let k = self.style.scale;
        if let Some(c) = self.style.color {
            for v in c {
                num(&mut o, v, 4);
                o.push(b' ');
            }
            o.extend(b"rg ");
        }

        struct Pen {
            /// Position in text space, relative to the matrix the operation started with.
            x: f64,
            y: f64,
            moved: bool,
            font: Vec<u8>,
            size: f64,
            open: bool,
            run: Vec<u8>,
        }
        let mut pen = Pen {
            x: 0.0,
            y: 0.0,
            moved: false,
            font: st.font_name.clone(),
            size: st.size,
            open: false,
            run: vec![],
        };
        fn flush_run(o: &mut Vec<u8>, pen: &mut Pen) {
            if !pen.run.is_empty() {
                let r = std::mem::take(&mut pen.run);
                write_str(o, &r);
            }
        }
        fn close(o: &mut Vec<u8>, pen: &mut Pen) {
            flush_run(o, pen);
            if pen.open {
                o.extend(b"] TJ ");
                pen.open = false;
            }
        }
        let draw = |o: &mut Vec<u8>,
                        pen: &mut Pen,
                        (lx, ly): (f64, f64),
                        font: &[u8],
                        size: f64,
                        code: u32,
                        len: u8,
                        w: f64| {
            if font != pen.font || (size - pen.size).abs() > 1e-9 {
                close(o, pen);
                write_name(o, font);
                o.push(b' ');
                num(o, size, 5);
                o.extend(b" Tf ");
                pen.font = font.to_vec();
                pen.size = size;
            }
            let per = size * st.tz / 1000.0;
            let em = (st.size * st.tz).abs().max(1e-9);
            if (ly - pen.y).abs() > 1e-4 * st.size.abs() || (lx - pen.x) * per.signum() < -2.0 * em {
                close(o, pen);
                write_mat(o, &Mat::translate(lx, ly).then(&show.tm));
                o.extend(b"Tm ");
                (pen.x, pen.y, pen.moved) = (lx, ly, true);
            }
            let adj = -(lx - pen.x) / per;
            if !pen.open {
                o.push(b'[');
                pen.open = true;
            }
            if adj.abs() >= 0.05 {
                flush_run(o, pen);
                let adj = (adj * 1000.0).round() / 1000.0;
                num(o, adj, 3);
                pen.x -= adj * per;
            }
            pen.run.extend(&code.to_be_bytes()[4 - usize::from(len)..]);
            let space = if len == 1 && code == 32 { st.tw } else { 0.0 };
            pen.x += w * per + (st.tc + space) * st.tz;
        };

        let mut placed = false;
        let mut place_mine = |o: &mut Vec<u8>, pen: &mut Pen| -> Result<()> {
            for s in list {
                let it = &self.items[s.item];
                let g = self.glyph(it);
                // From the reading frame back to the page, leaving out the rise the file adds itself.
                let (gx, gy) = from_frame(g.angle, g.s, g.t);
                let (x, y) = self.out(s.s, s.t);
                let rise = Mat([1.0, 0.0, 0.0, 1.0, (g.x - gx) * k, (g.y - gy) * k]);
                let (x, y) = rise.apply(x, y);
                let at = to_text.apply(x, y);
                let ch = it.text.chars().next().unwrap_or(' ');
                match (&it.kind, &ways[s.item]) {
                    (Kind::Old(_), _) => {
                        draw(o, pen, at, &st.font_name, st.size * k, g.code, g.len, g.w);
                    }
                    (Kind::New, Way::Own(c)) => {
                        draw(o, pen, at, &st.font_name, st.size * k, c.code, c.len, c.adv);
                    }
                    (Kind::New, Way::Sibling(f, c)) => {
                        let name = font_name(doc, p, show.source, res, f.id);
                        draw(o, pen, at, &name, st.size * k, c.code, c.len, c.adv);
                    }
                    (Kind::New, Way::Outside { face, scale, adv }) => {
                        let (id, codes) = &embedded[&face.entry.file];
                        let name = font_name(doc, p, show.source, res, *id);
                        let code = u32::from(codes[&ch]);
                        draw(o, pen, at, &name, st.size * k * scale, code, 2, adv / scale);
                    }
                    _ => {}
                }
            }
            Ok(())
        };
        for gi in show.glyphs.clone() {
            if mine.contains(&gi) {
                if !placed {
                    placed = true;
                    place_mine(&mut o, &mut pen)?;
                }
            } else {
                let g = &p.glyphs[gi];
                let at = to_text.apply(g.x, g.y);
                draw(&mut o, &mut pen, at, &st.font_name, st.size, g.code, g.len, g.w);
            }
        }
        close(&mut o, &mut pen);
        if pen.font != st.font_name || (pen.size - st.size).abs() > 1e-9 {
            write_name(&mut o, &st.font_name);
            o.push(b' ');
            num(&mut o, st.size, 5);
            o.extend(b" Tf ");
        }
        // Leave the text position where the original operation would have left it.
        let per = st.size * st.tz / 1000.0;
        if pen.moved {
            write_mat(&mut o, &show.tlm);
            o.extend(b"Tm ");
            pen.x = 0.0;
            // `tm` equals `tlm` except when earlier operations already moved along the line.
            if let Some(inv) = show.tlm.inverse() {
                let (x, _) = inv.apply(show.tm.0[4], show.tm.0[5]);
                pen.x = -x;
            }
        }
        if (show.moved - pen.x).abs() > 1e-6 && per.abs() > 1e-12 {
            o.push(b'[');
            num(&mut o, -(show.moved - pen.x) / per, 4);
            o.extend(b"] TJ ");
        }
        if self.style.color.is_some() {
            o.extend(&st.fill);
        }
        while o.last() == Some(&b' ') {
            o.pop();
        }
        if o.is_empty() {
            o.extend(b"[] TJ");
        }
        Ok(o)
    }
}

fn font_name(
    doc: &Doc,
    p: &PageText,
    source: usize,
    res: &mut [Option<Dictionary>],
    id: ObjectId,
) -> Vec<u8> {
    let r = res[source].get_or_insert_with(|| p.sources[source].resources.clone());
    doc.add_to_resources(r, "Font", "DF", id)
}

/// Writes changed streams back. A form is copied first, since other pages may show it too.
pub(crate) fn store(
    doc: &mut Doc,
    page: ObjectId,
    p: &PageText,
    mut cuts: Vec<Vec<(Range<usize>, Vec<u8>)>>,
    mut res: Vec<Option<Dictionary>>,
) -> Result<()> {
    for si in (0..p.sources.len()).rev() {
        let src = &p.sources[si];
        if cuts[si].is_empty() && res[si].is_none() {
            continue;
        }
        let list = &mut cuts[si];
        list.sort_by_key(|c| c.0.start);
        let mut data = Vec::with_capacity(src.data.len() + 256);
        let mut at = 0;
        for (r, b) in list.iter() {
            data.extend(&src.data[at..r.start]);
            data.extend(b);
            // Keep neighbours apart.
            if src.data.get(r.end).is_some_and(|b| !b.is_ascii_whitespace()) {
                data.push(b' ');
            }
            at = r.end;
        }
        data.extend(&src.data[at..]);
        match &src.form {
            None => {
                doc.set_page_content(page, &data)?;
                if let Some(r) = res[si].take() {
                    doc.edit_dict(page, |d| d.set("Resources", Object::Dictionary(r)))?;
                }
            }
            Some((id, parent, name)) => {
                let Some(Object::Stream(s)) = doc.pdf.objects.get(id) else { continue };
                let mut dict = s.dict.clone();
                for k in [b"Filter".as_slice(), b"DecodeParms", b"Length"] {
                    dict.remove(k);
                }
                let r = res[si].take().unwrap_or_else(|| src.resources.clone());
                dict.set("Resources", Object::Dictionary(r));
                let new = doc.add_stream(dict, &data);
                let pr = res[*parent].get_or_insert_with(|| p.sources[*parent].resources.clone());
                let mut xs = doc.dict(pr, b"XObject").cloned().unwrap_or_default();
                xs.set(name.clone(), Object::Reference(new));
                pr.set("XObject", Object::Dictionary(xs));
            }
        }
    }
    Ok(())
}

/// Reading-frame units per thousandth of the font size.
fn unit(g: &Glyph) -> f64 {
    if g.w.abs() > 1e-9 && g.sw.abs() > 1e-9 { g.sw / g.w } else { g.size / 1000.0 }
}

/// Letter spacing the file applies after every glyph, without the extra it gives to spaces.
fn letter_space(g: &Glyph, p: &PageText) -> f64 {
    let st = &p.shows[g.show].st;
    if st.size == 0.0 { 0.0 } else { st.tc * 1000.0 / st.size * unit(g) / st.tz.signum() }
}

/// Files often store kerning as small shifts between letters. Remember them per pair, so that new
/// text is spaced the way the rest of the page is.
fn learn_kerns(p: &PageText) -> HashMap<(ObjectId, u32, u32), f64> {
    let mut out: HashMap<(ObjectId, u32, u32), f64> = HashMap::new();
    for l in &p.lines {
        for w in l.glyphs.windows(2) {
            let (a, b) = (&p.glyphs[w[0]], &p.glyphs[w[1]]);
            let (Some(fa), Some(fb)) = (&p.shows[a.show].st.font, &p.shows[b.show].st.font) else {
                continue;
            };
            if fa.id != fb.id || a.blank() || b.blank() || (a.size - b.size).abs() > 0.01 {
                continue;
            }
            let k = b.s - a.end() - a.extra;
            if k.abs() > 0.15 * a.size {
                continue;
            }
            let k = k / unit(a);
            let e = out.entry((fa.id, a.code, b.code)).or_insert(k);
            if k.abs() < e.abs() {
                *e = k;
            }
        }
    }
    out
}

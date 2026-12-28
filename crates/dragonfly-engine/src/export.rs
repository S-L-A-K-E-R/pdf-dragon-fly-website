//! Turns a PDF into other kinds of files.

use crate::doc::{Doc, Error, Result};
use crate::fonts::FontBank;
use crate::images;
use crate::library::spoken_name;
use crate::render::{display, render};
use crate::text::{Align, PageText, read_page};
use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::Pdf;
use serde::{Deserialize, Serialize};
use std::io::{Cursor, Write};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    Png,
    Jpeg,
    Svg,
    Text,
    Markdown,
    Html,
    Docx,
}

/// Piece of text with one look.
struct Run {
    text: String,
    font: String,
    size: f64,
    bold: bool,
    italic: bool,
    mono: bool,
    color: [f64; 3],
}

enum Part {
    Para { runs: Vec<Run>, align: Align, size: f64 },
    Picture { png: Vec<u8>, width: f64, height: f64 },
    Page,
}

pub struct Output {
    pub bytes: Vec<u8>,
    pub ext: &'static str,
    pub mime: &'static str,
}

pub fn export(doc: &Doc, bank: &mut FontBank, picks: &[usize], f: Format, scale: f64) -> Result<Output> {
    if !doc.rights.copy {
        return Err(Error::Bad("The author of this PDF does not allow copying its content.".into()));
    }
    let mut picks = picks.to_vec();
    let mut seen = std::collections::HashSet::new();
    picks.retain(|p| seen.insert(*p));
    let picks = picks.as_slice();
    match f {
        Format::Png | Format::Jpeg | Format::Svg => {
            let (ext, mime) = match f {
                Format::Png => ("png", "image/png"),
                Format::Jpeg => ("jpg", "image/jpeg"),
                _ => ("svg", "image/svg+xml"),
            };
            let one = |p: usize| match f {
                Format::Svg => svg(doc, p),
                _ => images::encode(&render(doc, p, scale, None)?, f == Format::Jpeg),
            };
            if let [p] = picks {
                return Ok(Output { bytes: one(*p)?, ext, mime });
            }
            let mut z = Zip::new();
            for p in picks {
                z.add(&format!("page-{:03}.{ext}", p + 1), &one(*p)?)?;
            }
            Ok(Output { bytes: z.done()?, ext: "zip", mime: "application/zip" })
        }
        Format::Text => {
            let mut s = String::new();
            for p in picks {
                let t = read_page(doc, bank, doc.page_id(*p)?);
                for b in order(&t) {
                    s.push_str(&t.block_text(&t.blocks[b]));
                    s.push_str("\n\n");
                }
            }
            Ok(Output { bytes: s.into_bytes(), ext: "txt", mime: "text/plain" })
        }
        Format::Markdown => {
            let bytes = markdown(&parts(doc, bank, picks, false)?).into_bytes();
            Ok(Output { bytes, ext: "md", mime: "text/markdown" })
        }
        Format::Html => {
            let bytes = html(&parts(doc, bank, picks, true)?).into_bytes();
            Ok(Output { bytes, ext: "html", mime: "text/html" })
        }
        Format::Docx => Ok(Output {
            bytes: docx(doc, &parts(doc, bank, picks, true)?, picks)?,
            ext: "docx",
            mime: "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        }),
    }
}

fn svg(doc: &Doc, page: usize) -> Result<Vec<u8>> {
    let pdf = Pdf::new(doc.excerpt(&[doc.page_id(page)?], &[])?).map_err(|e| Error::Bad(e.to_string()))?;
    let Some(p) = pdf.pages().first() else { return Err(Error::Bad("This page cannot be shown.".into())) };
    let cache = hayro_svg::RenderCache::new();
    let set = hayro_svg::SvgRenderSettings { bg_color: [255; 4] };
    Ok(hayro_svg::convert(p, &cache, &InterpreterSettings::default(), &set).into_bytes())
}

/// Blocks in the order the file draws them, which is nearly always reading order.
pub fn order(t: &PageText) -> Vec<usize> {
    let mut o: Vec<usize> = (0..t.blocks.len()).collect();
    o.sort_by_key(|b| t.lines[t.blocks[*b].lines[0]].glyphs[0]);
    o
}

fn parts(doc: &Doc, bank: &mut FontBank, picks: &[usize], pictures: bool) -> Result<Vec<Part>> {
    let mut out = vec![];
    for (n, page) in picks.iter().enumerate() {
        if n > 0 {
            out.push(Part::Page);
        }
        let t = read_page(doc, bank, doc.page_id(*page)?);
        let (m, _, _) = display(doc, *page)?;
        let mut list: Vec<(f64, Part)> = vec![];
        for b in order(&t) {
            let b = &t.blocks[b];
            let y = m.apply(t.block_corners(b)[0].0, t.block_corners(b)[0].1).1;
            list.push((y, Part::Para { runs: runs(&t, b), align: b.align, size: t.lines[b.lines[0]].size }));
        }
        if pictures {
            for p in t.placed.iter().filter(|p| p.image) {
                let r = p.ctm.then(&m).bbox(p.unit);
                if r.width() < 8.0 || r.height() < 8.0 {
                    continue;
                }
                let Some(img) = images::decode(doc, p.id) else { continue };
                let mut png = vec![];
                if img.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).is_ok() {
                    let at = list.iter().position(|x| x.0 > r.y0).unwrap_or(list.len());
                    list.insert(at, (r.y0, Part::Picture { png, width: r.width(), height: r.height() }));
                }
            }
        }
        out.extend(list.into_iter().map(|x| x.1));
    }
    Ok(out)
}

fn runs(t: &PageText, b: &crate::text::Block) -> Vec<Run> {
    let mut out: Vec<Run> = vec![];
    let text = t.block_text(b);
    let mut chars = text.chars().peekable();
    // Walk the glyphs and the finished text together; spaces that exist only as gaps are in the text.
    for l in &b.lines {
        for g in &t.lines[*l].glyphs {
            let g = &t.glyphs[*g];
            let st = &t.shows[g.show].st;
            let Some(f) = &st.font else { continue };
            let mut piece = String::new();
            for c in g.text.chars() {
                while let Some(n) = chars.peek().copied() {
                    if n == c {
                        chars.next();
                        piece.push(c);
                        break;
                    }
                    if !n.is_whitespace() {
                        break;
                    }
                    chars.next();
                    piece.push(n);
                }
            }
            let font = spoken_name(&f.name);
            match out.last_mut() {
                Some(r)
                    if r.font == font && (r.size - g.size).abs() < 0.2 && r.color == st.rgb || g.blank() =>
                {
                    r.text.push_str(&piece);
                }
                _ => out.push(Run {
                    text: piece,
                    font,
                    size: g.size,
                    bold: f.bold,
                    italic: f.italic,
                    mono: f.mono,
                    color: st.rgb,
                }),
            }
        }
    }
    out.retain(|r| !r.text.is_empty());
    out
}

fn body_size(parts: &[Part]) -> f64 {
    let mut n: std::collections::BTreeMap<i64, usize> = Default::default();
    for p in parts {
        if let Part::Para { runs, size, .. } = p {
            *n.entry((size * 2.0) as i64).or_default() += runs.iter().map(|r| r.text.len()).sum::<usize>();
        }
    }
    n.into_iter().max_by_key(|x| x.1).map_or(11.0, |x| x.0 as f64 / 2.0)
}

fn heading(size: f64, body: f64) -> usize {
    match size / body {
        r if r > 1.7 => 1,
        r if r > 1.35 => 2,
        r if r > 1.13 => 3,
        _ => 0,
    }
}

fn markdown(parts: &[Part]) -> String {
    let body = body_size(parts);
    let mut o = String::new();
    for p in parts {
        match p {
            Part::Para { runs, size, .. } => {
                let h = heading(*size, body);
                if h > 0 {
                    o.push_str(&"#".repeat(h));
                    o.push(' ');
                }
                for r in runs {
                    let core = r.text.trim();
                    let (b, i) = (r.bold && h == 0, r.italic);
                    if core.is_empty() || !(b || i) {
                        o.push_str(&r.text);
                        continue;
                    }
                    let mark = if b && i {
                        "***"
                    } else if b {
                        "**"
                    } else {
                        "*"
                    };
                    let lead = r.text.len() - r.text.trim_start().len();
                    let tail = r.text.trim_end().len();
                    o.push_str(&format!("{}{mark}{core}{mark}{}", &r.text[..lead], &r.text[tail..]));
                }
                o.push_str("\n\n");
            }
            Part::Page => o.push_str("---\n\n"),
            Part::Picture { .. } => {}
        }
    }
    o
}

fn xml(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .collect::<String>()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn hex(c: [f64; 3]) -> String {
    c.iter().map(|v| format!("{:02x}", (v.clamp(0.0, 1.0) * 255.0).round() as u8)).collect()
}

fn html(parts: &[Part]) -> String {
    let body = body_size(parts);
    let mut o = String::from(
        "<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\"><style>body{max-width:44rem;margin:2rem auto;padding:0 1rem;font:1rem/1.5 system-ui}img{max-width:100%}hr{margin:3rem 0;border:0;border-top:1px solid #ccc}</style></head><body>\n",
    );
    for p in parts {
        match p {
            Part::Para { runs, align, size } => {
                let h = heading(*size, body);
                let tag = if h > 0 { format!("h{h}") } else { "p".into() };
                let a = match align {
                    Align::Center => " style=\"text-align:center\"",
                    Align::Right => " style=\"text-align:right\"",
                    _ => "",
                };
                o.push_str(&format!("<{tag}{a}>"));
                for r in runs {
                    let mut t = xml(&r.text).replace('\n', "<br>");
                    if r.color != [0.0; 3] {
                        t = format!("<span style=\"color:#{}\">{t}</span>", hex(r.color));
                    }
                    if r.mono {
                        t = format!("<code>{t}</code>");
                    }
                    if r.italic {
                        t = format!("<em>{t}</em>");
                    }
                    if r.bold && h == 0 {
                        t = format!("<strong>{t}</strong>");
                    }
                    o.push_str(&t);
                }
                o.push_str(&format!("</{tag}>\n"));
            }
            Part::Picture { png, width, .. } => {
                o.push_str(&format!(
                    "<p><img alt=\"\" width=\"{:.0}\" src=\"data:image/png;base64,{}\"></p>\n",
                    width * 4.0 / 3.0,
                    base64(png)
                ));
            }
            Part::Page => o.push_str("<hr>\n"),
        }
    }
    o.push_str("</body></html>\n");
    o
}

pub fn base64(d: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut o = String::with_capacity(d.len() * 4 / 3 + 4);
    for c in d.chunks(3) {
        let v = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= c.len() {
                o.push(A[(v >> (18 - 6 * i)) as usize & 63] as char);
            } else {
                o.push('=');
            }
        }
    }
    o
}

struct Zip(zip::ZipWriter<Cursor<Vec<u8>>>);

impl Zip {
    fn new() -> Zip {
        Zip(zip::ZipWriter::new(Cursor::new(vec![])))
    }

    fn add(&mut self, name: &str, data: &[u8]) -> Result<()> {
        let e = |m: String| Error::Bad(m);
        self.0.start_file(name, zip::write::SimpleFileOptions::default()).map_err(|x| e(x.to_string()))?;
        self.0.write_all(data).map_err(|x| e(x.to_string()))
    }

    fn done(self) -> Result<Vec<u8>> {
        Ok(self.0.finish().map_err(|e| Error::Bad(e.to_string()))?.into_inner())
    }
}

/// Several files as one ZIP. Files that would share a name are numbered.
pub fn pack(files: &[(String, Vec<u8>)]) -> Result<Vec<u8>> {
    let mut z = Zip::new();
    let mut used = std::collections::HashSet::new();
    for (name, data) in files {
        let mut n = name.clone();
        let mut k = 2;
        while !used.insert(n.clone()) {
            n = match name.rsplit_once('.') {
                Some((a, b)) => format!("{a} ({k}).{b}"),
                None => format!("{name} ({k})"),
            };
            k += 1;
        }
        z.add(&n, data)?;
    }
    z.done()
}

fn docx(doc: &Doc, parts: &[Part], picks: &[usize]) -> Result<Vec<u8>> {
    let mut z = Zip::new();
    let mut body = String::new();
    let mut rels = String::new();
    let mut n = 0;
    for p in parts {
        match p {
            Part::Para { runs, align, .. } => {
                let jc = match align {
                    Align::Left => "left",
                    Align::Right => "right",
                    Align::Center => "center",
                    Align::Justify => "both",
                };
                body.push_str(&format!(
                    "<w:p><w:pPr><w:spacing w:after=\"120\"/><w:jc w:val=\"{jc}\"/></w:pPr>"
                ));
                for r in runs {
                    let family = library_family(&r.font);
                    let size = (r.size * 2.0).round().max(2.0);
                    let (b, i) = (if r.bold { "<w:b/>" } else { "" }, if r.italic { "<w:i/>" } else { "" });
                    body.push_str(&format!(
                        "<w:r><w:rPr><w:rFonts w:ascii=\"{f}\" w:hAnsi=\"{f}\" w:cs=\"{f}\"/>{b}{i}<w:color w:val=\"{}\"/><w:sz w:val=\"{size}\"/></w:rPr>",
                        hex(r.color),
                        f = xml(&family),
                    ));
                    for (k, line) in r.text.split('\n').enumerate() {
                        if k > 0 {
                            body.push_str("<w:br/>");
                        }
                        body.push_str(&format!("<w:t xml:space=\"preserve\">{}</w:t>", xml(line)));
                    }
                    body.push_str("</w:r>");
                }
                body.push_str("</w:p>");
            }
            Part::Picture { png, width, height } => {
                n += 1;
                z.add(&format!("word/media/image{n}.png"), png)?;
                rels.push_str(&format!("<Relationship Id=\"img{n}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/image\" Target=\"media/image{n}.png\"/>"));
                let (w, h) = ((width * 12700.0) as i64, (height * 12700.0) as i64);
                body.push_str(&format!("<w:p><w:r><w:drawing><wp:inline><wp:extent cx=\"{w}\" cy=\"{h}\"/><wp:docPr id=\"{n}\" name=\"Picture {n}\"/><a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"><pic:pic><pic:nvPicPr><pic:cNvPr id=\"{n}\" name=\"Picture {n}\"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed=\"img{n}\"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{w}\" cy=\"{h}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"));
            }
            Part::Page => body.push_str("<w:p><w:r><w:br w:type=\"page\"/></w:r></w:p>"),
        }
    }
    let (_, w, h) = display(doc, picks.first().copied().unwrap_or(0))?;
    let (w, h) = ((w * 20.0) as i64, (h * 20.0) as i64);
    let side = 1134.min(w / 8);
    z.add("[Content_Types].xml", br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#)?;
    z.add("_rels/.rels", br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#)?;
    z.add("word/_rels/document.xml.rels", format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">{rels}</Relationships>").as_bytes())?;
    z.add("word/document.xml", format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" xmlns:wp=\"http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:pic=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"><w:body>{body}<w:sectPr><w:pgSz w:w=\"{w}\" w:h=\"{h}\"/><w:pgMar w:top=\"{side}\" w:right=\"{side}\" w:bottom=\"{side}\" w:left=\"{side}\" w:header=\"0\" w:footer=\"0\" w:gutter=\"0\"/></w:sectPr></w:body></w:document>").as_bytes())?;
    z.done()
}

/// The family part of a spoken font name.
fn library_family(name: &str) -> String {
    let skip = ["Bold", "Italic", "Oblique", "Semibold", "SemiBold", "Black", "Light", "Medium"];
    let w: Vec<&str> = name.split(' ').take_while(|w| !skip.contains(w)).collect();
    if w.is_empty() { name.into() } else { w.join(" ") }
}

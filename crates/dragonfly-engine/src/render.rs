//! Draws pages.

use crate::doc::{Doc, Error, Result};
use crate::geom::{Mat, Rect};
use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::Pdf;
use hayro::kurbo::Affine;
use hayro::vello_cpu::color::palette::css::{TRANSPARENT, WHITE};
use hayro::vello_cpu::{Pixmap, RasterizerSettings, RenderContext, Resources, TargetInit};
use hayro::{RenderCache, RenderSettings};

pub struct Picture {
    pub width: u32,
    pub height: u32,
    /// RGBA, top row first.
    pub rgba: Vec<u8>,
}

/// The visible part of a page and its turn in degrees.
pub fn page_box(doc: &Doc, page: usize) -> Result<(Rect, i64)> {
    let d = doc.page_dict(doc.page_id(page)?)?;
    let get = |k: &[u8]| {
        doc.nums(d, k).filter(|v| v.len() == 4).map(|v| Rect::new(v[0], v[1], v[2], v[3]))
    };
    let media = get(b"MediaBox")
        .filter(|r| !r.is_empty())
        .unwrap_or(Rect { x0: 0.0, y0: 0.0, x1: 612.0, y1: 792.0 });
    let mut b = media;
    if let Some(c) = get(b"CropBox") {
        let c = Rect {
            x0: c.x0.max(media.x0),
            y0: c.y0.max(media.y0),
            x1: c.x1.min(media.x1),
            y1: c.y1.min(media.y1),
        };
        if !c.is_empty() {
            b = c;
        }
    }
    Ok((b, doc.int(d, b"Rotate").unwrap_or(0).rem_euclid(360) / 90 * 90))
}

/// Page space to screen points: origin at the top left, y down, turned as shown.
pub fn display(doc: &Doc, page: usize) -> Result<(Mat, f64, f64)> {
    let (b, turn) = page_box(doc, page)?;
    let (w, h) = (b.width(), b.height());
    let m = Mat::translate(-b.x0, -b.y0);
    let (r, w, h) = match turn {
        90 => (Mat([0.0, 1.0, 1.0, 0.0, 0.0, 0.0]), h, w),
        180 => (Mat([-1.0, 0.0, 0.0, 1.0, w, 0.0]), w, h),
        270 => (Mat([0.0, -1.0, -1.0, 0.0, h, w]), h, w),
        _ => (Mat([1.0, 0.0, 0.0, -1.0, 0.0, h]), w, h),
    };
    Ok((m.then(&r), w, h))
}

const MAX_SIDE: f64 = 8000.0;

/// Draws a page, or the part of it inside `clip` (in screen points).
pub fn render(doc: &Doc, page: usize, scale: f64, clip: Option<Rect>) -> Result<Picture> {
    draw(doc, page, scale, clip, true)
}

/// With `paper` the background is white, otherwise what is not drawn on stays see-through.
pub(crate) fn draw(
    doc: &Doc,
    page: usize,
    scale: f64,
    clip: Option<Rect>,
    paper: bool,
) -> Result<Picture> {
    let (_, w, h) = display(doc, page)?;
    let clip = clip.unwrap_or(Rect::new(0.0, 0.0, w, h));
    let scale = scale.min(MAX_SIDE / clip.width().max(clip.height()).max(1.0));
    let pw = (clip.width() * scale).ceil().clamp(1.0, MAX_SIDE) as u16;
    let ph = (clip.height() * scale).ceil().clamp(1.0, MAX_SIDE) as u16;
    let pdf = Pdf::new(doc.excerpt(&[doc.page_id(page)?], &[])?)
        .map_err(|e| Error::Bad(format!("This page cannot be shown ({e}).")))?;
    let Some(p) = pdf.pages().first() else {
        return Err(Error::Bad("This page cannot be shown.".into()));
    };
    let mut ctx = RenderContext::new(pw, ph);
    let t = Affine::translate((-clip.x0 * scale, -clip.y0 * scale))
        * Affine::scale(scale)
        * hayro::hayro_interpret::util::TransformExt::to_kurbo(&p.initial_transform(true));
    let cache = RenderCache::new();
    // Hinting would shift letters by fractions of a pixel, and edits should look the same at any zoom.
    let settings = RenderSettings { hinting: false, ..Default::default() };
    hayro::render_into(p, &cache, &InterpreterSettings::default(), &settings, &mut ctx, t);
    ctx.flush();
    let mut pm = Pixmap::new(pw, ph);
    ctx.render_with(
        &mut pm,
        &mut Resources::default(),
        RasterizerSettings { target_init: TargetInit::Clear(if paper { WHITE } else { TRANSPARENT }), ..Default::default() },
    );
    let mut rgba = pm.data_as_u8_slice().to_vec();
    if !paper {
        // Colours come out multiplied by their opacity.
        for p in rgba.chunks_exact_mut(4).filter(|p| p[3] > 0 && p[3] < 255) {
            let a = u32::from(p[3]);
            for c in &mut p[..3] {
                *c = (u32::from(*c) * 255 / a).min(255) as u8;
            }
        }
    }
    Ok(Picture { width: pw.into(), height: ph.into(), rgba })
}

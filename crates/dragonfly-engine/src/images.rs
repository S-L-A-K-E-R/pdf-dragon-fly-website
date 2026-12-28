//! Pictures: putting them into a PDF, taking them out, and making them smaller.

use crate::doc::{Doc, Error, Result, bad, packed, stream_data};
use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, metadata::Orientation};
use lopdf::{Dictionary, Object, ObjectId, Stream};
use std::io::Cursor;

fn info(w: u32, h: u32, space: &str) -> Dictionary {
    Dictionary::from_iter([
        ("Type", Object::Name(b"XObject".to_vec())),
        ("Subtype", Object::Name(b"Image".to_vec())),
        ("Width", Object::Integer(w.into())),
        ("Height", Object::Integer(h.into())),
        ("ColorSpace", Object::Name(space.as_bytes().to_vec())),
        ("BitsPerComponent", Object::Integer(8)),
    ])
}

/// Adds a picture file to the document. Returns the object and its size in pixels.
pub fn embed(doc: &mut Doc, data: &[u8]) -> Result<(ObjectId, u32, u32)> {
    let no = |_| {
        Error::Bad("This picture format is not supported. PNG, JPEG, WebP, GIF, BMP and TIFF work.".into())
    };
    let reader =
        ImageReader::new(Cursor::new(data)).with_guessed_format().map_err(|e| Error::Bad(e.to_string()))?;
    let format = reader.format();
    let mut dec = reader.into_decoder().map_err(no)?;
    let turn = dec.orientation().unwrap_or(Orientation::NoTransforms);
    let (w, h) = dec.dimensions();
    let color = dec.color_type();
    // A plain JPEG goes in as it is, without losing quality.
    if format == Some(ImageFormat::Jpeg)
        && turn == Orientation::NoTransforms
        && matches!(color, image::ColorType::Rgb8 | image::ColorType::L8)
        && jpeg_parts(data) != Some(4)
    {
        let mut d = info(w, h, if color == image::ColorType::L8 { "DeviceGray" } else { "DeviceRGB" });
        d.set("Filter", Object::Name(b"DCTDecode".to_vec()));
        return Ok((doc.add(Stream::new(d, data.to_vec())), w, h));
    }
    let mut img = DynamicImage::from_decoder(dec).map_err(no)?;
    img.apply_orientation(turn);
    let (w, h) = (img.width(), img.height());
    let rgba = img.to_rgba8();
    let mut rgb = Vec::with_capacity(rgba.len() / 4 * 3);
    let mut alpha = Vec::with_capacity(rgba.len() / 4);
    for p in rgba.pixels() {
        rgb.extend(&p.0[..3]);
        alpha.push(p.0[3]);
    }
    let mut d = info(w, h, "DeviceRGB");
    if alpha.iter().any(|a| *a != 255) {
        let m = doc.add_stream(info(w, h, "DeviceGray"), &alpha);
        d.set("SMask", Object::Reference(m));
    }
    Ok((doc.add_stream(d, &rgb), w, h))
}

/// Number of colour channels in a JPEG.
fn jpeg_parts(d: &[u8]) -> Option<u8> {
    let mut i = 2;
    while i + 9 < d.len() {
        if d[i] != 0xFF {
            return None;
        }
        let m = d[i + 1];
        if (0xC0..=0xCF).contains(&m) && !matches!(m, 0xC4 | 0xC8 | 0xCC) {
            return Some(d[i + 9]);
        }
        i += 2 + usize::from(u16::from_be_bytes([d[i + 2], d[i + 3]]));
    }
    None
}

/// Reads a picture of the PDF, when it is stored in one of the common ways.
pub fn decode(doc: &Doc, id: ObjectId) -> Option<DynamicImage> {
    let Object::Stream(s) = doc.pdf.objects.get(&id)? else { return None };
    let filters: Vec<Vec<u8>> = match s.dict.get(b"Filter").ok().map(|f| doc.deref(f)) {
        None => vec![],
        Some(Object::Name(n)) => vec![n.clone()],
        Some(Object::Array(a)) => {
            a.iter().filter_map(|n| doc.deref(n).as_name().ok().map(<[u8]>::to_vec)).collect()
        }
        _ => return None,
    };
    if filters.iter().any(|f| f == b"DCTDecode") {
        if filters.len() != 1 || jpeg_parts(&s.content) == Some(4) || s.dict.has(b"Decode") {
            return None;
        }
        return image::load_from_memory_with_format(&s.content, ImageFormat::Jpeg).ok();
    }
    if filters.iter().any(|f| f != b"FlateDecode" && f != b"LZWDecode") || s.dict.has(b"Decode") {
        return None;
    }
    let int = |k: &[u8]| doc.int(&s.dict, k).and_then(|v| u32::try_from(v).ok());
    if int(b"BitsPerComponent")? != 8 {
        return None;
    }
    let (w, h) = (int(b"Width")?, int(b"Height")?);
    let parts = match doc.deref(s.dict.get(b"ColorSpace").ok()?) {
        Object::Name(n) if n == b"DeviceRGB" => 3,
        Object::Name(n) if n == b"DeviceGray" => 1,
        Object::Array(a) if doc.deref(a.first()?).as_name().ok()? == b"ICCBased" => {
            let Object::Stream(p) = doc.deref(a.get(1)?) else { return None };
            doc.int(&p.dict, b"N")?
        }
        _ => return None,
    };
    let mut data = stream_data(s);
    data.truncate(w as usize * h as usize * parts as usize);
    match parts {
        3 => image::RgbImage::from_raw(w, h, data).map(DynamicImage::ImageRgb8),
        1 => image::GrayImage::from_raw(w, h, data).map(DynamicImage::ImageLuma8),
        _ => None,
    }
}

/// Stores large pictures at a smaller size. `side` limits the longest side in pixels.
pub fn shrink(doc: &mut Doc, side: u32, quality: u8) -> Result<usize> {
    let ids: Vec<ObjectId> = doc
        .pdf
        .objects
        .iter()
        .filter(|(_, o)| {
            o.as_stream().is_ok_and(|s| {
                s.content.len() > 20_000
                    && s.dict.get(b"Subtype").and_then(Object::as_name).is_ok_and(|n| n == b"Image")
            })
        })
        .map(|(id, _)| *id)
        .collect();
    let mut saved = 0;
    for id in ids {
        let Some(img) = decode(doc, id) else { continue };
        let Some(Object::Stream(old)) = doc.pdf.objects.get(&id) else { continue };
        let (before, mut dict) = (old.content.len(), old.dict.clone());
        // Colour keys refer to exact values, which JPEG does not keep.
        if dict.has(b"Mask") {
            continue;
        }
        let img = if img.width().max(img.height()) > side {
            img.resize(side, side, image::imageops::FilterType::Triangle)
        } else {
            img
        };
        let mut out = vec![];
        if JpegEncoder::new_with_quality(&mut out, quality).encode_image(&img).is_err() || out.len() >= before
        {
            continue;
        }
        saved += before - out.len();
        dict.remove(b"DecodeParms");
        dict.set("Filter", Object::Name(b"DCTDecode".to_vec()));
        dict.set("Width", Object::Integer(img.width().into()));
        dict.set("Height", Object::Integer(img.height().into()));
        doc.put(id, Stream::new(dict, out));
    }
    // Streams that were stored without compression.
    let plain: Vec<ObjectId> = doc
        .pdf
        .objects
        .iter()
        .filter(|(_, o)| o.as_stream().is_ok_and(|s| !s.dict.has(b"Filter") && s.content.len() > 200))
        .map(|(id, _)| *id)
        .collect();
    for id in plain {
        let Some(Object::Stream(s)) = doc.pdf.objects.get(&id) else { continue };
        let new = packed(s.dict.clone(), &s.content);
        if new.content.len() < s.content.len() {
            saved += s.content.len() - new.content.len();
            doc.put(id, new);
        }
    }
    Ok(saved)
}

/// PNG or JPEG bytes of an RGBA picture.
pub fn encode(p: &crate::render::Picture, jpeg: bool) -> Result<Vec<u8>> {
    let mut out = vec![];
    let rgb: Vec<u8> = p.rgba.chunks(4).flat_map(|c| [c[0], c[1], c[2]]).collect();
    let Some(img) = image::RgbImage::from_raw(p.width, p.height, rgb) else {
        return bad("The page could not be drawn.");
    };
    let r = if jpeg {
        JpegEncoder::new_with_quality(&mut out, 90).encode_image(&img)
    } else {
        img.write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
    };
    r.map_err(|e| Error::Bad(e.to_string()))?;
    Ok(out)
}

//! Checks editing on many files: `corpus FILE...`
//!
//! For a few pages of each file it (1) rewrites every paragraph without changing it and compares the
//! picture, and (2) replaces a word, reads the page again, and looks for changes outside the paragraph.
use dragonfly_engine::*;
use std::rc::Rc;

fn diff(a: &render::Picture, b: &render::Picture, skip: Option<geom::Rect>) -> (usize, u8) {
    let (mut n, mut worst) = (0, 0);
    for (i, (p, q)) in a.rgba.chunks(4).zip(b.rgba.chunks(4)).enumerate() {
        let (x, y) = ((i as u32 % a.width) as f64, (i as u32 / a.width) as f64);
        if skip.is_some_and(|r| x >= r.x0 && x <= r.x1 && y >= r.y0 && y <= r.y1) {
            continue;
        }
        let d = (0..3).map(|k| p[k].abs_diff(q[k])).max().unwrap();
        if d > 24 {
            n += 1;
        }
        worst = worst.max(d);
    }
    (n, worst)
}

fn check(path: &str) -> Result<String> {
    let mut doc = Doc::open(&std::fs::read(path).unwrap(), None)?;
    let n = doc.page_count();
    let mut picks = vec![0, n / 2, n - 1];
    picks.dedup();
    let lib = library::Library::default();
    let (mut paras, mut moved, mut words, mut lost, mut spill, mut nofont) = (0, 0, 0, 0, 0, 0);
    for page in picks {
        let id = doc.page_object(page)?;
        let mut bank = fonts::FontBank::default();
        let before = render::render(&doc, page, 1.0, None)?;
        let count = text::read_page(&doc, &mut bank, id).blocks.len();
        doc.check_begin();
        for b in 0..count {
            let t = Rc::new(text::read_page(&doc, &mut bank, id));
            if b >= t.blocks.len() || count > 150 && b % 5 != 0 {
                continue;
            }
            let mut s = edit::Session::open(id, t, b)?;
            s.style.dx = 1e-9;
            s.apply(&mut doc, &mut bank, &lib)?;
            paras += 1;
        }
        let after = render::render(&doc, page, 1.0, None)?;
        let d = diff(&before, &after, None);
        if d.0 > 0 {
            moved += 1;
            println!("  MOVED {path} page {page}: {} px, worst {}", d.0, d.1);
        }
        doc.check_undo();
        let t = Rc::new(text::read_page(&doc, &mut bank, id));
        for (bi, b) in t.blocks.iter().enumerate().step_by(1 + t.blocks.len() / 4) {
            let text = t.block_text(b);
            let Some(w) = text
                .split_whitespace()
                .find(|w| w.chars().count() > 3 && w.chars().all(|c| c.is_ascii_lowercase()))
            else {
                continue;
            };
            let new: String = w.chars().rev().chain(w.chars().take(2)).collect();
            doc.check_begin();
            let mut s = edit::Session::open(id, t.clone(), bi)?;
            s.set_text(&text.replacen(w, &new, 1));
            let l = s.apply(&mut doc, &mut bank, &lib)?;
            words += 1;
            if !l.notes.is_empty() {
                nofont += 1;
                println!("  NOFONT {path} page {page} {w}: {:?}", l.notes);
            }
            let t2 = text::read_page(&doc, &mut bank, id);
            let all: String = t2.blocks.iter().map(|b| t2.block_text(b) + "\n").collect();
            if l.notes.is_empty() && !all.contains(&new) {
                lost += 1;
                println!("  LOST {path} page {page}: {w} -> {new}");
            }
            let (m, _, _) = render::display(&doc, page)?;
            let em = t.lines[b.lines[0]].size;
            let mut r = geom::Rect::EMPTY;
            for (x, y) in t.block_corners(b).into_iter().chain(l.carets.iter().copied()) {
                let (x, y) = m.apply(x, y);
                r = r.add(x, y);
            }
            let r = geom::Rect { x0: r.x0 - em, y0: r.y0 - em, x1: r.x1 + em, y1: r.y1 + em };
            let after = render::render(&doc, page, 1.0, None)?;
            let d = diff(&before, &after, Some(r));
            if d.0 > 0 {
                spill += 1;
                println!("  SPILL {path} page {page} {w}: {} px", d.0);
                if std::env::var_os("SHOW").is_some() {
                    let png = |p| images::encode(p, false).unwrap();
                    std::fs::write(format!("/tmp/spill-{words}-a.png"), png(&before)).unwrap();
                    std::fs::write(format!("/tmp/spill-{words}-b.png"), png(&after)).unwrap();
                }
            }
            doc.check_undo();
        }
    }
    Ok(format!("paras {paras} moved {moved} words {words} lost {lost} spill {spill} nofont {nofont}"))
}

fn main() {
    for f in std::env::args().skip(1) {
        let t = std::time::Instant::now();
        let r = std::panic::catch_unwind(|| check(&f));
        let name = f.rsplit('/').next().unwrap();
        match r {
            Ok(Ok(s)) => println!("OK {name}: {s} {}ms", t.elapsed().as_millis()),
            Ok(Err(e)) => println!("ERR {name}: {e}"),
            Err(_) => println!("PANIC {f}"),
        }
    }
}

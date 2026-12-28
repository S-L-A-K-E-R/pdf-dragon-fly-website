//! Lists the text blocks of a page, or replaces text in one and draws the result.
//! probe FILE PAGE [FIND REPLACE OUT-PREFIX [FONT...]]
use dragonfly_engine::*;
use std::rc::Rc;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mut doc = Doc::open(&std::fs::read(&a[1]).unwrap(), None).unwrap();
    let page: usize = a[2].parse().unwrap();
    let id = doc.page_object(page).unwrap();
    let mut bank = fonts::FontBank::default();
    let t = Rc::new(text::read_page(&doc, &mut bank, id));
    if a.len() < 6 {
        for (i, b) in t.blocks.iter().enumerate() {
            println!(
                "#{i} {:?} x{:.1}-{:.1} lead {:.2} {:?}\n{}",
                b.align,
                b.left,
                b.right,
                b.leading,
                b.breaks,
                t.block_text(b)
            );
        }
        return;
    }
    let mut lib = library::Library::default();
    for f in &a[6..] {
        lib.add(None, std::fs::read(f).unwrap(), library::Origin::System).unwrap();
    }
    let save = |doc: &Doc, name: &str| {
        let p = render::render(doc, page, 2.0, None).unwrap();
        image::save_buffer(name, &p.rgba, p.width, p.height, image::ColorType::Rgba8).unwrap();
    };
    save(&doc, &format!("{}-before.png", a[5]));
    let b = t.blocks.iter().position(|b| t.block_text(b).contains(&a[3])).expect("text not found");
    let mut s = edit::Session::open(id, t.clone(), b).unwrap();
    s.set_text(&s.text().replacen(&a[3], &a[4], 1));
    let l = s.apply(&mut doc, &mut bank, &lib).unwrap();
    println!("notes {:?} crowded {}", l.notes, l.crowded);
    save(&doc, &format!("{}-after.png", a[5]));
    std::fs::write(format!("{}.pdf", a[5]), doc.save().unwrap()).unwrap();
}

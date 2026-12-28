use dragonfly_engine::api::*;
use dragonfly_engine::edit::BlockStyle;
use dragonfly_engine::export::Format;
use dragonfly_engine::geom::{Mat, Rect};
use dragonfly_engine::library::Origin;
use dragonfly_engine::marks::{Drawing, NewText, Seg};
use dragonfly_engine::meta::{Clean, Field};

const BROWSER: &[u8] = include_bytes!("files/browser.pdf");
const OFFICE: &[u8] = include_bytes!("files/office.pdf");
const SANS: &[u8] = include_bytes!("files/LiberationSans-Regular.ttf");

struct App(Engine);

impl App {
    fn ask(&mut self, r: Req) -> Resp {
        self.send(r, None).0
    }
    fn send(&mut self, r: Req, b: Option<&[u8]>) -> (Resp, Option<Vec<u8>>) {
        let what = format!("{r:?}");
        let (a, b) = self.0.handle(r, b.map(<[u8]>::to_vec));
        if let Resp::Failed(m) = &a {
            panic!("{m} ({})", &what[..what.len().min(200)]);
        }
        (a, b)
    }
    fn open(&mut self, b: &[u8]) -> State {
        state(self.send(Req::Open { password: None }, Some(b)).0)
    }
    fn page(&mut self, doc: u32, page: usize) -> PageView {
        let Resp::Page(p) = self.ask(Req::Page { doc, page }) else { panic!() };
        p
    }
    fn save(&mut self, doc: u32) -> Vec<u8> {
        self.send(Req::Save { doc }, None).1.unwrap()
    }
    fn all(&mut self, doc: u32) -> String {
        let n = state(self.ask(Req::State { doc })).pages.len();
        (0..n).flat_map(|p| self.page(doc, p).blocks).map(|b| b.text + "\n").collect()
    }
    fn edit(&mut self, doc: u32, find: &str, with: &str) -> EditView {
        let b = self.page(doc, 0).blocks.into_iter().find(|b| b.text.contains(find)).unwrap();
        self.ask(Req::EditOpen { doc, page: 0, block: b.index });
        let Resp::Edit(v) = self.ask(Req::EditText { text: b.text.replacen(find, with, 1) }) else {
            panic!()
        };
        v
    }
}

fn state(r: Resp) -> State {
    match r {
        Resp::State(s) => s,
        o => panic!("{o:?}"),
    }
}

fn app() -> App {
    App(Engine::default())
}

#[test]
fn editing_keeps_the_font_and_survives_saving() {
    for file in [BROWSER, OFFICE] {
        let mut a = app();
        let d = a.open(file).doc;
        let v = a.edit(d, "the board", "our partners");
        assert!(v.notes.is_empty(), "{:?}", v.notes);
        assert_eq!(v.carets.len(), v.text.chars().count() + 1);
        let s = state(a.ask(Req::EditDone));
        assert_eq!(s.undo.as_deref(), Some("Edit text"));
        let saved = a.save(d);
        let d2 = a.open(&saved).doc;
        let t = a.all(d2);
        assert!(t.contains("Prepared for our partners on 14 March 2025."), "{t}");
        // No font was added.
        let count = |a: &mut App, d| match a.ask(Req::Report { doc: d }) {
            Resp::Report(r) => r.fonts.len(),
            _ => panic!(),
        };
        let before = a.open(file).doc;
        assert_eq!(count(&mut a, d2), count(&mut a, before));
    }
}

#[test]
fn amounts_stay_on_the_right_edge() {
    let mut a = app();
    let d = a.open(BROWSER).doc;
    let right = |p: &PageView, t: &str| p.blocks.iter().find(|b| b.text == t).unwrap().corners[1].0;
    let old = right(&a.page(d, 0), "86.50");
    a.edit(d, "86.50", "12,086.50");
    a.ask(Req::EditDone);
    assert!((right(&a.page(d, 0), "12,086.50") - old).abs() < 0.01);
}

#[test]
fn cancel_and_undo_restore_the_file() {
    let mut a = app();
    let d = a.open(OFFICE).doc;
    let before = a.all(d);
    a.edit(d, "Design", "Decoration");
    a.ask(Req::EditCancel);
    assert_eq!(a.all(d), before);
    a.edit(d, "Design", "Decoration");
    a.ask(Req::EditDone);
    assert_ne!(a.all(d), before);
    a.ask(Req::Undo { doc: d });
    assert_eq!(a.all(d), before);
    a.ask(Req::Redo { doc: d });
    assert!(a.all(d).contains("Decoration work"));
}

#[test]
fn a_missing_letter_is_reported_and_then_filled_in() {
    let mut a = app();
    let d = a.open(OFFICE).doc;
    let v = a.edit(d, "Design work", "Quartz Ω");
    assert_eq!(v.notes[0].font, "Liberation Sans");
    assert!(v.notes[0].letters.contains('Ω'));
    assert!(v.notes[0].using.is_none());
    a.send(Req::AddFont { file: None, origin: Origin::User }, Some(SANS));
    let Resp::Edit(v) = a.ask(Req::EditAgain) else { panic!() };
    assert_eq!(v.notes[0].how, Some(dragonfly_engine::library::Match::Same));
    a.ask(Req::EditDone);
    let saved = a.save(d);
    let d = a.open(&saved).doc;
    assert!(a.all(d).contains("Quartz Ω"));
}

#[test]
fn moving_scaling_and_colouring_a_paragraph() {
    let mut a = app();
    let d = a.open(BROWSER).doc;
    let b = a.page(d, 0).blocks.into_iter().find(|b| b.text.starts_with("Thank")).unwrap();
    a.ask(Req::EditOpen { doc: d, page: 0, block: b.index });
    let style = BlockStyle { dx: 30.0, dy: 40.0, scale: 1.5, color: Some([0.8, 0.0, 0.1]) };
    a.ask(Req::EditStyle { style });
    a.ask(Req::EditDone);
    let n = a.page(d, 0).blocks.into_iter().find(|b| b.text.starts_with("Thank")).unwrap();
    assert!((n.size / b.size - 1.5).abs() < 0.01);
    assert!((n.corners[3].0 - b.corners[3].0 - 30.0).abs() < 0.1);
    assert!((n.corners[3].1 - b.corners[3].1 - 40.0).abs() < b.size, "it moved down");
    assert_eq!(n.color, [0.8, 0.0, 0.1]);
}

#[test]
fn find_and_replace_everywhere() {
    let mut a = app();
    let d = a.open(OFFICE).doc;
    let find = |a: &mut App, t: &str| match a.ask(Req::Find { doc: d, text: t.into(), exact_case: false }) {
        Resp::Hits(h) => h,
        _ => panic!(),
    };
    let n = find(&mut a, "the").len();
    assert!(n > 5);
    let r = Req::Replace { doc: d, text: "the".into(), with: "this".into(), exact_case: false, only: None };
    let Resp::Replaced { count, .. } = a.ask(r) else { panic!() };
    assert_eq!(count, n);
    assert_eq!(find(&mut a, "the").len(), 0);
    a.ask(Req::Undo { doc: d });
    assert_eq!(find(&mut a, "the").len(), n);
}

#[test]
fn pages_can_be_combined_moved_and_split() {
    let mut a = app();
    let x = a.open(OFFICE);
    let y = a.open(BROWSER);
    let s = state(a.ask(Req::Insert { doc: x.doc, at: 0, from: y.doc, pages: vec![0, 0] }));
    assert_eq!(s.pages.len(), x.pages.len() + 2);
    assert_ne!(s.pages[0].key, s.pages[1].key);
    let keys: Vec<u32> = s.pages.iter().map(|p| p.key).collect();
    let s = state(a.ask(Req::Relocate { doc: x.doc, pages: vec![0], to: 3 }));
    assert_eq!(s.pages.iter().map(|p| p.key).collect::<Vec<_>>(), [keys[1], keys[2], keys[0]]);
    let s = state(a.ask(Req::Rotate { doc: x.doc, pages: vec![0], degrees: 90 }));
    assert!(s.pages[0].width > s.pages[0].height);
    a.ask(Req::Duplicate { doc: x.doc, pages: vec![1] });
    a.ask(Req::Blank { doc: x.doc, at: 1 });
    let s = state(a.ask(Req::Delete { doc: x.doc, pages: vec![0, 1] }));
    assert_eq!(s.pages.len(), 3);
    let one = state(a.ask(Req::Extract { doc: x.doc, pages: vec![0] }));
    let saved = a.save(one.doc);
    let again = a.open(&saved);
    assert_eq!(again.pages.len(), 1);
    assert!(a.all(again.doc).contains("Maple Street"));
}

#[test]
fn turned_pages_can_be_edited() {
    let mut a = app();
    let d = a.open(BROWSER).doc;
    a.ask(Req::Rotate { doc: d, pages: vec![0], degrees: 90 });
    let v = a.edit(d, "the board", "everyone");
    // Text now runs downwards on screen.
    assert!(v.carets[5].1 > v.carets[0].1 + 5.0 && (v.carets[5].0 - v.carets[0].0).abs() < 0.01);
}

#[test]
fn marks_can_be_added_moved_and_removed_after_reopening() {
    let mut a = app();
    let d = a.open(BROWSER).doc;
    let drawing = Drawing {
        kind: "signature".into(),
        path: vec![Seg::M(100.0, 700.0), Seg::C(120.0, 650.0, 150.0, 750.0, 200.0, 700.0)],
        fill: None,
        stroke: Some([0.0, 0.0, 0.6]),
        width: 2.0,
        opacity: 1.0,
        multiply: false,
    };
    a.ask(Req::AddDrawing { doc: d, page: 0, drawing });
    let saved = a.save(d);
    let d = a.open(&saved).doc;
    let it = a.page(d, 0).items.into_iter().find(|i| i.kind == "signature").unwrap();
    assert!((it.corners[0].0 - 98.0).abs() < 0.1, "{it:?}");
    a.ask(Req::MoveItem { doc: d, page: 0, index: it.index, by: Mat([2.0, 0.0, 0.0, 2.0, 10.0, -700.0]) });
    let m = a.page(d, 0).items.into_iter().find(|i| i.kind == "signature").unwrap();
    assert!((m.corners[0].0 - (it.corners[0].0 * 2.0 + 10.0)).abs() < 0.1);
    assert!((m.corners[0].1 - (it.corners[0].1 * 2.0 - 700.0)).abs() < 0.1);
    a.ask(Req::RemoveItem { doc: d, page: 0, index: m.index });
    assert!(a.page(d, 0).items.is_empty());
}

#[test]
fn an_item_can_be_shown_on_its_own() {
    let mut a = app();
    let doc = a.open(OFFICE).doc;
    let drawing = Drawing {
        kind: "shape".into(),
        path: vec![Seg::M(100.0, 100.0), Seg::L(200.0, 100.0), Seg::L(200.0, 150.0), Seg::Z],
        fill: Some([1.0, 0.0, 0.0]),
        stroke: None,
        width: 1.0,
        opacity: 1.0,
        multiply: false,
    };
    a.ask(Req::AddDrawing { doc, page: 0, drawing });
    let show = Req::Render { doc, page: 0, scale: 1.0, clip: None };
    let before = (a.ask(Req::State { doc }), a.send(show.clone(), None).1);
    let index = a.page(doc, 0).items[0].index;
    let (r, px) = a.send(Req::ShowItem { doc, page: 0, index, scale: 1.0 }, None);
    let Resp::Picture { width, height } = r else { panic!() };
    assert!((98..=106).contains(&width) && (48..=56).contains(&height), "{width} {height}");
    let px = px.unwrap();
    let at = |x: u32, y: u32| &px[((y * width + x) * 4) as usize..][..4];
    assert_eq!(at(80, 15), [255, 0, 0, 255]);
    assert_eq!(at(10, 45)[3], 0, "no page behind it");
    let after = (a.ask(Req::State { doc }), a.send(show, None).1);
    assert!(state(before.0) == state(after.0) && before.1 == after.1, "looking changes nothing");
}

#[test]
fn added_text_is_real_text() {
    let mut a = app();
    let d = a.open(BROWSER).doc;
    let Resp::Font(f) = a.send(Req::AddFont { file: None, origin: Origin::User }, Some(SANS)).0 else {
        panic!()
    };
    let text = NewText {
        text: "Paid in full\nZoë".into(),
        x: 100.0,
        y: 600.0,
        size: 14.0,
        color: [0.0, 0.4, 0.0],
        angle: 0.0,
        opacity: 1.0,
    };
    a.ask(Req::AddText { doc: d, page: 0, font: f.file.clone(), text: text.clone() });
    let b = a.page(d, 0).blocks.into_iter().find(|b| b.text.contains("Paid in full")).unwrap();
    assert!(b.text.contains("Zoë") && (b.corners[3].0 - 100.0).abs() < 1.5);
    let stamp = NewText { text: "Page {n} of {total}".into(), ..text };
    a.ask(Req::Stamp { doc: d, pages: vec![0], font: f.file, text: stamp, place: Place::Bottom });
    assert!(a.all(d).contains("Page 1 of 1"));
}

#[test]
fn passwords_are_added_and_never_dropped() {
    let mut a = app();
    let d = a.open(OFFICE).doc;
    a.ask(Req::Protect { doc: d, password: "blue heron".into() });
    let locked = a.save(d);
    assert!(matches!(a.0.handle(Req::Open { password: None }, Some(locked.clone())).0, Resp::NeedPassword));
    let bad = Req::Open { password: Some("wrong".into()) };
    assert!(matches!(a.0.handle(bad, Some(locked.clone())).0, Resp::NeedPassword));
    let good = Req::Open { password: Some("blue heron".into()) };
    let s = state(a.send(good.clone(), Some(&locked)).0);
    assert!(s.protected && s.rights.edit);
    a.edit(s.doc, "Design", "Decoration");
    // Saving keeps the password, and so does moving its pages elsewhere.
    let again = a.save(s.doc);
    assert!(matches!(a.0.handle(Req::Open { password: None }, Some(again.clone())).0, Resp::NeedPassword));
    let s = state(a.send(good.clone(), Some(&again)).0);
    assert!(a.all(s.doc).contains("Decoration work"));
    let part = state(a.ask(Req::Extract { doc: s.doc, pages: vec![0] }));
    let part = a.save(part.doc);
    assert!(matches!(a.0.handle(Req::Open { password: None }, Some(part)).0, Resp::NeedPassword));
}

#[test]
fn details_can_be_read_changed_and_cleaned() {
    let mut a = app();
    let d = a.open(BROWSER).doc;
    let f = |n: &str, v: &str| Field { name: n.into(), value: v.into() };
    let fields =
        vec![f("Author", "Zoë Ångström"), f("Title", "Invoice"), f("CreationDate", "2025-03-14 09:00")];
    a.ask(Req::SetInfo { doc: d, fields });
    let saved = a.save(d);
    let d = a.open(&saved).doc;
    let Resp::Report(r) = a.ask(Req::Report { doc: d }) else { panic!() };
    let get = |r: &dragonfly_engine::meta::Report, n: &str| {
        r.info.iter().find(|f| f.name == n).unwrap().value.clone()
    };
    assert_eq!(get(&r, "Author"), "Zoë Ångström");
    assert_eq!(get(&r, "CreationDate"), "2025-03-14 09:00:00");
    assert_eq!(r.pages, 1);
    assert!(r.fonts.iter().any(|f| f.name == "Carlito" && f.embedded && f.subset));
    a.ask(Req::Clean { doc: d, what: Clean { details: true, ..Default::default() } });
    let saved = a.save(d);
    assert!(!saved.windows(5).any(|w| w == b"/Info"));
    let d = a.open(&saved).doc;
    let Resp::Report(r) = a.ask(Req::Report { doc: d }) else { panic!() };
    assert_eq!(get(&r, "Author"), "");
}

#[test]
fn exports() {
    let mut a = app();
    let d = a.open(OFFICE).doc;
    let mut get = |format, pages: Vec<usize>| {
        let (r, b) = a.send(Req::Export { doc: d, pages, format, scale: 1.0 }, None);
        let Resp::File { ext, .. } = r else { panic!() };
        (ext, b.unwrap())
    };
    assert!(get(Format::Png, vec![0]).1.starts_with(b"\x89PNG"));
    assert_eq!(get(Format::Jpeg, vec![0, 0]).0, "jpg");
    assert!(get(Format::Svg, vec![0]).1.starts_with(b"<svg"));
    let text = |b: Vec<u8>| String::from_utf8(b).unwrap();
    let md = text(get(Format::Markdown, vec![0]).1);
    assert!(md.starts_with("# Invoice for Maple Street Studio") && md.contains("**euros**"), "{md}");
    assert!(text(get(Format::Html, vec![0]).1).contains("<strong>euros</strong>"));
    assert!(text(get(Format::Text, vec![0]).1).contains("Thank you for your business"));
    assert!(get(Format::Docx, vec![0]).1.starts_with(b"PK"));
}

#[test]
fn pictures_become_pages_and_parts_of_pages() {
    let mut a = app();
    let mut png = vec![];
    image::RgbaImage::from_fn(40, 20, |x, _| image::Rgba([200, 30, 30, (x * 6) as u8]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let s = state(a.send(Req::OpenPicture, Some(&png)).0);
    assert_eq!((s.pages[0].width, s.pages[0].height), (30.0, 15.0));
    let d = a.open(BROWSER).doc;
    let rect = Rect::new(50.0, 500.0, 150.0, 550.0);
    a.send(Req::AddPicture { doc: d, page: 0, kind: "stamp".into(), rect }, Some(&png));
    let it = a.page(d, 0).items.pop().unwrap();
    assert!((it.corners[0].0 - 50.0).abs() < 0.01 && (it.corners[0].1 - 500.0).abs() < 0.01);
    let (_, px) = a.send(Req::Render { doc: d, page: 0, scale: 1.0, clip: Some(rect) }, None);
    let px = px.unwrap();
    let at = |x: usize, y: usize| &px[(y * 100 + x) * 4..][..3];
    assert!(at(3, 25)[1] > 200 && at(97, 25)[1] < 80, "{:?} {:?}", at(3, 25), at(97, 25));
}

#[test]
fn words_added_at_the_end_stay_on_the_line() {
    for file in [BROWSER, OFFICE] {
        let mut a = app();
        let d = a.open(file).doc;
        let v = a.edit(d, "euros.", "euros. Thanks");
        assert_eq!(v.rows.last(), Some(&0), "{:?}", v.text);
        let n = v.carets.len();
        assert!(v.carets.windows(2).all(|w| w[1].0 >= w[0].0 - 0.01), "carets run along the line");
        assert!((v.carets[0].1 - v.carets[n - 1].1).abs() < 0.1);
    }
}

#[test]
fn splitting_gives_one_file_for_each_part() {
    let mut a = app();
    let s = a.open(BROWSER);
    let from = s.doc;
    a.ask(Req::Duplicate { doc: from, pages: vec![0] });
    let r = a.send(Req::Split { doc: from, groups: vec![vec![0], vec![1, 0]], name: "x".into() }, None);
    let zip = r.1.unwrap();
    assert_eq!(&zip[..2], b"PK");
    for name in ["x 1.pdf", "x 2-1.pdf"] {
        assert!(zip.windows(name.len()).any(|w| w == name.as_bytes()), "{name}");
    }
}

#[test]
fn typed_signatures_become_outlines() {
    let mut a = app();
    let (r, _) = a.send(Req::AddFont { file: None, origin: Origin::User }, Some(SANS));
    let Resp::Font(f) = r else { panic!() };
    let Resp::Path(p) = a.ask(Req::TextPath { font: f.file, text: "Ada".into(), size: 60.0 }) else {
        panic!()
    };
    assert!(p.iter().filter(|s| matches!(s, Seg::M(..))).count() >= 5, "letters and their holes");
}

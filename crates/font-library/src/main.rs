use std::path::Path;

fn main() -> font_library::Res<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    match a.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["update"] => font_library::update(),
        ["fetch", dir] => font_library::fetch(Path::new(dir)),
        _ => Err("usage: font-library update | fetch DIR".into()),
    }
}

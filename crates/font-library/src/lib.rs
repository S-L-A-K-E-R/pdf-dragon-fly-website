//! Collects the font library.
//!
//! `font-library update` looks the families of `families.txt` up and writes `fonts.lock.json`.
//! `font-library fetch DIR` downloads the locked files into DIR, checks them, and writes the
//! catalog the app reads. The fonts are served from the app's own address, so that opening a PDF
//! never tells anyone else which fonts it uses.

use dragonfly_engine::library::{Entry, Origin, describe};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use skrifa::{FontRef, MetadataProvider, string::StringId};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

pub type Res<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Serialize, Deserialize, Clone)]
struct Locked {
    url: String,
    /// Path inside the package, for fonts that come from one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    inside: Option<String>,
    file: String,
    sha256: String,
    license: String,
}

fn home() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).into()
}

/// Downloads a file, with a few more tries when the connection drops.
fn get(url: &str) -> Res<Vec<u8>> {
    let mut why = String::new();
    for wait in [0, 2, 5, 15] {
        std::thread::sleep(Duration::from_secs(wait));
        let o = Command::new("curl").args(["-sSfL", "--retry", "3", url]).output()?;
        if o.status.success() {
            return Ok(o.stdout);
        }
        why = format!("{url}: {} {}", o.status, String::from_utf8_lossy(&o.stderr).trim());
    }
    Err(why.into())
}

fn hash(b: &[u8]) -> String {
    Sha256::digest(b).iter().map(|b| format!("{b:02x}")).collect()
}

/// Reads a font out of a Debian package.
fn unpack(deb: &[u8], inside: &str) -> Res<Vec<u8>> {
    // Many fonts share a package: the first one unpacks it while the others wait.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let dir = std::env::temp_dir().join(format!("font-library-{}", hash(deb)));
    let guard = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    if !dir.exists() {
        let file = dir.with_extension("deb");
        std::fs::write(&file, deb)?;
        let part = dir.with_extension("part");
        // What an interrupted run left behind.
        std::fs::remove_dir_all(&part).ok();
        std::fs::create_dir_all(&part)?;
        let done = match Command::new("dpkg-deb").arg("-x").arg(&file).arg(&part).status() {
            Ok(s) => s.success(),
            // The tar of macOS and Windows opens the package and the archive inside it.
            Err(_) => {
                let tar = |f: &Path| {
                    Command::new("tar")
                        .arg("-xf")
                        .arg(f)
                        .current_dir(&part)
                        .status()
                        .is_ok_and(|s| s.success())
                };
                tar(&file)
                    && std::fs::read_dir(&part)?
                        .flatten()
                        .map(|f| f.path())
                        .find(|f| f.file_name().is_some_and(|n| n.to_string_lossy().starts_with("data.tar")))
                        .is_some_and(|f| tar(&f))
            }
        };
        if !done {
            return Err("the package could not be unpacked".into());
        }
        std::fs::rename(part, &dir)?;
    }
    drop(guard);
    Ok(std::fs::read(dir.join(inside))?)
}

/// The license as the font states it. Only licenses that allow redistribution are accepted.
fn license(data: &[u8], given: &str) -> Res<String> {
    let f = FontRef::new(data)?;
    let get = |id| f.localized_strings(id).english_or_first().map(|s| s.chars().collect::<String>());
    let all = [get(StringId::LICENSE_DESCRIPTION), get(StringId::LICENSE_URL), Some(given.into())]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    for (word, name) in [
        ("open font", "OFL-1.1"),
        ("openfont", "OFL-1.1"),
        ("ofl", "OFL-1.1"),
        ("apache", "Apache-2.0"),
        ("ubuntu font", "UFL-1.0"),
        ("ufl", "UFL-1.0"),
        ("gust", "GUST Font License"),
    ] {
        if all.contains(word) {
            return Ok(name.into());
        }
    }
    Err(format!("no open license found: {all}").into())
}

fn slug(s: &str) -> String {
    s.to_lowercase().replace(' ', "-")
}

pub fn update() -> Res<()> {
    let list = std::fs::read_to_string(home().join("families.txt"))?;
    let mut out: Vec<Locked> = vec![];
    for line in list.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        if let Some(rest) = line.strip_prefix("deb ") {
            // deb LICENSE URL FILE...
            let mut it = rest.split_whitespace();
            let (lic, url) = (it.next().ok_or("license")?, it.next().ok_or("url")?);
            let deb = get(url)?;
            for inside in it {
                let data = unpack(&deb, inside)?;
                let file = inside.rsplit('/').next().unwrap().to_lowercase();
                out.push(Locked {
                    url: url.into(),
                    inside: Some(inside.into()),
                    sha256: hash(&data),
                    license: license(&data, lic)?,
                    file,
                });
            }
            continue;
        }
        let (line, given) = line.split_once(" | ").unwrap_or((line, ""));
        let family = line.replace(' ', "+");
        // Ask for each style alone: a family without it answers with an error, not with a fake.
        for (tag, query) in [
            ("regular", "ital,wght@0,400"),
            ("bold", "ital,wght@0,700"),
            ("italic", "ital,wght@1,400"),
            ("bold-italic", "ital,wght@1,700"),
        ] {
            let mut css = get(&format!("https://fonts.googleapis.com/css2?family={family}:{query}"));
            if css.is_err() && !tag.contains("italic") {
                let w = if tag == "bold" { 700 } else { 400 };
                css = get(&format!("https://fonts.googleapis.com/css2?family={family}:wght@{w}"));
                if css.is_err() && tag == "regular" {
                    css = get(&format!("https://fonts.googleapis.com/css2?family={family}"));
                }
            }
            let Ok(css) = css else { continue };
            let css = String::from_utf8(css)?;
            let Some(url) = css.split("url(").nth(1).and_then(|s| s.split(')').next()) else { continue };
            if !url.ends_with(".ttf") && !url.ends_with(".otf") {
                eprintln!("{line} {tag}: unexpected {url}");
                continue;
            }
            let data = get(url)?;
            match license(&data, given) {
                Ok(l) => out.push(Locked {
                    url: url.into(),
                    inside: None,
                    file: format!("{}-{tag}.ttf", slug(line)),
                    sha256: hash(&data),
                    license: l,
                }),
                Err(e) => eprintln!("{line} {tag}: {e}"),
            }
        }
        eprintln!("{line}: {} files so far", out.len());
    }
    std::fs::write(home().join("fonts.lock.json"), serde_json::to_string_pretty(&out)? + "\n")?;
    Ok(())
}

pub fn fetch(dir: &Path) -> Res<()> {
    let lock: Vec<Locked> = serde_json::from_str(&std::fs::read_to_string(home().join("fonts.lock.json"))?)?;
    std::fs::create_dir_all(dir)?;
    // Packages first, so that parallel downloads below only read them.
    let mut debs = std::collections::BTreeMap::new();
    for l in lock.iter().filter(|l| l.inside.is_some()) {
        if !dir.join(&l.file).exists() && !debs.contains_key(&l.url) {
            debs.insert(l.url.clone(), get(&l.url)?);
        }
    }
    let next = AtomicUsize::new(0);
    let made: Mutex<Vec<(usize, Entry)>> = Mutex::new(vec![]);
    let failed: Mutex<Vec<String>> = Mutex::new(vec![]);
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(l) = lock.get(i) else { break };
                    let one = || -> Res<Entry> {
                        let path = dir.join(&l.file);
                        let have = std::fs::read(&path).ok().filter(|b| hash(b) == l.sha256);
                        let data = match (have, &l.inside) {
                            (Some(d), _) => d,
                            (None, Some(p)) => unpack(&debs[&l.url], p)?,
                            (None, None) => get(&l.url)?,
                        };
                        if hash(&data) != l.sha256 {
                            return Err("the file has changed since it was locked".into());
                        }
                        std::fs::write(&path, &data)?;
                        Ok(describe(&data, &l.file, Origin::Library)?)
                    };
                    match one() {
                        Ok(e) => made.lock().unwrap().push((i, e)),
                        Err(e) => failed.lock().unwrap().push(format!("{}: {e}", l.file)),
                    }
                }
            });
        }
    });
    let failed = failed.into_inner().unwrap();
    if !failed.is_empty() {
        return Err(failed.join("\n").into());
    }
    let mut made = made.into_inner().unwrap();
    made.sort_by_key(|m| m.0);
    let entries: Vec<Entry> = made.into_iter().map(|m| m.1).collect();
    std::fs::write(dir.join("catalog.json"), serde_json::to_string(&entries)?)?;
    let mut credits = String::from("Fonts served with PDF Dragonfly, and their licenses\n\n");
    for (l, e) in lock.iter().zip(&entries) {
        credits.push_str(&format!("{} ({}): {}\n", e.family, l.file, l.license));
    }
    std::fs::write(dir.join("LICENSES.txt"), credits)?;
    println!("{} fonts", entries.len());
    Ok(())
}

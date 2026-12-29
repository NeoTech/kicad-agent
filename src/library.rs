//! The symbol and footprint libraries of KiCad 10.

use crate::Res;
use crate::geo::{P, Rect, p};
use crate::sexpr::{Node, parse};
use std::cell::RefCell;
use std::path::{Path, PathBuf};

/// The library of the project itself, `parts:NAME`.
pub const OWN: &str = "parts";

thread_local! {
    static PROJECT: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

/// From here on `parts:` means the library in this project.
pub fn use_project(dir: &Path) {
    PROJECT.with(|q| *q.borrow_mut() = Some(dir.to_path_buf()));
}

fn own() -> Res<PathBuf> {
    PROJECT.with(|q| q.borrow().clone()).ok_or("'parts:' is the library of a project; name the project".into())
}

fn symbols_of(lib: &str) -> Res<PathBuf> {
    if lib == OWN { Ok(own()?.join("parts.kicad_sym")) } else { Ok(share()?.join("symbols").join(format!("{lib}.kicad_sym"))) }
}

fn footprints_of(lib: &str) -> Res<PathBuf> {
    if lib == OWN { Ok(own()?.join("parts.pretty")) } else { Ok(share()?.join("footprints").join(format!("{lib}.pretty"))) }
}

fn swap(path: &Path, text: &str) -> Res<()> {
    let new = path.with_extension("tmp-kicad-agent");
    std::fs::write(&new, text).and_then(|()| std::fs::rename(&new, path)).map_err(|e| format!("{}: {e}", path.display()))
}

/// Names the library of the project in the table that KiCad reads.
fn table(dir: &Path, file: &str, head: &str, place: &str) -> Res<()> {
    let path = dir.join(file);
    let mut node = parse(&std::fs::read_to_string(&path).unwrap_or_else(|_| format!("({head} (version 7))")))?;
    if !node.all("lib").any(|l| l.value("name") == OWN) {
        node.items_mut().push(parse(&format!(
            "(lib (name \"{OWN}\") (type \"KiCad\") (uri \"${{KIPRJMOD}}/{place}\") (options \"\") (descr \"Parts of this project\"))"
        ))?);
        swap(&path, &node.write())?;
    }
    Ok(())
}

/// Puts a symbol into the library of the project; one with the same name is replaced.
pub fn put_symbol(dir: &Path, symbol: Node) -> Res<String> {
    let path = dir.join("parts.kicad_sym");
    let empty = "(kicad_symbol_lib (version 20251024) (generator \"kicad_agent\") (generator_version \"10.0\"))";
    let mut file = parse(&std::fs::read_to_string(&path).unwrap_or_else(|_| empty.into()))?;
    let name = symbol.arg(1).to_string();
    file.items_mut().retain(|n| !(n.is("symbol") && n.arg(1) == name));
    file.items_mut().push(symbol);
    swap(&path, &file.write())?;
    table(dir, "sym-lib-table", "sym_lib_table", "parts.kicad_sym")?;
    Ok(format!("{OWN}:{name}"))
}

pub fn put_footprint(dir: &Path, name: &str, footprint: Node) -> Res<String> {
    let folder = dir.join("parts.pretty");
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    swap(&folder.join(format!("{name}.kicad_mod")), &footprint.write())?;
    table(dir, "fp-lib-table", "fp_lib_table", "parts.pretty")?;
    Ok(format!("{OWN}:{name}"))
}

/// A footprint of the project itself.
pub fn footprint_in(dir: &Path, name: &str) -> Res<Node> {
    let path = dir.join("parts.pretty").join(format!("{name}.kicad_mod"));
    parse(&std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?)
}

/// The `share/kicad` folder with `symbols/` and `footprints/`.
pub fn share() -> Res<PathBuf> {
    let mut places: Vec<PathBuf> = Vec::new();
    if let Some(dir) = std::env::var_os("KICAD_AGENT_SHARE") {
        places.push(dir.into());
    }
    if let Some(home) = std::env::home_dir() {
        places.push(home.join(".cache/kicad-agent/share-10.0.9"));
    }
    places.push(r"C:\Program Files\KiCad\10.0\share\kicad".into());
    places.push("/usr/share/kicad".into());
    if let Some(dir) = places.into_iter().find(|d| d.join("symbols").is_dir() && d.join("footprints").is_dir()) {
        return Ok(dir);
    }
    let dir = crate::model::cache()?.join("share-10.0.9");
    crate::kicad::libraries(&dir).map_err(|e| format!("no KiCad 10 libraries: {e}; set KICAD_AGENT_SHARE to a share/kicad folder"))?;
    Ok(dir)
}

fn split(id: &str) -> Res<(&str, &str)> {
    let (lib, name) = id.split_once(':').ok_or(format!("'{id}' must be LIBRARY:NAME, such as Device:R"))?;
    if [lib, name].iter().any(|s| s.is_empty() || s.contains(['/', '\\']) || s.contains("..")) {
        return Err(format!("'{id}' is not a library name"));
    }
    Ok((lib, name))
}

fn near(id: &str, found: Vec<String>) -> String {
    let hint = if found.is_empty() { String::new() } else { format!("; similar: {}", found.join(", ")) };
    format!("'{id}' is not in the libraries{hint}")
}

/// One symbol, complete: a symbol that extends another one gets the drawing and the pins of its base.
pub fn symbol(id: &str) -> Res<Node> {
    let (lib, name) = split(id)?;
    let missing = || near(id, search_symbols(name, 5).unwrap_or_default().into_iter().map(|x| x.0).collect());
    let text = std::fs::read_to_string(symbols_of(lib)?).map_err(|_| missing())?;
    let file = parse(&text)?;
    let find = |n: &str| file.all("symbol").find(|s| s.arg(1) == n).cloned();
    let mut found = find(name).ok_or_else(missing)?;
    let mut depth = 0;
    while let Some(base_name) = found.get("extends").map(|e| e.arg(1).to_string()) {
        depth += 1;
        let mut base = find(&base_name).ok_or(format!("the base '{base_name}' of '{id}' is missing"))?;
        if depth > 8 {
            return Err(format!("'{id}' extends itself"));
        }
        for item in base.items_mut().iter_mut().filter(|n| n.is("symbol")) {
            let tail = item.arg(1).strip_prefix(&base_name).unwrap_or("").to_string();
            item.items_mut()[1] = Node::Str(format!("{name}{tail}"));
        }
        for prop in found.all("property") {
            match base.property_mut(prop.arg(1)) {
                Some(old) => *old = prop.clone(),
                None => {
                    let place = base.items().iter().position(|n| n.is("symbol")).unwrap_or(base.items().len());
                    base.items_mut().insert(place, prop.clone());
                }
            }
        }
        base.items_mut()[1] = Node::Str(name.into());
        found = base;
    }
    Ok(found)
}

pub fn footprint(id: &str) -> Res<Node> {
    let (lib, name) = split(id)?;
    let path = footprints_of(lib)?.join(format!("{name}.kicad_mod"));
    let text = std::fs::read_to_string(path)
        .map_err(|_| near(id, search_footprints(name, 5).unwrap_or_default()))?;
    parse(&text)
}

fn matches(text: &str, words: &[String]) -> bool {
    let text = text.to_lowercase();
    words.iter().all(|w| text.contains(w))
}

fn words(query: &str) -> Vec<String> {
    query.to_lowercase().split_whitespace().map(String::from).collect()
}

fn best_first<T>(found: &mut Vec<T>, name: impl Fn(&T) -> &str, words: &[String], limit: usize) {
    let short = |s: &str| s.split_once(':').map_or(s, |x| x.1).to_lowercase();
    found.sort_by_cached_key(|f| {
        let n = short(name(f));
        let hits = words.iter().filter(|w| n.contains(w.as_str())).count();
        (words.first() != Some(&n), usize::MAX - hits, n.len(), n)
    });
    found.truncate(limit);
}

/// (id, description), the best hit first.
pub fn search_symbols(query: &str, limit: usize) -> Res<Vec<(String, String)>> {
    let words = words(query);
    let mut found = Vec::new();
    for entry in std::fs::read_dir(share()?.join("symbols")).map_err(|e| e.to_string())?.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "kicad_sym") {
            continue;
        }
        let lib = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        // By lines: the full reader is not needed to look for a name.
        let (mut name, mut keys, mut about) = (String::new(), String::new(), String::new());
        let mut done = |name: &mut String, keys: &mut String, about: &mut String| {
            if !name.is_empty() && matches(&format!("{lib}:{name} {keys} {about}"), &words) {
                found.push((format!("{lib}:{name}"), about.clone()));
            }
            name.clear();
            keys.clear();
            about.clear();
        };
        let inner = |line: &str, start: &str| line.strip_prefix(start).map(|r| r.trim_end_matches(['"', ')']).to_string());
        for line in text.lines() {
            if let Some(n) = inner(line, "\t(symbol \"") {
                done(&mut name, &mut keys, &mut about);
                name = n;
            } else if let Some(k) = inner(line, "\t\t(property \"ki_keywords\" \"") {
                keys = k;
            } else if let Some(d) = inner(line, "\t\t(property \"Description\" \"") {
                about = d;
            }
        }
        done(&mut name, &mut keys, &mut about);
    }
    best_first(&mut found, |f| &f.0, &words, limit);
    Ok(found)
}

pub fn search_footprints(query: &str, limit: usize) -> Res<Vec<String>> {
    let words = words(query);
    let mut found = Vec::new();
    for dir in std::fs::read_dir(share()?.join("footprints")).map_err(|e| e.to_string())?.flatten() {
        let lib = dir.file_name().to_string_lossy().trim_end_matches(".pretty").to_string();
        for file in std::fs::read_dir(dir.path()).into_iter().flatten().flatten() {
            let file = file.file_name().to_string_lossy().into_owned();
            if let Some(name) = file.strip_suffix(".kicad_mod") {
                let id = format!("{lib}:{name}");
                if matches(&id, &words) {
                    found.push(id);
                }
            }
        }
    }
    best_first(&mut found, |f| f, &words, limit);
    Ok(found)
}

#[derive(Clone, Debug)]
pub struct Pin {
    pub number: String,
    pub name: String,
    pub kind: String,
    /// End of the pin where a wire goes, from the origin of the symbol, Y down.
    pub at: P,
    /// Unit step away from the body.
    pub out: P,
    pub length: f64,
}

/// The parts of a symbol that belong to one unit in the normal drawing style.
fn unit_parts(symbol: &Node, unit: u32) -> impl Iterator<Item = &Node> {
    symbol.all("symbol").filter(move |s| {
        let mut tail = s.arg(1).rsplit('_');
        let style = tail.next().unwrap_or("");
        let u: u32 = tail.next().and_then(|u| u.parse().ok()).unwrap_or(0);
        (style == "0" || style == "1") && (u == 0 || u == unit)
    })
}

pub fn units(symbol: &Node) -> u32 {
    symbol.all("symbol").filter_map(|s| s.arg(1).rsplit('_').nth(1)?.parse().ok()).max().unwrap_or(1).max(1)
}

pub fn pins(symbol: &Node, unit: u32) -> Vec<Pin> {
    unit_parts(symbol, unit)
        .flat_map(|s| s.all("pin"))
        .map(|pin| {
            let (x, y, angle) = pin.at();
            Pin {
                number: pin.value("number").into(),
                name: pin.value("name").into(),
                kind: pin.arg(1).into(),
                at: p(x, -y),
                out: p(-1.0, 0.0).rot(angle),
                length: pin.get("length").map_or(0.0, |l| l.num(1)),
            }
        })
        .collect()
}

/// The box of the drawing without the pins, from the origin of the symbol, Y down.
pub fn body(symbol: &Node, unit: u32) -> Option<Rect> {
    fn collect(node: &Node, out: &mut Vec<P>) {
        for item in node.items() {
            match item.head() {
                "start" | "end" | "mid" | "xy" => out.push(p(item.num(1), -item.num(2))),
                "circle" => {
                    let c = item.get("center").map_or(p(0.0, 0.0), |c| p(c.num(1), -c.num(2)));
                    let r = item.get("radius").map_or(0.0, |r| r.num(1));
                    out.extend([c - p(r, r), c + p(r, r)]);
                }
                "pin" | "text" => {}
                _ => collect(item, out),
            }
        }
    }
    let mut points = Vec::new();
    unit_parts(symbol, unit).for_each(|s| collect(s, &mut points));
    Rect::around(points)
}

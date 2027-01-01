//! Finds parts in the shops, and brings one with symbol, footprint and 3D body into the project.

use crate::foot::{self, Kind, Pad};
use crate::project::Project;
use crate::sexpr::Node;
use crate::{Res, easyeda, library, model, net, symbol, verify};
use rusqlite::types::ValueRef;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

const DATABASE: &str = "https://cdfer.github.io/jlcpcb-parts-database/jlcpcb-components.sqlite3";
const COLUMNS: &str = "lcsc, mfr, manufacturer, package, description, stock, price, library_type, preferred, basic, datasheet, category, subcategory, joints";

fn database() -> Res<PathBuf> {
    Ok(model::cache()?.join("parts/jlcpcb.sqlite3"))
}

/// Loads the part list of JLCPCB, about 500 MB.
pub fn update() -> Res<Value> {
    let path = database()?;
    net::file(DATABASE, &path)?;
    let c = open()?;
    let count: i64 = c.query_row("SELECT count(*) FROM jlc_components", [], |r| r.get(0)).map_err(|e| e.to_string())?;
    Ok(json!({ "parts": count, "file": path }))
}

fn open() -> Res<rusqlite::Connection> {
    let path = database()?;
    if !path.is_file() {
        return Err("the part list of JLCPCB is not here yet; load it with parts_update".into());
    }
    rusqlite::Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|e| e.to_string())
}

fn cell(v: ValueRef) -> Value {
    match v {
        ValueRef::Integer(i) => json!(i),
        ValueRef::Real(f) => json!(f),
        ValueRef::Text(t) | ValueRef::Blob(t) => json!(String::from_utf8_lossy(t)),
        ValueRef::Null => Value::Null,
    }
}

fn truth(v: &Value) -> bool {
    v.as_i64().is_some_and(|n| n != 0) || v.as_str().is_some_and(|s| !["", "0", "false", "no"].contains(&s.to_lowercase().as_str()))
}

/// `1-9:0.9966,10-29:0.9081` as [[1, 0.9966], [10, 0.9081]], in US dollars.
fn prices(text: &str) -> Vec<(u64, f64)> {
    text.split(',').filter_map(|s| s.split_once(':')).filter_map(|(n, p)| Some((n.split('-').next()?.trim().parse().ok()?, p.trim().parse().ok()?))).collect()
}

fn tidy(row: &Map<String, Value>) -> Value {
    let v = |k: &str| row.get(k).cloned().unwrap_or(Value::Null);
    let id = v("lcsc").as_i64().unwrap_or(0);
    json!({
        "shop": "JLCPCB/LCSC", "part": format!("C{id}"), "mpn": v("mfr"), "manufacturer": v("manufacturer"), "package": v("package"),
        "about": v("description"), "stock": v("stock"), "prices_usd": prices(v("price").as_str().unwrap_or("")),
        "basic": truth(&v("basic")) || v("library_type") == "base", "preferred": truth(&v("preferred")),
        "datasheet": v("datasheet"), "category": v("subcategory"), "url": format!("https://www.lcsc.com/product-detail/C{id}.html"),
    })
}

fn rows(sql: &str, values: &[&dyn rusqlite::ToSql], mut take: impl FnMut(Map<String, Value>) -> bool) -> Res<()> {
    let c = open()?;
    let e = |e: rusqlite::Error| e.to_string();
    let mut q = c.prepare(sql).map_err(e)?;
    let names: Vec<String> = q.column_names().into_iter().map(String::from).collect();
    let mut found = q.query(values).map_err(e)?;
    while let Some(r) = found.next().map_err(e)? {
        let mut row = Map::new();
        for (i, name) in names.iter().enumerate() {
            row.insert(name.clone(), cell(r.get_ref(i).map_err(e)?));
        }
        if !take(row) {
            break;
        }
    }
    Ok(())
}

/// `10k` is in `10kΩ` but not in `510kΩ`.
fn word_starts(text: &str, word: &str) -> bool {
    text.match_indices(word).any(|(i, _)| {
        let before = text[..i].chars().next_back();
        let first = word.chars().next();
        !(before.is_some_and(|c| c.is_ascii_digit() || c == '.') && first.is_some_and(|c| c.is_ascii_digit()))
    })
}

fn jlcpcb(query: &str, limit: usize, basic: bool) -> Res<Vec<Value>> {
    let words: Vec<String> = query.to_lowercase().split_whitespace().map(String::from).collect();
    if words.is_empty() {
        return Err("'query' is empty".into());
    }
    let place = "(mfr || ' ' || package || ' ' || manufacturer || ' ' || subcategory || ' ' || description)";
    let mut sql = format!("SELECT {COLUMNS} FROM jlc_components WHERE stock > 0");
    if basic {
        sql.push_str(" AND (basic = 1 OR library_type = 'base')");
    }
    let like: Vec<String> = words.iter().map(|w| format!("%{}%", w.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"))).collect();
    let mut values: Vec<&dyn rusqlite::ToSql> = Vec::new();
    for (i, w) in like.iter().enumerate() {
        sql.push_str(&format!(" AND {place} LIKE ?{} ESCAPE '\\'", i + 1));
        values.push(w);
    }
    // The exact name first, then the parts without a loading fee, then the stock.
    let exact = words.join(" ");
    values.push(&exact);
    sql.push_str(&format!(" ORDER BY lower(mfr) = ?{} DESC, basic DESC, preferred DESC, stock DESC", values.len()));
    let mut out = Vec::new();
    rows(&sql, &values, |row| {
        let text = ["mfr", "package", "manufacturer", "subcategory", "description"].iter().filter_map(|k| row[*k].as_str()).collect::<Vec<_>>().join(" ").to_lowercase();
        if words.iter().all(|w| word_starts(&text, w)) {
            out.push(tidy(&row));
        }
        out.len() < limit
    })?;
    Ok(out)
}

fn mouser(query: &str, limit: usize, key: &str) -> Res<Vec<Value>> {
    let body = json!({ "SearchByKeywordRequest": { "keyword": query, "records": limit.min(50), "startingRecord": 0, "searchOptions": "InStock" } });
    let v = net::post(&format!("https://api.mouser.com/api/v1/search/keyword?apiKey={}", net::escape(key)), &[], &body)?;
    if let Some(e) = v["Errors"].as_array().and_then(|e| e.first()) {
        return Err(format!("Mouser: {}", e["Message"]));
    }
    Ok(v["SearchResults"]["Parts"].as_array().into_iter().flatten().map(|q| json!({
        "shop": "Mouser", "part": q["MouserPartNumber"], "mpn": q["ManufacturerPartNumber"], "manufacturer": q["Manufacturer"],
        "about": q["Description"], "stock": q["AvailabilityInStock"],
        "prices": q["PriceBreaks"].as_array().into_iter().flatten().map(|b| json!([b["Quantity"], b["Price"], b["Currency"]])).collect::<Vec<_>>(),
        "datasheet": q["DataSheetUrl"], "url": q["ProductDetailUrl"],
    })).collect())
}

fn digikey(query: &str, limit: usize, id: &str, secret: &str) -> Res<Vec<Value>> {
    let t = net::post_form("https://api.digikey.com/v1/oauth2/token", &[("client_id", id), ("client_secret", secret), ("grant_type", "client_credentials")])?;
    let token = format!("Bearer {}", t["access_token"].as_str().ok_or("DigiKey gave no token")?);
    let v = net::post("https://api.digikey.com/products/v4/search/keyword", &[("X-DIGIKEY-Client-Id", id), ("Authorization", &token)], &json!({ "Keywords": query, "Limit": limit.min(50) }))?;
    Ok(v["Products"].as_array().into_iter().flatten().map(|q| json!({
        "shop": "DigiKey", "part": q["ProductVariations"][0]["DigiKeyProductNumber"], "mpn": q["ManufacturerProductNumber"],
        "manufacturer": q["Manufacturer"]["Name"], "about": q["Description"]["ProductDescription"], "stock": q["QuantityAvailable"],
        "prices": [[1, q["UnitPrice"]]], "datasheet": q["DatasheetUrl"], "url": q["ProductUrl"],
    })).collect())
}

/// One search over all shops. A shop that fails or has no key is named, the others answer.
pub fn search(query: &str, limit: usize, basic: bool) -> Res<Value> {
    let key = |name: &str| std::env::var(name).ok().filter(|k| !k.is_empty());
    let mut found = Vec::new();
    let mut silent = Vec::new();
    let mut add = |shop: &str, r: Res<Vec<Value>>| match r {
        Ok(v) => found.extend(v),
        Err(e) => silent.push(json!({ "shop": shop, "why": e })),
    };
    add("JLCPCB/LCSC", jlcpcb(query, limit, basic));
    if !basic {
        add("Mouser", key("MOUSER_API_KEY").ok_or("no key; set MOUSER_API_KEY".into()).and_then(|k| mouser(query, limit, &k)));
        add("DigiKey", match (key("DIGIKEY_CLIENT_ID"), key("DIGIKEY_CLIENT_SECRET")) {
            (Some(i), Some(s)) => digikey(query, limit, &i, &s),
            _ => Err("no key; set DIGIKEY_CLIENT_ID and DIGIKEY_CLIENT_SECRET".into()),
        });
    }
    Ok(json!({ "found": found, "not_asked": silent }))
}

pub fn number(part: &str) -> Res<i64> {
    part.trim().trim_start_matches(['C', 'c']).parse().map_err(|_| format!("'{part}' is no LCSC number, such as C2040"))
}

/// All that the part list knows about one part.
pub fn row(part: &str) -> Res<Value> {
    let n = number(part)?;
    let mut out = None;
    rows(&format!("SELECT {COLUMNS} FROM jlc_components WHERE lcsc = ?1"), &[&n], |r| {
        out = Some(tidy(&r));
        false
    })?;
    out.ok_or(format!("C{n} is not in the part list"))
}

/// The stock of this minute, when the service answers.
fn live(part: &str) -> Option<Value> {
    let n = number(part).ok()?;
    let v = net::json(&format!("https://jlcsearch.tscircuit.com/api/search?q=C{n}&limit=5")).ok()?;
    let one = v["components"].as_array()?.iter().find(|c| c["lcsc"].as_i64() == Some(n))?;
    Some(json!({ "stock": one["stock"], "price_usd": one["price"] }))
}

pub fn drawing(part: &str) -> Res<easyeda::Part> {
    let n = number(part)?;
    let path = model::cache()?.join(format!("easyeda/C{n}.json"));
    if !path.is_file() {
        let v = net::json(&format!("https://easyeda.com/api/products/C{n}/components?version=6.4.19.5"))?;
        // Kept only when it can be used.
        easyeda::read(&v)?;
        std::fs::create_dir_all(path.parent().ok_or("no folder")?).map_err(|e| e.to_string())?;
        std::fs::write(&path, v.to_string()).map_err(|e| e.to_string())?;
    }
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    easyeda::read(&v)
}

pub fn show(part: &str) -> Res<Value> {
    let mut out = row(part)?;
    out["live"] = live(part).unwrap_or(Value::Null);
    match drawing(part) {
        Ok(d) => out["drawing"] = json!({ "package": d.package, "pins": pins_json(&d.pins), "pads": pads_json(&d.foot.pads), "body_mm": [round(d.foot.body.b.x - d.foot.body.a.x), round(d.foot.body.b.y - d.foot.body.a.y)], "3d": d.body.map(|b| b.title) }),
        Err(e) => out["drawing"] = json!({ "none": e }),
    }
    Ok(out)
}

fn round(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

fn pins_json(pins: &[symbol::Pin]) -> Value {
    pins.iter().map(|q| json!([q.number, q.name, q.kind])).collect()
}

pub fn pads_json(pads: &[Pad]) -> Value {
    pads.iter().map(|q| {
        let mut v = json!({ "pad": q.number, "at": [round(q.at.x), round(q.at.y)], "size": [round(q.size.x), round(q.size.y)] });
        if q.angle != 0.0 {
            v["angle"] = json!(q.angle);
        }
        if q.kind != Kind::Smd {
            v["drill"] = json!([round(q.drill.x), round(q.drill.y)]);
        }
        v
    }).collect()
}

fn names(symbol: &Node) -> Vec<(String, String)> {
    (1..=library::units(symbol)).flat_map(|u| library::pins(symbol, u)).map(|q| (q.number, q.name)).collect()
}

fn borrowed(pins: &[(String, String)]) -> impl Iterator<Item = (&str, &str)> {
    pins.iter().map(|q| (q.0.as_str(), q.1.as_str()))
}

fn plain(s: &str) -> String {
    s.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_uppercase()
}

/// The size code of a chip part: 0402 and its metric name.
fn chip(package: &str) -> Option<&'static str> {
    const SIZES: [(&str, &str); 8] = [("0201", "0201_0603Metric"), ("0402", "0402_1005Metric"), ("0603", "0603_1608Metric"), ("0805", "0805_2012Metric"), ("1206", "1206_3216Metric"), ("1210", "1210_3225Metric"), ("1812", "1812_4532Metric"), ("2512", "2512_6332Metric")];
    let digits: String = package.chars().filter(char::is_ascii_digit).collect();
    SIZES.iter().find(|s| s.0 == digits).map(|s| s.1)
}

/// The smallest distance between two pads: the pitch.
fn pitch(pads: &[Pad]) -> f64 {
    let copper: Vec<&Pad> = pads.iter().filter(|q| q.kind != Kind::Npth).collect();
    let mut best = f64::MAX;
    for (i, a) in copper.iter().enumerate() {
        for b in &copper[i + 1..] {
            if a.number != b.number {
                best = best.min((a.at - b.at).len());
            }
        }
    }
    best
}

/// Footprints of KiCad that can fit, by name.
fn candidates(symbol: Option<&Node>, mpn: &str, package: &str, category: &str, pads: &[Pad]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Some(metric) = chip(package).filter(|_| pads.len() == 2) {
        let c = category.to_lowercase();
        let (lib, letter) = if c.contains("capacitor") || c.contains("mlcc") {
            ("Capacitor_SMD", "C")
        } else if c.contains("light emitting") || c.contains("led") {
            ("LED_SMD", "LED")
        } else if c.contains("inductor") || c.contains("bead") {
            ("Inductor_SMD", "L")
        } else if c.contains("fuse") {
            ("Fuse", "Fuse")
        } else {
            ("Resistor_SMD", "R")
        };
        out.push(format!("{lib}:{letter}_{metric}"));
    }
    if let Some(f) = symbol.map(|s| s.property("Footprint")).filter(|f| f.contains(':')) {
        out.push(f.into());
    }
    let mut look = |words: String| {
        for id in library::search_footprints(&words, 60).unwrap_or_default() {
            if !out.contains(&id) {
                out.push(id);
            }
        }
    };
    look(mpn.to_string());
    named_after(mpn).into_iter().for_each(&mut look);
    let count = pads.iter().filter(|q| q.kind != Kind::Npth).map(|q| q.number.as_str()).collect::<BTreeSet<_>>().len();
    let p = pitch(pads);
    if count > 2 && p < 10.0 {
        let family: String = package.chars().take_while(char::is_ascii_alphabetic).collect();
        let step = format!("p{}mm", crate::sexpr::num(round(p)));
        for n in [count, count - 1] {
            // LQFN is QFN in KiCad.
            for f in [family.as_str(), family.trim_start_matches(['L', 'V', 'W', 'U', 'T', 'H'])] {
                if f.len() > 1 {
                    look(format!("{f}-{n} {step}"));
                    look(format!("{f}-{n}"));
                }
            }
        }
    }
    out.truncate(150);
    out
}

/// The start of the part number that has names, with these names. The end of an order number is the packing.
fn by_start<T>(mpn: &str, least: usize, find: impl Fn(&str) -> Vec<T>) -> Vec<T> {
    let marks: Vec<usize> = mpn.char_indices().map(|c| c.0).chain([mpn.len()]).filter(|n| *n >= least).collect();
    marks.into_iter().rev().take(7).map(|n| find(&mpn[..n])).find(|f| !f.is_empty()).unwrap_or_default()
}

/// Footprints of KiCad that carry the part number in their name.
fn named_after(mpn: &str) -> Vec<String> {
    by_start(mpn, 6, |word| library::search_footprints(word, 5).unwrap_or_default())
}

fn symbol_candidate(mpn: &str, pins: &[symbol::Pin]) -> Option<String> {
    let want = plain(mpn);
    let mut found: Vec<String> = Vec::new();
    // The end of an order number is the packing: it is not in the name of the symbol.
    for cut in 0..=(mpn.len().saturating_sub(5)).min(6) {
        let word = mpn.get(..mpn.len() - cut)?;
        found = library::search_symbols(word, 20).ok()?.into_iter().map(|s| s.0).collect();
        found.retain(|id| {
            let name = plain(id.split_once(':').map_or("", |x| x.1));
            name.starts_with(&plain(word)) && (want.starts_with(&name) || name.starts_with(&want) || name.len() >= want.len().saturating_sub(4))
        });
        if !found.is_empty() {
            break;
        }
    }
    let theirs: Vec<(String, String)> = pins.iter().map(|q| (q.number.clone(), q.name.clone())).collect();
    found.into_iter().find(|id| library::symbol(id).is_ok_and(|s| verify::pins(&names(&s), &theirs)["same"] == true))
}

/// What the caller wants other than the tool's own choice.
#[derive(Default)]
pub struct Wish {
    pub symbol: Option<String>,
    pub footprint: Option<String>,
    /// `shop`: the body of EasyEDA; `made` (default): a simple body of our own.
    pub model: Option<String>,
    pub height: Option<f64>,
}

fn height_in(title: &str) -> Option<f64> {
    title.split(['-', '_']).filter_map(|w| w.strip_prefix('H')).filter_map(|h| h.parse().ok()).find(|h| (0.1..50.0).contains(h))
}

pub fn records(project: &Project) -> Value {
    std::fs::read_to_string(project.dir.join("parts.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_else(|| json!({}))
}

fn keep(project: &Project, all: &Value) -> Res<()> {
    let text = serde_json::to_string_pretty(all).map_err(|e| e.to_string())?;
    { let to = project.dir.join("parts.json"); let new = to.with_extension("tmp-kicad-agent"); std::fs::write(&new, text + "\n").and_then(|()| std::fs::rename(&new, &to)).map_err(|e| e.to_string()) }
}

pub fn add(project: &Project, part: &str, wish: &Wish) -> Res<Value> {
    let info = row(part)?;
    let id = info["part"].as_str().unwrap_or(part).to_string();
    let text = |k: &str| info[k].as_str().unwrap_or("").to_string();
    let (mpn, package, category) = (text("mpn"), text("package"), text("category"));
    let theirs = drawing(&id);
    let mut notes: Vec<String> = Vec::new();
    if let Err(e) = &theirs {
        if wish.symbol.is_none() || wish.footprint.is_none() {
            return Err(format!("{e}; make symbol and footprint from the datasheet (symbol_make, footprint_make) and give both here"));
        }
        notes.push(format!("no second drawing to compare with: {e}"));
    }
    let theirs = theirs.ok();

    // Symbol: the wanted one, else one of KiCad with the same pins, else drawn from the pin list.
    let mut symbol_id = wish.symbol.clone();
    let mut symbol_from = "given";
    if symbol_id.is_none() {
        if let Some(d) = &theirs {
            symbol_id = match (chip(&package).filter(|_| d.pins.len() == 2), category.to_lowercase()) {
                (Some(_), c) if c.contains("capacitor") || c.contains("mlcc") => Some("Device:C".into()),
                (Some(_), c) if c.contains("resistor") => Some("Device:R".into()),
                _ => symbol_candidate(&mpn, &d.pins),
            };
        }
        symbol_from = "KiCad";
    }
    let symbol_id = match (symbol_id, &theirs) {
        (Some(id), _) => id,
        (None, Some(d)) => {
            symbol_from = "EasyEDA pin list";
            let name = easyeda::clean(&mpn);
            let about = format!("{}; pins: {}", text("about"), easyeda::SOURCE);
            let node = symbol::write(&symbol::About { name: &name, letter: &d.letter, about: &about, datasheet: &text("datasheet"), footprint: "" }, &d.pins)?;
            library::put_symbol(&project.dir, node)?
        }
        (None, None) => return Err("no symbol".into()),
    };
    let mut symbol_id = symbol_id;
    let mut node = library::symbol(&symbol_id)?;
    let mut mine = names(&node);
    let mut pin_check = Value::Null;
    if let Some(d) = theirs.as_ref().filter(|_| symbol_from != "EasyEDA pin list") {
        let other: Vec<(String, String)> = d.pins.iter().map(|q| (q.number.clone(), q.name.clone())).collect();
        pin_check = if mine.len() == 2 && chip(&package).is_some() { json!({ "same": true, "pins": 2 }) } else { verify::pins(&mine, &other) };
        if pin_check["same"] != true {
            notes.push(format!("the pins of {symbol_id} and of EasyEDA are not the same; read the datasheet"));
        }
    }

    // Footprint, the same way.
    let mut foot_from = "given";
    let mut foot_id = wish.footprint.clone();
    let mut pad_check = Value::Null;
    if let Some(d) = &theirs {
        let compare = |id: &str| library::footprint(id).ok().map(|n| verify::footprints(&foot::read(&n), &d.foot.pads));
        match &foot_id {
            Some(id) => {
                let m = compare(id).ok_or(format!("there is no footprint {id}"))?;
                // The pins of a symbol that was not given are numbered as the shop numbers its pads.
                if !m.good && wish.symbol.is_none() && verify::other_numbers(&foot::read(&library::footprint(id)?), &d.foot.pads) {
                    return Err(format!("{id} has its pads where EasyEDA has them, but with other numbers, so {symbol_id} would join the wrong pins; give a 'symbol' with the numbers of this footprint too, after you read the datasheet"));
                }
                if !m.good {
                    notes.push(format!("the pads of {id} and of EasyEDA are not the same; read the datasheet"));
                }
                pad_check = m.report;
            }
            None => {
                let mut tried = 0;
                let best = candidates(Some(&node), &mpn, &package, &category, &d.foot.pads)
                    .into_iter()
                    .filter_map(|id| compare(&id).map(|m| (id, m)))
                    .inspect(|_| tried += 1)
                    .filter(|(_, m)| m.good)
                    .min_by(|a, b| {
                        let miss = |m: &verify::Match| m.report["largest_shift_mm"].as_f64().unwrap_or(9.0) - m.report["smallest_cover"].as_f64().unwrap_or(0.0);
                        // The names with extra holes or hand-solder pads are longer.
                        ((miss(&a.1) * 20.0).round(), a.0.len()).partial_cmp(&((miss(&b.1) * 20.0).round(), b.0.len())).unwrap_or(std::cmp::Ordering::Equal)
                    });
                if let Some((id, m)) = best {
                    foot_from = "KiCad";
                    pad_check = m.report;
                    foot_id = Some(id);
                } else {
                    notes.push(format!("no footprint of KiCad has the same pads ({tried} compared)"));
                    let named = named_after(&mpn);
                    if !named.is_empty() {
                        notes.push(format!("KiCad has a footprint with this part number in its name: {}; its pads or pad names are not those of EasyEDA; compare both with the datasheet and give the right one as 'footprint'", named.join(", ")));
                    }
                }
            }
        }
    }
    // A diode or a capacitor turned round looks the same by its pads: the names of its pins tell it.
    if let Some(id) = &foot_id {
        if reversed(id, borrowed(&mine)) {
            let other = theirs.as_ref().filter(|_| symbol_from != "given").and_then(|d| renumbered(&d.pins, !id.contains(":CP_")).map(|q| (d, q)));
            let Some((d, list)) = other else {
                return Err(format!("{symbol_id} does not have its cathode (or plus) on pin 1, as {id} has it on pad 1; the part would be mounted the wrong way round: give a 'symbol' that fits"));
            };
            // Its own name: a sheet keeps the old symbol of parts that are there already.
            let name = format!("{}_pin1", easyeda::clean(&mpn));
            let about = format!("{}; pins numbered as {id}; pins: {}", text("about"), easyeda::SOURCE);
            let drawn = symbol::write(&symbol::About { name: &name, letter: &d.letter, about: &about, datasheet: &text("datasheet"), footprint: "" }, &list)?;
            symbol_id = library::put_symbol(&project.dir, drawn)?;
            node = library::symbol(&symbol_id)?;
            mine = names(&node);
            (symbol_from, pin_check) = ("EasyEDA pin list", Value::Null);
            notes.push(format!("EasyEDA numbers the two pins the other way round than {id}: {symbol_id} has the numbers of the footprint"));
        }
    } else if let (Some(d), "given") = (&theirs, symbol_from) {
        // The footprint of the shop has the numbers of the shop.
        let a = ends(borrowed(&mine));
        let b = ends(d.pins.iter().map(|q| (q.number.as_str(), q.name.as_str())));
        if let (Some(a), Some(b)) = (a, b)
            && a != b
        {
            return Err(format!("{symbol_id} numbers its two pins the other way round than the footprint of EasyEDA: give a 'footprint' that fits, or no 'symbol'"));
        }
    }
    let height = wish.height.or_else(|| theirs.as_ref().and_then(|d| height_in(&d.body.as_ref()?.title)));
    let mut body = Value::Null;
    let foot_id = match (foot_id, &theirs) {
        (Some(id), _) => {
            if let Some(m) = library::footprint(&id)?.get("model").map(|m| m.arg(1).to_string()) {
                body = match model::official(&m) {
                    Ok(_) => json!({ "from": "KiCad", "file": m }),
                    Err(e) => json!({ "from": "KiCad", "file": m, "not_here": e }),
                };
            }
            id
        }
        (None, Some(d)) => {
            foot_from = "EasyEDA";
            let mut f = d.foot.clone();
            let file = format!("{}.step", f.name);
            let to = project.dir.join("3d").join(&file);
            std::fs::create_dir_all(project.dir.join("3d")).map_err(|e| e.to_string())?;
            let shop = wish.model.as_deref() == Some("shop");
            match d.body.as_ref().filter(|_| shop) {
                Some(b) => {
                    net::file(&format!("https://modules.easyeda.com/qAxj6KHrDKw4blvCG8QJPs7Y/{}", b.uuid), &to)?;
                    f.model = Some(foot::Model { file, ..b.model.clone() });
                    body = json!({ "from": "EasyEDA", "title": b.title });
                }
                None => {
                    let h = height.unwrap_or(1.0);
                    if height.is_none() {
                        notes.push("the height of the part is not known; the 3D body is 1 mm high; give 'height'".into());
                    }
                    model::make(&f, model::guess(&f), h, &to)?;
                    f.model = Some(foot::Model { file, offset: [0.0; 3], rotate: [0.0; 3] });
                    body = json!({ "from": "made", "height_mm": h });
                }
            }
            library::put_footprint(&project.dir, &f.name, f.write()?)?
        }
        (None, None) => return Err("no footprint".into()),
    };
    let footprint = library::footprint(&foot_id)?;
    let mechanical = without_pin(&symbol_id, &node, &footprint)?;
    if !mechanical.is_empty() {
        notes.push(format!("the mechanical pads {} have no pin in {symbol_id}: they are on no net", mechanical.join(", ")));
    }
    let pads: Vec<String> = footprint.all("pad").map(|q| q.arg(1).to_string()).collect();
    let without: Vec<&String> = mine.iter().map(|q| &q.0).filter(|n| !pads.contains(n)).collect();
    if !without.is_empty() {
        return Err(format!("{foot_id} has no pad for pin {without:?} of {symbol_id}"));
    }
    let two = |from: &str, check: &Value| from == "KiCad" && check["same"] == true;
    let record = json!({
        "part": id, "mpn": mpn, "manufacturer": info["manufacturer"], "package": package, "about": info["about"], "datasheet": info["datasheet"],
        "symbol": { "id": symbol_id, "from": symbol_from, "against_second_source": pin_check },
        "footprint": { "id": foot_id, "from": foot_from, "against_second_source": pad_check },
        "model": body,
        "checked": { "pins": if two(symbol_from, &pin_check) { "two sources agree" } else { "no" }, "pads": if two(foot_from, &pad_check) { "two sources agree" } else { "no" } },
    });
    let mut all = records(project);
    all[&id] = record.clone();
    keep(project, &all)?;
    let mut out = record;
    out["stock"] = info["stock"].clone();
    out["prices_usd"] = info["prices_usd"].clone();
    out["basic"] = info["basic"].clone();
    out["notes"] = json!(notes);
    Ok(out)
}

/// The pad numbers of the two ends of a polar part: cathode and anode, or plus and minus.
pub fn ends<'a>(pins: impl Iterator<Item = (&'a str, &'a str)>) -> Option<[String; 2]> {
    let pins: BTreeMap<&str, String> = pins.map(|(number, name)| (number, name.to_uppercase())).collect();
    let find = |names: &[&str]| pins.iter().find(|q| names.contains(&q.1.as_str())).map(|q| q.0.to_string());
    let pair = |a: &[&str], b: &[&str]| Some([find(a)?, find(b)?]);
    if pins.len() != 2 {
        return None;
    }
    pair(&["K", "C", "CATHODE"], &["A", "ANODE"]).or_else(|| pair(&["+"], &["-"]))
}

/// The cathode and the anode of a diode. Some drawings of the shop name them "-" and "+" (B5819W, C8598): there
/// "-" is the cathode, while on a capacitor "+" is the pad that counts.
pub fn diode_ends<'a>(pins: impl Iterator<Item = (&'a str, &'a str)>) -> Option<[String; 2]> {
    let pins: Vec<(&str, &str)> = pins.collect();
    let [a, b] = ends(pins.iter().copied())?;
    Some(if pins.iter().any(|q| q.1 == "+") { [b, a] } else { [a, b] })
}

/// In KiCad's footprints of diodes, LEDs and polar capacitors pad 1 is the cathode or the plus. True when
/// these pins of such a footprint have it the other way round.
pub fn reversed<'a>(footprint: &str, pins: impl Iterator<Item = (&'a str, &'a str)>) -> bool {
    let name = footprint.rsplit(':').next().unwrap_or(footprint);
    ["D_", "LED_", "CP_"].iter().any(|s| name.starts_with(s)) && ends(pins).is_some_and(|e| e[0] != "1")
}

/// The shop's pins with the numbers of such a footprint.
fn renumbered(pins: &[symbol::Pin], diode: bool) -> Option<Vec<symbol::Pin>> {
    let named = pins.iter().map(|q| (q.number.as_str(), q.name.as_str()));
    let ends = if diode { diode_ends(named) } else { ends(named) }?;
    let number = |old: &str| if old == ends[0] { "1" } else { "2" };
    Some(pins.iter().map(|q| symbol::Pin { number: number(&q.number).into(), ..q.clone() }).collect())
}

/// A shield or a mounting pad, by its number.
fn mechanical(pad: &str) -> bool {
    ["MP", "MH", "SH", "SHIELD"].contains(&pad.to_uppercase().trim_end_matches(|c: char| c.is_ascii_digit()))
}

/// Refuses a footprint with a pad that no pin of the symbol can reach. Gives the mechanical pads without a pin.
pub fn without_pin(id: &str, symbol: &Node, footprint: &Node) -> Res<Vec<String>> {
    let pins: BTreeSet<String> = names(symbol).into_iter().map(|q| q.0).collect();
    let pads: BTreeSet<String> = foot::read(footprint).into_iter().filter(|q| q.kind != Kind::Npth && !q.number.is_empty()).map(|q| q.number).collect();
    let (quiet, open): (Vec<String>, Vec<String>) = pads.into_iter().filter(|q| !pins.contains(q)).partition(|q| mechanical(q));
    if open.is_empty() {
        return Ok(quiet);
    }
    let what = if pins.is_empty() { "has no pins at all".to_string() } else { format!("has no pin for pad {}", open.join(", ")) };
    Err(format!("{id} {what}, so the part cannot be wired; give a 'symbol' that fits the footprint, or draw one from the datasheet (symbol_make) and run part_add with it"))
}

/// Compares a part of the project with what was read in the datasheet, and writes the result down.
pub fn check(project: &Project, part: &str, pins: Option<&[Value]>, numbers: Option<&Value>, page: &str) -> Res<Value> {
    let mut all = records(project);
    let id = format!("C{}", number(part)?);
    let record = all.get_mut(&id).ok_or(format!("{id} is not in the project; bring it in with part_add"))?;
    let mut out = json!({ "part": id });
    if let Some(list) = pins {
        let read: Vec<(String, String)> = symbol::from_json(list)?.into_iter().map(|q| (q.number, q.name)).collect();
        let r = verify::pins(&names(&library::symbol(record["symbol"]["id"].as_str().unwrap_or(""))?), &read);
        record["checked"]["pins"] = json!(if r["same"] == true { format!("datasheet {page}") } else { "WRONG: differs from the datasheet".into() });
        out["pins"] = r;
    }
    if let Some(n) = numbers {
        let f = foot::from_numbers("datasheet", n)?;
        let m = verify::footprints(&foot::read(&library::footprint(record["footprint"]["id"].as_str().unwrap_or(""))?), &f.pads);
        record["checked"]["pads"] = json!(if m.good { format!("datasheet {page}") } else { "WRONG: differs from the datasheet".into() });
        out["pads"] = m.report;
    }
    if pins.is_none() && numbers.is_none() {
        return Err("give 'pins' or 'numbers' as the datasheet has them".into());
    }
    out["checked"] = record["checked"].clone();
    keep(project, &all)?;
    Ok(out)
}

/// Parts whose pins or pads no second source confirmed.
pub fn unchecked(project: &Project) -> Vec<String> {
    records(project).as_object().into_iter().flatten().flat_map(|(id, r)| {
        ["pins", "pads"].into_iter().filter_map(move |k| {
            let state = r["checked"][k].as_str().unwrap_or("no");
            (state == "no" || state.starts_with("WRONG")).then(|| format!("{id} {} ({}): {k} {}", r["mpn"].as_str().unwrap_or(""), r["footprint"]["id"].as_str().unwrap_or(""), if state == "no" { "not checked" } else { state }))
        })
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_led_gets_the_numbers_of_the_footprint_of_kicad() {
        let led = |names: [&str; 2]| symbol::from_json(&[json!({ "number": 1, "name": names[0] }), json!({ "number": 2, "name": names[1] })]).unwrap();
        let tell = |pins: &[symbol::Pin], footprint: &str| reversed(footprint, pins.iter().map(|q| (q.number.as_str(), q.name.as_str())));
        let (anode_first, cathode_first) = (led(["A", "K"]), led(["K", "A"]));
        assert!(tell(&anode_first, "LED_SMD:LED_0603_1608Metric") && !tell(&cathode_first, "LED_SMD:LED_0603_1608Metric"));
        // The shop's own footprint has no such rule.
        assert!(!tell(&anode_first, "parts:LED-SMD_L1.6-W0.8"));
        assert!(tell(&led(["-", "+"]), "Capacitor_SMD:CP_Elec_6.3x7.7") && !tell(&led(["~", "~"]), "Diode_SMD:D_SMA"));
        let new = renumbered(&anode_first, true).unwrap();
        assert_eq!(new.iter().map(|q| (q.number.as_str(), q.name.as_str())).collect::<Vec<_>>(), [("2", "A"), ("1", "K")]);
        assert!(!tell(&new, "LED_SMD:LED_0603_1608Metric"));
    }

    #[test]
    fn a_pad_without_a_pin_is_refused_unless_it_is_mechanical() {
        let pins = symbol::from_json(&[json!({ "number": 1 }), json!({ "number": 2 })]).unwrap();
        let two = symbol::write(&symbol::About { name: "X", letter: "U", about: "", datasheet: "", footprint: "" }, &pins).unwrap();
        let empty = symbol::write(&symbol::About { name: "E", letter: "U", about: "", datasheet: "", footprint: "" }, &[]).unwrap();
        let foot = |numbers: &[&str]| {
            let pads: String = numbers.iter().map(|n| format!("(pad \"{n}\" smd rect (at 0 0) (size 1 1) (layers \"F.Cu\"))")).collect();
            crate::sexpr::parse(&format!("(footprint \"f\" {pads})")).unwrap()
        };
        assert_eq!(without_pin("s", &two, &foot(&["1", "2", "SH1", "MP", ""])).unwrap(), ["MP", "SH1"]);
        let e = without_pin("s", &two, &foot(&["1", "2", "3", "4"])).unwrap_err();
        assert!(e.contains("pad 3, 4"), "{e}");
        assert!(without_pin("s", &empty, &foot(&["1"])).unwrap_err().contains("no pins"));
        assert_eq!(without_pin("s", &empty, &foot(&[""])), Ok(vec![]));
    }

    #[test]
    fn words_and_prices() {
        assert!(word_starts("0402 10kω", "10k") && !word_starts("0402 510kω", "10k") && !word_starts("1.10k", "10k"));
        assert!(word_starts("w25q128jvsiq", "q128"));
        assert_eq!(prices("1-9:0.9966,10-29:0.9081"), [(1, 0.9966), (10, 0.9081)]);
        assert_eq!(chip("0402"), Some("0402_1005Metric"));
        assert_eq!(chip("SOIC-8"), None);
        assert_eq!(height_in("SOIC-8_L5.3-W5.3-H1.9-LS7.9-P1.27"), Some(1.9));
        assert_eq!(number("C2040"), Ok(2040));
        let names = ["TYPE-C-31-M-12"];
        let find = |w: &str| names.iter().filter(|n| n.starts_with(w)).collect::<Vec<_>>();
        assert_eq!(by_start("TYPE-C-31-M-12-TR", 6, find).len(), 1);
        assert!(by_start("TYPE-A", 6, find).is_empty() && by_start("\u{b5}A", 6, find).is_empty());
        assert!(number("RP2040").is_err());
    }
}

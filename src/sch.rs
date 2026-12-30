//! The schematic: parts, wires, labels. KiCad's own netlist is the judge after each change.

use crate::geo::{P, Rect, p, point_to_segment};
use crate::library::{self, Pin};
use crate::project::Project;
use crate::sexpr::{Node, make, num, quote};
use crate::{Res, kicad, search};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};

const GRID: f64 = 1.27;

pub fn uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}

pub fn empty(paper: &str) -> Node {
    make(&format!(
        "(kicad_sch (version 20260306) (generator \"kicad_agent\") (generator_version \"10.0\") (uuid \"{}\") \
         (paper \"{paper}\") (lib_symbols) (sheet_instances (path \"/\" (page \"1\"))) (embedded_fonts no))",
        uuid()
    ))
}

fn snap(v: f64) -> f64 {
    (v / GRID).round() * GRID
}

pub struct Part {
    pub index: usize,
    pub id: String,
    pub reference: String,
    pub value: String,
    pub footprint: String,
    pub unit: u32,
    pub at: P,
    pub angle: f64,
    pub pins: Vec<Pin>,
    /// The body without the pins, on the sheet.
    pub body: Rect,
}

impl Part {
    fn is_power(&self) -> bool {
        self.reference.starts_with('#')
    }

    /// The body with the pins.
    fn bounds(&self) -> Rect {
        Rect::around(self.body.corners().into_iter().chain(self.pins.iter().map(|q| q.at))).unwrap_or(self.body)
    }
}

/// Pins and body of a library symbol at a place on the sheet.
fn put(symbol: &Node, unit: u32, at: P, angle: f64, mirror: &str) -> (Vec<Pin>, Rect) {
    let turn = |q: P| {
        let q = q.rot(angle);
        match mirror {
            "x" => p(q.x, -q.y),
            "y" => p(-q.x, q.y),
            _ => q,
        }
    };
    let mut pins = library::pins(symbol, unit);
    for pin in &mut pins {
        pin.at = turn(pin.at) + at;
        pin.out = turn(pin.out);
    }
    let body = library::body(symbol, unit)
        .and_then(|b| Rect::around(b.corners().map(|c| turn(c) + at)))
        .unwrap_or(Rect { a: at, b: at });
    (pins, body)
}

pub fn parts(sheet: &Node) -> Res<Vec<Part>> {
    let none = Node::List(vec![]);
    let library = sheet.get("lib_symbols").unwrap_or(&none);
    let mut out = Vec::new();
    for (index, s) in sheet.items().iter().enumerate().filter(|(_, n)| n.is("symbol")) {
        let id = s.value("lib_id").to_string();
        let name = s.get("lib_name").map_or(id.as_str(), |n| n.arg(1));
        let symbol = library
            .all("symbol")
            .find(|l| l.arg(1) == name)
            .ok_or(format!("the schematic has no drawing for {name}"))?;
        let (x, y, angle) = s.at();
        let unit = s.value("unit").parse().unwrap_or(1);
        let (pins, body) = put(symbol, unit, p(x, y), angle, s.value("mirror"));
        out.push(Part {
            index,
            id,
            reference: s.property("Reference").into(),
            value: s.property("Value").into(),
            footprint: s.property("Footprint").into(),
            unit,
            at: p(x, y),
            angle,
            pins,
            body,
        });
    }
    Ok(out)
}

pub type Nets = BTreeMap<String, BTreeSet<(String, String)>>;

/// Net name to (part, pin), as KiCad reads the schematic.
pub fn nets(project: &Project) -> Res<Nets> {
    Ok(nets_of(&kicad::netlist(&project.dir, &project.file("kicad_sch"))?))
}

pub fn nets_of(netlist: &Node) -> Nets {
    let mut out = Nets::new();
    for net in netlist.get("nets").into_iter().flat_map(|n| n.all("net")) {
        let nodes = net.all("node").map(|n| (n.value("ref").to_string(), n.value("pin").to_string())).collect();
        out.insert(net.value("name").into(), nodes);
    }
    out
}

pub fn nets_json(nets: &Nets) -> Value {
    let named = nets.iter().filter(|(n, _)| !n.starts_with("unconnected-"));
    named
        .map(|(n, pins)| (n.clone(), pins.iter().map(|(r, q)| json!(format!("{r}.{q}"))).collect::<Vec<_>>().into()))
        .collect::<serde_json::Map<_, _>>()
        .into()
}

/// How KiCad writes the name of a label of this sheet.
fn local(project: &Project, name: &str) -> String {
    project.sheet.as_ref().map_or(format!("/{name}"), |s| format!("/{s}/{name}"))
}

/// The parts of all other sheets, for numbers that nobody has.
fn elsewhere(project: &Project) -> Res<Vec<Part>> {
    let mut out = Vec::new();
    for other in project.each_sheet()?.iter().filter(|q| q.sheet != project.sheet) {
        out.extend(parts(&other.load("kicad_sch")?)?);
    }
    Ok(out)
}

/// Adds an empty subsheet, and its box on the first sheet. Nets between sheets are global labels and power symbols.
pub fn sheet(project: &Project, name: &str, paper: &str) -> Res<Value> {
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || "-_".contains(c)) {
        return Err("name: use letters, digits, '-' and '_' only".into());
    }
    if !["A4", "A3", "A2"].contains(&paper) {
        return Err("paper: A4, A3 or A2".into());
    }
    let project = project.on(None);
    let file = project.dir.join(format!("{name}.kicad_sch"));
    if file.exists() {
        return Err(format!("{} is there already", file.display()));
    }
    let mut root = project.load("kicad_sch")?;
    let page = root.all("sheet").count() + 2;
    let (w, h) = (50.8, 12.7);
    let size = Rect { a: p(0.0, 0.0), b: p(w, h) };
    let all = parts(&root)?;
    let at = place(&root, &all, |at| Rect { a: at + size.a - p(5.0, 5.0), b: at + size.b + p(5.0, 5.0) })?;
    let text = |key: &str, value: &str, y: f64, side: &str| {
        format!("(property \"{key}\" {} (at {} {} 0) (effects (font (size 1.27 1.27)) (justify left {side})))", quote(value), num(at.x), num(y))
    };
    let node = make(&format!(
        "(sheet (at {} {}) (size {w} {h}) (exclude_from_sim no) (in_bom yes) (on_board yes) (dnp no) (stroke (width 0.1524) (type solid)) \
         (fill (color 0 0 0 0.0000)) (uuid \"{}\") {} {} (instances (project {} (path \"/{}\" (page \"{page}\")))))",
        num(at.x), num(at.y), uuid(), text("Sheetname", name, at.y - 0.7, "bottom"), text("Sheetfile", &format!("{name}.kicad_sch"), at.y + h + 0.6, "top"),
        quote(&project.name), root.value("uuid")
    ));
    insert(&mut root, node);
    let mut empty = empty(paper);
    empty.remove("sheet_instances");
    let before = nets(&project)?;
    project.on(Some(name)).save("kicad_sch", &empty)?;
    project.save("kicad_sch", &root)?;
    expect(&project, groups(&before))?;
    Ok(json!({ "sheet": name, "page": page }))
}

pub fn read(project: &Project) -> Res<Value> {
    let nets = nets(project)?;
    let net_of: HashMap<_, _> =
        nets.iter().flat_map(|(n, pins)| pins.iter().map(move |q| (q.clone(), n.as_str()))).collect();
    let mut list = Vec::new();
    let sheets = if project.sheet.is_some() { vec![project.on(project.sheet.as_deref())] } else { project.each_sheet()? };
    for here in &sheets {
        for part in parts(&here.load("kicad_sch")?)?.iter().filter(|q| !q.is_power()) {
        let pins: Vec<Value> = part
            .pins
            .iter()
            .map(|q| {
                let net = net_of.get(&(part.reference.clone(), q.number.clone())).copied().unwrap_or("");
                let net = if net.starts_with("unconnected-") { Value::Null } else { json!(net) };
                json!({ "pin": q.number, "name": q.name, "type": q.kind, "net": net })
            })
            .collect();
        list.push(json!({
            "ref": part.reference, "sheet": here.sheet, "symbol": part.id, "value": part.value, "footprint": part.footprint,
            "unit": part.unit, "at": [part.at.x, part.at.y], "angle": part.angle, "pins": pins,
        }));
        }
    }
    Ok(json!({ "parts": list, "nets": nets_json(&nets) }))
}

fn insert(sheet: &mut Node, node: Node) {
    let end = sheet.items().iter().position(|n| n.is("sheet_instances")).unwrap_or(sheet.items().len());
    sheet.items_mut().insert(end, node);
}

struct New<'a> {
    id: &'a str,
    reference: &'a str,
    value: &'a str,
    footprint: &'a str,
    unit: u32,
    at: P,
    angle: f64,
}

fn insert_symbol(sheet: &mut Node, project: &Project, new: &New) -> Res<()> {
    let symbol = library::symbol(new.id)?;
    let mut stored = symbol.clone();
    stored.items_mut()[1] = Node::Str(new.id.into());
    if sheet.get("lib_symbols").is_none() {
        return Err("the schematic has no lib_symbols".into());
    }
    if let Some(library) = sheet.get_mut("lib_symbols")
        && !library.all("symbol").any(|s| s.arg(1) == new.id)
    {
        library.items_mut().push(stored);
    }
    let root = match &project.sheet {
        None => sheet.value("uuid").to_string(),
        Some(name) => {
            let id = project.sheets()?.into_iter().find(|s| s.0 == *name).ok_or("the sheet has no box on the first sheet")?.1;
            format!("{}/{id}", project.on(None).load("kicad_sch")?.value("uuid"))
        }
    };
    let flag = |name: &str| if symbol.value(name) == "no" { "no" } else { "yes" };
    let (pins, body) = put(&symbol, new.unit, new.at, new.angle, "");
    let mut node = make(&format!(
        "(symbol (lib_id {}) (at {} {} {}) (unit {}) (body_style 1) (exclude_from_sim no) (in_bom {}) (on_board {}) \
         (in_pos_files {}) (dnp no) (uuid \"{}\"))",
        quote(new.id),
        num(new.at.x),
        num(new.at.y),
        num(new.angle),
        new.unit,
        flag("in_bom"),
        flag("on_board"),
        flag("in_pos_files"),
        uuid()
    ));
    // The texts stand beside the part: right of a tall one, above and below a flat one.
    let tall = pins.iter().any(|q| q.out.y != 0.0) && !pins.iter().any(|q| q.out.x != 0.0);
    let power = symbol.get("power").is_some();
    for prop in symbol.all("property").filter(|q| !q.arg(1).starts_with("ki_")) {
        let name = prop.arg(1);
        let mut prop = prop.clone();
        let value = match name {
            "Reference" => new.reference,
            "Value" => new.value,
            "Footprint" => new.footprint,
            _ => prop.arg(2),
        }
        .to_string();
        prop.items_mut()[2] = Node::Str(value);
        let (x, y, text_angle) = prop.at();
        let shown = prop.value("hide") != "yes" && matches!(name, "Reference" | "Value");
        if shown && !power {
            let first = name == "Reference";
            let (q, justify) = if pins.len() > 4 || body.b.x - body.a.x > 12.0 {
                // A chip: at the left corner, or beside the pins that leave there.
                let up = if first { -1.0 } else { 1.0 };
                let beside = pins.iter().filter(|q| q.out.y * up > 0.5).map(|q| q.at.x + 2.0 * GRID).fold(body.a.x, f64::max);
                (p(beside, if first { body.a.y - GRID } else { body.b.y + GRID }), "(justify left)")
            } else if tall {
                (p(body.b.x + GRID, body.centre().y + if first { -GRID } else { GRID }), "(justify left)")
            } else {
                (p(body.centre().x, if first { body.a.y - 2.0 * GRID } else { body.b.y + 2.0 * GRID }), "")
            };
            // The angle in the file is the one before the turn of the part.
            let text_angle = if new.angle.rem_euclid(180.0) == 90.0 { 90 } else { 0 };
            prop.set(make(&format!("(at {} {} {text_angle})", num(q.x), num(q.y))));
            prop.set(make(&format!("(effects (font (size 1.27 1.27)) {justify})")));
        } else {
            let q = p(x, -y).rot(new.angle) + new.at;
            prop.set(make(&format!("(at {} {} {})", num(q.x), num(q.y), num(text_angle))));
        }
        node.items_mut().push(prop);
    }
    for pin in &pins {
        node.items_mut().push(make(&format!("(pin {} (uuid \"{}\"))", quote(&pin.number), uuid())));
    }
    node.items_mut().push(make(&format!(
        "(instances (project {} (path \"/{root}\" (reference {}) (unit {}))))",
        quote(&project.name),
        quote(new.reference),
        new.unit
    )));
    insert(sheet, node);
    Ok(())
}

fn next_reference<'a>(parts: impl Iterator<Item = &'a Part> + Clone, prefix: &str) -> String {
    let used = |n: &u32| parts.clone().any(|q| q.reference == format!("{prefix}{n}"));
    let number = (1..).find(|n| !used(n)).unwrap_or(1);
    format!("{prefix}{number}")
}

fn wires(sheet: &Node) -> Vec<(P, P)> {
    sheet
        .all("wire")
        .filter_map(|w| {
            let mut q = w.get("pts")?.all("xy").map(|xy| p(xy.num(1), xy.num(2)));
            Some((q.next()?, q.next()?))
        })
        .collect()
}

/// A part with the space for its texts and for the labels and power symbols at its pins.
fn with_room(pins: &[Pin], body: Rect) -> Rect {
    let ends = pins.iter().flat_map(|q| [q.at, q.at + q.out * if q.out.x == 0.0 { 7.62 } else { 12.7 }]);
    let r = Rect::around(body.corners().into_iter().chain(ends)).unwrap_or(body);
    let texts = if pins.iter().all(|q| q.out.x == 0.0) { 10.16 } else { 2.54 };
    Rect { a: r.a - p(1.27, 3.81), b: r.b + p(texts, 3.81) }
}

/// Width and height of the sheet, lying.
fn paper(sheet: &Node) -> (f64, f64) {
    match sheet.value("paper") {
        "A3" => (420.0, 297.0),
        "A2" => (594.0, 420.0),
        _ => (297.0, 210.0),
    }
}

fn free_place(sheet: &Node, all: &[Part], symbol: &Node, unit: u32, angle: f64) -> Res<P> {
    place(sheet, all, |at| {
        let (pins, body) = put(symbol, unit, at, angle, "");
        with_room(&pins, body)
    })
}

/// The first place in reading order where `space` meets nothing.
fn place(sheet: &Node, all: &[Part], space: impl Fn(P) -> Rect) -> Res<P> {
    let boxes = sheet.all("sheet").filter_map(|s| {
        let (at, size) = (s.at(), s.get("size")?);
        Some(Rect { a: p(at.0, at.1), b: p(at.0 + size.num(1), at.1 + size.num(2)) }.grow(5.0))
    });
    let taken: Vec<Rect> = all
        .iter()
        .map(|q| with_room(&q.pins, q.body))
        .chain(wires(sheet).into_iter().filter_map(|(a, b)| Rect::around([a, b])))
        .chain(boxes)
        .collect();
    let (w, h) = paper(sheet);
    // The title block is at the bottom right.
    let paper = Rect { a: p(12.0, 12.0), b: p(w - 12.0, h - 50.0) };
    for row in 0..(h / 5.08) as u32 {
        for column in 0..(w / 5.08) as u32 {
            let at = p(25.4 + f64::from(column) * 5.08, 25.4 + f64::from(row) * 5.08);
            let b = space(at);
            if paper.holds(b) && !taken.iter().any(|t| t.meets(b)) {
                return Ok(at);
            }
        }
    }
    Err("no free place on the sheet; give 'at', or make a subsheet with sch_sheet".into())
}

#[derive(Default)]
pub struct Add {
    pub symbol: String,
    pub reference: Option<String>,
    pub value: Option<String>,
    pub footprint: Option<String>,
    pub at: Option<P>,
    pub angle: f64,
    pub unit: u32,
}

fn straight(angle: f64) -> Res<f64> {
    let angle = angle.rem_euclid(360.0);
    if angle % 90.0 == 0.0 { Ok(angle) } else { Err("angle: 0, 90, 180 or 270".into()) }
}

pub fn add(project: &Project, new: &Add) -> Res<Value> {
    let mut sheet = project.load("kicad_sch")?;
    let all = parts(&sheet)?;
    let others = elsewhere(project)?;
    let symbol = library::symbol(&new.symbol)?;
    if symbol.get("power").is_some() {
        return Err("this is a power symbol; use sch_power".into());
    }
    let unit = new.unit.max(1);
    if unit > library::units(&symbol) {
        return Err(format!("{} has {} unit(s)", new.symbol, library::units(&symbol)));
    }
    let angle = straight(new.angle)?;
    let reference = match &new.reference {
        Some(r) => {
            if r.is_empty() || r.starts_with('#') || !r.ends_with(|c: char| c.is_ascii_digit()) {
                return Err(format!("ref '{r}': use letters and a number, such as R1"));
            }
            if let Some(old) = all.iter().chain(&others).find(|q| q.reference == *r && (q.unit == unit || q.id != new.symbol)) {
                return Err(format!("{r} is there already ({}, unit {})", old.id, old.unit));
            }
            r.clone()
        }
        None => next_reference(all.iter().chain(&others), symbol.property("Reference")),
    };
    let footprint = match &new.footprint {
        Some(f) => {
            let pads: BTreeSet<String> = library::footprint(f)?.all("pad").map(|q| q.arg(1).to_string()).collect();
            let missing: Vec<String> = (1..=library::units(&symbol))
                .flat_map(|u| library::pins(&symbol, u))
                .map(|q| q.number)
                .filter(|n| !pads.contains(n))
                .collect();
            if !missing.is_empty() {
                return Err(format!("{f} has no pad for pin {} of {}", missing.join(", "), new.symbol));
            }
            f.clone()
        }
        None => symbol.property("Footprint").into(),
    };
    // A symbol without pins is good for a mounting hole, not for a part with pads.
    if (1..=library::units(&symbol)).all(|u| library::pins(&symbol, u).is_empty()) && !footprint.is_empty() {
        crate::parts::without_pin(&new.symbol, &symbol, &library::footprint(&footprint)?)?;
    }
    let at = match new.at {
        Some(q) => p(snap(q.x), snap(q.y)),
        None => free_place(&sheet, &all, &symbol, unit, angle)?,
    };
    let (pins, body) = put(&symbol, unit, at, angle, "");
    if let Some(other) = all.iter().find(|q| q.body.grow(0.1).meets(body.grow(0.1))) {
        return Err(format!("the place is taken by {}", other.reference));
    }
    let value = new.value.clone().unwrap_or_else(|| symbol.property("Value").into());
    let before = nets(project)?;
    insert_symbol(
        &mut sheet,
        project,
        &New { id: &new.symbol, reference: &reference, value: &value, footprint: &footprint, unit, at, angle },
    )?;
    project.save("kicad_sch", &sheet)?;
    let mut want = groups(&before);
    // Pins drawn on one point are one net from the start, such as the supply pins of a chip.
    let mut points: Vec<(P, BTreeSet<(String, String)>)> = Vec::new();
    for q in &pins {
        let name = (reference.clone(), q.number.clone());
        match points.iter_mut().find(|(at, _)| (*at - q.at).len() < 1e-3) {
            Some((_, group)) => drop(group.insert(name)),
            None => points.push((q.at, BTreeSet::from([name]))),
        }
    }
    want.extend(points.into_iter().map(|(_, group)| group));
    expect(project, want)?;
    Ok(json!({
        "ref": reference, "at": [at.x, at.y], "footprint": footprint,
        "pins": pins.iter().map(|q| json!({ "pin": q.number, "name": q.name, "type": q.kind })).collect::<Vec<_>>(),
    }))
}

/// The pins that belong together, without the names of the nets.
type Groups = BTreeSet<BTreeSet<(String, String)>>;

fn groups(nets: &Nets) -> Groups {
    nets.values().filter(|g| !g.is_empty()).cloned().collect()
}

/// KiCad must read exactly these connections from the new file.
fn expect(project: &Project, want: Groups) -> Res<Nets> {
    let nets = nets(project)?;
    let have = groups(&nets);
    let show = |g: &BTreeSet<(String, String)>| g.iter().map(|(r, q)| format!("{r}.{q}")).collect::<Vec<_>>().join("+");
    let wrong: Vec<String> = have.difference(&want).map(show).collect();
    if have != want {
        let missing: Vec<String> = want.difference(&have).map(show).collect();
        return Err(format!("KiCad reads other connections than wanted: has {wrong:?}, wanted {missing:?}"));
    }
    Ok(nets)
}

/// `R1.2` by number, `U1.VCC` by name.
fn find_pin<'a>(all: &'a [Part], name: &str) -> Res<(&'a Part, &'a Pin)> {
    let (reference, pin) = name.split_once('.').ok_or(format!("'{name}' must be PART.PIN, such as R1.2"))?;
    let of: Vec<&Part> = all.iter().filter(|q| q.reference == reference).collect();
    if of.is_empty() {
        return Err(format!("there is no part {reference}"));
    }
    let pins = || of.iter().flat_map(|q| q.pins.iter().map(move |pin| (*q, pin)));
    if let Some(hit) = pins().find(|(_, q)| q.number == pin) {
        return Ok(hit);
    }
    let named: Vec<_> = pins().filter(|(_, q)| q.name == pin).collect();
    match named.len() {
        1 => Ok(named[0]),
        0 => Err(format!(
            "{reference} has no pin '{pin}'; it has {}",
            pins().map(|(_, q)| if q.name.is_empty() { q.number.clone() } else { format!("{} ({})", q.number, q.name) }).collect::<Vec<_>>().join(", ")
        )),
        _ => Err(format!(
            "{reference} has more than one pin '{pin}'; use the number: {}",
            named.iter().map(|(_, q)| q.number.as_str()).collect::<Vec<_>>().join(", ")
        )),
    }
}

fn insert_wire(sheet: &mut Node, a: P, b: P) {
    if a.key() == b.key() {
        return;
    }
    insert(
        sheet,
        make(&format!(
            "(wire (pts (xy {} {}) (xy {} {})) (stroke (width 0) (type default)) (uuid \"{}\"))",
            num(a.x),
            num(a.y),
            num(b.x),
            num(b.y),
            uuid()
        )),
    );
}

fn insert_label(sheet: &mut Node, name: &str, at: P, out: P) {
    insert_name(sheet, "label", name, at, out);
}

/// `kind`: a label for this sheet, or a global_label for all.
fn insert_name(sheet: &mut Node, kind: &str, name: &str, at: P, out: P) {
    let (shape, down) = if kind == "label" { ("", " bottom") } else { ("(shape bidirectional) ", "") };
    let (angle, side) = match (out.x.round() as i32, out.y.round() as i32) {
        (-1, _) => (180, "right"),
        (_, -1) => (90, "left"),
        (_, 1) => (270, "right"),
        _ => (0, "left"),
    };
    insert(
        sheet,
        make(&format!(
            "({kind} {} {shape}(at {} {} {angle}) (effects (font (size 1.27 1.27)) (justify {side}{down})) (uuid \"{}\"))",
            quote(name),
            num(at.x),
            num(at.y),
            uuid()
        )),
    );
}

/// A dot where three or more ends meet.
fn insert_dots(sheet: &mut Node, all: &[Part]) {
    let mut ends: HashMap<(i64, i64), (u32, P)> = HashMap::new();
    for q in wires(sheet).into_iter().flat_map(|(a, b)| [a, b]).chain(all.iter().flat_map(|q| q.pins.iter().map(|w| w.at))) {
        ends.entry(q.key()).or_insert((0, q)).0 += 1;
    }
    let have: BTreeSet<_> = sheet.all("junction").map(|j| p(j.at().0, j.at().1).key()).collect();
    let mut new: Vec<P> = ends.iter().filter(|(k, (n, _))| *n >= 3 && !have.contains(k)).map(|(_, v)| v.1).collect();
    new.sort_by_key(|q| q.key());
    for q in new {
        insert(
            sheet,
            make(&format!("(junction (at {} {}) (diameter 0) (color 0 0 0 0) (uuid \"{}\"))", num(q.x), num(q.y), uuid())),
        );
    }
}

fn on_grid(q: P) -> bool {
    (q.x - snap(q.x)).abs() < 1e-3 && (q.y - snap(q.y)).abs() < 1e-3
}

/// A way for a wire that touches nothing else: few corners, some distance to other things.
fn wire_way(sheet: &Node, all: &[Part], from: &Pin, to: &Pin) -> Option<Vec<P>> {
    if !on_grid(from.at) || !on_grid(to.at) {
        return None;
    }
    let size = paper(sheet);
    let (w, h) = ((size.0 / GRID) as i64 - 9, (size.1 / GRID) as i64 - 5);
    let cell = |q: P| ((q.x / GRID).round() as i64, (q.y / GRID).round() as i64);
    let (start, goal) = (cell(from.at), cell(to.at));
    let bodies: Vec<Rect> = all.iter().map(|q| q.body.grow(0.6)).collect();
    let mut lines = wires(sheet);
    for pin in all.iter().flat_map(|q| &q.pins) {
        lines.push((pin.at, pin.at - pin.out * pin.length));
    }
    for l in sheet.items().iter().filter(|n| n.head().ends_with("label") || n.is("no_connect")) {
        let (x, y, _) = l.at();
        lines.push((p(x, y), p(x, y)));
    }
    // The way out of the other pins stays free where it can: they get wires too.
    let doors: Vec<(P, P)> = all.iter().flat_map(|q| &q.pins).filter(|q| q.at != from.at && q.at != to.at).map(|q| (q.at, q.at + q.out * (2.0 * GRID))).collect();
    let mut price = vec![Some(0_u32); (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            let q = p(x as f64 * GRID, y as f64 * GRID);
            let near = lines.iter().map(|(a, b)| point_to_segment(q, *a, *b)).fold(f64::MAX, f64::min);
            let blocked = near < 0.3 || bodies.iter().any(|b| b.has(q));
            price[(y * w + x) as usize] = if (x, y) == start || (x, y) == goal {
                Some(0)
            } else if blocked {
                None
            } else if doors.iter().any(|(a, b)| point_to_segment(q, *a, *b) < 0.3) {
                Some(8)
            } else if near < GRID * 1.1 {
                Some(3)
            } else {
                Some(0)
            };
        }
    }
    const STEPS: [(i64, i64); 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];
    let straight_on = |out: P| STEPS.iter().position(|s| (s.0 as f64 - out.x).abs() < 0.1 && (s.1 as f64 - out.y).abs() < 0.1);
    let state = |x: i64, y: i64, d: usize| ((y * w + x) as usize) * 4 + d;
    let first = state(start.0, start.1, straight_on(from.out)?);
    // The wire comes in against the direction of the pin.
    let last = straight_on(to.out * -1.0)?;
    let path = search::way(
        (w * h * 4) as usize,
        &[first],
        |s| s / 4 == (goal.1 * w + goal.0) as usize,
        |s| {
            let c = (s / 4) as i64;
            (10 * ((c % w - goal.0).abs() + (c / w - goal.1).abs())) as u32
        },
        |s, out| {
            let (c, d) = ((s / 4) as i64, s % 4);
            let (x, y) = (c % w, c / w);
            for (n, step) in STEPS.iter().enumerate() {
                let (nx, ny) = (x + step.0, y + step.1);
                if (n + 2) % 4 == d || nx < 0 || ny < 0 || nx >= w || ny >= h {
                    continue;
                }
                if let Some(extra) = price[(ny * w + nx) as usize] {
                    let turn = if n == d { 0 } else { 25 };
                    let end = if (nx, ny) == goal && n != last { 25 } else { 0 };
                    out.push((state(nx, ny, n), 10 + extra * 10 + turn + end));
                }
            }
        },
    )?;
    let points: Vec<P> = path.iter().map(|s| (s / 4) as i64).map(|c| p((c % w) as f64 * GRID, (c / w) as f64 * GRID)).collect();
    let mut corners: Vec<P> = vec![from.at];
    for w in points.windows(3) {
        if (w[1] - w[0]).key() != (w[2] - w[1]).key() {
            corners.push(w[1]);
        }
    }
    corners.push(to.at);
    Some(corners)
}

fn merged(before: &Nets, pins: &BTreeSet<(String, String)>, names: &[String]) -> Groups {
    let mut one = pins.clone();
    let mut rest = Groups::new();
    for (name, group) in before {
        if names.contains(name) || !group.is_disjoint(pins) {
            one.extend(group.iter().cloned());
        } else if !group.is_empty() {
            rest.insert(group.clone());
        }
    }
    rest.insert(one);
    rest
}

/// How far a wire end can leave the pin, at most two steps, without touching other wires, pins or labels.
fn free_steps(sheet: &Node, all: &[Part], pin: &Pin) -> u8 {
    let mut lines = wires(sheet);
    lines.extend(all.iter().flat_map(|q| &q.pins).map(|q| (q.at, q.at - q.out * q.length)));
    lines.extend(sheet.items().iter().filter(|n| n.head().ends_with("label") || n.is("no_connect")).map(|n| (p(n.at().0, n.at().1), p(n.at().0, n.at().1))));
    let free = |n: u8| {
        let q = pin.at + pin.out * (f64::from(n) * GRID);
        lines.iter().all(|(a, b)| point_to_segment(q, *a, *b) > 0.3) && !all.iter().any(|o| o.body.has(q))
    };
    if !free(1) { 0 } else if !free(2) { 1 } else { 2 }
}

/// One pin of each point: those on the same point are connected already.
fn one_each<'a>(found: Vec<(&'a Part, &'a Pin)>) -> Vec<(&'a Part, &'a Pin)> {
    let mut out: Vec<(&Part, &Pin)> = Vec::new();
    for q in found {
        if !out.iter().any(|o| (o.1.at - q.1.at).len() < 1e-3) {
            out.push(q);
        }
    }
    out
}

fn ids(found: &[(&Part, &Pin)]) -> BTreeSet<(String, String)> {
    found.iter().map(|(a, b)| (a.reference.clone(), b.number.clone())).collect()
}

fn net_with<'a>(nets: &'a Nets, pin: &(String, String)) -> &'a str {
    nets.iter().find(|(_, g)| g.contains(pin)).map_or("", |(n, _)| n)
}

pub fn connect(project: &Project, names: &[String], net: Option<&str>, style: &str) -> Res<Value> {
    if !["auto", "wire", "label", "global"].contains(&style) {
        return Err("style: auto, wire, label or global".into());
    }
    if names.len() + usize::from(net.is_some()) < 2 {
        return Err("give two pins or more, or one pin and a net name".into());
    }
    let mut sheet = project.load("kicad_sch")?;
    let all = parts(&sheet)?;
    let found = names.iter().map(|n| find_pin(&all, n)).collect::<Res<Vec<_>>>()?;
    let wanted = ids(&found);
    if wanted.len() != found.len() {
        return Err("one pin is named two times".into());
    }
    let found = one_each(found);
    let before = nets(project)?;
    if let Some(name) = net {
        if name.is_empty() || name.contains([' ', '/', '"']) {
            return Err("net: no spaces, no '/' and no quotes".into());
        }
        if style != "global" && before.contains_key(name) {
            return Err(format!("{name} is a net of all sheets; join it with style global, or with sch_power when it is a power net"));
        }
    }
    // The name as KiCad writes it.
    let full_name = |n: &str| if style == "global" { n.to_string() } else { local(project, n) };
    // Two different nets with names of their own are joined only when the caller says so with a new call per net.
    let own: BTreeSet<&str> = wanted
        .iter()
        .map(|q| net_with(&before, q))
        .filter(|n| !n.starts_with("unconnected-") && !n.starts_with("Net-") && !n.is_empty())
        // A net of this sheet that now goes to all sheets keeps its name.
        .filter(|n| !(style == "global" && net.is_some_and(|name| *n == local(project, name))))
        .collect();
    let full = net.map(full_name);
    if own.len() > 1 || own.iter().any(|o| full.as_deref().is_some_and(|f| f != *o)) {
        return Err(format!("this would join nets that have names: {}{}", own.into_iter().collect::<Vec<_>>().join(", "), net.map(|n| format!(" and {n}")).unwrap_or_default()));
    }
    let mut ways = Vec::new();
    if !["label", "global"].contains(&style) {
        let mut trial = sheet.clone();
        for i in 1..found.len() {
            let mut done: Vec<&Pin> = found[..i].iter().map(|f| f.1).collect();
            done.sort_by(|a, b| (a.at - found[i].1.at).len().total_cmp(&(b.at - found[i].1.at).len()));
            let Some(way) = done.iter().find_map(|d| wire_way(&trial, &all, found[i].1, d)) else {
                ways.clear();
                break;
            };
            way.windows(2).for_each(|w| insert_wire(&mut trial, w[0], w[1]));
            ways.push(way);
        }
        // A long wire is hard to follow: names are better.
        let long: f64 = ways.iter().flat_map(|w| w.windows(2)).map(|w| (w[1] - w[0]).len()).sum();
        if style == "auto" && long > 80.0 {
            ways.clear();
        }
        if ways.len() + 1 == found.len() && found.len() > 1 {
            sheet = trial;
        }
    }
    let wired = !ways.is_empty();
    if !wired && style == "wire" {
        return Err("no free way for a wire; use style label".into());
    }
    let mut extra = Vec::new();
    if wired {
        if let Some(name) = net
            && !before.contains_key(&full_name(name))
        {
            // On the longest piece of the first wire, or the name stands alone on a pin.
            let way = &ways[0];
            if let Some(w) = way.windows(2).max_by(|a, b| (a[1] - a[0]).len().total_cmp(&(b[1] - b[0]).len())) {
                let flat = (w[0].y - w[1].y).abs() < 1e-6;
                let start = if flat == (w[0].x < w[1].x) || (!flat && w[0].y > w[1].y) { w[0] } else { w[1] };
                insert_label(&mut sheet, name, start, if flat { p(1.0, 0.0) } else { p(0.0, -1.0) });
            }
        } else if let Some(name) = net {
            insert_label(&mut sheet, name, found[0].1.at, found[0].1.out);
        }
    } else {
        let name = match net {
            Some(n) => n.to_string(),
            None => match own.iter().next() {
                Some(o) if o.starts_with(&local(project, "")) => o[local(project, "").len()..].to_string(),
                Some(o) => return Err(format!("{o} is a net of all sheets; name it in 'net' with style global, or use sch_power")),
                None => (1..).map(|n| format!("N{n}")).find(|n| !before.contains_key(&full_name(n))).unwrap_or_default(),
            },
        };
        for (_, pin) in &found {
            // A pin that has the name already needs no second label.
            if net_with(&before, &ids(&[(found[0].0, pin)]).pop_first().unwrap_or_default()) == full_name(&name) {
                continue;
            }
            let end = pin.at + pin.out * (f64::from(free_steps(&sheet, &all, pin)) * GRID);
            insert_wire(&mut sheet, pin.at, end);
            insert_name(&mut sheet, if style == "global" { "global_label" } else { "label" }, &name, end, pin.out);
        }
        extra.push(full_name(&name));
    }
    extra.extend(full);
    insert_dots(&mut sheet, &all);
    project.save("kicad_sch", &sheet)?;
    let after = expect(project, merged(&before, &wanted, &extra))?;
    let name = wanted.first().map_or("", |q| net_with(&after, q)).to_string();
    Ok(json!({ "net": name, "drawn_as": if wired { "wire" } else { "label" }, "pins": after[&name].iter().map(|(r, q)| format!("{r}.{q}")).collect::<Vec<_>>() }))
}

fn goes_down(net: &str) -> bool {
    let n = net.to_uppercase();
    ["GND", "VSS", "VEE", "EARTH"].iter().any(|w| n.contains(w)) || n.starts_with('-')
}

/// Pins at the left or right of a part, 2.54 mm under each other, are one row, from top to bottom.
fn rows<'a>(found: &[(&'a Part, &'a Pin)]) -> Vec<Vec<&'a Pin>> {
    let mut pins: Vec<&Pin> = found.iter().map(|q| q.1).collect();
    pins.sort_by(|a, b| (a.at.x, a.at.y).partial_cmp(&(b.at.x, b.at.y)).unwrap_or(std::cmp::Ordering::Equal));
    let mut out: Vec<Vec<&Pin>> = Vec::new();
    for q in pins {
        match out.last_mut() {
            Some(row) if row.last().is_some_and(|l| q.out.x.abs() > 0.5 && (l.out - q.out).len() < 1e-6 && (q.at - l.at - p(0.0, 2.0 * GRID)).len() < 1e-6) => row.push(q),
            _ => out.push(vec![q]),
        }
    }
    out
}

pub fn power(project: &Project, net: &str, names: &[String], flag: bool) -> Res<Value> {
    if names.is_empty() {
        return Err("pins: at least one".into());
    }
    let mut sheet = project.load("kicad_sch")?;
    let all = parts(&sheet)?;
    let found = names.iter().map(|n| find_pin(&all, n)).collect::<Res<Vec<_>>>()?;
    let wanted = ids(&found);
    let found = one_each(found);
    let before = nets(project)?;
    let others = elsewhere(project)?;
    for q in &wanted {
        let now = net_with(&before, q);
        if now == net {
            return Err(format!("{}.{} is on {net} already", q.0, q.1));
        }
        if !now.starts_with("unconnected-") && !now.starts_with("Net-") {
            return Err(format!("{}.{} is on {now} already", q.0, q.1));
        }
    }
    let known = format!("power:{net}");
    let id = if library::symbol(&known).is_ok() { known } else if goes_down(net) { "power:GND".into() } else { "power:VCC".into() };
    let down = goes_down(net);
    let angle = if down == id.contains("GND") || !down && id != "power:GND" { 0.0 } else { 180.0 };
    let mut flagged = !flag;
    for row in rows(&found) {
        // Pins side by side get one symbol: a wire joins them.
        for w in row.windows(2) {
            let (a, b) = (w[0].at + w[0].out * (2.0 * GRID), w[1].at + w[1].out * (2.0 * GRID));
            insert_wire(&mut sheet, w[0].at, a);
            insert_wire(&mut sheet, w[1].at, b);
            insert_wire(&mut sheet, a, b);
        }
        let Some(pin) = (if down { row.last() } else { row.first() }) else { continue };
        let start = if row.len() > 1 { pin.at + pin.out * (2.0 * GRID) } else { pin.at };
        let now = parts(&sheet)?;
        let lines: Vec<(P, P)> = wires(&sheet).into_iter().filter(|(a, b)| a.key() != start.key() && b.key() != start.key()).collect();
        let symbol = library::symbol(&id)?;
        // The nearest place beside the pin where the new symbol meets nothing.
        let end = (2..14)
            .map(|n| pin.at + pin.out * (f64::from(n) * GRID))
            .find(|end| {
                let (_, body) = put(&symbol, 1, *end, angle, "");
                let space = Rect::around(body.corners().into_iter().chain([*end])).unwrap_or(body).grow(0.6);
                !now.iter().any(|q| q.bounds().grow(0.1).meets(space))
                    && !lines.iter().any(|(a, b)| Rect::around([*a, *b]).is_some_and(|r| r.grow(0.1).meets(space)))
            })
            .ok_or(format!("no free place for {net} beside a pin"))?;
        insert_wire(&mut sheet, start, end);
        let reference = next_reference(now.iter().chain(&others), "#PWR");
        insert_symbol(&mut sheet, project, &New { id: &id, reference: &reference, value: net, footprint: "", unit: 1, at: end, angle })?;
        if !flagged {
            flagged = true;
            let side = if pin.out.x < -0.5 { -1.0 } else { 1.0 };
            let q = end + p(side * 8.0 * GRID, 0.0);
            insert_wire(&mut sheet, end, q);
            let reference = next_reference(now.iter().chain(&others), "#FLG");
            let turn = if down { 180.0 } else { 0.0 };
            insert_symbol(&mut sheet, project, &New { id: "power:PWR_FLAG", reference: &reference, value: "PWR_FLAG", footprint: "", unit: 1, at: q, angle: turn })?;
        }
    }
    let all = parts(&sheet)?;
    insert_dots(&mut sheet, &all);
    project.save("kicad_sch", &sheet)?;
    let after = expect(project, merged(&before, &wanted, &[net.to_string()]))?;
    let group = after.get(net).ok_or(format!("KiCad does not name the net {net}"))?;
    Ok(json!({ "net": net, "pins": group.iter().map(|(r, q)| format!("{r}.{q}")).collect::<Vec<_>>() }))
}

/// Says that a net gets its power from outside: a flag with the name of the net, at a free place.
pub fn source(project: &Project, net: &str) -> Res<Value> {
    let mut sheet = project.load("kicad_sch")?;
    let all = parts(&sheet)?;
    let before = nets(project)?;
    let net = net.rsplit('/').next().unwrap_or(net);
    let (full, kind) = if before.contains_key(&local(project, net)) { (local(project, net), "label") } else { (net.to_string(), "global_label") };
    if !before.contains_key(&full) {
        return Err(format!("there is no net {net} with a label; a power symbol gets its flag from sch_power with 'source'"));
    }
    let flag = library::symbol("power:PWR_FLAG")?;
    let at = free_place(&sheet, &all, &flag, 1, 0.0)?;
    let reference = next_reference(all.iter().chain(&elsewhere(project)?), "#FLG");
    insert_symbol(&mut sheet, project, &New { id: "power:PWR_FLAG", reference: &reference, value: "PWR_FLAG", footprint: "", unit: 1, at, angle: 0.0 })?;
    let end = at + p(0.0, 2.0 * GRID);
    insert_wire(&mut sheet, at, end);
    insert_name(&mut sheet, kind, net, end, p(1.0, 0.0));
    project.save("kicad_sch", &sheet)?;
    expect(project, before.into_values().collect())?;
    Ok(json!({ "net": full, "source": true }))
}

pub fn no_connect(project: &Project, names: &[String]) -> Res<Value> {
    let mut sheet = project.load("kicad_sch")?;
    let all = parts(&sheet)?;
    let before = nets(project)?;
    let found = names.iter().map(|n| find_pin(&all, n)).collect::<Res<Vec<_>>>()?;
    for (part, pin) in found {
        let now = net_with(&before, &(part.reference.clone(), pin.number.clone()));
        if !now.starts_with("unconnected-") {
            return Err(format!("{}.{} is on the net {now}", part.reference, pin.number));
        }
        insert(&mut sheet, make(&format!("(no_connect (at {} {}) (uuid \"{}\"))", num(pin.at.x), num(pin.at.y), uuid())));
    }
    project.save("kicad_sch", &sheet)?;
    expect(project, groups(&before))?;
    Ok(json!({ "no_connect": names }))
}

pub fn set(project: &Project, reference: &str, fields: &serde_json::Map<String, Value>) -> Res<Value> {
    let mut sheet = project.load("kicad_sch")?;
    let places: Vec<usize> = parts(&sheet)?.iter().filter(|q| q.reference == reference).map(|q| q.index).collect();
    if places.is_empty() {
        return Err(format!("there is no part {reference}"));
    }
    for (name, value) in fields {
        let value = value.as_str().ok_or(format!("{name}: a text"))?;
        let name = match name.to_lowercase().as_str() {
            "value" => "Value".to_string(),
            "footprint" => {
                library::footprint(value)?;
                "Footprint".into()
            }
            "reference" | "ref" => return Err("the name of a part cannot be changed here".into()),
            _ => name.clone(),
        };
        for &i in &places {
            let node = &mut sheet.items_mut()[i];
            if let Some(prop) = node.property_mut(&name) {
                prop.items_mut()[2] = Node::Str(value.into());
                continue;
            }
            let (x, y, _) = node.at();
            let end = node.items().iter().rposition(|n| n.is("property")).map_or(node.items().len(), |i| i + 1);
            let prop = make(&format!(
                "(property {} {} (at {} {} 0) (show_name no) (do_not_autoplace no) (hide yes) (effects (font (size 1.27 1.27))))",
                quote(&name), quote(value), num(x), num(y)
            ));
            node.items_mut().insert(end, prop);
        }
    }
    project.save("kicad_sch", &sheet)?;
    nets(project)?;
    Ok(json!({ "ref": reference, "set": fields }))
}

/// Takes a part away. Wires that end at it go too, back to the next corner or part.
pub fn remove(project: &Project, reference: &str) -> Res<Value> {
    let mut sheet = project.load("kicad_sch")?;
    let all = parts(&sheet)?;
    let gone: BTreeSet<usize> = all.iter().filter(|q| q.reference == reference).map(|q| q.index).collect();
    if gone.is_empty() || reference.starts_with('#') {
        return Err(format!("there is no part {reference}"));
    }
    let mut index = 0;
    sheet.items_mut().retain(|_| {
        index += 1;
        !gone.contains(&(index - 1))
    });
    // A wire with an end in the air goes, again and again, with the label or power symbol that hangs on it.
    let loose: BTreeSet<_> = all.iter().filter(|q| gone.contains(&q.index)).flat_map(|q| q.pins.iter().map(|w| w.at.key())).collect();
    let mut open = loose;
    while let Some(q) = open.pop_first() {
        let here: Vec<_> = wires(&sheet).into_iter().filter(|(a, b)| a.key() == q || b.key() == q).collect();
        let now = parts(&sheet)?;
        let held = now.iter().any(|w| !w.is_power() && w.pins.iter().any(|v| v.at.key() == q));
        if held || here.len() > 1 {
            continue;
        }
        let powers: BTreeSet<usize> = now.iter().filter(|w| w.is_power() && w.pins.iter().any(|v| v.at.key() == q)).map(|w| w.index).collect();
        let mut index = 0;
        sheet.items_mut().retain(|n| {
            index += 1;
            let at_q = |n: &Node| p(n.at().0, n.at().1).key() == q;
            let wire = n.is("wire") && n.get("pts").is_some_and(|w| w.all("xy").any(|xy| p(xy.num(1), xy.num(2)).key() == q));
            let mark = (n.is("label") || n.is("junction") || n.is("no_connect")) && at_q(n);
            !(wire || mark || powers.contains(&(index - 1)))
        });
        open.extend(here.into_iter().flat_map(|(a, b)| [a.key(), b.key()]).filter(|k| *k != q));
    }
    project.save("kicad_sch", &sheet)?;
    Ok(json!({ "removed": reference, "nets": nets_json(&nets(project)?) }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wire_end_stops_before_another_wire() {
        let q = Pin { number: "1".into(), name: String::new(), kind: "passive".into(), at: p(10.16, 10.16), out: p(1.0, 0.0), length: 2.54 };
        let mut sheet = crate::sexpr::parse("(kicad_sch)").unwrap();
        assert_eq!(free_steps(&sheet, &[], &q), 2);
        insert_wire(&mut sheet, p(10.16 + 2.0 * GRID, 0.0), p(10.16 + 2.0 * GRID, 20.32));
        assert_eq!(free_steps(&sheet, &[], &q), 1);
        insert_wire(&mut sheet, p(10.16 + GRID, 0.0), p(10.16 + GRID, 20.32));
        assert_eq!(free_steps(&sheet, &[], &q), 0);
    }

    #[test]
    fn pins_under_each_other_are_one_row() {
        let pin = |x: f64, y: f64, side: f64| Pin { number: String::new(), name: String::new(), kind: "passive".into(), at: p(x, y), out: p(side, 0.0), length: 2.54 };
        let part = Part {
            index: 0,
            id: String::new(),
            reference: "J1".into(),
            value: String::new(),
            footprint: String::new(),
            unit: 1,
            at: p(0.0, 0.0),
            angle: 0.0,
            pins: vec![pin(0.0, 5.08, -1.0), pin(0.0, 0.0, -1.0), pin(0.0, 2.54, -1.0), pin(0.0, 10.16, -1.0), pin(20.0, 0.0, 1.0)],
            body: Rect { a: p(0.0, 0.0), b: p(1.0, 1.0) },
        };
        let found: Vec<(&Part, &Pin)> = part.pins.iter().map(|q| (&part, q)).collect();
        assert_eq!(rows(&found).iter().map(Vec::len).collect::<Vec<_>>(), [3, 1, 1]);
    }

    #[test]
    fn pins_on_one_point_count_once() {
        let pin = |number: &str, x: f64| Pin { number: number.into(), name: "IOVDD".into(), kind: "power_in".into(), at: p(x, 0.0), out: p(0.0, -1.0), length: 2.54 };
        let part = Part {
            index: 0,
            id: String::new(),
            reference: "U3".into(),
            value: String::new(),
            footprint: String::new(),
            unit: 1,
            at: p(0.0, 0.0),
            angle: 0.0,
            pins: vec![pin("1", 0.0), pin("10", 0.0), pin("22", 2.54)],
            body: Rect { a: p(0.0, 0.0), b: p(1.0, 1.0) },
        };
        let left = one_each(part.pins.iter().map(|q| (&part, q)).collect());
        assert_eq!(left.iter().map(|q| q.1.number.as_str()).collect::<Vec<_>>(), ["1", "22"]);
    }
}

//! The board: parts from the schematic, outline, places, tracks, copper areas.

use crate::geo::{P, Rect, p, point_to_segment};
use crate::project::Project;
use crate::sch::uuid;
use crate::sexpr::{Node, make, num, quote};
use crate::{Res, kicad, library, sch};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub fn empty() -> Node {
    make(
        "(kicad_pcb (version 20260206) (generator \"kicad_agent\") (generator_version \"10.0\") \
         (general (thickness 1.6) (legacy_teardrops no)) (paper \"A4\") \
         (layers (0 \"F.Cu\" signal) (2 \"B.Cu\" signal) (9 \"F.Adhes\" user \"F.Adhesive\") (11 \"B.Adhes\" user \"B.Adhesive\") \
          (13 \"F.Paste\" user) (15 \"B.Paste\" user) (5 \"F.SilkS\" user \"F.Silkscreen\") (7 \"B.SilkS\" user \"B.Silkscreen\") \
          (1 \"F.Mask\" user) (3 \"B.Mask\" user) (17 \"Dwgs.User\" user \"User.Drawings\") (19 \"Cmts.User\" user \"User.Comments\") \
          (21 \"Eco1.User\" user \"User.Eco1\") (23 \"Eco2.User\" user \"User.Eco2\") (25 \"Edge.Cuts\" user) (27 \"Margin\" user) \
          (31 \"F.CrtYd\" user \"F.Courtyard\") (29 \"B.CrtYd\" user \"B.Courtyard\") (35 \"F.Fab\" user) (33 \"B.Fab\" user)) \
         (setup (pad_to_mask_clearance 0) (allow_soldermask_bridges_in_footprints no)) (embedded_fonts no))",
    )
}

fn insert(board: &mut Node, node: Node) {
    let end = board.items().iter().position(|n| n.is("embedded_fonts")).unwrap_or(board.items().len());
    board.items_mut().insert(end, node);
}

#[derive(Clone, Debug)]
pub struct Pad {
    pub number: String,
    pub net: String,
    pub at: P,
    /// Box around the copper.
    pub copper: Rect,
    pub hole: f64,
    /// Front, back.
    pub layers: [bool; 2],
}

pub fn pads(footprint: &Node) -> Vec<Pad> {
    let (x, y, turn) = footprint.at();
    footprint
        .all("pad")
        .map(|pad| {
            let (px, py, angle) = pad.at();
            let at = p(x, y) + p(px, py).rot(turn);
            let (w, h) = pad.get("size").map_or((0.0, 0.0), |s| (s.num(1), s.num(2)));
            let drill = pad.get("drill");
            let offset = drill.and_then(|d| d.get("offset")).map_or(p(0.0, 0.0), |o| p(o.num(1), o.num(2)));
            let mut corners = vec![p(-w / 2.0, -h / 2.0), p(w / 2.0, -h / 2.0), p(w / 2.0, h / 2.0), p(-w / 2.0, h / 2.0)];
            if let Some(shape) = pad.get("primitives") {
                // The own drawing of a pad, with its line width.
                let mut stack = vec![shape];
                while let Some(n) = stack.pop() {
                    if matches!(n.head(), "xy" | "start" | "end" | "mid" | "center") {
                        corners.push(p(n.num(1), n.num(2)));
                    }
                    stack.extend(n.items().iter().filter(|i| matches!(i, Node::List(_))));
                }
            }
            let copper = Rect::around(corners.into_iter().map(|c| at + (c + offset).rot(angle))).unwrap_or(Rect { a: at, b: at });
            let on = |side: &str| {
                pad.get("layers").is_some_and(|l| l.items().iter().skip(1).any(|n| n.text() == side || n.text() == "*.Cu"))
            };
            let hole = drill.map_or(0.0, |d| d.num(1).max(d.num(2)).max(d.num(3)));
            Pad { number: pad.arg(1).into(), net: pad.value("net").into(), at, copper, hole, layers: [on("F.Cu"), on("B.Cu")] }
        })
        .collect()
}

/// The space that a part needs, on the board.
pub fn courtyard(footprint: &Node) -> Rect {
    let (x, y, turn) = footprint.at();
    let mut points = Vec::new();
    for shape in footprint.items().iter().filter(|n| n.value("layer").ends_with(".CrtYd")) {
        let mut local = Vec::new();
        for n in shape.items().iter().chain(shape.get("pts").into_iter().flat_map(|q| q.items())) {
            if matches!(n.head(), "start" | "end" | "mid" | "xy") {
                local.push(p(n.num(1), n.num(2)));
            }
        }
        if let (true, Some(c), Some(e)) = (shape.is("fp_circle"), shape.get("center"), shape.get("end")) {
            let c = p(c.num(1), c.num(2));
            let r = (p(e.num(1), e.num(2)) - c).len();
            local = vec![c - p(r, r), c + p(r, r)];
        }
        // The corners of the box, so that a turned rectangle keeps its size.
        if let Some(b) = Rect::around(local) {
            points.extend(b.corners());
        }
    }
    if points.is_empty() {
        let pads = pads(footprint);
        return Rect::around(pads.iter().flat_map(|q| q.copper.corners())).unwrap_or(Rect { a: p(x, y), b: p(x, y) }).grow(0.25);
    }
    Rect::around(points.into_iter().map(|q| p(x, y) + q.rot(turn))).unwrap_or(Rect { a: p(x, y), b: p(x, y) })
}

/// The board edge as straight pieces.
pub fn edge(board: &Node) -> Vec<(P, P)> {
    let mut out = Vec::new();
    for g in board.items().iter().filter(|n| n.value("layer") == "Edge.Cuts") {
        let q = |name: &str| g.get(name).map_or(p(0.0, 0.0), |n| p(n.num(1), n.num(2)));
        match g.head() {
            "gr_line" => out.push((q("start"), q("end"))),
            "gr_rect" => {
                if let Some(r) = Rect::around([q("start"), q("end")]) {
                    let c = r.corners();
                    out.extend((0..4).map(|i| (c[i], c[(i + 1) % 4])));
                }
            }
            "gr_circle" => {
                let (c, r) = (q("center"), q("end") - q("center"));
                out.extend((0..36).map(|i| (c + r.rot(f64::from(i) * 10.0), c + r.rot(f64::from(i + 1) * 10.0))));
            }
            "gr_arc" => {
                let (a, m, b) = (q("start"), q("mid"), q("end"));
                let d = 2.0 * (a.x * (m.y - b.y) + m.x * (b.y - a.y) + b.x * (a.y - m.y));
                if d.abs() < 1e-9 {
                    out.push((a, b));
                    continue;
                }
                let s = |q: P| q.x * q.x + q.y * q.y;
                let c = p(
                    (s(a) * (m.y - b.y) + s(m) * (b.y - a.y) + s(b) * (a.y - m.y)) / d,
                    (s(a) * (b.x - m.x) + s(m) * (a.x - b.x) + s(b) * (m.x - a.x)) / d,
                );
                let angle = |q: P| (-(q.y - c.y)).atan2(q.x - c.x).to_degrees();
                let to_mid = (angle(m) - angle(a)).rem_euclid(360.0);
                let to_end = (angle(b) - angle(a)).rem_euclid(360.0);
                let sweep = if to_mid <= to_end { to_end } else { to_end - 360.0 };
                let at = |i: i32| c + (a - c).rot(sweep * f64::from(i) / 16.0);
                out.extend((0..16).map(|i| (at(i), at(i + 1))));
            }
            _ => {}
        }
    }
    out
}

pub fn ring(corners: &[P]) -> Vec<(P, P)> {
    (0..corners.len()).map(|i| (corners[i], corners[(i + 1) % corners.len()])).collect()
}

pub fn inside(edge: &[(P, P)], q: P) -> bool {
    edge.iter().filter(|(a, b)| (a.y > q.y) != (b.y > q.y) && q.x < (b.x - a.x) * (q.y - a.y) / (b.y - a.y) + a.x).count() % 2 == 1
}

fn fits(edge: &[(P, P)], r: Rect) -> bool {
    r.corners().iter().all(|c| inside(edge, *c)) && !edge.iter().any(|(a, b)| r.has(*a) || r.has(*b))
}

pub fn read(project: &Project) -> Res<Value> {
    let board = project.load("kicad_pcb")?;
    let round = |v: f64| (v * 1e4).round() / 1e4;
    let xy = |q: P| json!([round(q.x), round(q.y)]);
    let list: Vec<Value> = board
        .all("footprint")
        .map(|f| {
            let (x, y, angle) = f.at();
            let c = courtyard(f);
            json!({
                "ref": f.property("Reference"), "value": f.property("Value"), "footprint": f.arg(1), "side": f.value("layer"),
                "at": xy(p(x, y)), "angle": angle, "space": [xy(c.a), xy(c.b)],
                "pads": pads(f).iter().map(|q| json!({ "pad": q.number, "net": q.net, "at": xy(q.at) })).collect::<Vec<_>>(),
            })
        })
        .collect();
    let edge = edge(&board);
    let mut tracks: BTreeMap<String, (u32, u32, f64)> = BTreeMap::new();
    for s in board.all("segment") {
        let t = tracks.entry(s.value("net").into()).or_default();
        let q = |n: &str| s.get(n).map_or(p(0.0, 0.0), |n| p(n.num(1), n.num(2)));
        t.0 += 1;
        t.2 += (q("start") - q("end")).len();
    }
    for v in board.all("via") {
        tracks.entry(v.value("net").into()).or_default().1 += 1;
    }
    Ok(json!({
        "outline": Rect::around(edge.iter().map(|e| e.0)).map(|r| json!([xy(r.a), xy(r.b)])),
        "parts": list,
        "tracks": tracks.iter().map(|(n, t)| json!({ "net": n, "segments": t.0, "vias": t.1, "length": round(t.2) })).collect::<Vec<_>>(),
        "areas": board.all("zone").map(|z| json!({ "net": z.value("net"), "layer": z.value("layer") })).collect::<Vec<_>>(),
    }))
}

/// Gives each drawing item an id, and turns the texts and pads with the part.
fn settle(footprint: &mut Node, turn: f64, new_ids: bool) {
    for item in footprint.items_mut().iter_mut() {
        let head = item.head().to_string();
        if matches!(head.as_str(), "property" | "fp_text" | "pad") && turn != 0.0 {
            let (x, y, angle) = item.at();
            item.set(make(&format!("(at {} {} {})", num(x), num(y), num((angle + turn).rem_euclid(360.0)))));
        }
        if new_ids && (head == "property" || head == "pad" || head.starts_with("fp_")) {
            item.set(make(&format!("(uuid \"{}\")", uuid())));
        }
    }
}

fn new_footprint(id: &str) -> Res<Node> {
    let mut f = library::footprint(id)?;
    f.items_mut()[1] = Node::Str(id.into());
    for name in ["version", "generator", "generator_version"] {
        f.remove(name);
    }
    settle(&mut f, 0.0, true);
    let place = f.items().iter().position(|n| n.is("layer")).map_or(2, |i| i + 1);
    f.items_mut().insert(place, make("(at 0 0)"));
    f.items_mut().insert(place, make(&format!("(uuid \"{}\")", uuid())));
    Ok(f)
}

fn move_to(footprint: &mut Node, at: P, angle: f64) {
    let old = footprint.at().2;
    settle(footprint, angle - old, false);
    footprint.set(make(&format!("(at {} {} {})", num(at.x), num(at.y), num(angle))));
}

fn set_property(footprint: &mut Node, name: &str, value: &str) {
    if let Some(prop) = footprint.property_mut(name) {
        prop.items_mut()[2] = Node::Str(value.into());
        return;
    }
    let end = footprint.items().iter().rposition(|n| n.is("property")).map_or(footprint.items().len(), |i| i + 1);
    let node = make(&format!(
        "(property {} {} (at 0 0 0) (layer \"F.Fab\") (hide yes) (uuid \"{}\") (effects (font (size 1 1) (thickness 0.15))))",
        quote(name),
        quote(value),
        uuid()
    ));
    footprint.items_mut().insert(end, node);
}

fn board_only(footprint: &Node) -> bool {
    footprint.get("attr").is_some_and(|a| a.items().iter().any(|n| n.text() == "board_only"))
}

/// Brings the parts and nets of the schematic to the board. Parts that are placed stay where they are.
pub fn sync(project: &Project) -> Res<Value> {
    let netlist = kicad::netlist(&project.dir, &project.file("kicad_sch"))?;
    let mut board = project.load("kicad_pcb")?;
    let mut net_of: HashMap<(String, String), (String, String, String)> = HashMap::new();
    for net in netlist.get("nets").into_iter().flat_map(|n| n.all("net")) {
        for n in net.all("node") {
            let about = (net.value("name").to_string(), n.value("pinfunction").to_string(), n.value("pintype").to_string());
            net_of.insert((n.value("ref").into(), n.value("pin").into()), about);
        }
    }
    let (mut added, mut changed, mut without) = (Vec::new(), Vec::new(), Vec::new());
    let mut wanted = BTreeSet::new();
    let mut renamed: HashMap<String, BTreeSet<String>> = HashMap::new();
    for comp in netlist.get("components").into_iter().flat_map(|c| c.all("comp")) {
        let reference = comp.value("ref");
        let id = comp.value("footprint");
        if comp.all("property").any(|q| q.value("name") == "exclude_from_board") {
            continue;
        }
        if id.is_empty() {
            without.push(reference.to_string());
            continue;
        }
        wanted.insert(reference.to_string());
        let sheet = comp.get("sheetpath").map_or("/", |s| s.value("tstamps"));
        let path = format!("{sheet}{}", comp.value("tstamps"));
        let old = board.items().iter().position(|n| n.is("footprint") && (n.value("path") == path || n.property("Reference") == reference));
        let mut f = match old {
            Some(i) if board.items()[i].arg(1) == id => board.items()[i].clone(),
            _ => new_footprint(id)?,
        };
        if let Some(i) = old {
            let before = &board.items()[i];
            for (a, b) in pads(before).iter().zip(pads(&f)) {
                if let (true, Some(n)) = (a.number == b.number, net_of.get(&(reference.into(), a.number.clone()))) {
                    renamed.entry(a.net.clone()).or_default().insert(n.0.clone());
                }
            }
            if before.arg(1) != id {
                let (x, y, angle) = before.at();
                move_to(&mut f, p(x, y), angle);
                changed.push(reference.to_string());
            }
        }
        set_property(&mut f, "Reference", reference);
        set_property(&mut f, "Value", comp.value("value"));
        for field in comp.get("fields").into_iter().flat_map(|q| q.all("field")) {
            let name = field.value("name");
            if name != "Footprint" {
                let value = field.items().iter().skip(1).find(|n| !matches!(n, Node::List(_))).map_or("", |n| n.text());
                set_property(&mut f, name, value);
            }
        }
        f.set(make(&format!("(path {})", quote(&path))));
        let about = |key: &str| comp.all("property").find(|q| q.value("name") == key).map_or("", |q| q.value("value"));
        f.set(make(&format!("(sheetname {})", quote(if sheet == "/" { "/" } else { about("Sheetname") }))));
        f.set(make(&format!("(sheetfile {})", quote(about("Sheetfile")))));
        for pad in f.items_mut().iter_mut().filter(|n| n.is("pad")) {
            for name in ["net", "pinfunction", "pintype"] {
                pad.remove(name);
            }
            if let Some((net, function, kind)) = net_of.get(&(reference.into(), pad.arg(1).into())) {
                pad.set(make(&format!("(net {})", quote(net))));
                if !function.is_empty() {
                    pad.set(make(&format!("(pinfunction {})", quote(function))));
                }
                pad.set(make(&format!("(pintype {})", quote(kind))));
            }
        }
        match old {
            Some(i) => board.items_mut()[i] = f,
            None => {
                let at = free_place(&board, &f);
                move_to(&mut f, at, 0.0);
                insert(&mut board, f);
                added.push(reference.to_string());
            }
        }
    }
    let mut removed = Vec::new();
    board.items_mut().retain(|n| {
        let gone = n.is("footprint") && !board_only(n) && !wanted.contains(n.property("Reference"));
        if gone {
            removed.push(n.property("Reference").to_string());
        }
        !gone
    });
    // Tracks follow a net with a new name. Tracks of a net that is gone or was divided go away.
    let nets: BTreeSet<&String> = net_of.values().map(|n| &n.0).collect();
    let mut tracks_removed = 0;
    board.items_mut().retain_mut(|n| {
        if !matches!(n.head(), "segment" | "arc" | "via" | "zone") {
            return true;
        }
        let net = n.value("net").to_string();
        let new = match renamed.get(&net) {
            Some(to) if to.len() == 1 => to.first().cloned().unwrap_or_default(),
            Some(_) if !n.is("zone") => String::new(),
            _ => net.clone(),
        };
        if !nets.contains(&new) {
            tracks_removed += 1;
            return false;
        }
        if new != net {
            n.set(make(&format!("(net {})", quote(&new))));
        }
        true
    });
    tidy_texts(&mut board);
    project.save("kicad_pcb", &board)?;
    Ok(json!({ "added": added, "footprint_changed": changed, "removed": removed, "without_footprint": without, "tracks_removed": tracks_removed }))
}

/// The nearest free place to the parts with the same nets; without an outline a place right of all parts.
fn free_place(board: &Node, new: &Node) -> P {
    let edge = edge(board);
    let taken: Vec<Rect> = board.all("footprint").map(courtyard).collect();
    let size = courtyard(new);
    let all: Vec<Pad> = board.all("footprint").flat_map(pads).collect();
    let mine = pads(new);
    let friends: Vec<P> = all.iter().filter(|q| !q.net.is_empty() && mine.iter().any(|m| m.net == q.net)).map(|q| q.at).collect();
    if let Some(r) = Rect::around(edge.iter().map(|e| e.0)) {
        let mut best: Option<(f64, P)> = None;
        let steps = |a: f64, b: f64| (0..=((b - a) / 0.5) as i32).map(move |i| (a * 2.0).ceil() / 2.0 + f64::from(i) * 0.5);
        for y in steps(r.a.y, r.b.y) {
            for x in steps(r.a.x, r.b.x) {
                let at = p(x, y);
                let here = Rect { a: size.a + at, b: size.b + at };
                if fits(&edge, here.grow(0.5)) && !taken.iter().any(|t| t.grow(1.0).meets(here)) {
                    let far: f64 = if friends.is_empty() { (at - r.centre()).len() } else { friends.iter().map(|f| (*f - here.centre()).len()).sum() };
                    if best.is_none_or(|b| far < b.0) {
                        best = Some((far, at));
                    }
                }
            }
        }
        if let Some((_, at)) = best {
            return at;
        }
    }
    let right = Rect::around(taken.iter().map(|t| t.b).chain(edge.iter().map(|e| e.0))).map_or(100.0, |r| r.b.x + 5.0);
    p(right - size.a.x, 100.0 - size.a.y)
}

pub fn outline(project: &Project, at: P, width: f64, height: f64, radius: f64) -> Res<Value> {
    if !(1.0..=1000.0).contains(&width) || !(1.0..=1000.0).contains(&height) || radius < 0.0 || radius * 2.0 > width.min(height) {
        return Err("width and height: 1 to 1000 mm; radius: at most half of the shorter side".into());
    }
    let mut board = project.load("kicad_pcb")?;
    let before = Rect::around(edge(&board).iter().map(|e| e.0));
    board.items_mut().retain(|n| !(n.head().starts_with("gr_") && n.value("layer") == "Edge.Cuts"));
    let end = at + p(width, height);
    let line = |board: &mut Node, a: P, b: P| {
        insert(board, make(&format!(
            "(gr_line (start {} {}) (end {} {}) (stroke (width 0.1) (type solid)) (layer \"Edge.Cuts\") (uuid \"{}\"))",
            num(a.x), num(a.y), num(b.x), num(b.y), uuid()
        )));
    };
    let c = [at, p(end.x, at.y), end, p(at.x, end.y)];
    let d = [p(1.0, 0.0), p(0.0, 1.0), p(-1.0, 0.0), p(0.0, -1.0)];
    for i in 0..4 {
        let next = (i + 1) % 4;
        let (from, to) = (c[i] + d[i] * radius, c[next] - d[i] * radius);
        if (to - from).len() > 1e-6 {
            line(&mut board, from, to);
        }
        if radius > 0.0 {
            let centre = to + d[next] * radius;
            let mid = centre + (c[next] - centre) * (radius / (c[next] - centre).len());
            let last = c[next] + d[next] * radius;
            insert(&mut board, make(&format!(
                "(gr_arc (start {} {}) (mid {} {}) (end {} {}) (stroke (width 0.1) (type solid)) (layer \"Edge.Cuts\") (uuid \"{}\"))",
                num(to.x), num(to.y), num(mid.x), num(mid.y), num(last.x), num(last.y), uuid()
            )));
        }
    }
    if let Some(old) = before {
        areas_follow(&mut board, old, Rect { a: at, b: end });
    }
    project.save("kicad_pcb", &board)?;
    let edge = edge(&board);
    let out: Vec<&str> = board.all("footprint").filter(|f| !fits(&edge, courtyard(f))).map(|f| f.property("Reference")).collect();
    Ok(json!({ "outline": [[at.x, at.y], [end.x, end.y]], "parts_outside": out }))
}

/// A copper area over the whole old board covers the whole new one.
fn areas_follow(board: &mut Node, old: Rect, new: Rect) {
    let points: String = new.corners().iter().map(|c| format!("(xy {} {})", num(c.x), num(c.y))).collect();
    for zone in board.items_mut().iter_mut().filter(|n| n.is("zone")) {
        let now = zone.get("polygon").and_then(|q| q.get("pts")).and_then(|q| Rect::around(q.all("xy").map(|c| p(c.num(1), c.num(2)))));
        if now.is_some_and(|r| (r.a - old.a).len() < 1e-3 && (r.b - old.b).len() < 1e-3) {
            zone.set(make(&format!("(polygon (pts {points}))")));
            while zone.get("filled_polygon").is_some() {
                zone.remove("filled_polygon");
            }
        }
    }
}

pub fn place(project: &Project, reference: &str, at: P, angle: f64, over_edge: bool) -> Res<Value> {
    let mut board = project.load("kicad_pcb")?;
    let index = board
        .items()
        .iter()
        .position(|n| n.is("footprint") && n.property("Reference") == reference)
        .ok_or(format!("the board has no part {reference}; run pcb_sync first"))?;
    let mut f = board.items()[index].clone();
    move_to(&mut f, at, angle.rem_euclid(360.0));
    let space = courtyard(&f);
    let side = f.value("layer").to_string();
    if let Some(other) = board
        .all("footprint")
        .find(|o| o.property("Reference") != reference && o.value("layer") == side && courtyard(o).meets(space))
    {
        let c = courtyard(other);
        return Err(format!(
            "{reference} would meet {} (its space is {:.2},{:.2} to {:.2},{:.2})",
            other.property("Reference"), c.a.x, c.a.y, c.b.x, c.b.y
        ));
    }
    let edge = edge(&board);
    if !over_edge && !edge.is_empty() && !fits(&edge, space) {
        return Err(format!(
            "{reference} would go over the board edge (its space is {:.2},{:.2} to {:.2},{:.2}); for a connector use over_edge",
            space.a.x, space.a.y, space.b.x, space.b.y
        ));
    }
    // Tracks of the moved pads have no sense any more.
    let nets: BTreeSet<String> = pads(&f).into_iter().map(|q| q.net).filter(|n| !n.is_empty()).collect();
    board.items_mut()[index] = f;
    let before = board.items().len();
    board.items_mut().retain(|n| !(matches!(n.head(), "segment" | "arc" | "via") && nets.contains(n.value("net"))));
    let gone = before - board.items().len();
    tidy_texts(&mut board);
    project.save("kicad_pcb", &board)?;
    Ok(json!({ "ref": reference, "at": [at.x, at.y], "angle": angle, "space": [[space.a.x, space.a.y], [space.b.x, space.b.y]], "tracks_removed": gone }))
}

/// Puts each reference beside its part, where it covers no pad and no other part.
fn tidy_texts(board: &mut Node) {
    let edge = edge(board);
    let spaces: Vec<(usize, Rect)> =
        board.items().iter().enumerate().filter(|(_, n)| n.is("footprint")).map(|(i, f)| (i, courtyard(f))).collect();
    let mut texts: Vec<Rect> = board
        .all("gr_text")
        .filter(|t| !t.value("layer").starts_with("B."))
        .map(|t| text_box(t.arg(1), p(t.at().0, t.at().1), t.get("effects").and_then(|e| e.get("font")).and_then(|f| f.get("size")).map_or(1.0, |s| s.num(1))))
        .collect();
    for &(i, space) in &spaces {
        let f = &mut board.items_mut()[i];
        let (x, y, turn) = f.at();
        let name = f.property("Reference").to_string();
        let side = if f.value("layer") == "B.Cu" { "B" } else { "F" };
        let Some(prop) = f.property_mut("Reference") else { continue };
        if prop.value("hide") == "yes" {
            continue;
        }
        let c = space.centre();
        let gap = 0.25;
        let free = |q: P, size: f64| {
            let r = text_box(&name, q, size);
            !spaces.iter().any(|(j, s)| *j != i && s.meets(r)) && !texts.iter().any(|t| t.meets(r)) && (edge.is_empty() || fits(&edge, r))
        };
        // Above, below, right, left; then along these sides; then the same in small.
        let choices = [1.0, 0.8].into_iter().flat_map(|size| {
            let half = text_box(&name, p(0.0, 0.0), size).b;
            let (w, h) = ((space.b.x - space.a.x) / 2.0, (space.b.y - space.a.y) / 2.0);
            [0.0, 0.5, -0.5, 1.0, -1.0].into_iter().flat_map(move |s| {
                let (x, y) = (c.x + s * (w + half.x), c.y + s * (h + half.y));
                [p(x, space.a.y - half.y - gap), p(x, space.b.y + half.y + gap), p(space.b.x + half.x + gap, y), p(space.a.x - half.x - gap, y)].map(|q| (q, size))
            })
        });
        let place = choices.into_iter().find(|(q, size)| free(*q, *size));
        // Without a free place it goes on the drawing layer: a text over pads helps nobody.
        let (q, size) = place.unwrap_or((c, 0.8));
        if place.is_some() {
            texts.push(text_box(&name, q, size));
        }
        let local = (q - p(x, y)).rot(-turn);
        prop.set(make(&format!("(at {} {} 0)", num(local.x), num(local.y))));
        prop.set(make(&format!("(layer \"{side}.{}\")", if place.is_some() { "SilkS" } else { "Fab" })));
        prop.set(make(&format!("(effects (font (size {size} {size}) (thickness 0.15)){})", if side == "B" { " (justify mirror)" } else { "" })));
    }
}

fn text_box(text: &str, at: P, size: f64) -> Rect {
    let half = p(text.chars().count() as f64 * size * 0.5, size * 0.75);
    Rect { a: at - half, b: at + half }
}

/// What print on the back must not cover: the holes with copper, and their pads.
fn in_the_way(board: &Node, here: Rect, back: bool) -> Option<String> {
    if !back {
        return board.all("footprint").find(|f| courtyard(f).meets(here)).map(|f| f.property("Reference").to_string());
    }
    board.all("footprint").find(|f| pads(f).iter().any(|q| (q.layers[1] || q.hole > 0.0) && q.copper.meets(here))).map(|f| f.property("Reference").to_string())
}

pub fn text(project: &Project, text: &str, at: P, size: f64, back: bool) -> Res<Value> {
    if text.is_empty() || !(0.8..=20.0).contains(&size) {
        return Err("text: not empty; size: 0.8 to 20 mm".into());
    }
    let mut board = project.load("kicad_pcb")?;
    let here = text_box(text, at, size);
    let edge = edge(&board);
    if !edge.is_empty() && !fits(&edge, here) {
        return Err("the text would go over the board edge".into());
    }
    if let Some(part) = in_the_way(&board, here, back) {
        return Err(format!("the text would cover {part}"));
    }
    let (layer, mirror) = if back { ("B.SilkS", " (justify mirror)") } else { ("F.SilkS", "") };
    insert(&mut board, make(&format!(
        "(gr_text {} (at {} {} 0) (layer \"{layer}\") (uuid \"{}\") (effects (font (size {size} {size}) (thickness {})){mirror}))",
        quote(text), num(at.x), num(at.y), uuid(), num(size * 0.15)
    )));
    tidy_texts(&mut board);
    project.save("kicad_pcb", &board)?;
    Ok(json!({ "text": text, "space": [[here.a.x, here.a.y], [here.b.x, here.b.y]] }))
}

/// Print the shapes of an SVG, `width` mm wide, with its middle at `at`. On the back it is mirrored, so that it reads right there.
pub fn logo(project: &Project, file: &str, at: P, width: f64, back: bool) -> Res<Value> {
    if !(2.0..=300.0).contains(&width) {
        return Err("width: 2 to 300 mm".into());
    }
    let svg = std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?;
    let paths = crate::logo::read(&svg)?;
    let all = Rect::around(paths.iter().flatten().flatten().copied()).ok_or("the drawing is empty")?;
    let scale = width / (all.b.x - all.a.x).max(1e-9);
    let half = (all.b - all.a) * (scale / 2.0);
    let here = Rect { a: at - half, b: at + half };
    let mut board = project.load("kicad_pcb")?;
    let edge = edge(&board);
    if !edge.is_empty() && !fits(&edge, here) {
        return Err("the drawing would go over the board edge".into());
    }
    if let Some(part) = in_the_way(&board, here, back) {
        return Err(format!("the drawing would cover {part}"));
    }
    let (layer, turn) = if back { ("B.SilkS", -1.0) } else { ("F.SilkS", 1.0) };
    let mut count = 0;
    for shape in paths.iter().flat_map(|s| crate::logo::solid(s)) {
        let points: String = shape.iter().map(|q| {
            let q = (*q - all.centre()) * scale;
            format!("(xy {} {})", num(at.x + q.x * turn), num(at.y + q.y))
        }).collect();
        insert(&mut board, make(&format!("(gr_poly (pts {points}) (stroke (width 0) (type solid)) (fill yes) (layer \"{layer}\") (uuid \"{}\"))", uuid())));
        count += 1;
    }
    project.save("kicad_pcb", &board)?;
    Ok(json!({ "shapes": count, "layer": layer, "space": [[here.a.x, here.a.y], [here.b.x, here.b.y]] }))
}

/// A mounting hole that only the board knows.
pub fn hole(project: &Project, at: P, size: &str) -> Res<Value> {
    let known = [("M2", "2.2"), ("M2.5", "2.7"), ("M3", "3.2"), ("M4", "4.3"), ("M5", "5.3")];
    let mm = known.iter().find(|k| k.0 == size).ok_or("size: M2, M2.5, M3, M4 or M5")?.1;
    let mut board = project.load("kicad_pcb")?;
    let mut f = new_footprint(&format!("MountingHole:MountingHole_{mm}mm_{size}"))?;
    let number = (1..).find(|n| !board.all("footprint").any(|f| f.property("Reference") == format!("H{n}"))).unwrap_or(1);
    let reference = format!("H{number}");
    set_property(&mut f, "Reference", &reference);
    if let Some(prop) = f.property_mut("Reference") {
        prop.set(make("(hide yes)"));
    }
    f.set(make("(attr board_only exclude_from_pos_files exclude_from_bom)"));
    move_to(&mut f, at, 0.0);
    let space = courtyard(&f);
    if let Some(other) = board.all("footprint").find(|o| courtyard(o).meets(space)) {
        return Err(format!("the hole would meet {}", other.property("Reference")));
    }
    let edge = edge(&board);
    if !edge.is_empty() && !pads(&f).iter().all(|q| fits(&edge, q.copper.grow(0.5))) {
        return Err("the hole is too near to the board edge".into());
    }
    insert(&mut board, f);
    tidy_texts(&mut board);
    project.save("kicad_pcb", &board)?;
    Ok(json!({ "ref": reference, "at": [at.x, at.y] }))
}

fn known_net(project: &Project, board: &Node, net: &str) -> Res<String> {
    let all: BTreeSet<String> = board.all("footprint").flat_map(pads).map(|q| q.net).filter(|n| !n.is_empty()).collect();
    for name in [net.to_string(), format!("/{net}")] {
        if all.contains(&name) {
            return Ok(name);
        }
    }
    let _ = project;
    Err(format!("the board has no net {net}; it has {}", all.into_iter().filter(|n| !n.starts_with("unconnected-")).collect::<Vec<_>>().join(", ")))
}

/// Does the area cover the whole board? Then its net is joined everywhere on that layer.
pub fn whole(zone: &Node, edge: &[(P, P)]) -> bool {
    let Some(board) = Rect::around(edge.iter().map(|e| e.0)) else { return false };
    let area = zone.get("polygon").and_then(|q| q.get("pts")).and_then(|q| Rect::around(q.all("xy").map(|c| p(c.num(1), c.num(2)))));
    // Without a stated shape it is one of the tests.
    area.is_none_or(|r| r.grow(0.01).holds(board))
}

/// Copper over the whole board, or over `corners` only: then it lies over the area of the board, which keeps its distance.
/// With `spokes` such a shape is for ground: it takes the place of the area over the whole layer, and pads are easy to solder.
pub fn area(project: &Project, net: &str, layer: &str, clearance: f64, corners: &[P], spokes: bool) -> Res<Value> {
    if !corners.is_empty() && corners.len() < 3 {
        return Err("points: three corners or more".into());
    }
    let mut board = project.load("kicad_pcb")?;
    if !layer.ends_with(".Cu") || !board.get("layers").is_some_and(|l| l.items().iter().any(|n| n.arg(1) == layer)) {
        return Err("layer: F.Cu or B.Cu; In1.Cu or In2.Cu on a board with four layers (pcb_layers)".into());
    }
    let net = known_net(project, &board, net)?;
    let r = Rect::around(edge(&board).iter().map(|e| e.0)).ok_or("the board has no outline; use pcb_outline first")?;
    let edges = edge(&board);
    if let Some(old) = board.all("zone").find(|z| corners.is_empty() && z.value("layer") == layer && whole(z, &edges)) {
        return Err(format!("{layer} has an area of {} already", old.value("net")));
    }
    if spokes && !corners.is_empty() {
        board.items_mut().retain(|z| !(z.is("zone") && z.value("layer") == layer && z.value("net") == net && whole(z, &edges)));
    }
    let shape = if corners.is_empty() { r.corners().to_vec() } else { corners.to_vec() };
    let points: String = shape.iter().map(|c| format!("(xy {} {})", num(c.x), num(c.y))).collect();
    // Small areas carry current: their pads join without spokes.
    let (first, join) = if corners.is_empty() || spokes { (0, "") } else { (1 + board.all("zone").filter(|z| !whole(z, &edges)).count(), " yes") };
    insert(&mut board, make(&format!(
        "(zone (net {}) (layer \"{layer}\") (uuid \"{}\") (hatch edge 0.5) (priority {first}) (connect_pads{join} (clearance {})) (min_thickness 0.2) \
         (fill yes (thermal_gap 0.3) (thermal_bridge_width 0.4)) (polygon (pts {points})))",
        quote(&net), uuid(), num(clearance)
    )));
    project.save("kicad_pcb", &board)?;
    Ok(json!({ "net": net, "layer": layer }))
}

/// Four copper layers: two inner ones, each with an area of one net over the whole board.
pub fn layers(project: &Project, inner: &[String]) -> Res<Value> {
    let [one, two] = inner else { return Err("inner: two nets, such as [\"GND\", \"+3V3\"]".into()) };
    let mut board = project.load("kicad_pcb")?;
    let list = board.get_mut("layers").ok_or("the board has no layers")?;
    if list.items().iter().any(|n| n.arg(1) == "In1.Cu") {
        return Err("the board has four layers already".into());
    }
    let at = list.items().iter().position(|n| n.arg(1) == "B.Cu").ok_or("the board has no B.Cu")?;
    list.items_mut().splice(at..at, [make("(4 \"In1.Cu\" power)"), make("(6 \"In2.Cu\" power)")]);
    for name in [one, two] {
        known_net(project, &board, name)?;
    }
    project.save("kicad_pcb", &board)?;
    area(project, one, "In1.Cu", 0.2, &[], false)?;
    area(project, two, "In2.Cu", 0.2, &[], false)?;
    Ok(json!({ "layers": ["F.Cu", "In1.Cu", "In2.Cu", "B.Cu"], "inner": inner }))
}

pub struct PairWish<'a> {
    /// How each line goes on alone after the pair.
    pub tails: [Vec<P>; 2],
    pub layer: &'a str,
    pub width: f64,
    pub gap: f64,
    pub equal: f64,
}

/// Draws two lines side by side along a centre line, from pad to pad.
pub fn pair(project: &Project, nets: &[String], points: &[P], wish: &PairWish) -> Res<Value> {
    if nets.len() != 2 || !["F.Cu", "B.Cu"].contains(&wish.layer) || !(0.1..=3.0).contains(&wish.width) || !(0.1..=3.0).contains(&wish.gap) {
        return Err("a pair needs two nets, F.Cu or B.Cu, and a width and a gap of 0.1 to 3 mm".into());
    }
    let mut board = project.load("kicad_pcb")?;
    let names = nets.iter().map(|n| known_net(project, &board, n)).collect::<Res<Vec<_>>>()?;
    let layer = usize::from(wish.layer == "B.Cu");
    let all: Vec<Pad> = board.all("footprint").flat_map(pads).filter(|q| q.layers[layer]).collect();
    let on = |net: &String| all.iter().filter(|q| q.net == *net).map(|q| q.copper).collect::<Vec<_>>();
    let done = crate::pair::draw(points, wish.width, wish.gap, &[on(&names[0]), on(&names[1])], &wish.tails, 3.0, wish.equal)?;
    for (net, line) in names.iter().zip(&done.lines) {
        for w in line.windows(2) {
            insert(&mut board, segment(&crate::route::Track { net: net.clone(), a: w[0], b: w[1], width: wish.width, layer }));
        }
    }
    project.save("kicad_pcb", &board)?;
    let r = |v: f64| (v * 100.0).round() / 100.0;
    Ok(json!({ "nets": names, "lengths": done.lines.iter().map(|l| r(crate::pair::length(l))).collect::<Vec<_>>(), "difference_before": r(done.before), "difference": r(done.after), "bumps": done.bumps }))
}

pub fn unroute(project: &Project, nets: &[String]) -> Res<Value> {
    let mut board = project.load("kicad_pcb")?;
    let names = nets.iter().map(|n| known_net(project, &board, n)).collect::<Res<Vec<_>>>()?;
    let before = board.items().len();
    board.items_mut().retain(|n| {
        !(matches!(n.head(), "segment" | "arc" | "via") && (names.is_empty() || names.iter().any(|w| w == n.value("net"))))
    });
    project.save("kicad_pcb", &board)?;
    Ok(json!({ "tracks_removed": before - board.items().len() }))
}

pub fn route(project: &Project, nets: &[String], width: Option<f64>, within: Vec<P>) -> Res<Value> {
    let mut board = project.load("kicad_pcb")?;
    let names = nets.iter().map(|n| known_net(project, &board, n)).collect::<Res<Vec<_>>>()?;
    let mut rules = crate::route::Rules::read(&project.settings()?, width)?;
    if !within.is_empty() && (within.len() < 3 || names.is_empty()) {
        return Err("within: three corners or more, together with 'nets'".into());
    }
    rules.within = within;
    let done = crate::route::route(&board, &names, &rules)?;
    done.tracks.iter().for_each(|t| insert(&mut board, segment(t)));
    done.vias.iter().for_each(|v| insert(&mut board, via(&v.net, v.at, &rules)));
    project.save("kicad_pcb", &board)?;
    Ok(json!({ "segments": done.tracks.len(), "vias": done.vias.len(), "not_routed": done.failed, "no_way_between": done.stuck.iter().map(|(n, q)| json!({ "net": n, "pieces_at": q.iter().map(|q| [q.x, q.y]).collect::<Vec<_>>() })).collect::<Vec<_>>(), "complete": done.failed.is_empty() }))
}

pub fn nets_match(project: &Project) -> Res<Vec<String>> {
    let nets = sch::nets(project)?;
    let board = project.load("kicad_pcb")?;
    let on_board: HashMap<(String, String), String> = board
        .all("footprint")
        .flat_map(|f| pads(f).into_iter().map(|q| ((f.property("Reference").to_string(), q.number), q.net)))
        .collect();
    Ok(nets
        .iter()
        .flat_map(|(n, pins)| pins.iter().map(move |q| (n, q)))
        .filter(|(n, q)| on_board.get(*q) != Some(*n))
        .map(|(_, q)| format!("{}.{}", q.0, q.1))
        .collect())
}

pub fn distance(q: P, r: Rect) -> f64 {
    let dx = (r.a.x - q.x).max(q.x - r.b.x).max(0.0);
    let dy = (r.a.y - q.y).max(q.y - r.b.y).max(0.0);
    dx.hypot(dy)
}

pub fn edge_distance(edge: &[(P, P)], q: P) -> f64 {
    edge.iter().map(|(a, b)| point_to_segment(q, *a, *b)).fold(f64::MAX, f64::min)
}

/// Makes the tracks of some nets wider wherever there is room.
fn via(net: &str, at: P, rules: &crate::route::Rules) -> Node {
    make(&format!(
        "(via (at {} {}) (size {}) (drill {}) (layers \"F.Cu\" \"B.Cu\") (net {}) (uuid \"{}\"))",
        num(at.x), num(at.y), num(rules.via), num(rules.drill), quote(net), uuid()
    ))
}

/// Supply nets need more than a clean check: one piece, enough vias, wide tracks.
pub fn copper(project: &Project, nets: &[String]) -> Res<Value> {
    let board = project.load("kicad_pcb")?;
    let rules = crate::route::Rules::read(&project.settings()?, None)?;
    let nets = nets.iter().map(|n| known_net(project, &board, n)).collect::<Res<Vec<_>>>()?;
    nets.iter()
        .map(|net| {
            let c = crate::route::copper(&board, net, &rules)?;
            let pieces: Vec<_> = c.pieces.iter().map(|(pads, q)| json!({ "pads": pads, "at": [q.x, q.y] })).collect();
            let narrowest = c.narrowest.map(|(w, q)| json!({ "width": w, "at": [q.x, q.y] }));
            Ok(json!({ "net": net, "one_piece": pieces.len() < 2, "pieces": pieces, "loose": c.loose, "vias": c.vias, "track_mm": (c.length * 10.0).round() / 10.0, "narrowest": narrowest }))
        })
        .collect::<Res<Vec<_>>>()
        .map(Value::from)
}

pub fn join(project: &Project, net: &str) -> Res<Value> {
    let mut board = project.load("kicad_pcb")?;
    let net = known_net(project, &board, net)?;
    let rules = crate::route::Rules::read(&project.settings()?, None)?;
    let (done, alone) = crate::route::join(&board, &net, &rules)?;
    done.tracks.iter().for_each(|t| insert(&mut board, segment(t)));
    done.vias.iter().for_each(|v| insert(&mut board, via(&v.net, v.at, &rules)));
    project.save("kicad_pcb", &board)?;
    let alone: Vec<_> = alone.iter().map(|q| json!([q.x, q.y])).collect();
    Ok(json!({ "net": net, "tracks": done.tracks.len(), "vias": done.vias.len(), "still_alone_at": alone }))
}

/// A track that the caller chose. The router keeps it and goes around it.
pub fn track(project: &Project, net: &str, layer: &str, width: f64, points: &[P]) -> Res<Value> {
    if points.len() < 2 || !(0.1..=10.0).contains(&width) || !["F.Cu", "B.Cu"].contains(&layer) {
        return Err("a track needs two points or more, a width of 0.1 to 10 mm, and F.Cu or B.Cu".into());
    }
    let mut board = project.load("kicad_pcb")?;
    let net = known_net(project, &board, net)?;
    for w in points.windows(2) {
        insert(&mut board, segment(&crate::route::Track { net: net.clone(), a: w[0], b: w[1], width, layer: usize::from(layer == "B.Cu") }));
    }
    project.save("kicad_pcb", &board)?;
    Ok(json!({ "net": net, "layer": layer, "pieces": points.len() - 1 }))
}

pub fn solid(project: &Project, names: &[String]) -> Res<Value> {
    let mut board = project.load("kicad_pcb")?;
    for name in names {
        let (reference, number) = name.split_once('.').ok_or_else(|| format!("{name}: write it as U5.7"))?;
        let mut found = 0;
        for f in board.items_mut().iter_mut().filter(|n| n.is("footprint") && n.property("Reference") == reference) {
            for pad in f.items_mut().iter_mut().filter(|q| q.is("pad") && q.arg(1) == number) {
                pad.set(make("(zone_connect 2)"));
                found += 1;
            }
        }
        if found == 0 {
            return Err(format!("there is no pad {name}"));
        }
    }
    project.save("kicad_pcb", &board)?;
    Ok(json!({ "solid": names }))
}

pub fn stitch(project: &Project, net: &str, pitch: f64) -> Res<Value> {
    if !(0.7..=50.0).contains(&pitch) {
        return Err("pitch: 0.7 to 50 mm".into());
    }
    let mut board = project.load("kicad_pcb")?;
    let net = known_net(project, &board, net)?;
    let rules = crate::route::Rules::read(&project.settings()?, None)?;
    let outline = |z: &Node| -> Option<Vec<(P, P)>> {
            let q: Vec<P> = z.get("polygon")?.get("pts")?.all("xy").map(|c| p(c.num(1), c.num(2))).collect();
            Some((0..q.len()).map(|i| (q[i], q[(i + 1) % q.len()])).collect())
    };
    let shapes = |layer: &str| -> Vec<Vec<(P, P)>> {
        board.all("zone").filter(|z| z.value("net") == net && z.value("layer") == layer).filter_map(outline).collect()
    };
    // Small areas of other nets lie over the area of this one: a via there joins nothing and makes a hole in them.
    let edges = edge(&board);
    let others: Vec<Vec<(P, P)>> = board.all("zone").filter(|z| z.value("net") != net && !whole(z, &edges)).filter_map(outline).collect();
    let free = |q: P| !others.iter().any(|o| inside(o, q) || edge_distance(o, q) < rules.via / 2.0 + rules.clearance);
    let sides = [shapes("F.Cu"), shapes("B.Cu")];
    let in_both = |q: P| free(q) && sides.iter().all(|s| s.iter().any(|edge| inside(edge, q) && edge_distance(edge, q) > rules.via / 2.0));
    let vias: Vec<_> = crate::route::stitch(&board, &net, pitch, &rules)?.into_iter().filter(|v| in_both(v.at)).collect();
    // A via of an earlier call that has no area on one side now, and no track, joins nothing.
    let ends: Vec<P> = board.all("segment").filter(|s| s.value("net") == net)
        .flat_map(|s| ["start", "end"].map(|e| s.get(e).map_or(p(0.0, 0.0), |n| p(n.num(1), n.num(2))))).collect();
    let idle = |n: &Node| {
        let at = p(n.at().0, n.at().1);
        n.is("via") && n.value("net") == net && !in_both(at) && !ends.iter().any(|e| (*e - at).len() < rules.via / 2.0)
    };
    let before = board.items().len();
    let kept: Vec<bool> = board.items().iter().map(|n| !idle(n)).collect();
    let mut kept = kept.into_iter();
    board.items_mut().retain(|_| kept.next().unwrap_or(true));
    let removed = before - board.items().len();
    vias.iter().for_each(|v| insert(&mut board, via(&v.net, v.at, &rules)));
    project.save("kicad_pcb", &board)?;
    Ok(json!({ "net": net, "vias": vias.len(), "removed": removed }))
}

pub fn widen(project: &Project, nets: &[String], width: f64) -> Res<Value> {
    if !(0.1..=10.0).contains(&width) {
        return Err("width: 0.1 to 10 mm".into());
    }
    let mut board = project.load("kicad_pcb")?;
    let names = nets.iter().map(|n| known_net(project, &board, n)).collect::<Res<Vec<_>>>()?;
    let rules = crate::route::Rules::read(&project.settings()?, None)?;
    let (tracks, full) = crate::route::widen(&board, &names, width, &rules);
    board.items_mut().retain(|n| !(n.is("segment") && names.iter().any(|w| w == n.value("net"))));
    tracks.iter().for_each(|t| insert(&mut board, segment(t)));
    project.save("kicad_pcb", &board)?;
    let least = tracks.iter().map(|t| t.width).fold(f64::MAX, f64::min);
    Ok(json!({ "pieces": tracks.len(), "half_millimetres_at_full_width": full, "narrowest": least }))
}

fn segment(t: &crate::route::Track) -> Node {
    make(&format!(
        "(segment (start {} {}) (end {} {}) (width {}) (layer \"{}\") (net {}) (uuid \"{}\"))",
        num(t.a.x), num(t.a.y), num(t.b.x), num(t.b.y), num(t.width), if t.layer == 0 { "F.Cu" } else { "B.Cu" }, quote(&t.net), uuid()
    ))
}

/// Clearance, track width and vias of the project, for new tracks and for KiCad's check.
pub fn rules(project: &Project, wanted: &[(&str, Option<f64>)]) -> Res<Value> {
    let mut settings = project.settings()?;
    for (name, value) in wanted {
        let Some(value) = value else { continue };
        // The class value, the limit of the board under it, and what a cheap two-layer order allows.
        let (class, limit, least) = match *name {
            "clearance" => ("clearance", "min_clearance", 0.127),
            "width" => ("track_width", "min_track_width", 0.127),
            "via" => ("via_diameter", "min_via_diameter", 0.45),
            _ => ("via_drill", "min_through_hole_diameter", 0.2),
        };
        if !(least..=10.0).contains(value) {
            return Err(format!("{name}: {least} to 10 mm"));
        }
        settings["net_settings"]["classes"][0][class] = json!(value);
        let low = &mut settings["board"]["design_settings"]["rules"][limit];
        if low.as_f64().is_none_or(|l| l > *value) {
            *low = json!(value);
        }
    }
    let class = &settings["net_settings"]["classes"][0];
    let now = json!({ "clearance": class["clearance"], "width": class["track_width"], "via": class["via_diameter"], "drill": class["via_drill"] });
    let text = serde_json::to_string_pretty(&settings).map_err(|e| e.to_string())?;
    project.write_settings(&(text + "\n"))?;
    Ok(now)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_area_over_the_whole_board_follows_the_outline() {
        let rect = |a: f64, b: f64| format!("(polygon (pts (xy {a} 0) (xy {b} 0) (xy {b} 20) (xy {a} 20)))");
        let mut board = make(&format!(
            "(kicad_pcb (zone (net \"GND\") (layer \"B.Cu\") {} (filled_polygon (layer \"B.Cu\"))) (zone (net \"V\") (layer \"F.Cu\") {}))",
            rect(0.0, 30.0),
            rect(5.0, 9.0)
        ));
        areas_follow(&mut board, Rect { a: p(0.0, 0.0), b: p(30.0, 20.0) }, Rect { a: p(-1.0, 0.0), b: p(31.0, 20.0) });
        let right: Vec<f64> = board.all("zone").map(|z| z.get("polygon").unwrap().get("pts").unwrap().all("xy").map(|c| c.num(1)).fold(f64::MIN, f64::max)).collect();
        assert_eq!(right, [31.0, 9.0]);
        assert!(board.all("zone").all(|z| z.get("filled_polygon").is_none()));
    }
}

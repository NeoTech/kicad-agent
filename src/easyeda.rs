//! Reads the part data of the EasyEDA/JLCEDA library: pins, pads and the 3D body of one part.
//!
//! Own reader. The library belongs to its makers; every part taken from it names the source.

use crate::Res;
use crate::foot::{Foot, Kind, Model, Pad, Shape};
use crate::geo::{P, Rect, p};
use crate::symbol::{Pin, Side, kind_by_name};
use serde_json::Value;

pub const SOURCE: &str = "JLCEDA/EasyEDA Official Library, https://lceda.cn/ https://easyeda.com/";
const UNIT: f64 = 0.254;

pub struct Body {
    /// Key of the STEP file.
    pub uuid: String,
    pub title: String,
    pub model: Model,
}

pub struct Part {
    pub letter: String,
    pub package: String,
    pub pins: Vec<Pin>,
    pub foot: Foot,
    pub body: Option<Body>,
    /// The origin of the drawing from the middle of the pads: the shop places a part by it.
    pub origin: P,
}

fn n(text: Option<&&str>) -> f64 {
    text.and_then(|t| t.trim().parse().ok()).unwrap_or(0.0)
}

fn points(text: &str) -> Vec<P> {
    let v: Vec<f64> = text.split([' ', ',']).filter(|s| !s.is_empty()).filter_map(|s| s.parse().ok()).collect();
    v.chunks_exact(2).map(|c| p(c[0], c[1])).collect()
}

/// The numbers of an SVG path; good for the outlines here, which are straight lines or shallow arcs.
fn path_points(text: &str) -> Vec<P> {
    let spaced: String = text.chars().map(|c| if c.is_ascii_alphabetic() { ' ' } else { c }).collect();
    points(&spaced)
}

fn pad(text: &str, zero: P) -> Res<Pad> {
    let f: Vec<&str> = text.split('~').collect();
    let mm = |i: usize| n(f.get(i)) * UNIT;
    let (at, size) = (p(mm(2), mm(3)) - zero * UNIT, p(mm(4), mm(5)));
    let number = f.get(8).unwrap_or(&"").to_string();
    let corners: Vec<P> = points(f.get(10).unwrap_or(&"")).into_iter().map(|q| (q - zero) * UNIT - at).collect();
    let mut angle = n(f.get(11));
    if angle % 90.0 != 0.0 && !corners.is_empty() {
        // Which way the angle turns is read from the corners.
        let miss = |a: f64| {
            let r = Rect { a: size * -0.5, b: size * 0.5 }.corners().map(|c| c.rot(a));
            corners.iter().map(|c| r.iter().map(|q| (*q - *c).len()).fold(f64::MAX, f64::min)).sum::<f64>()
        };
        if miss(-angle) < miss(angle) {
            angle = -angle;
        }
    }
    let round = mm(9) * 2.0;
    let plated = f.get(15) != Some(&"N");
    let slot = mm(13);
    let drill = if round <= 0.0 {
        p(0.0, 0.0)
    } else if slot <= round {
        p(round, round)
    } else {
        // The slot lies along the longer side of the pad, or as its two end points say.
        let ends = points(f.get(14).unwrap_or(&""));
        let flat = match ends.as_slice() {
            [a, b, ..] => {
                let d = (*b - *a).rot(-angle);
                d.x.abs() > d.y.abs()
            }
            _ => size.x > size.y,
        };
        if flat { p(slot, round) } else { p(round, slot) }
    };
    let kind = match (round > 0.0, plated) {
        (false, _) => Kind::Smd,
        (true, true) => Kind::Thru,
        (true, false) => Kind::Npth,
    };
    let mut out = Pad { number, kind, shape: Shape::Rect, at, angle: angle.rem_euclid(360.0), size, drill };
    match *f.get(1).unwrap_or(&"") {
        "RECT" => {}
        "OVAL" => out.shape = Shape::Oval,
        "ELLIPSE" => out.shape = if (size.x - size.y).abs() < 1e-3 { Shape::Circle } else { Shape::Oval },
        "POLYGON" => {
            out.angle = 0.0;
            let r = Rect::around(corners.iter().copied()).ok_or(format!("pad {} has no corners", out.number))?;
            let on_edge = |q: &P| [r.a.x - q.x, r.b.x - q.x].iter().any(|d| d.abs() < 0.01) && [r.a.y - q.y, r.b.y - q.y].iter().any(|d| d.abs() < 0.01);
            if corners.iter().all(on_edge) {
                // A rectangle, written as a polygon.
                out.at = out.at + r.centre();
                out.size = r.b - r.a;
            } else {
                out.shape = Shape::Poly(corners);
            }
        }
        other => return Err(format!("pad {}: unknown shape '{other}'", out.number)),
    }
    Ok(out)
}

/// The pins of one unit, from the top left.
fn unit_pins(unit: &Value) -> Res<Vec<Pin>> {
    let mut pins: Vec<(f64, f64, Pin)> = Vec::new();
    for shape in unit["dataStr"]["shape"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|s| s.starts_with("P~")) {
        let groups: Vec<Vec<&str>> = shape.split("^^").map(|g| g.split('~').collect()).collect();
        let head = groups.first().ok_or("pin without data")?;
        let text = |g: usize| groups.get(g).and_then(|g| g.get(4)).map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
        let number = head.get(3).map(|t| t.to_string()).filter(|t| !t.is_empty()).or_else(|| text(4)).ok_or("pin without a number")?;
        let name = text(3).unwrap_or_else(|| "~".into());
        let kind = match *head.get(2).unwrap_or(&"") {
            "1" => "input",
            "2" => "output",
            "3" => "bidirectional",
            "4" => "power_in",
            _ => kind_by_name(&name),
        };
        let side = match n(head.get(6)) as i64 {
            0 => Side::Right,
            90 => Side::Top,
            180 => Side::Left,
            _ => Side::Bottom,
        };
        pins.push((n(head.get(4)), n(head.get(5)), Pin { number, name, kind: kind.into(), side: Some(side) }));
    }
    pins.sort_by(|a, b| {
        let flat = |s: &(f64, f64, Pin)| matches!(s.2.side, Some(Side::Top | Side::Bottom));
        let key = |s: &(f64, f64, Pin)| if flat(s) { (s.0, s.1) } else { (s.1, s.0) };
        let (a, b) = (key(a), key(b));
        a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1))
    });
    Ok(pins.into_iter().map(|q| q.2).collect())
}

/// `answer` is the reply of the library for one part.
pub fn read(answer: &Value) -> Res<Part> {
    let r = &answer["result"];
    let title = r["title"].as_str().filter(|t| !t.is_empty()).ok_or("EasyEDA has no drawing of this part")?.to_string();
    let para = &r["dataStr"]["head"]["c_para"];
    // A symbol with several units, such as four comparators, has one drawing of pins for each unit.
    let units = r["subparts"].as_array().filter(|u| !u.is_empty()).map_or_else(|| vec![r], |u| u.iter().collect());
    let mut pins = Vec::new();
    for unit in units {
        pins.extend(unit_pins(unit)?);
    }

    let detail = &r["packageDetail"];
    let data = &detail["dataStr"];
    let head = |k: &str| data["head"][k].as_f64().or_else(|| data["head"][k].as_str()?.parse().ok()).unwrap_or(0.0);
    let zero = p(head("x"), head("y"));
    let package = detail["title"].as_str().unwrap_or(&title).to_string();
    let (mut pads, mut outline, mut silk, mut body): (Vec<Pad>, Vec<P>, Vec<P>, Option<Body>) = Default::default();
    for shape in data["shape"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        let f: Vec<&str> = shape.split('~').collect();
        match f[0] {
            "PAD" => pads.push(pad(shape, zero)?),
            "HOLE" => {
                let d = n(f.get(3)) * 2.0 * UNIT;
                let at = (p(n(f.get(1)), n(f.get(2))) - zero) * UNIT;
                pads.push(Pad { number: String::new(), kind: Kind::Npth, shape: Shape::Circle, at, angle: 0.0, size: p(d, d), drill: p(d, d) });
            }
            "SOLIDREGION" if f.get(1) == Some(&"99") => outline.extend(path_points(f.get(3).unwrap_or(&""))),
            "TRACK" if f.get(2) == Some(&"3") => silk.extend(points(f.get(4).unwrap_or(&""))),
            "SVGNODE" => {
                let node: Value = serde_json::from_str(shape.split_once('~').map_or("", |s| s.1)).unwrap_or_default();
                let a = &node["attrs"];
                if let Some(uuid) = a["uuid"].as_str().filter(|u| u.chars().all(|c| c.is_ascii_alphanumeric()) && !u.is_empty()) {
                    let three: Vec<f64> = a["c_rotation"].as_str().unwrap_or("").split(',').filter_map(|s| s.trim().parse().ok()).collect();
                    let turn = |i: usize| three.get(i).copied().unwrap_or(0.0);
                    let c = points(a["c_origin"].as_str().unwrap_or("")).first().map_or(p(0.0, 0.0), |c| (*c - zero) * UNIT);
                    let z = a["z"].as_str().and_then(|z| z.parse().ok()).or_else(|| a["z"].as_f64()).unwrap_or(0.0) * UNIT;
                    body = Some(Body {
                        uuid: uuid.into(),
                        title: a["title"].as_str().unwrap_or("").into(),
                        model: Model { file: String::new(), offset: [c.x, -c.y, z], rotate: [turn(0), turn(1), (360.0 - turn(2)).rem_euclid(360.0)] },
                    });
                }
            }
            _ => {}
        }
    }
    if pads.is_empty() {
        return Err(format!("EasyEDA has no pads for {title}"));
    }
    let mm = |v: Vec<P>| Rect::around(v.into_iter().map(|q| (q - zero) * UNIT));
    let inner = Rect::around(pads.iter().map(|q| q.at)).unwrap_or(Rect { a: p(0.0, 0.0), b: p(0.0, 0.0) });
    let area = mm(outline).or_else(|| mm(silk)).unwrap_or(inner);
    // The origin of the drawing can be far from the part: the middle of the pads is the origin here.
    let copper = Rect::around(pads.iter().filter(|q| q.kind != Kind::Npth).flat_map(|q| q.area().corners())).map_or(p(0.0, 0.0), Rect::centre);
    for q in &mut pads {
        q.at = q.at - copper;
    }
    let area = Rect { a: area.a - copper, b: area.b - copper };
    if let Some(b) = &mut body {
        b.model.offset[0] -= copper.x;
        b.model.offset[1] += copper.y;
    }
    // The middle pad of a QFN gets paste in windows.
    let total = area.b - area.a;
    let thermal = pads
        .iter()
        .filter(|q| q.kind == Kind::Smd && q.at.len() < 0.2 && q.size.x.min(q.size.y) > 1.5 && q.size.x * q.size.y > 0.1 * total.x * total.y && pads.len() > 4)
        .map(|q| q.number.clone())
        .next();
    let foot = Foot { name: clean(&package), about: format!("{package}; source: {SOURCE}"), tags: "EasyEDA".into(), pads, body: area, thermal, model: None };
    let letter = para["pre"].as_str().unwrap_or("U").trim_end_matches('?').to_string();
    Ok(Part { letter, package, pins, foot, body, origin: copper * -1.0 })
}

/// A name that is good as a file name on every system.
pub fn clean(name: &str) -> String {
    name.trim().chars().map(|c| if c.is_ascii_alphanumeric() || "-_.+".contains(c) { c } else { '_' }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pins_of_all_units_arrive() {
        let pin = |n: u32| format!("P~show~0~{n}~360~{}~180~gge~0^^0^^0^^0~0~0~0~P{n}", 290 + n);
        let unit = |n: &[u32]| serde_json::json!({ "dataStr": { "shape": n.iter().map(|n| pin(*n)).collect::<Vec<_>>() } });
        let pad = |n: u32| format!("PAD~RECT~{}~3000~4~4~1~~{n}~0~~0~x~0~~Y", 4000 + 10 * n);
        let answer = serde_json::json!({ "result": {
            "title": "X", "dataStr": { "head": {}, "shape": [] }, "subparts": [unit(&[1, 2]), unit(&[3])],
            "packageDetail": { "dataStr": { "head": { "x": 4000, "y": 3000 }, "shape": [pad(1), pad(2), pad(3)] } },
        }});
        let part = read(&answer).unwrap();
        assert_eq!(part.pins.iter().map(|q| q.number.as_str()).collect::<Vec<_>>(), ["1", "2", "3"]);
        // The pads are moved to their middle; the origin of the drawing stays known.
        assert!((part.origin - p(-20.0 * UNIT, 0.0)).len() < 1e-6, "{:?}", part.origin);
    }

    #[test]
    fn pads_of_every_kind() {
        let zero = p(4000.0, 3000.0);
        let q = pad("PAD~RECT~3986.0~2990.0~3.3465~0.7874~1~~56~0~3986.39 2988.33 3986.39 2991.67 3985.6 2991.67 3985.6 2988.33~270~x~0~~Y", zero).unwrap();
        assert_eq!((q.number.as_str(), q.kind), ("56", Kind::Smd));
        assert!((q.at - p(-3.556, -2.54)).len() < 1e-6);
        let r = q.area();
        assert!((r.b.y - r.a.y - 0.85).abs() < 0.001 && (r.b.x - r.a.x - 0.2).abs() < 0.001);
        let s = pad("PAD~OVAL~4017.717~2990.702~4.7244~7.874~11~~1~1.5748~~0~x~5.9055~4017.7164 2992.0803 4017.7164 2989.3244~Y", zero).unwrap();
        assert_eq!(s.kind, Kind::Thru);
        assert!((s.drill - p(0.8, 1.5)).len() < 0.001, "{:?}", s.drill);
        let box_ = pad("PAD~POLYGON~4000~3000~2~4~1~~A4B9~0~3999 2998 4001 2998 4001 3002 3999 3002~0~x~0~~Y", zero).unwrap();
        assert_eq!(box_.shape, Shape::Rect);
        assert!((box_.size - p(0.508, 1.016)).len() < 1e-6);
    }
}

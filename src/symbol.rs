//! Symbols from a list of pins. Every symbol gets the same tidy drawing: a box, pins on a 2.54 mm grid.

use crate::Res;
use crate::sexpr::{Node, num, parse, quote};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

#[derive(Clone, Debug)]
pub struct Pin {
    pub number: String,
    pub name: String,
    pub kind: String,
    pub side: Option<Side>,
}

const KINDS: [&str; 12] = [
    "input", "output", "bidirectional", "tri_state", "passive", "free", "unspecified", "power_in", "power_out", "open_collector", "open_emitter", "no_connect",
];

fn is_ground(name: &str) -> bool {
    let n = name.to_uppercase();
    ["GND", "VSS", "AGND", "DGND", "PGND", "EP", "EPAD"].iter().any(|g| n == *g || (g.len() > 2 && n.starts_with(g)))
}

fn is_supply(name: &str) -> bool {
    let n = name.to_uppercase();
    ["VCC", "VDD", "AVCC", "AVDD", "DVDD", "IOVDD", "VBUS", "VBAT", "VIN", "V+"].iter().any(|g| n.starts_with(g)) || n.ends_with("VDD") || n.ends_with("VCC")
}

/// A kind for a pin whose source names none: only what the name says for sure.
pub fn kind_by_name(name: &str) -> &'static str {
    if is_ground(name) || is_supply(name) { "power_in" } else { "passive" }
}

pub fn from_json(v: &[Value]) -> Res<Vec<Pin>> {
    let mut out: Vec<Pin> = Vec::new();
    for one in v {
        let text = |k: &str| one[k].as_str().map(String::from).or_else(|| one[k].as_u64().map(|n| n.to_string()));
        let number = text("number").filter(|n| !n.is_empty()).ok_or(format!("a pin needs a 'number': {one}"))?;
        let name = text("name").unwrap_or_else(|| "~".into());
        let kind = text("type").unwrap_or_else(|| kind_by_name(&name).into());
        if !KINDS.contains(&kind.as_str()) {
            return Err(format!("pin {number}: there is no type '{kind}'; there are {}", KINDS.join(", ")));
        }
        if out.iter().any(|q| q.number == number) {
            return Err(format!("pin {number} is there twice"));
        }
        let side = match text("side").as_deref() {
            None => None,
            Some("left") => Some(Side::Left),
            Some("right") => Some(Side::Right),
            Some("top") => Some(Side::Top),
            Some("bottom") => Some(Side::Bottom),
            Some(other) => return Err(format!("pin {number}: there is no side '{other}'")),
        };
        out.push(Pin { number, name, kind, side });
    }
    if out.is_empty() { Err("no pins".into()) } else { Ok(out) }
}

pub struct About<'a> {
    pub name: &'a str,
    /// Letter of the reference, such as U.
    pub letter: &'a str,
    pub about: &'a str,
    pub datasheet: &'a str,
    pub footprint: &'a str,
}

pub fn write(about: &About, pins: &[Pin]) -> Res<Node> {
    let mut sides: [Vec<&Pin>; 4] = Default::default();
    let loose: Vec<&Pin> = pins.iter().filter(|q| q.side.is_none() && !is_ground(&q.name) && !is_supply(&q.name)).collect();
    for q in pins {
        let side = q.side.unwrap_or_else(|| {
            if is_ground(&q.name) {
                Side::Bottom
            } else if is_supply(&q.name) {
                Side::Top
            } else if loose.iter().position(|l| std::ptr::eq(*l, q)).unwrap_or(0) * 2 < loose.len() {
                Side::Left
            } else {
                Side::Right
            }
        });
        sides[side as usize].push(q);
    }
    const STEP: f64 = 2.54;
    let long = |s: &[&Pin]| s.iter().map(|q| q.name.chars().count()).max().unwrap_or(0) as f64;
    let rows = sides[0].len().max(sides[1].len()).max(1) as f64;
    let columns = sides[2].len().max(sides[3].len()) as f64;
    // Room for the names: 1.27 mm letters are about 1.1 mm wide.
    let half = |mm: f64| (mm / 2.0 / STEP).ceil().max(2.0) * STEP;
    let w = half(((long(&sides[0]) + long(&sides[1])) * 1.1 + 5.0).max((columns + 1.0) * STEP));
    let ends = (long(&sides[2]) + long(&sides[3])) * 1.1;
    let h = half(rows * STEP + ends + 2.0 * STEP);
    let drop = (long(&sides[3]) - long(&sides[2])) * 1.1 / 2.0;
    let snap = |v: f64| (v / 1.27).round() * 1.27;

    let font = "(effects (font (size 1.27 1.27)))";
    let mut t = format!("(symbol {} (pin_names (offset 1.016)) (exclude_from_sim no) (in_bom yes) (on_board yes) (in_pos_files yes) (duplicate_pin_numbers_are_jumpers no)\n", quote(about.name));
    let mut property = |name: &str, value: &str, y: f64, hide: bool| {
        let hide = if hide { " (hide yes)" } else { "" };
        t.push_str(&format!("(property \"{name}\" {} (at 0 {} 0) (show_name no) (do_not_autoplace no){hide} {font})\n", quote(value), num(y)));
    };
    property("Reference", about.letter, h + 5.08, false);
    property("Value", about.name, h + 2.54 + 5.08, false);
    property("Footprint", about.footprint, 0.0, true);
    property("Datasheet", about.datasheet, 0.0, true);
    property("Description", about.about, 0.0, true);
    t.push_str(&format!(
        "(symbol {} (rectangle (start {} {}) (end {} {}) (stroke (width 0.254) (type default)) (fill (type background)))\n",
        quote(&format!("{}_1_1", about.name)), num(-w), num(h), num(w), num(-h)
    ));
    for (side, pins) in sides.iter().enumerate() {
        let start = snap((pins.len() as f64 - 1.0) / 2.0 * STEP);
        for (i, q) in pins.iter().enumerate() {
            let along = start - i as f64 * STEP;
            let (x, y, angle) = match side {
                0 => (-w - STEP, along + snap(drop), 0),
                1 => (w + STEP, along + snap(drop), 180),
                2 => (-along, h + STEP, 270),
                _ => (-along, -h - STEP, 90),
            };
            t.push_str(&format!(
                "(pin {} line (at {} {} {angle}) (length 2.54) (name {} {font}) (number {} {font}))\n",
                q.kind, num(x), num(y), quote(&q.name), quote(&q.number)
            ));
        }
    }
    t.push_str(") (embedded_fonts no))");
    parse(&t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn pins_stand_on_the_grid_and_none_is_lost() {
        let v: Vec<Value> = (1..=13).map(|i| json!({ "number": i, "name": if i == 1 { "VDD".into() } else if i == 2 { "GND".into() } else { format!("IO{i}") } })).collect();
        let pins = from_json(&v).unwrap();
        let s = write(&About { name: "X", letter: "U", about: "", datasheet: "", footprint: "" }, &pins).unwrap();
        let back = crate::library::pins(&s, 1);
        assert_eq!(back.len(), 13);
        for q in &back {
            assert!((q.at.x / 1.27 - (q.at.x / 1.27).round()).abs() < 1e-6 && (q.at.y / 1.27 - (q.at.y / 1.27).round()).abs() < 1e-6, "{q:?}");
        }
        assert!(back.iter().any(|q| q.name == "GND" && q.kind == "power_in" && q.out.y > 0.0));
        assert!(from_json(&[json!({ "number": 1, "type": "magic" })]).is_err());
    }
}

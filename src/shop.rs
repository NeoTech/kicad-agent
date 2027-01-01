//! The two files that JLCPCB wants for assembly.
//!
//! The shop counts the angle and the place of a part from its own drawing of it (EasyEDA), which often lies
//! another way than the footprint of KiCad. So both are laid on each other, pad on pad. On the back the shop
//! looks at the part from the back.

use crate::Res;
use crate::easyeda;
use crate::foot::{self, Kind, Pad};
use crate::geo::{P, Rect, p};
use crate::parts::{diode_ends, ends, reversed};
use crate::sexpr::Node;
use std::collections::BTreeMap;

pub struct Files {
    pub parts: String,
    pub places: String,
    /// Parts without an order number.
    pub missing: Vec<String>,
    /// Parts with another angle than in KiCad, and with another place.
    pub turned: usize,
    pub moved: usize,
    /// Parts whose turn a person has to look at, with the reason.
    pub look: Vec<String>,
    /// Polar parts that would be put in the wrong way round: no export.
    pub wrong: Vec<String>,
}

/// The number of pads and the box of the copper, for each pad number.
fn boxes(pads: &[Pad]) -> BTreeMap<&str, (usize, Rect)> {
    let mut out: BTreeMap<&str, (usize, Rect)> = BTreeMap::new();
    for q in pads.iter().filter(|q| q.kind != Kind::Npth && !q.number.is_empty()) {
        let a = q.area();
        let (count, r) = out.entry(&q.number).or_insert((0, a));
        *count += 1;
        *r = Rect::around(r.corners().into_iter().chain(a.corners())).unwrap_or(a);
    }
    out
}

fn middle(boxes: &BTreeMap<&str, (usize, Rect)>) -> P {
    Rect::around(boxes.values().flat_map(|b| b.1.corners())).map_or(p(0.0, 0.0), Rect::centre)
}

/// How the drawing lies on the footprint: the turn against the clock, and where its origin comes to be.
/// `either_way` is a part without polarity, such as a resistor.
fn lay(own: &[Pad], drawing: &[Pad], origin: P, either_way: bool) -> Option<(f64, P)> {
    let (a, b) = (boxes(own), boxes(drawing));
    let common: Vec<&str> = a.keys().copied().filter(|k| b.contains_key(k)).collect();
    // A number on several pads (thermal vias, a split tab) can cover other copper in each drawing.
    let single: Vec<&str> = common.iter().copied().filter(|k| a[k].0 == 1 && b[k].0 == 1).collect();
    let used = if single.len() > 1 { single } else { common };
    if used.len() < 2 {
        return None;
    }
    let mean = |x: &BTreeMap<&str, (usize, Rect)>| used.iter().fold(p(0.0, 0.0), |s, k| s + x[k].1.centre()) * (1.0 / used.len() as f64);
    let (mean_a, mean_b) = (mean(&a), mean(&b));
    let mut tries = [0.0, 90.0, 180.0, 270.0].map(|turn| {
        let miss = used.iter().map(|k| (a[k].1.centre() - mean_a - (b[k].1.centre() - mean_b).rot(turn)).len()).fold(0.0, f64::max);
        (miss, turn)
    });
    tries.sort_by(|x, y| x.0.total_cmp(&y.0));
    let size = used.iter().map(|k| (a[k].1.centre() - mean_a).len()).fold(0.0, f64::max);
    // Land patterns differ by some tenths; a wrong turn or a mirrored part misses by far more.
    let limit = (0.5 * size).clamp(0.3, 1.5);
    let turn = match either_way {
        true => tries[0].1 % 180.0,
        // One way fits, and only one.
        false if tries[0].0 <= limit && tries[1].0 > limit => tries[0].1,
        false => return None,
    };
    Some((turn, middle(&a) + (origin - middle(&b)).rot(turn)))
}

/// A diode or LED, by its footprint or its reference.
fn diode(footprint: &str, reference: &str) -> bool {
    let letters = reference.trim_end_matches(|c: char| c.is_ascii_digit());
    ["D_", "LED_", "LED-"].iter().any(|s| footprint.starts_with(s)) || ["D", "LED", "ZD"].contains(&letters)
}

struct Place {
    at: P,
    angle: f64,
    doubt: Option<String>,
    /// The shop would put the part in with its two ends swapped.
    wrong: bool,
}

/// Where and how the shop has to put one part of the board.
fn place(footprint: &Node, symbol: &Node, drawing: Result<&easyeda::Part, &String>) -> Place {
    let (x, y, angle) = footprint.at();
    let back = footprint.value("layer") == "B.Cu";
    // A footprint on the back is stored mirrored, top to bottom.
    let mirror = |q: P| if back { p(q.x, -q.y) } else { q };
    let mut own = foot::read(footprint);
    own.iter_mut().for_each(|q| (q.at, q.angle) = (mirror(q.at), q.angle - angle));
    let (id, reference) = (footprint.arg(1), footprint.property("Reference"));
    let name = id.rsplit(':').next().unwrap_or(id);
    let pins = footprint.all("pad").map(|q| {
        let number = q.arg(1);
        (number, q.value("pinfunction").strip_suffix(&format!("_{number}")).unwrap_or(q.value("pinfunction")))
    });
    let pins: Vec<(&str, &str)> = pins.filter(|q| !q.0.is_empty()).collect();
    // An old symbol can have the anode where the footprint of KiCad has its cathode: the footprint is mounted as it is drawn.
    let against = reversed(id, pins.iter().copied());
    let named = ends(pins.into_iter()).map(|e| if against { ["1".into(), "2".into()] } else { e });
    let numbers = boxes(&own);
    let either_way = named.is_none()
        && numbers.len() == 2
        && ["R", "C", "L", "F", "FB"].contains(&reference.trim_end_matches(|c: char| c.is_ascii_digit()))
        && !symbol.value("lib_id").contains("Polarized")
        && !["CP_", "CAP-SMD_BD", "Tantalum", "Elec"].iter().any(|s| name.contains(s));
    let mut out = Place { at: p(x, y), angle: (if back { 180.0 - angle } else { angle }).rem_euclid(360.0), doubt: None, wrong: false };
    let centred = (middle(&numbers).len()) < 0.1;
    let drawing = match drawing {
        Ok(d) => d,
        Err(e) => {
            out.doubt = (!either_way || !centred).then(|| format!("no drawing: {e}"));
            return out;
        }
    };
    let pins = drawing.pins.iter().map(|q| (q.number.as_str(), q.name.as_str()));
    let theirs = if diode(name, reference) { diode_ends(pins) } else { ends(pins) };
    let mut pads = drawing.foot.pads.clone();
    // Polar parts are matched by the names of the pins: the drawing can number them the other way round.
    // In the footprints of KiCad the cathode (or plus) is pad 1.
    let mine = named.clone().or_else(|| (!id.starts_with("parts:")).then(|| ["1".into(), "2".into()]));
    if let (Some(theirs), Some(mine)) = (&theirs, mine) {
        for q in &mut pads {
            if let Some(i) = theirs.iter().position(|n| *n == q.number) {
                q.number = mine[i].clone();
            }
        }
    }
    match lay(&own, &pads, drawing.origin, either_way) {
        Some((turn, origin)) => {
            // Looked at once more without the numbers: the pad that the shop calls the cathode (or plus) has to lie at ours.
            if let (Some(theirs), Some(mine)) = (&theirs, named.as_ref()) {
                let first = drawing.foot.pads.iter().find(|q| q.number == theirs[0]).map(|q| origin + (q.at - drawing.origin).rot(turn));
                let far = |n: &String| first.and_then(|f| numbers.get(n.as_str()).map(|b| (b.1.centre() - f).len()));
                out.wrong = far(&mine[0]).zip(far(&mine[1])).is_some_and(|(right, other)| right > other);
            }
            out.at = p(x, y) + mirror(origin).rot(angle);
            out.angle = (out.angle + turn).rem_euclid(360.0);
            if named.is_some() && theirs.is_none() && !id.starts_with("parts:") {
                out.doubt = Some("the drawing does not say which pad is which; its numbers were taken".into());
            }
        }
        None => out.doubt = (!either_way || !centred).then(|| "its pads and those of the drawing do not fit in one clear way".into()),
    }
    if against {
        let why = "symbol and footprint contradict each other: pad 1 of the footprint is the cathode (or plus), the symbol has the other pin there; the turn follows the footprint, look at the schematic";
        out.doubt = Some(out.doubt.map_or(why.into(), |d| format!("{why}; {d}")));
    }
    out
}

/// `drawing` gives the shop's drawing of an order number.
pub fn files(sheets: &[Node], board: &Node, drawing: impl Fn(&str) -> Res<easyeda::Part>) -> Files {
    let field = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
    let mut groups: BTreeMap<(String, String, String), Vec<String>> = BTreeMap::new();
    let mut drawings: BTreeMap<&str, Res<easyeda::Part>> = BTreeMap::new();
    let mut out = Files { parts: String::new(), places: String::from("Designator,Mid X,Mid Y,Layer,Rotation\n"), missing: Vec::new(), turned: 0, moved: 0, look: Vec::new(), wrong: Vec::new() };
    for f in board.all("footprint") {
        let reference = f.property("Reference");
        let Some(part) = sheets.iter().flat_map(|q| q.all("symbol")).find(|s| s.property("Reference") == reference) else { continue };
        if part.value("in_bom") == "no" || part.value("dnp") == "yes" {
            continue;
        }
        let number = part.property("LCSC");
        if number.is_empty() {
            out.missing.push(reference.to_string());
            continue;
        }
        let package = f.arg(1).rsplit(':').next().unwrap_or("").to_string();
        groups.entry((number.into(), part.property("Value").into(), package)).or_default().push(reference.into());
        let found = drawings.entry(number).or_insert_with(|| drawing(number));
        let put = place(f, part, found.as_ref());
        let (x, y, angle) = f.at();
        out.turned += usize::from((put.angle - angle.rem_euclid(360.0)).abs() > 1e-6);
        out.moved += usize::from((put.at - p(x, y)).len() > 0.1);
        if put.wrong {
            out.wrong.push(format!("{reference} ({number})"));
        }
        out.look.extend(put.doubt.map(|why| format!("{reference} ({number}): {why}")));
        let side = if f.value("layer") == "B.Cu" { "bottom" } else { "top" };
        out.places += &format!("{},{:.3}mm,{:.3}mm,{side},{}\n", field(reference), put.at.x, -put.at.y, put.angle);
    }
    out.parts = String::from("Comment,Designator,Footprint,LCSC Part #\n");
    for ((number, value, package), mut refs) in groups {
        refs.sort();
        out.parts += &format!("{},{},{},{number}\n", field(&value), field(&refs.join(",")), field(&package));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::symbol::Pin;

    /// A made-up drawing: pads at these points, turned and moved as a shop might draw them.
    fn drawing(pads: &[(&str, f64, f64)], names: &[&str], origin: P) -> easyeda::Part {
        let pads = pads.iter().map(|q| Pad::smd(q.0, p(q.1, q.2), p(0.6, 0.6))).collect::<Vec<_>>();
        let pins = names.iter().enumerate().map(|(i, n)| Pin { number: (i + 1).to_string(), name: (*n).into(), kind: "passive".into(), side: None });
        let area = Rect { a: p(0.0, 0.0), b: p(0.0, 0.0) };
        let foot = foot::Foot { name: String::new(), about: String::new(), tags: String::new(), pads, body: area, thermal: None, model: None };
        easyeda::Part { letter: "U".into(), package: String::new(), pins: pins.collect(), foot, body: None, origin }
    }

    /// Pads: number, x, y, name of the pin. All in the frame of the footprint.
    fn footprint(reference: &str, at: &str, layer: &str, pads: &[(&str, f64, f64, &str)]) -> Node {
        let pads: String = pads
            .iter()
            .map(|(n, x, y, name)| format!("(pad \"{n}\" smd rect (at {x} {y}) (size 0.6 0.6) (layers \"{layer}\") (pinfunction \"{name}\"))"))
            .collect();
        let text = format!("(footprint \"Lib:X\" (layer \"{layer}\") (at {at}) (property \"Reference\" \"{reference}\") {pads})");
        crate::sexpr::parse(&text).unwrap()
    }

    fn put(f: &Node, d: &easyeda::Part) -> (f64, f64, f64, bool) {
        let symbol = crate::sexpr::parse("(symbol (lib_id \"Device:X\"))").unwrap();
        let q = place(f, &symbol, Ok(d));
        let round = |v: f64| (v * 1000.0).round() / 1000.0;
        (round(q.at.x), round(q.at.y), q.angle, q.doubt.is_some())
    }

    /// Two rows of three, pin 1 at the top left.
    const ROWS: [(&str, f64, f64, &str); 6] =
        [("1", -2.0, -1.0, ""), ("2", -2.0, 0.0, ""), ("3", -2.0, 1.0, ""), ("4", 2.0, 1.0, ""), ("5", 2.0, 0.0, ""), ("6", 2.0, -1.0, "")];
    /// The same drawn lying: pin 1 at the bottom left.
    const LYING: [(&str, f64, f64); 6] = [("1", -1.0, 2.0), ("2", 0.0, 2.0), ("3", 1.0, 2.0), ("4", 1.0, -2.0), ("5", 0.0, -2.0), ("6", -1.0, -2.0)];

    #[test]
    fn the_angle_is_that_of_the_drawing() {
        let d = drawing(&LYING, &[], p(0.0, 0.0));
        assert_eq!(put(&footprint("U1", "10 20 90", "F.Cu", &ROWS), &d), (10.0, 20.0, 0.0, false));
        // On the back the file holds the pads mirrored, and the shop looks from the back.
        let under = ROWS.map(|(n, x, y, name)| (n, x, -y, name));
        assert_eq!(put(&footprint("U1", "10 20 90", "B.Cu", &under), &d), (10.0, 20.0, 0.0, false));
        assert_eq!(put(&footprint("U1", "10 20 30", "B.Cu", &under), &d), (10.0, 20.0, 60.0, false));
        // Mirrored pads on the front fit no turn.
        assert_eq!(put(&footprint("U1", "10 20 90", "F.Cu", &under), &d), (10.0, 20.0, 90.0, true));
    }

    #[test]
    fn another_land_pattern_still_fits() {
        // Three legs, with rows 1.9 mm apart here and 2.5 mm apart in the drawing.
        let own = [("1", -0.94, -0.95, ""), ("2", -0.94, 0.95, ""), ("3", 0.94, 0.0, "")];
        let d = drawing(&[("1", 1.24, 0.95), ("2", 1.24, -0.95), ("3", -1.24, 0.0)], &[], p(0.0, 0.0));
        let got = put(&footprint("Q1", "0 0 0", "F.Cu", &own), &d);
        assert_eq!((got.2, got.3), (180.0, false));
    }

    #[test]
    fn pads_that_share_a_number_do_not_spoil_the_fit() {
        // A thermal pad with vias off its middle, and in the drawing as one pad.
        let mut own = ROWS.to_vec();
        own.extend([("7", 0.0, 0.0, ""), ("7", 1.2, 1.2, "")]);
        let mut theirs = LYING.to_vec();
        theirs.push(("7", 0.0, 0.0));
        assert_eq!(put(&footprint("U1", "0 0 0", "F.Cu", &own), &drawing(&theirs, &[], p(0.0, 0.0))).2, 270.0);
    }

    #[test]
    fn a_diode_is_matched_by_the_names_of_its_pins() {
        let own = [("1", -1.0, 0.0, "K_1"), ("2", 1.0, 0.0, "A_2")];
        // The drawing calls the anode pad 1 and puts it on the left.
        let d = drawing(&[("1", -1.0, 0.0), ("2", 1.0, 0.0)], &["A", "K"], p(0.0, 0.0));
        assert_eq!(put(&footprint("D1", "0 0 0", "F.Cu", &own), &d).2, 180.0);
        // "-" and "+" are the cathode and the anode of a diode, not the minus and the plus of a capacitor (C8598).
        let d = drawing(&[("1", -1.0, 0.0), ("2", 1.0, 0.0)], &["-", "+"], p(0.0, 0.0));
        assert_eq!(put(&footprint("D1", "0 0 0", "F.Cu", &own), &d).2, 0.0);
        let plus = [("1", -1.0, 0.0, "+_1"), ("2", 1.0, 0.0, "-_2")];
        assert_eq!(put(&footprint("C1", "0 0 0", "F.Cu", &plus), &d).2, 180.0);
        // Without names in the drawing the numbers count, and a person looks.
        let d = drawing(&[("1", -1.0, 0.0), ("2", 1.0, 0.0)], &["1", "2"], p(0.0, 0.0));
        assert_eq!(put(&footprint("D1", "0 0 0", "F.Cu", &own), &d), (0.0, 0.0, 0.0, true));
    }

    #[test]
    fn a_symbol_against_the_footprint_is_turned_as_the_footprint_and_named() {
        // An old project: the symbol has the anode on pad 1 of a LED of KiCad.
        let mut f = footprint("D1", "0 0 0", "F.Cu", &[("1", -1.0, 0.0, "A_1"), ("2", 1.0, 0.0, "K_2")]);
        f.items_mut()[1] = Node::Str("LED_SMD:LED_0603_1608Metric".into());
        // The drawing has its cathode on the left, as pad 2.
        let d = drawing(&[("1", 1.0, 0.0), ("2", -1.0, 0.0)], &["A", "K"], p(0.0, 0.0));
        assert_eq!(put(&f, &d), (0.0, 0.0, 0.0, true));
    }

    #[test]
    fn an_origin_beside_the_middle_moves_the_place() {
        // KiCad: origin on pad 1. The drawing: origin in the middle of the pads.
        let own = [("1", 0.0, 0.0, ""), ("2", 0.0, 2.54, ""), ("3", 0.0, 5.08, "")];
        let pads = [("1", -2.54, 0.0), ("2", 0.0, 0.0), ("3", 2.54, 0.0)];
        let f = footprint("J1", "10 20 0", "F.Cu", &own);
        assert_eq!(put(&f, &drawing(&pads, &[], p(0.0, 0.0))), (10.0, 22.54, 270.0, false));
        // A drawing with its origin on its own pad 1 needs no move.
        assert_eq!(put(&f, &drawing(&pads, &[], p(-2.54, 0.0))), (10.0, 20.0, 270.0, false));
    }

    #[test]
    fn without_a_drawing_the_angle_stays_and_the_part_is_named() {
        let pads = [("1", -0.5, 0.0, ""), ("2", 0.5, 0.0, "")];
        let board = |f: &[Node]| Node::List([vec![Node::Str("kicad_pcb".into())], f.to_vec()].concat());
        let sheet = crate::sexpr::parse(
            "(kicad_sch (symbol (property \"Reference\" \"R1\") (property \"LCSC\" \"C1\")) (symbol (property \"Reference\" \"U1\") (property \"LCSC\" \"C2\")) (symbol (property \"Reference\" \"R2\")))",
        )
        .unwrap();
        let parts = [footprint("R1", "1 2 90", "F.Cu", &pads), footprint("U1", "3 4 90", "F.Cu", &ROWS), footprint("R2", "0 0 0", "F.Cu", &pads)];
        let got = files(&[sheet], &board(&parts), |_| Err("offline".into()));
        assert_eq!(got.places, "Designator,Mid X,Mid Y,Layer,Rotation\n\"R1\",1.000mm,-2.000mm,top,90\n\"U1\",3.000mm,-4.000mm,top,90\n");
        assert_eq!((got.turned, got.moved, got.missing), (0, 0, vec!["R2".to_string()]));
        assert_eq!(got.look, ["U1 (C2): no drawing: offline"]);
    }
}

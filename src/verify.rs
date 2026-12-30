//! Compares a footprint or a symbol with a second source.

use crate::foot::{Kind, Pad};
use crate::geo::{Rect, p};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn copper(q: &Pad) -> bool {
    q.kind != Kind::Npth && !q.number.is_empty()
}

/// The copper box of each pad number.
fn boxes(pads: &[Pad]) -> BTreeMap<String, Rect> {
    let mut out: BTreeMap<String, Rect> = BTreeMap::new();
    for q in pads.iter().filter(|q| copper(q)) {
        let a = q.area();
        out.entry(q.number.clone())
            .and_modify(|r| *r = Rect::around(r.corners().into_iter().chain(a.corners())).unwrap_or(*r))
            .or_insert(a);
    }
    out
}

fn turn(r: Rect, angle: f64) -> Rect {
    Rect::around(r.corners().map(|c| c.rot(angle))).unwrap_or(r)
}

/// The shared copper as a part of the smaller pad.
fn cover(a: Rect, b: Rect) -> f64 {
    let area = |r: Rect| (r.b.x - r.a.x) * (r.b.y - r.a.y);
    let w = a.b.x.min(b.b.x) - a.a.x.max(b.a.x);
    let h = a.b.y.min(b.b.y) - a.a.y.max(b.a.y);
    if w <= 0.0 || h <= 0.0 { 0.0 } else { w * h / area(a).min(area(b)) }
}

pub struct Match {
    pub good: bool,
    /// Turn of the second footprint, against the clock, that lays it on the first one.
    pub report: Value,
}

/// Lays `b` on `a` in the best of the four directions and compares every pad.
pub fn footprints(first: &[Pad], second: &[Pad]) -> Match {
    let (a, b) = (boxes(first), boxes(second));
    let only = |x: &BTreeMap<String, Rect>, y: &BTreeMap<String, Rect>| -> Vec<String> { x.keys().filter(|k| !y.contains_key(*k)).cloned().collect() };
    let (only_a, only_b) = (only(&a, &b), only(&b, &a));
    let same: Vec<&String> = a.keys().filter(|k| b.contains_key(*k)).collect();
    if same.is_empty() {
        return Match { good: false, report: json!({ "same": false, "why": "no pad number is in both", "only_first": only_a, "only_second": only_b }) };
    }
    let count = same.len() as f64;
    let best = [0.0, 90.0, 180.0, 270.0]
        .map(|angle| {
            let shift = same.iter().fold(p(0.0, 0.0), |s, k| s + a[*k].centre() - turn(b[*k], angle).centre()) * (1.0 / count);
            let miss: f64 = same.iter().map(|k| (turn(b[*k], angle).centre() + shift - a[*k].centre()).len()).sum();
            (miss, angle, shift)
        })
        .into_iter()
        .min_by(|x, y| x.0.total_cmp(&y.0))
        .unwrap_or((0.0, 0.0, p(0.0, 0.0)));
    let (_, angle, shift) = best;
    let mut wrong = Vec::new();
    let mut worst: f64 = 0.0;
    let mut worst_cover: f64 = 1.0;
    for k in &same {
        let r = turn(b[*k], angle);
        let r = Rect { a: r.a + shift, b: r.b + shift };
        let (away, on) = ((r.centre() - a[*k].centre()).len(), cover(a[*k], r));
        worst = worst.max(away);
        worst_cover = worst_cover.min(on);
        let size = |r: Rect| json!([round(r.b.x - r.a.x), round(r.b.y - r.a.y)]);
        if on < 0.7 {
            wrong.push(json!({ "pad": k, "away_mm": round(away), "first_size": size(a[*k]), "second_size": size(r) }));
        }
    }
    // A pad may not reach a pad of another pin either.
    let crossed = second.iter().filter(|q| copper(q)).any(|q| {
        let r = turn(q.area(), angle);
        let r = Rect { a: r.a + shift, b: r.b + shift };
        // Two pins on one pad (USB-C) are no crossing when the first drawing has the own pad there too.
        first.iter().filter(|o| copper(o) && o.number != q.number && !first.iter().any(|s| s.number == q.number && (s.at - o.at).len() < 1e-6)).any(|o| cover(o.area(), r) > 0.05)
    });
    let good = wrong.is_empty() && !crossed && only_a.is_empty() && only_b.is_empty();
    wrong.truncate(8);
    let mut report = json!({ "same": good, "pads": same.len(), "largest_shift_mm": round(worst), "smallest_cover": round(worst_cover), "turned": angle });
    if !good {
        report["wrong"] = json!(wrong);
        report["only_first"] = json!(only_a);
        report["only_second"] = json!(only_b);
        report["pad_on_a_strange_pin"] = json!(crossed);
    }
    Match { good, report }
}

/// The pads lie at the same places but carry other numbers, such as a transistor with another order of pins.
pub fn other_numbers(first: &[Pad], second: &[Pad]) -> bool {
    let (a, b) = (boxes(first), boxes(second));
    if a.len() != b.len() || a.is_empty() {
        return false;
    }
    let mean = |r: &[(&String, Rect)]| r.iter().fold(p(0.0, 0.0), |s, q| s + q.1.centre()) * (1.0 / r.len() as f64);
    let mut other = false;
    for angle in [0.0, 90.0, 180.0, 270.0] {
        let a: Vec<(&String, Rect)> = a.iter().map(|q| (q.0, *q.1)).collect();
        let b: Vec<(&String, Rect)> = b.iter().map(|q| (q.0, turn(*q.1, angle))).collect();
        let shift = mean(&a) - mean(&b);
        let on = |x: Rect, y: Rect| cover(x, Rect { a: y.a + shift, b: y.b + shift }) >= 0.7;
        if a.iter().all(|x| b.iter().filter(|y| on(x.1, y.1)).count() == 1) {
            if a.iter().all(|x| b.iter().any(|y| x.0 == y.0 && on(x.1, y.1))) {
                return false;
            }
            other = true;
        }
    }
    other
}

fn round(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

/// `D+`, `DP` and `DP1` are one USB line, `D-`, `DM` and `DN2` the other.
fn usb(word: &str) -> String {
    match word.trim_end_matches(char::is_numeric) {
        "D+" | "DP" => "DP".into(),
        "D-" | "DM" | "DN" => "DN".into(),
        _ => word.into(),
    }
}

/// Names of one pin that mean the same: `GPIO0/SPI0 RX` and `GPIO0`, `~{RUN}` and `RUN`.
fn same_name(a: &str, b: &str) -> bool {
    let words = |s: &str| -> Vec<String> {
        let s = s.replace(['~', '{', '}'], "").to_uppercase().replace("GPIO", "IO");
        s.split(|c: char| "/ ,()_".contains(c)).filter(|w| !w.is_empty()).map(usb).collect()
    };
    let (a, b) = (words(a), words(b));
    let join = |w: &[String]| w.concat();
    join(&a) == join(&b) || a.iter().any(|w| b.contains(w)) || (!a.is_empty() && !b.is_empty() && (join(&a).contains(&join(&b)) || join(&b).contains(&join(&a))))
}

/// Compares pin names by number. `None` when a side has no names.
pub fn pins(a: &[(String, String)], b: &[(String, String)]) -> Value {
    let b: BTreeMap<&str, &str> = b.iter().map(|(n, m)| (n.as_str(), m.as_str())).collect();
    let numbers: Vec<&str> = a.iter().map(|x| x.0.as_str()).collect();
    let missing: Vec<&str> = a.iter().map(|x| x.0.as_str()).filter(|n| !b.contains_key(n)).collect();
    let more: Vec<&&str> = b.keys().filter(|n| !numbers.contains(*n)).collect();
    let differ: Vec<Value> = a
        .iter()
        .filter_map(|(n, name)| b.get(n.as_str()).filter(|other| !same_name(name, other)).map(|other| json!({ "pin": n, "first": name, "second": other })))
        .collect();
    json!({ "same": missing.is_empty() && more.is_empty() && differ.is_empty(), "pins": a.len(), "only_first": missing, "only_second": more, "other_names": differ })
}

/// Middle of the copper, for tests and placing.
#[cfg(test)]
fn middle(pads: &[Pad]) -> crate::geo::P {
    Rect::around(boxes(pads).values().flat_map(|r| r.corners())).map_or(p(0.0, 0.0), Rect::centre)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::foot::from_numbers;

    #[test]
    fn a_tab_with_the_number_of_a_pin_is_no_crossing() {
        let f = from_numbers("S", &json!({ "family": "pads", "body": [6.5, 3.5], "pads": [
            { "number": "1", "at": [-3.15, -2.3], "size": [2, 1.5] }, { "number": "2", "at": [-3.15, 0], "size": [2, 1.5] },
            { "number": "3", "at": [-3.15, 2.3], "size": [2, 1.5] }, { "number": "2", "at": [3.15, 0], "size": [2, 3.8] }] })).unwrap().pads;
        assert!(footprints(&f, &f).good);
    }

    #[test]
    fn another_order_of_pins_is_seen() {
        let three = |n: [&str; 3]| {
            let at = [p(-0.94, -0.95), p(-0.94, 0.95), p(0.94, 0.0)];
            n.iter().zip(at).map(|(n, at)| Pad::smd(*n, at, p(1.0, 0.6))).collect::<Vec<_>>()
        };
        let kicad = three(["1", "2", "3"]);
        for order in [["2", "1", "3"], ["3", "2", "1"], ["2", "3", "1"]] {
            assert!(!footprints(&kicad, &three(order)).good && other_numbers(&kicad, &three(order)), "{order:?}");
        }
        assert!(!other_numbers(&kicad, &kicad));
    }

    #[test]
    fn a_turned_part_is_the_same_and_a_mirrored_one_is_not() {
        let f = from_numbers("S", &json!({ "family": "two_row", "pins": 8, "pitch": 1.27, "body": [4, 5], "span": 6, "lead": [0.6, 0.4] })).unwrap().pads;
        let turned: Vec<Pad> = f.iter().cloned().map(|mut q| { q.at = q.at.rot(90.0) + p(3.0, 1.0); q.angle = 90.0; q }).collect();
        assert!((middle(&turned) - p(3.0, 1.0)).len() < 1e-6);
        let m = footprints(&f, &turned);
        assert!(m.good && m.report["turned"] == 270.0, "{}", m.report);
        let mirrored: Vec<Pad> = f.iter().cloned().map(|mut q| { q.at.x = -q.at.x; q }).collect();
        assert!(!footprints(&f, &mirrored).good);
        assert!(same_name("GPIO0", "IO0") && same_name("~{RUN}", "RUN") && !same_name("SDA", "SCL") && same_name("D+", "DP1") && !same_name("D+", "DN1"));
    }
}

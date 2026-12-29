//! Bodies that look like the part: connectors, switches, plugs. Each one is drawn from the outline and the pads of the
//! footprint, with its opening at the lower side of the footprint (Y down), as EasyEDA and KiCad draw edge connectors.
//! The sizes that a footprint does not give are typical ones of the maker's drawings.

use crate::Res;
use crate::foot::{Foot, Kind};
use crate::geo::Rect;
use crate::model::{BLACK, GOLD, METAL, Script};

const GREEN: &str = "#3f8f4a";
const DARK: &str = "#0c0c0e";
const WHITE: &str = "#ecebe6";
const SILVER: &str = "#d9dadc";
const YELLOW: &str = "#e0b83a";
const LAMP: &str = "#59c36a";

/// The kinds of `draw`, for the help text and the error.
pub const KINDS: &[&str] = &["plug", "terminal", "socket", "stack", "stack-short", "usb-c", "usb-a", "hdmi", "vga", "rj45", "button", "dip", "slide", "knob", "electrolytic", "diode"];

/// The kind of a footprint by its name, when the name is clear enough.
pub fn guess(name: &str) -> Option<&'static str> {
    let n = name.to_uppercase();
    let has = |words: &[&str]| words.iter().any(|w| n.contains(w));
    Some(match () {
        _ if has(&["EDGRC", "EDGVC", "PHOENIX_MC"]) => "plug",
        _ if has(&["WJ500", "KF301", "KF128", "DB127", "TERMINALBLOCK"]) => "terminal",
        _ if has(&["TYPE-C", "USB_C", "USB-C"]) => "usb-c",
        _ if has(&["USB-A", "USB_A"]) => "usb-a",
        _ if has(&["HDMI"]) => "hdmi",
        _ if has(&["DS1038", "DSUB-15", "VGA"]) => "vga",
        _ if has(&["RJ45"]) => "rj45",
        _ if has(&["SW-SMD_4P"]) => "button",
        _ if has(&["CAP-SMD_BD", "CP_ELEC"]) => "electrolytic",
        _ if has(&["PINSOCKET"]) => "socket",
        _ => return None,
    })
}

struct Pin {
    x: f64,
    y: f64,
}

/// Draws `kind`; `b` is the outline with Y up, so the opening is at `b.a.y`. False: `kind` is none of `KINDS`.
pub fn draw(s: &mut Script, foot: &Foot, b: Rect, kind: &str, h: f64) -> Res<bool> {
    let (x0, x1, front, back) = (b.a.x, b.b.x, b.a.y, b.b.y);
    let (cx, cy, w) = ((x0 + x1) / 2.0, (front + back) / 2.0, x1 - x0);
    let named: Vec<&crate::foot::Pad> = foot.pads.iter().filter(|q| !q.number.is_empty()).collect();
    let thru: Vec<Pin> = named.iter().filter(|q| q.kind == Kind::Thru).map(|q| Pin { x: q.at.x, y: -q.at.y }).collect();
    match kind {
        // WJ15EDGRC: a green case with one chamber for each pole, open to the front, and a slot in the top for the plug.
        "plug" => {
            s.block([x0, front, 0.0], [x1, back, h - 0.25], GREEN);
            for q in &thru {
                s.cut_block([q.x - 1.6, front - 1.0, 0.9], [q.x + 1.6, back - 1.9, h - 1.0]);
                s.cut_block([q.x - 1.1, front - 1.0, h - 1.5], [q.x + 1.1, front + 4.7, h + 1.0]);
            }
            s.block([x0, back - 3.0, h - 0.25], [x1, back - 2.2, h], GREEN);
            for q in &thru {
                let z = h * 0.48;
                s.block([q.x - 0.4, front + 1.2, z - 0.4], [q.x + 0.4, back - 1.9, z + 0.4], METAL);
                s.block([q.x - 0.4, q.y - 0.4, -3.5], [q.x + 0.4, q.y + 0.4, 0.0], METAL);
            }
        }
        // A screw terminal: the wire goes in at the front, the screw is on top.
        "terminal" => {
            let step = h * 0.5;
            s.block([x0, front, 0.0], [x1, back, step], GREEN);
            s.block([x0, front + 1.2, step], [x1, back - 0.8, h], GREEN);
            for q in &thru {
                let y = (front + 1.2 + back - 0.8) / 2.0;
                s.rod([q.x, y, h], "Z", 4.0, 0.01, DARK);
                s.rod([q.x, y, h + 0.01], "Z", 3.4, 0.02, METAL);
                s.block([q.x - 1.6, y - 0.3, h + 0.03], [q.x + 1.6, y + 0.3, h + 0.04], DARK);
                s.block([q.x - 1.3, front - 0.01, h * 0.12], [q.x + 1.3, front, h * 0.4], DARK);
                s.block([q.x - 0.5, q.y - 0.4, -3.5], [q.x + 0.5, q.y + 0.4, 0.0], METAL);
            }
        }
        // Sockets for 2.54 mm pins. A stacking one has long pins that go into the socket of the card below.
        "socket" | "stack" | "stack-short" => {
            let area = Rect::around(thru.iter().map(|q| crate::geo::p(q.x, q.y))).ok_or("a socket needs pads with holes")?;
            let (l, r, d, u) = (area.a.x - 1.27, area.b.x + 1.27, area.a.y - 1.27, area.b.y + 1.27);
            // PC104: a socket of 8.5 mm on a foot, 11.04 mm in all, pins of 12.46 mm from the board surface.
            let foot_top = if kind == "socket" { 0.0 } else { h - 8.5 };
            if foot_top > 0.0 {
                s.block([l + 0.3, d + 0.3, 0.0], [r - 0.3, u - 0.3, foot_top], BLACK);
            }
            // Real openings: the top is a grid of bars around each contact.
            let deep = h - 3.0;
            s.block([l, d, foot_top], [r, u, deep], BLACK);
            let lines = |mut v: Vec<f64>| {
                v.sort_by(f64::total_cmp);
                v.dedup_by(|a, b| (*a - *b).abs() < 0.1);
                v
            };
            let bars = |v: &[f64], from: f64, to: f64| {
                let starts = std::iter::once(from).chain(v.iter().map(|c| c + 0.5));
                starts.zip(v.iter().map(|c| c - 0.5).chain(std::iter::once(to))).collect::<Vec<_>>()
            };
            let (xs, ys) = (lines(thru.iter().map(|q| q.x).collect()), lines(thru.iter().map(|q| q.y).collect()));
            for (a, e) in bars(&xs, l, r) {
                s.block([a, d, deep], [e, u, h], BLACK);
            }
            for x in &xs {
                for (a, e) in bars(&ys, d, u) {
                    s.block([x - 0.5, a, deep], [x + 0.5, e, h], BLACK);
                }
            }
            let long = if kind == "stack" { 12.46 } else { 3.2 };
            for q in &thru {
                s.block([q.x - 0.4, q.y - 0.1, deep], [q.x + 0.4, q.y + 0.1, deep + 0.05], GOLD);
                s.block([q.x - 0.32, q.y - 0.32, -long], [q.x + 0.32, q.y + 0.32, 0.0], GOLD);
            }
        }
        // HRO TYPE-C-31-M-12: shell 8.94 x 3.26, opening 8.34 x 2.56, tongue 0.7 thick.
        "usb-c" => {
            let z = h / 2.0;
            s.prism(&oval(cx, z, w, h), front, back - 0.9, METAL);
            s.cut_prism(&oval(cx, z, w - 0.6, h - 0.7), front - 1.0, back - 1.4);
            s.prism(&oval(cx, z, w - 0.2, h - 0.2), back - 0.9, back, BLACK);
            s.block([cx - 3.35, front + 0.8, z - 0.35], [cx + 3.35, back - 1.4, z + 0.35], BLACK);
            for i in 0..12 {
                let x = cx - 2.75 + 0.5 * f64::from(i);
                s.block([x - 0.13, front + 1.3, z + 0.35], [x + 0.13, back - 2.4, z + 0.37], GOLD);
                s.block([x - 0.13, front + 1.3, z - 0.37], [x + 0.13, back - 2.4, z - 0.35], GOLD);
            }
            smd_feet(s, foot, 0.2);
            tabs(s, foot, [0.3, 0.9], [-1.01, z]);
        }
        // Kinghelm KH-AF90DIP-112: shell 13.1 wide with flared lips of 14.26, tongue at the top.
        "usb-a" => {
            let (low, high) = (0.45, h - 0.45);
            let hollow = ([cx - 6.15, front - 1.0, low + 0.4], [cx + 6.15, back - 2.5, high - 0.4]);
            s.block([cx - 7.13, front, 0.1], [cx + 7.13, front + 0.35, h], METAL);
            s.cut_block(hollow.0, hollow.1);
            s.block([cx - 6.55, front + 0.35, low], [cx + 6.55, back, high], METAL);
            s.cut_block(hollow.0, hollow.1);
            for x in [cx - 3.3, cx + 3.3] {
                s.cut_block([x - 1.3, front + 2.0, high - 1.0], [x + 1.3, front + 7.0, high + 1.0]);
            }
            for x in [cx - 3.3, cx + 3.3] {
                s.block([x - 0.8, front + 2.6, high - 0.5], [x + 0.8, front + 7.0, high - 0.2], METAL);
            }
            s.block([cx - 6.5, front + 6.0, 0.0], [cx + 6.5, back, low], WHITE);
            s.block([cx - 5.6, front + 0.9, 3.6], [cx + 5.6, back - 2.5, 5.4], WHITE);
            for x in [-3.5, -1.0, 1.0, 3.5] {
                s.block([cx + x - 0.5, front + 1.6, 3.5], [cx + x + 0.5, back - 2.5, 3.6], GOLD);
            }
            tabs(s, foot, [0.5, 2.0], [-2.6, 2.0]);
        }
        // HDMI-001 19PCBTP: shell 15 x 6.1, opening 14 x 4.55 with slanted lower corners, tongue 10.8 wide.
        "hdmi" => {
            let shape = |half: f64, foot: f64, low: f64, side: f64, high: f64| {
                [[cx - foot, low], [cx + foot, low], [cx + half, side], [cx + half, high], [cx - half, high], [cx - half, side]]
            };
            s.prism(&shape(7.5, 5.7, 0.55, 2.3, h), front, front + 11.1, METAL);
            s.cut_prism(&shape(7.0, 5.4, 1.05, 2.6, h - 0.5), front - 1.0, front + 9.6);
            for x in [cx - 4.5, cx + 4.5] {
                s.cut_block([x - 0.8, front + 1.3, h - 0.8], [x + 0.8, front + 6.6, h + 1.0]);
            }
            for x in [cx - 4.5, cx + 4.5] {
                s.block([x - 0.45, front + 2.0, h - 0.5], [x + 0.45, front + 6.6, h - 0.2], METAL);
            }
            s.block([cx - 5.4, front + 1.0, 2.65], [cx + 5.4, front + 9.6, 4.0], BLACK);
            for i in 0..19 {
                let (x, z) = (cx - 4.5 + 0.5 * f64::from(i), if i % 2 == 0 { 4.0 } else { 2.62 });
                s.block([x - 0.15, front + 1.6, z], [x + 0.15, front + 8.0, z + 0.03], GOLD);
            }
            s.block([cx - 5.6, front + 9.0, 0.1], [cx + 5.6, front + 11.1, 0.55], BLACK);
            smd_feet(s, foot, 0.2);
            tabs(s, foot, [0.5, 1.2], [-2.2, 2.0]);
        }
        // Connfly DS1038-15F: plate 30.84 x 12.5, shell 16.33 x 7.9 and 5.9 long, screw nuts 4.8 long at 24.99.
        "vga" => {
            let (plate, z) = (front + 5.9, h / 2.0);
            let shape = |by: f64| {
                let (t, b, half, c) = (8.165 - by, 6.77 - by, 3.95 - by, 1.3);
                [[-b + c, -half], [b - c, -half], [b, c - half], [t, half - c], [t - c, half], [c - t, half], [-t, half - c], [-b, c - half]].map(|q| [cx + q[0], z + q[1]])
            };
            s.block([cx - 15.42, plate, 0.0], [cx + 15.42, plate + 0.8, h], METAL);
            s.block([cx - 9.0, plate + 0.8, 0.3], [cx + 9.0, back, h - 0.6], BLACK);
            s.prism(&shape(0.0), front, plate, METAL);
            s.cut_prism(&shape(0.4), front - 1.0, plate);
            s.prism(&shape(0.45), front + 0.3, plate, BLACK);
            let holes: Vec<[f64; 2]> = [(1.98, 0.0), (0.0, 1.14), (-1.98, 0.0)]
                .iter()
                .flat_map(|(row, shift)| (0..5).map(move |i| [cx - 4.86 + shift + 2.29 * f64::from(i), z + row]))
                .collect();
            for q in &holes {
                s.cut_rod([q[0], front - 1.0, q[1]], "Y", 1.1, 4.5);
            }
            for q in &holes {
                s.rod([q[0], front + 1.5, q[1]], "Y", 0.9, 0.3, GOLD);
            }
            for x in [cx - 12.495, cx + 12.495] {
                let hex: Vec<[f64; 2]> = (0..6).map(|i| (30.0 + 60.0 * f64::from(i)).to_radians()).map(|a| [x + 2.75 * a.cos(), z + 2.75 * a.sin()]).collect();
                s.prism(&hex, plate - 4.8, plate, METAL);
                s.cut_rod([x, plate - 5.8, z], "Y", 2.8, 5.0);
                s.block([x - 2.4, plate + 0.8, 0.0], [x + 2.4, back, h * 0.75], METAL);
            }
            legs(s, foot, b);
        }
        // Hanrun HR911105A: the latch and the lamps are at the bottom, next to the board; the contacts hang from the top.
        "rj45" => {
            s.block([x0, front, 0.0], [x1, back, h], METAL);
            s.cut_block([x0 + 0.35, front - 1.0, 0.0 - 1.0], [x1 - 0.35, front + 13.0, h - 0.35]);
            s.block([x0 + 0.35, front + 0.3, 0.0], [x1 - 0.35, front + 13.0, h - 0.35], BLACK);
            for (half, low, high) in [(6.05, 4.6, 11.25), (3.5, 2.4, 5.0), (1.6, 0.95, 3.0)] {
                s.cut_block([cx - half, front - 1.0, low], [cx + half, front + 11.0, high]);
            }
            for i in 0..8 {
                let x = cx - 3.57 + 1.02 * f64::from(i);
                s.block([x - 0.2, front + 2.0, 10.4], [x + 0.2, front + 4.0, 11.25], GOLD);
                s.block([x - 0.2, front + 4.0, 9.2], [x + 0.2, front + 10.0, 9.6], GOLD);
                s.block([x - 0.2, front + 4.0, 9.6], [x + 0.2, front + 4.4, 11.25], GOLD);
            }
            s.block([cx - 6.8, front + 0.2, 0.5], [cx - 4.15, front + 0.3, 2.25], LAMP);
            s.block([cx + 4.15, front + 0.2, 0.5], [cx + 6.8, front + 0.3, 2.25], YELLOW);
            legs(s, foot, b);
        }
        "button" => {
            s.block([x0, front, 0.02], [x1, back, h * 0.35], BLACK);
            s.block([x0 + 0.1, front + 0.1, h * 0.35], [x1 - 0.1, back - 0.1, h * 0.7], METAL);
            s.rod([cx, cy, h * 0.7], "Z", w * 0.6, h * 0.3, BLACK);
            for (x, y) in [(x0, front), (x1, front), (x0, back), (x1, back)] {
                let (ix, iy) = (x + (cx - x).signum() * 0.7, y + (cy - y).signum() * 0.7);
                s.rod([ix, iy, h * 0.7], "Z", 0.6, 0.05, BLACK);
            }
            smd_feet(s, foot, 0.2);
        }
        // Slide switches in a row; they stand at the side of the first pads.
        "dip" => {
            let body = h - 0.25;
            s.block([x0, front, 0.1], [x1, back, body], BLACK);
            let mut xs: Vec<f64> = named.iter().map(|q| q.at.x).collect();
            xs.sort_by(f64::total_cmp);
            xs.dedup_by(|a, b| (*a - *b).abs() < 0.1);
            for x in xs {
                s.block([x - 0.6, cy - 1.5, body], [x + 0.6, cy + 1.5, body + 0.01], DARK);
                s.block([x - 0.5, cy - 1.4, body + 0.01], [x + 0.5, cy - 0.4, h], WHITE);
                s.rod([x, front + 0.7, body], "Z", 0.5, 0.01, WHITE);
            }
            smd_feet(s, foot, 0.25);
        }
        // An upright slide switch: a metal frame of 4.7 mm and a knob up to the height.
        "slide" => {
            let frame = h.min(4.7);
            s.block([x0, front, 0.0], [x1, back, frame], METAL);
            s.block([cx - 2.1, cy - 1.05, frame], [cx + 2.1, cy + 1.05, frame + 0.01], DARK);
            s.block([cx - 2.0, cy - 1.0, frame], [cx, cy + 1.0, h], BLACK);
            legs(s, foot, b);
        }
        // A potentiometer: its shaft stands between the two fixing pads, which are the largest.
        "knob" => {
            let size = |q: &crate::foot::Pad| q.size.x * q.size.y;
            let most = named.iter().map(|q| size(q)).fold(0.0, f64::max);
            let fix: Vec<f64> = named.iter().filter(|q| size(q) > most * 0.9).map(|q| -q.at.y).collect();
            let y = fix.iter().sum::<f64>() / fix.len().max(1) as f64;
            s.block([x0, front, 0.0], [x1, back, 4.5], BLACK);
            s.block([x0, front, 4.5], [x1, back, 6.8], METAL);
            s.rod([cx, y, 6.8], "Z", 7.0, 0.8, METAL);
            s.rod([cx, y, 7.6], "Z", 6.0, h - 7.6, BLACK);
            s.block([cx - 0.3, y - 2.9, h], [cx + 0.3, y, h + 0.01], WHITE);
            legs(s, foot, b);
        }
        // Pad 1 is plus: the dark mark stands at the other pad.
        "electrolytic" => {
            let d = w.min(back - front) * 0.96;
            s.block([x0, front, 0.02], [x1, back, 1.0], BLACK);
            s.rod([cx, cy, 1.0], "Z", d, h - 1.0, SILVER);
            let plus = named.iter().find(|q| q.number == "1").map_or(-1.0, |q| (q.at.x - cx).signum());
            let (a, e) = (cx - plus * d * 0.24, cx - plus * d * 0.4);
            s.block([a.min(e), cy - d * 0.28, h], [a.max(e), cy + d * 0.28, h + 0.01], DARK);
            smd_feet(s, foot, 0.2);
        }
        // Pad 1 is the cathode: the band stands there. Compare that with the drawing of the maker first.
        "diode" => {
            let one = named.iter().find(|q| q.number == "1").ok_or("a diode needs a pad 1")?;
            let side = (one.at.x - cx).signum();
            s.block([x0, front, 0.1], [x1, back, h], BLACK);
            let edge = if side < 0.0 { x0 } else { x1 };
            let (a, e) = (edge - side * w * 0.1, edge - side * w * 0.24);
            s.block([a.min(e), front, h], [a.max(e), back, h + 0.01], SILVER);
            for q in &named {
                let out = (q.at.x - cx).signum();
                let (from, to) = (if out < 0.0 { x0 } else { x1 }, q.at.x + out * q.size.x * 0.3);
                let y = -q.at.y;
                s.block([from.min(to), y - 1.0, 0.0], [from.max(to), y + 1.0, 0.2], METAL);
                let up = [from, from + out * 0.2];
                s.block([up[0].min(up[1]), y - 1.0, 0.2], [up[0].max(up[1]), y + 1.0, h * 0.55], METAL);
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

/// An oval as a line of points: `w` wide, `h` high, with round ends.
fn oval(cx: f64, cz: f64, w: f64, h: f64) -> Vec<[f64; 2]> {
    let (r, half) = (h / 2.0, (w - h) / 2.0);
    let end = |x: f64, from: f64| (0..=12).map(move |i| (from + 15.0 * f64::from(i)).to_radians()).map(move |a| [x + r * a.cos(), cz + r * a.sin()]);
    end(cx + half, -90.0).chain(end(cx - half, 90.0)).collect()
}

/// The metal tongues of a shell in its holes: `size` in x and y, `z` from and to.
fn tabs(s: &mut Script, foot: &Foot, size: [f64; 2], z: [f64; 2]) {
    let shell = |q: &&crate::foot::Pad| q.kind == Kind::Thru && q.size.x.max(q.size.y) > 1.65;
    for q in foot.pads.iter().filter(shell) {
        s.block([q.at.x - size[0] / 2.0, -q.at.y - size[1] / 2.0, z[0]], [q.at.x + size[0] / 2.0, -q.at.y + size[1] / 2.0, z[1]], METAL);
    }
    for q in foot.pads.iter().filter(|q| q.kind == Kind::Thru && !shell(q) && !q.number.is_empty()) {
        s.block([q.at.x - 0.3, -q.at.y - 0.15, -2.6], [q.at.x + 0.3, -q.at.y + 0.15, 0.5], METAL);
    }
}

/// Flat feet on the pads without a hole.
fn smd_feet(s: &mut Script, foot: &Foot, thick: f64) {
    for r in foot.pads.iter().filter(|q| q.kind == Kind::Smd).map(|q| q.area()) {
        let (dx, dy) = ((r.b.x - r.a.x) * 0.12, (r.b.y - r.a.y) * 0.12);
        s.block([r.a.x + dx, -r.b.y + dy, 0.0], [r.b.x - dx, -r.a.y - dy, thick], METAL);
    }
}

/// Pins through the board; they reach up to the body when they stand beside it.
fn legs(s: &mut Script, foot: &Foot, b: Rect) {
    for q in foot.pads.iter().filter(|q| q.kind == Kind::Thru && !q.number.is_empty()) {
        let (x, y) = (q.at.x, -q.at.y);
        let near = x > b.a.x && x < b.b.x && y > b.a.y && y < b.b.y;
        s.block([x - 0.25, y - 0.25, -2.6], [x + 0.25, y + 0.25, if near { 0.0 } else { 1.0 }], METAL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::foot::{Pad, Shape};
    use crate::geo::p;

    fn part() -> Foot {
        let pin = |n: usize, x: f64, y: f64| Pad { number: n.to_string(), kind: Kind::Thru, shape: Shape::Circle, at: p(x, y), angle: 0.0, size: p(1.8, 1.8), drill: p(1.0, 1.0) };
        let body = Rect { a: p(-8.0, -7.0), b: p(8.0, 7.0) };
        Foot { name: "X".into(), about: String::new(), tags: String::new(), pads: vec![pin(1, -2.0, -4.0), pin(2, 2.0, -4.0)], body, thermal: None, model: None }
    }

    #[test]
    fn each_kind_is_drawn_and_an_unknown_one_is_refused() {
        let (foot, b) = (part(), Rect { a: p(-8.0, -7.0), b: p(8.0, 7.0) });
        for kind in KINDS {
            let mut s = Script::default();
            assert!(draw(&mut s, &foot, b, kind, 12.0).unwrap(), "{kind}");
            assert!(s.count() > 2, "{kind}");
        }
        assert!(!draw(&mut Script::default(), &foot, b, "sofa", 12.0).unwrap());
    }

    #[test]
    fn names_that_are_clear_give_a_kind() {
        assert_eq!(guess("CONN-TH_2P-P3.81_WJ15EDGRC-3.81-2P"), Some("plug"));
        assert_eq!(guess("USB_C_Receptacle_HRO_TYPE-C-31-M-12"), Some("usb-c"));
        assert_eq!(guess("RJ45_Hanrun_HR911105A_Horizontal"), Some("rj45"));
        assert_eq!(guess("R_0402_1005Metric"), None);
    }
}

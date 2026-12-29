//! Impedance of two lines side by side over a ground layer, from the electric field of their cross-section.

use crate::Res;

/// Everything in mm.
pub struct Section {
    pub width: f64,
    pub gap: f64,
    /// From the lines down to the ground layer.
    pub height: f64,
    pub copper: f64,
    pub er: f64,
    /// Solder mask over the lines; 0 without one.
    pub mask: f64,
    /// From a line to the ground copper beside it; none: no ground there.
    pub beside: Option<f64>,
}

const MASK_ER: f64 = 3.8;

/// `room`: 1 for the usual space around the lines up to the edge of the picture, 2 for twice as much.
/// Charge on one line at 1 V against -1 V on the other, in units of the field constant.
fn charge(s: &Section, air: bool, step: f64, room: f64) -> f64 {
    let n = |v: f64| (v / step).round() as usize;
    let (half_gap, w, h, t, m) = (n(s.gap / 2.0), n(s.width), n(s.height), n(s.copper).max(1), n(s.mask));
    // The middle between the lines is a wall of 0 V: one half is enough.
    let (nx, ny) = (half_gap + w + n(room * (8.0 * s.height).max(1.5)), h + t + n(room * (6.0 * s.height).max(1.2)));
    let at = |x: usize, y: usize| y * (nx + 1) + x;
    let ground = s.beside.map(|b| half_gap + w + n(b));
    let line = |x: usize, y: usize| (h..=h + t).contains(&y) && (half_gap..=half_gap + w).contains(&x);
    let copper = |x: usize, y: usize| line(x, y) || ((h..=h + t).contains(&y) && ground.is_some_and(|g| x >= g));
    // The material of the square whose lower left corner is (x, y).
    let er = |x: usize, y: usize| {
        if air {
            return 1.0;
        }
        if y < h {
            return s.er;
        }
        let near = |d: usize| (0..=d).any(|k| copper(x.saturating_sub(k), h) || copper(x + 1 + k, h));
        if y < h + m || (y < h + t + m && near(m)) { MASK_ER } else { 1.0 }
    };
    let mut v = vec![0.0f64; (nx + 1) * (ny + 1)];
    let mut free = Vec::new();
    for y in 0..=ny {
        for x in 0..=nx {
            if line(x, y) {
                v[at(x, y)] = 1.0;
            } else if x > 0 && x < nx && y > 0 && y < ny && !copper(x, y) {
                let (a, b, c, d) = (er(x - 1, y - 1), er(x, y - 1), er(x - 1, y), er(x, y));
                // To the left, right, down and up.
                free.push((at(x, y), [(a + c) / 2.0, (b + d) / 2.0, (a + b) / 2.0, (c + d) / 2.0]));
            }
        }
    }
    let row = nx + 1;
    let over = 2.0 / (1.0 + std::f64::consts::PI / nx.min(ny) as f64);
    for _ in 0..20_000 {
        let mut most = 0.0f64;
        for (i, k) in &free {
            let new = (k[0] * v[i - 1] + k[1] * v[i + 1] + k[2] * v[i - row] + k[3] * v[i + row]) / k.iter().sum::<f64>();
            let d = over * (new - v[*i]);
            v[*i] += d;
            most = most.max(d.abs());
        }
        if most < 1e-7 {
            break;
        }
    }
    // Energy of the field: twice that is the charge at 1 V.
    let mut sum = 0.0;
    for y in 0..ny {
        for x in 0..nx {
            let (a, b, c, d) = (v[at(x, y)], v[at(x + 1, y)], v[at(x, y + 1)], v[at(x + 1, y + 1)]);
            sum += er(x, y) * ((b - a).powi(2) + (d - c).powi(2) + (c - a).powi(2) + (d - b).powi(2)) / 2.0;
        }
    }
    sum
}

/// At a sharp corner the field is steep and a grid makes the charge too large, by about as much as its step:
/// twice the fine grid less the coarse one takes that error out.
fn solve(s: &Section, step: f64, room: f64) -> f64 {
    let at = |air| std::thread::scope(|t| {
        let coarse = t.spawn(move || charge(s, air, step, room));
        2.0 * charge(s, air, step / 2.0, room) - coarse.join().expect("the coarse grid")
    });
    2.0 * 376.73 / (at(false) * at(true)).sqrt()
}

/// In ohm, between the two lines.
pub fn pair(s: &Section) -> Res<f64> {
    if !(0.05..=3.0).contains(&s.width) || !(0.05..=3.0).contains(&s.gap) || !(0.05..=2.0).contains(&s.height) || !(1.0..=12.0).contains(&s.er) {
        return Err("width and gap: 0.05 to 3 mm; height: 0.05 to 2 mm; er: 1 to 12".into());
    }
    Ok(solve(s, 0.005, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn far_apart_lines_in_air_have_twice_the_impedance_of_one() {
        // One line in air over ground, w/h = 2, copper h/10: 85.5 ohm by Hammerstad and Jensen with their correction
        // for the copper, less 0.2 for the second line, 4.8 mm away.
        let z = solve(&Section { width: 0.4, gap: 4.8, height: 0.2, copper: 0.02, er: 1.0, mask: 0.0, beside: None }, 0.02, 2.0);
        assert!((z / 2.0 - 85.3).abs() < 1.0, "{z}");
    }

    #[test]
    fn nearer_lines_and_ground_beside_them_make_it_lower() {
        let z = |gap, beside| solve(&Section { width: 0.2, gap, height: 0.21, copper: 0.035, er: 4.4, mask: 0.0, beside }, 0.01, 1.0);
        assert!(z(0.16, None) < z(0.4, None));
        assert!(z(0.16, Some(0.15)) < z(0.16, None));
    }
}

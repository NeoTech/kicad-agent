//! Points in millimetres. X to the right, Y down, angles in degrees against the clock, as on a KiCad sheet.

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct P {
    pub x: f64,
    pub y: f64,
}

pub fn p(x: f64, y: f64) -> P {
    P { x, y }
}

impl std::ops::Add for P {
    type Output = P;
    fn add(self, o: P) -> P {
        p(self.x + o.x, self.y + o.y)
    }
}

impl std::ops::Sub for P {
    type Output = P;
    fn sub(self, o: P) -> P {
        p(self.x - o.x, self.y - o.y)
    }
}

impl std::ops::Mul<f64> for P {
    type Output = P;
    fn mul(self, f: f64) -> P {
        p(self.x * f, self.y * f)
    }
}

impl P {
    pub fn rot(self, degrees: f64) -> P {
        let (s, c) = match degrees.rem_euclid(360.0) {
            0.0 => (0.0, 1.0),
            90.0 => (1.0, 0.0),
            180.0 => (0.0, -1.0),
            270.0 => (-1.0, 0.0),
            d => d.to_radians().sin_cos(),
        };
        p(self.x * c + self.y * s, -self.x * s + self.y * c)
    }

    pub fn len(self) -> f64 {
        self.x.hypot(self.y)
    }

    /// Key for maps: 0.1 micrometre.
    pub fn key(self) -> (i64, i64) {
        ((self.x * 1e4).round() as i64, (self.y * 1e4).round() as i64)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub a: P,
    pub b: P,
}

impl Rect {
    pub fn around(points: impl IntoIterator<Item = P>) -> Option<Rect> {
        points.into_iter().fold(None, |r: Option<Rect>, q| {
            Some(match r {
                None => Rect { a: q, b: q },
                Some(r) => Rect { a: p(r.a.x.min(q.x), r.a.y.min(q.y)), b: p(r.b.x.max(q.x), r.b.y.max(q.y)) },
            })
        })
    }

    pub fn corners(self) -> [P; 4] {
        [self.a, p(self.b.x, self.a.y), self.b, p(self.a.x, self.b.y)]
    }

    pub fn grow(self, by: f64) -> Rect {
        Rect { a: p(self.a.x - by, self.a.y - by), b: p(self.b.x + by, self.b.y + by) }
    }

    pub fn meets(self, o: Rect) -> bool {
        self.a.x < o.b.x - 1e-6 && o.a.x < self.b.x - 1e-6 && self.a.y < o.b.y - 1e-6 && o.a.y < self.b.y - 1e-6
    }

    pub fn holds(self, o: Rect) -> bool {
        self.a.x <= o.a.x + 1e-6 && self.a.y <= o.a.y + 1e-6 && self.b.x >= o.b.x - 1e-6 && self.b.y >= o.b.y - 1e-6
    }

    pub fn has(self, q: P) -> bool {
        self.holds(Rect { a: q, b: q })
    }

    pub fn centre(self) -> P {
        (self.a + self.b) * 0.5
    }
}

pub fn point_to_segment(q: P, a: P, b: P) -> f64 {
    let d = b - a;
    let l2 = d.x * d.x + d.y * d.y;
    let t = if l2 == 0.0 { 0.0 } else { (((q.x - a.x) * d.x + (q.y - a.y) * d.y) / l2).clamp(0.0, 1.0) };
    (q - (a + d * t)).len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quarter_turn_goes_against_the_clock_on_the_screen() {
        assert_eq!(p(1.0, 0.0).rot(90.0), p(0.0, -1.0)); // right becomes up
        assert_eq!(p(0.0, -1.0).rot(90.0), p(-1.0, 0.0)); // up becomes left
        assert_eq!(p(-1.0, 0.0).rot(270.0).key(), p(0.0, -1.0).key());
    }

    #[test]
    fn distance_to_a_segment() {
        assert_eq!(point_to_segment(p(5.0, 3.0), p(0.0, 0.0), p(10.0, 0.0)), 3.0);
        assert_eq!(point_to_segment(p(13.0, 4.0), p(0.0, 0.0), p(10.0, 0.0)), 5.0);
    }
}

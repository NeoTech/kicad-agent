//! Two lines that carry one signal: drawn side by side around a centre line, and made equal in length with small bumps.

use crate::Res;
use crate::geo::{P, Rect, p};

/// The most that one bump goes to the side, in mm.
const BUMP: f64 = 1.2;

#[derive(Debug)]
pub struct Pair {
    /// The two lines from pad to pad, in the order of the nets.
    pub lines: [Vec<P>; 2],
    /// Difference of the lengths before and after the bumps.
    pub before: f64,
    pub after: f64,
    pub bumps: usize,
}

pub fn length(line: &[P]) -> f64 {
    line.windows(2).map(|w| (w[1] - w[0]).len()).sum()
}

fn unit(v: P) -> P {
    v * (1.0 / v.len().max(1e-9))
}

/// To the left of the way, seen with Y down.
fn left(v: P) -> P {
    p(v.y, -v.x)
}

/// The line at `by` to the left of `line`, with sharp corners.
fn beside(line: &[P], by: f64) -> Vec<P> {
    let way: Vec<P> = line.windows(2).map(|w| unit(w[1] - w[0])).collect();
    (0..line.len())
        .map(|i| {
            let (a, b) = (way[i.saturating_sub(1)], way[i.min(way.len() - 1)]);
            let middle = unit(left(a) + left(b));
            let c = left(b);
            line[i] + middle * (by / (middle.x * c.x + middle.y * c.y).max(0.3))
        })
        .collect()
}

/// Bumps on the longest straight piece of `line`, away from the other line. None: there is no room.
fn longer(line: &[P], by: f64, side: f64, width: f64) -> Option<(Vec<P>, usize)> {
    // Up, along and down again, with cut corners of `c`: that adds twice the height less what the corners save.
    let saved = 8.0 - 4.0 * std::f64::consts::SQRT_2;
    let count = (by / (2.0 * BUMP - saved * width)).ceil().max(1.0);
    let each = by / count;
    let c = width.min(each / (4.0 - saved));
    let high = (each + saved * c) / 2.0;
    // Three widths from wall to wall.
    let (flat, pause) = (width.max(3.0 * width - 2.0 * c), width.max(3.0 * width - 2.0 * c));
    let one = 4.0 * c + flat + pause;
    let at = (0..line.len() - 1).max_by(|a, b| (line[a + 1] - line[*a]).len().total_cmp(&(line[b + 1] - line[*b]).len()))?;
    let (a, b) = (line[at], line[at + 1]);
    let room = (b - a).len();
    if one * count + pause > room {
        return None;
    }
    let (way, out) = (unit(b - a), left(unit(b - a)) * side);
    let mut new = line[..=at].to_vec();
    let mut from = (room - one * count + pause) / 2.0;
    for _ in 0..count as usize {
        for (along, up) in [(0.0, 0.0), (c, c), (c, high - c), (2.0 * c, high), (2.0 * c + flat, high), (3.0 * c + flat, high - c), (3.0 * c + flat, c), (4.0 * c + flat, 0.0)] {
            new.push(a + way * (from + along) + out * up);
        }
        from += one;
    }
    new.extend_from_slice(&line[at + 1..]);
    new.dedup_by(|a, b| (*a - *b).len() < 1e-6);
    Some((new, count as usize))
}

/// Where a line from `q` goes into a pad: at the near end of a long one.
fn entry(pad: Rect, q: P) -> P {
    let size = pad.b - pad.a;
    let in_from = size.x.min(size.y) / 2.0;
    p(q.x.clamp(pad.a.x + in_from, pad.b.x - in_from), q.y.clamp(pad.a.y + in_from, pad.b.y - in_from))
}

/// `pads`: for each of the two nets, its pads on this layer. A pad within `reach` of an end of its line is joined to it.
/// `tails`: how each line goes on alone at the end, where the pins of a socket stand apart.
pub fn draw(centre: &[P], width: f64, gap: f64, pads: &[Vec<Rect>; 2], tails: &[Vec<P>; 2], reach: f64, equal: f64) -> Res<Pair> {
    if centre.len() < 2 || centre.windows(2).any(|w| (w[1] - w[0]).len() < 0.05) {
        return Err("points: two places or more, not on each other".into());
    }
    let by = (width + gap) / 2.0;
    let sides = [beside(centre, by), beside(centre, -by)];
    let near = |net: usize, q: P| pads[net].iter().map(|r| entry(*r, q)).min_by(|a, b| (*a - q).len().total_cmp(&(*b - q).len())).filter(|a| (*a - q).len() <= reach);
    // The way without a crossing at each end: the first net on the left or on the right.
    let cost = |swap: usize, end: fn(&[P]) -> P| {
        (0..2).map(|n| end(&sides[n ^ swap])).enumerate().map(|(n, q)| near(n, q).map_or(0.0, |a| (a - q).len())).sum::<f64>()
    };
    let tail_cost = |swap: usize| {
        (0..2).filter_map(|n| Some((*tails[n].first()? - *sides[n ^ swap].last()?).len())).sum::<f64>()
    };
    let (first, last): (fn(&[P]) -> P, fn(&[P]) -> P) = (|l| l[0], |l| l[l.len() - 1]);
    let better = |d: f64| if d.abs() < 1e-6 { None } else { Some(usize::from(d > 0.0)) };
    let at_end = if tails.iter().all(Vec::is_empty) { cost(0, last) - cost(1, last) } else { tail_cost(0) - tail_cost(1) };
    let swap = match (better(cost(0, first) - cost(1, first)), better(at_end)) {
        (Some(a), Some(b)) if a != b => return Err("the two lines would cross: at one end the first net is on the left, at the other end on the right".into()),
        (a, b) => a.or(b).unwrap_or(0),
    };
    let mut lines = [0, 1].map(|n| {
        let mut line = sides[n ^ swap].clone();
        if let Some(q) = near(n, line[0]).filter(|q| (*q - line[0]).len() > 1e-3) {
            line.insert(0, q);
        }
        line.extend(&tails[n]);
        let end = line[line.len() - 1];
        if tails[n].is_empty()
            && let Some(q) = near(n, end).filter(|q| (*q - end).len() > 1e-3) {
            line.push(q);
        }
        line
    });
    let before = (length(&lines[0]) - length(&lines[1])).abs();
    let mut bumps = 0;
    if before > equal {
        let short = usize::from(length(&lines[0]) > length(&lines[1]));
        let side = if short ^ swap == 0 { 1.0 } else { -1.0 };
        let (line, n) = longer(&lines[short], before, side, width).ok_or(format!("no straight piece has room for bumps of {before:.2} mm; make the way more even"))?;
        lines[short] = line;
        bumps = n;
    }
    let after = (length(&lines[0]) - length(&lines[1])).abs();
    Ok(Pair { lines, before, after, bumps })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spot(x: f64, y: f64) -> Rect {
        Rect { a: p(x, y), b: p(x, y) }
    }

    #[test]
    fn a_straight_pair_keeps_its_gap() {
        let pads = [vec![spot(0.0, -0.5), spot(20.0, -0.5)], vec![spot(0.0, 0.5), spot(20.0, 0.5)]];
        let pair = draw(&[p(1.0, 0.0), p(19.0, 0.0)], 0.2, 0.15, &pads, &[vec![], vec![]], 2.0, 0.1).unwrap();
        assert_eq!((pair.bumps, pair.lines[0].len()), (0, 4));
        assert!((pair.lines[1][1].y - pair.lines[0][1].y - 0.35).abs() < 1e-9);
    }

    #[test]
    fn a_bend_is_made_equal_with_bumps_on_the_outer_side_of_the_short_line() {
        let pads = [vec![], vec![]];
        let pair = draw(&[p(0.0, 0.0), p(20.0, 0.0), p(20.0, 10.0)], 0.2, 0.2, &pads, &[vec![], vec![]], 1.0, 0.05).unwrap();
        assert!(pair.before > 0.7 && pair.after < 1e-6 && pair.bumps > 0, "{pair:?}");
        // The inner line is the lower one: its bumps go down, away from the other line.
        let long = &pair.lines[usize::from(pair.lines[0].len() < pair.lines[1].len())];
        assert!(long.iter().filter(|q| q.x < 19.0).all(|q| q.y > 0.1));
    }

    #[test]
    fn crossed_pads_are_told() {
        let pads = [vec![spot(0.0, -0.5), spot(20.0, 0.5)], vec![spot(0.0, 0.5), spot(20.0, -0.5)]];
        assert!(draw(&[p(1.0, 0.0), p(19.0, 0.0)], 0.2, 0.15, &pads, &[vec![], vec![]], 2.0, 0.1).unwrap_err().contains("cross"));
    }
}

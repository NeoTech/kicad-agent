//! A drawing (SVG) as print on the board.

use crate::Res;
use crate::geo::{P, p};
use crate::pcb::inside;

type Shape = Vec<P>;

/// The value of an attribute in the text of one tag.
fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = tag;
    loop {
        let at = rest.find(name)?;
        let before = rest[..at].chars().next_back();
        let after = rest[at + name.len()..].trim_start();
        if before.is_some_and(char::is_whitespace) && let Some(value) = after.strip_prefix('=') {
            let value = value.trim_start();
            let quote = value.chars().next().filter(|c| "\"'".contains(*c))?;
            return value[1..].split(quote).next();
        }
        rest = &rest[at + name.len()..];
    }
}

/// The filled shapes of an SVG, a list for each path. Only what it can draw truly; anything else is an error.
pub fn read(svg: &str) -> Res<Vec<Vec<Shape>>> {
    let (mut out, mut seen) = (Vec::new(), Vec::new());
    for part in svg.split('<').skip(1) {
        let tag = part.split('>').next().unwrap_or_default();
        let name: String = tag.chars().take_while(|c| c.is_alphanumeric()).collect();
        if attribute(tag, "transform").is_some() {
            return Err("the drawing has a 'transform'; save it with the shapes at their final place".into());
        }
        match name.as_str() {
            // The same path again, such as a white one below a black one, prints nothing new.
            "path" => {
                let d = attribute(tag, "d").unwrap_or_default();
                if !seen.contains(&d) {
                    seen.push(d);
                    out.push(path(d)?);
                }
            }
            "rect" | "circle" | "ellipse" | "polygon" | "polyline" | "line" | "text" | "image" | "use" => {
                return Err(format!("the drawing has a '{name}'; turn everything into paths first"));
            }
            _ => {}
        }
    }
    out.retain(|p| !p.is_empty());
    if out.is_empty() { Err("the file has no path of an SVG".into()) } else { Ok(out) }
}

fn numbers(text: &str) -> Res<Vec<f64>> {
    let (mut out, mut word) = (Vec::new(), String::new());
    let mut end = |word: &mut String| -> Res<()> {
        if !word.is_empty() {
            out.push(word.parse().map_err(|_| format!("'{word}' is no number of a path"))?);
            word.clear();
        }
        Ok(())
    };
    for c in text.chars() {
        let power = word.ends_with(['e', 'E']);
        if c == ',' || c.is_whitespace() {
            end(&mut word)?;
            continue;
        }
        if ("+-".contains(c) && !power) || (c == '.' && word.contains(['.', 'e', 'E'])) {
            end(&mut word)?;
        }
        word.push(c);
    }
    end(&mut word)?;
    Ok(out)
}

fn path(d: &str) -> Res<Vec<Shape>> {
    let (mut out, mut now): (Vec<Shape>, Shape) = (Vec::new(), Vec::new());
    let (mut at, mut pull) = (p(0.0, 0.0), None::<P>);
    let is_command = |c: char| c.is_ascii_alphabetic() && !"eE".contains(c);
    let mut rest = d.trim_start();
    while let Some(c) = rest.chars().next() {
        if !is_command(c) {
            return Err("the path does not begin with a command".into());
        }
        let end = rest[1..].find(is_command).map_or(rest.len(), |e| e + 1);
        let n = numbers(&rest[1..end])?;
        rest = &rest[end..];
        let size = match c.to_ascii_uppercase() {
            'M' | 'L' => 2,
            'H' | 'V' => 1,
            'S' | 'Q' => 4,
            'C' => 6,
            'Z' => 0,
            _ => return Err(format!("the path has the command '{c}', which is not built")),
        };
        if size == 0 {
            if let Some(first) = now.first() {
                at = *first;
            }
            out.push(std::mem::take(&mut now));
            continue;
        }
        if n.is_empty() || n.len() % size != 0 {
            return Err(format!("the command '{c}' has {} numbers", n.len()));
        }
        for (i, v) in n.chunks(size).enumerate() {
            let base = if c.is_ascii_lowercase() { at } else { p(0.0, 0.0) };
            let q = |i: usize| base + p(v[i], v[i + 1]);
            let start = at;
            let mut curve = |a: P, b: P, to: P| {
                for i in 1..=12 {
                    let t = f64::from(i) / 12.0;
                    let s = 1.0 - t;
                    now.push(start * (s * s * s) + a * (3.0 * s * s * t) + b * (3.0 * s * t * t) + to * (t * t * t));
                }
            };
            let mut next = None;
            at = match c.to_ascii_uppercase() {
                'C' => {
                    curve(q(0), q(2), q(4));
                    next = Some(q(2));
                    q(4)
                }
                'S' => {
                    let a = pull.map_or(start, |b| start + (start - b));
                    curve(a, q(0), q(2));
                    next = Some(q(0));
                    q(2)
                }
                'Q' => {
                    let third = 2.0 / 3.0;
                    curve(start + (q(0) - start) * third, q(2) + (q(0) - q(2)) * third, q(2));
                    q(2)
                }
                'H' => p(base.x + v[0], at.y),
                'V' => p(at.x, base.y + v[0]),
                _ => q(0),
            };
            pull = next;
            if c.eq_ignore_ascii_case(&'M') && i == 0 && !now.is_empty() {
                out.push(std::mem::take(&mut now));
            }
            if now.is_empty() && !c.eq_ignore_ascii_case(&'M') {
                now.push(start);
            }
            now.push(at);
        }
    }
    out.push(now);
    for shape in &mut out {
        shape.dedup_by(|a, b| (*a - *b).len() < 1e-6);
        while shape.len() > 1 && (shape[0] - shape[shape.len() - 1]).len() < 1e-6 {
            shape.pop();
        }
    }
    out.retain(|s| s.len() > 2);
    Ok(out)
}

fn sides(shape: &[P]) -> Vec<(P, P)> {
    (0..shape.len()).map(|i| (shape[i], shape[(i + 1) % shape.len()])).collect()
}

/// More than 0 for one way round, less for the other.
fn turning(shape: &[P]) -> f64 {
    sides(shape).iter().map(|(a, b)| a.x * b.y - b.x * a.y).sum()
}

fn cross(a: P, b: P, c: P) -> f64 {
    (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)
}

fn cuts(a: P, b: P, side: &(P, P)) -> bool {
    let (c, d) = *side;
    cross(a, b, c) * cross(a, b, d) < 0.0 && cross(c, d, a) * cross(c, d, b) < 0.0
}

/// Shapes without holes that cover the same: a hole hangs on the shape around it by a cut without width.
pub fn solid(shapes: &[Shape]) -> Vec<Shape> {
    let lines: Vec<_> = shapes.iter().map(|s| sides(s)).collect();
    let around = |i: usize| -> Vec<usize> { (0..shapes.len()).filter(|&k| k != i && inside(&lines[k], shapes[i][0])).collect() };
    let depth: Vec<Vec<usize>> = (0..shapes.len()).map(around).collect();
    let mut out = Vec::new();
    for i in (0..shapes.len()).filter(|&i| depth[i].len() % 2 == 0) {
        let mut whole = shapes[i].clone();
        let mut holes: Vec<usize> = (0..shapes.len()).filter(|&k| depth[k].len() == depth[i].len() + 1 && depth[k].contains(&i)).collect();
        while !holes.is_empty() {
            let all: Vec<(P, P)> = sides(&whole).into_iter().chain(holes.iter().flat_map(|&h| lines[h].clone())).collect();
            let mut best = None::<(f64, usize, usize, usize)>;
            for (n, &h) in holes.iter().enumerate() {
                for (a, from) in whole.iter().enumerate() {
                    for (b, to) in shapes[h].iter().enumerate() {
                        let far = (*from - *to).len();
                        if best.is_none_or(|x| far < x.0) && !all.iter().any(|s| cuts(*from, *to, s)) {
                            best = Some((far, n, a, b));
                        }
                    }
                }
            }
            let Some((_, n, a, b)) = best else { break };
            let hole = &shapes[holes.remove(n)];
            // A hole goes the other way round than its outline: then every program sees it as open.
            let same = turning(hole) * turning(&shapes[i]) > 0.0;
            let count = hole.len();
            let round = (0..=count).map(|k| hole[(if same { b + count - k } else { b + k }) % count]);
            let back = whole[a];
            let way: Vec<P> = round.chain([back]).collect();
            whole.splice(a + 1..a + 1, way);
        }
        out.push(whole);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(s: &[P]) -> f64 {
        (turning(s) / 2.0).abs()
    }

    #[test]
    fn a_path_with_all_kinds_of_steps_is_read() {
        let svg = "<svg><style>.a{}</style><path class=\"a\" id=\"d\" d=\"M1,1h4v4H1z M10-1.5.5l1e1,0,0 2Z\"/></svg>";
        let err = read(svg);
        assert!(err.is_err(), "three numbers for M: {err:?}");
        let got = read("<path d='M1,1h4v4H1z m9 0l1e1,0,0 2Z'/>").unwrap();
        assert_eq!(got[0].len(), 2);
        assert_eq!((area(&got[0][0]), area(&got[0][1])), (16.0, 10.0));
        assert!(read("<path d='M0 0A1 1 0 0 0 2 2z'/>").is_err());
        assert!(read("<g transform='scale(2)'><path d='M0 0h1v1z'/></g>").is_err());
        assert!(read("<circle r='2'/>").is_err());
        assert_eq!(read("<path fill='white' d='M0 0h1v1z'/><path d='M0 0h1v1z'/>").unwrap().len(), 1);
    }

    #[test]
    fn a_curve_goes_through_its_middle() {
        let got = read("<path d='M0 0C0 4 4 4 4 0z'/>").unwrap();
        assert!(got[0][0].iter().any(|q| (*q - p(2.0, 3.0)).len() < 1e-9));
    }

    #[test]
    fn holes_stay_open_and_a_piece_in_a_hole_stays_filled() {
        let got = read("<path d='M0 0h10v10h-10z M1 1h3v8h-3z M5 1h4v8h-4z M6 2h2v2h-2z'/>").unwrap();
        let solid = solid(&got[0]);
        assert_eq!(solid.len(), 2);
        let sum: f64 = solid.iter().map(|s| area(s)).sum();
        assert!((sum - (100.0 - 24.0 - 32.0 + 4.0)).abs() < 1e-9, "{sum}");
    }
}

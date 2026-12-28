//! Footprints from numbers: pads, body, silkscreen, courtyard and the mark of pin 1.

use crate::Res;
use crate::geo::{P, Rect, p};
use crate::sexpr::{Node, num, parse, quote};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Smd,
    Thru,
    /// A hole without copper.
    Npth,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Rect,
    /// Corner radius as a part of the short side.
    Round(f64),
    Oval,
    Circle,
    /// Corners from the middle of the pad.
    Poly(Vec<P>),
}

#[derive(Clone, Debug)]
pub struct Pad {
    pub number: String,
    pub kind: Kind,
    pub shape: Shape,
    pub at: P,
    pub angle: f64,
    pub size: P,
    /// Width and height of the hole; 0 without one.
    pub drill: P,
}

impl Pad {
    pub fn smd(number: impl Into<String>, at: P, size: P) -> Pad {
        let short = size.x.min(size.y);
        Pad { number: number.into(), kind: Kind::Smd, shape: Shape::Round((0.25 / short).min(0.25)), at, angle: 0.0, size, drill: p(0.0, 0.0) }
    }

    pub fn area(&self) -> Rect {
        let corners: Vec<P> = match &self.shape {
            Shape::Poly(points) => points.clone(),
            _ => Rect { a: self.size * -0.5, b: self.size * 0.5 }.corners().to_vec(),
        };
        Rect::around(corners.into_iter().map(|c| self.at + c.rot(self.angle))).unwrap_or(Rect { a: self.at, b: self.at })
    }
}

#[derive(Clone, Debug)]
pub struct Model {
    /// File name in the folder `3d` of the project.
    pub file: String,
    pub offset: [f64; 3],
    pub rotate: [f64; 3],
}

#[derive(Clone, Debug)]
pub struct Foot {
    pub name: String,
    pub about: String,
    pub tags: String,
    pub pads: Vec<Pad>,
    pub body: Rect,
    /// Paste in windows under a large pad, by its number.
    pub thermal: Option<String>,
    pub model: Option<Model>,
}

fn xy(q: P) -> String {
    format!("{} {}", num(q.x), num(q.y))
}

/// The parts of a line that no pad comes near.
fn free_parts(a: P, b: P, pads: &[Rect]) -> Vec<(P, P)> {
    let steps = ((b - a).len() / 0.05).ceil().max(1.0) as usize;
    let at = |i: usize| a + (b - a) * (i as f64 / steps as f64);
    let mut out = Vec::new();
    let mut start = None;
    for i in 0..=steps {
        let free = !pads.iter().any(|r| r.has(at(i)));
        match (free, start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                out.push((at(s), at(i.saturating_sub(1))));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        out.push((at(s), b));
    }
    out.retain(|(a, b)| (*b - *a).len() > 0.25);
    out
}

impl Foot {
    pub fn area(&self) -> Rect {
        let points = self.pads.iter().flat_map(|q| q.area().corners()).chain(self.body.corners());
        Rect::around(points).unwrap_or(self.body)
    }

    /// The dot beside pin 1: outside the body, away from all pads.
    fn mark(&self) -> Option<P> {
        let first = self.pads.iter().find(|q| ["1", "A1"].contains(&q.number.as_str()))?.area();
        let pads: Vec<Rect> = self.pads.iter().map(|q| q.area().grow(0.3)).collect();
        let body = self.body.grow(0.35);
        let (c, half) = (first.centre(), (first.b - first.a) * 0.5);
        let away = c - self.body.centre();
        let mut ways = [p(-1.0, 0.0), p(0.0, -1.0), p(0.0, 1.0), p(1.0, 0.0)];
        ways.sort_by(|a, b| (b.x * away.x + b.y * away.y).total_cmp(&(a.x * away.x + a.y * away.y)));
        // Beside the pad first: there it does not make the courtyard larger.
        ways.rotate_left(1);
        for far in [0.5, 0.8, 1.2] {
            for w in ways {
                let q = c + p(w.x * (half.x + far), w.y * (half.y + far));
                if !body.has(q) && !pads.iter().any(|r| r.has(q)) {
                    return Some(q);
                }
            }
        }
        None
    }

    pub fn write(&self) -> Res<Node> {
        let mut t = String::new();
        let mut line = |s: String| {
            t.push_str(&s);
            t.push('\n');
        };
        let all = self.area();
        let yard = all.grow(0.25);
        let yard = Rect { a: p((yard.a.x * 100.0).floor() / 100.0, (yard.a.y * 100.0).floor() / 100.0), b: p((yard.b.x * 100.0).ceil() / 100.0, (yard.b.y * 100.0).ceil() / 100.0) };
        let smd = self.pads.iter().any(|q| q.kind == Kind::Smd);
        let font = |size: f64, thick: f64| format!("(effects (font (size {0} {0}) (thickness {1})))", num(size), num(thick));
        line(format!("(footprint {} (version 20260206) (generator \"kicad_agent\") (generator_version \"10.0\") (layer \"F.Cu\")", quote(&self.name)));
        line(format!("(descr {}) (tags {})", quote(&self.about), quote(&self.tags)));
        let middle = yard.centre().x;
        for (name, value, y, layer) in [("Reference", "REF**", yard.a.y - 0.9, "F.SilkS"), ("Value", self.name.as_str(), yard.b.y + 0.9, "F.Fab")] {
            line(format!("(property \"{name}\" {} (at {} 0) (layer \"{layer}\") {})", quote(value), xy(p(middle, y)), font(1.0, 0.15)));
        }
        for name in ["Datasheet", "Description"] {
            line(format!("(property \"{name}\" \"\" (at 0 0 0) (layer \"F.Fab\") (hide yes) {})", font(1.27, 0.15)));
        }
        line(format!("(attr {})", if smd { "smd" } else { "through_hole" }));

        let mut draw = |kind: &str, a: P, b: P, width: f64, layer: &str| {
            let fill = if kind == "fp_rect" { " (fill no)" } else { "" };
            line(format!("({kind} (start {}) (end {}) (stroke (width {}) (type solid)){fill} (layer \"{layer}\"))", xy(a), xy(b), num(width)));
        };
        draw("fp_rect", yard.a, yard.b, 0.05, "F.CrtYd");
        let b = self.body;
        let cut = ((b.b.x - b.a.x).min(b.b.y - b.a.y) * 0.25).min(1.0);
        // The cut corner of the assembly drawing is the one nearest to pin 1.
        let first = self.pads.iter().find(|q| q.number == "1").map_or(b.a, |q| q.at);
        let corners = b.corners();
        let near = (0..4).min_by(|i, j| (corners[*i] - first).len().total_cmp(&(corners[*j] - first).len())).unwrap_or(0);
        let mut outline = Vec::new();
        for (i, c) in corners.iter().enumerate() {
            if i == near && cut > 0.05 {
                let toward = |o: P| *c + (o - *c) * (cut / (o - *c).len());
                outline.extend([toward(corners[(i + 3) % 4]), toward(corners[(i + 1) % 4])]);
            } else {
                outline.push(*c);
            }
        }
        for (i, a) in outline.iter().enumerate() {
            draw("fp_line", *a, outline[(i + 1) % outline.len()], 0.1, "F.Fab");
        }
        let pads: Vec<Rect> = self.pads.iter().map(|q| q.area().grow(0.26)).collect();
        let silk = b.grow(0.11).corners();
        for i in 0..4 {
            for (a, b) in free_parts(silk[i], silk[(i + 1) % 4], &pads) {
                draw("fp_line", a, b, 0.12, "F.SilkS");
            }
        }
        if let Some(q) = self.mark() {
            line(format!("(fp_circle (center {}) (end {}) (stroke (width 0.1) (type solid)) (fill yes) (layer \"F.SilkS\"))", xy(q), xy(q + p(0.12, 0.0))));
        }
        let size = ((b.b.x - b.a.x) / 4.0).clamp(0.3, 1.0);
        line(format!("(fp_text user \"${{REFERENCE}}\" (at {} 0) (layer \"F.Fab\") {})", xy(b.centre()), font(size, (size * 0.15).max(0.05))));

        for q in &self.pads {
            let kind = match q.kind {
                Kind::Smd => "smd",
                Kind::Thru => "thru_hole",
                Kind::Npth => "np_thru_hole",
            };
            let (shape, more) = match &q.shape {
                Shape::Rect => ("rect", String::new()),
                Shape::Round(r) => ("roundrect", format!(" (roundrect_rratio {})", num(*r))),
                Shape::Oval => ("oval", String::new()),
                Shape::Circle => ("circle", String::new()),
                Shape::Poly(points) => {
                    let points: Vec<String> = points.iter().map(|c| format!("(xy {})", xy(*c))).collect();
                    ("custom", format!(" (options (clearance outline) (anchor circle)) (primitives (gr_poly (pts {}) (width 0) (fill yes)))", points.join(" ")))
                }
            };
            let size = if let Shape::Poly(_) = q.shape { p(0.1, 0.1) } else { q.size };
            let drill = match q.drill {
                d if d.x <= 0.0 => String::new(),
                d if (d.x - d.y).abs() < 1e-6 => format!(" (drill {})", num(d.x)),
                d => format!(" (drill oval {})", xy(d)),
            };
            let windows = self.thermal.as_ref() == Some(&q.number) && q.kind == Kind::Smd;
            let layers = match q.kind {
                Kind::Smd if windows => "\"F.Cu\" \"F.Mask\"",
                Kind::Smd => "\"F.Cu\" \"F.Mask\" \"F.Paste\"",
                Kind::Thru => "\"*.Cu\" \"*.Mask\"",
                Kind::Npth => "\"*.Cu\" \"*.Mask\"",
            };
            line(format!("(pad {} {kind} {shape} (at {} {}) (size {}){drill} (layers {layers}){more})", quote(&q.number), xy(q.at), num(q.angle), xy(size)));
            if windows {
                // About 60 % paste: a full window lifts the part.
                let n = |s: f64| (s / 1.3).round().max(1.0);
                let (nx, ny) = (n(q.size.x), n(q.size.y));
                let step = p(q.size.x / nx, q.size.y / ny);
                for i in 0..(nx * ny) as usize {
                    let at = q.at - q.size * 0.5 + p(step.x * ((i % nx as usize) as f64 + 0.5), step.y * ((i / nx as usize) as f64 + 0.5));
                    line(format!("(pad \"\" smd roundrect (at {}) (size {}) (layers \"F.Paste\") (roundrect_rratio 0.25))", xy(at), xy(step * 0.78)));
                }
            }
        }
        line("(embedded_fonts no)".into());
        if let Some(m) = &self.model {
            let three = |v: [f64; 3]| format!("(xyz {} {} {})", num(v[0]), num(v[1]), num(v[2]));
            line(format!("(model {} (offset {}) (scale (xyz 1 1 1)) (rotate {}))", quote(&format!("${{KIPRJMOD}}/3d/{}", m.file)), three(m.offset), three(m.rotate)));
        }
        t.push(')');
        parse(&t)
    }
}

/// The pads of a `.kicad_mod`, without the pads that are only paste.
pub fn read(node: &Node) -> Vec<Pad> {
    node.all("pad")
        .filter(|n| n.arg(2) == "np_thru_hole" || n.get("layers").is_some_and(|l| l.items().iter().any(|i| i.text().ends_with(".Cu"))))
        .map(|n| {
            let (x, y, angle) = n.at();
            let two = |name: &str| n.get(name).map_or(p(0.0, 0.0), |s| p(s.num(1), s.num(2)));
            let drill = n.get("drill").map_or(p(0.0, 0.0), |d| if d.arg(1) == "oval" { p(d.num(2), d.num(3)) } else { p(d.num(1), d.num(1)) });
            let shape = match n.arg(3) {
                "rect" => Shape::Rect,
                "oval" => Shape::Oval,
                "circle" => Shape::Circle,
                "custom" => {
                    let mut points: Vec<P> = Rect { a: two("size") * -0.5, b: two("size") * 0.5 }.corners().to_vec();
                    for poly in n.get("primitives").into_iter().flat_map(|q| q.all("gr_poly")) {
                        points.extend(poly.get("pts").into_iter().flat_map(|q| q.all("xy")).map(|q| p(q.num(1), q.num(2))));
                    }
                    Rect::around(points).map_or(Shape::Rect, |r| Shape::Poly(r.corners().to_vec()))
                }
                _ => Shape::Round(n.get("roundrect_rratio").map_or(0.0, |r| r.num(1))),
            };
            let kind = match n.arg(2) {
                "smd" | "connect" => Kind::Smd,
                "np_thru_hole" => Kind::Npth,
                _ => Kind::Thru,
            };
            Pad { number: n.arg(1).into(), kind, shape, at: p(x, y), angle, size: two("size"), drill }
        })
        .collect()
}

/// Reads the numbers that an agent took from a datasheet.
struct Numbers<'a>(&'a Value);

impl Numbers<'_> {
    fn one(&self, name: &str) -> Res<Option<f64>> {
        match &self.0[name] {
            Value::Null => Ok(None),
            v => v.as_f64().filter(|n| *n >= 0.0).map(Some).ok_or(format!("'{name}' must be a number in mm")),
        }
    }
    fn must(&self, name: &str) -> Res<f64> {
        self.one(name)?.filter(|n| *n > 0.0).ok_or(format!("'{name}' is missing; read it from the datasheet"))
    }
    fn two(&self, name: &str) -> Res<Option<P>> {
        match &self.0[name] {
            Value::Null => Ok(None),
            v => match (v[0].as_f64(), v[1].as_f64()) {
                (Some(x), Some(y)) if x.is_finite() && y.is_finite() => Ok(Some(p(x, y))),
                _ => Err(format!("'{name}' must be [number, number] in mm")),
            },
        }
    }
    fn must_two(&self, name: &str) -> Res<P> {
        self.two(name)?.ok_or(format!("'{name}' is missing; read it from the datasheet"))
    }
    fn known(&self, names: &[&str]) -> Res<()> {
        for name in self.0.as_object().into_iter().flat_map(|o| o.keys()) {
            if !names.contains(&name.as_str()) && !["family", "about"].contains(&name.as_str()) {
                return Err(format!("this family has no '{name}'; it has {}", names.join(", ")));
            }
        }
        Ok(())
    }
}

pub const FAMILIES: &str = "qfn {pins, pitch, body:[w,h], lead:[length,width], ep:[w,h], sides:[pins left, pins bottom]}; \
two_row {pins, pitch, body:[w,h], span: tip to tip, lead:[length,width], ep, skip:[pin numbers]}; \
chip {body:[l,w], terminal}; header {rows, columns, pitch, drill, pad}; \
pads {body:[w,h], pads:[{number, at, size, shape: rect|round|oval|circle, drill, angle}]}. \
qfn, two_row and chip also take the land pattern of the datasheet: pad:[length,width] and between: distance of the pad rows, middle to middle ([x,y] when they differ)";

/// Builds a footprint from the numbers of a datasheet.
pub fn from_numbers(name: &str, v: &Value) -> Res<Foot> {
    let n = Numbers(v);
    let family = v["family"].as_str().unwrap_or("");
    let mut thermal = None;
    let (pads, body) = match family {
        "qfn" => {
            n.known(&["pins", "pitch", "body", "lead", "ep", "sides", "pad", "between"])?;
            let (pins, pitch, body) = (n.must("pins")? as usize, n.must("pitch")?, n.must_two("body")?);
            let sides = n.two("sides")?.unwrap_or(p(pins as f64 / 4.0, pins as f64 / 4.0));
            let (tall, wide) = (sides.x as usize, sides.y as usize);
            if 2 * (tall + wide) != pins {
                return Err(format!("{pins} pins are not 2 x ({tall} + {wide}); give 'sides'"));
            }
            let (pad, between) = land(&n, body, 0.35, 0.1, 0.0)?;
            let mut pads = Vec::new();
            let mut number = 0;
            // Left side down, bottom to the right, right side up, top to the left.
            for (count, turn) in [(tall, 0.0), (wide, 90.0), (tall, 180.0), (wide, 270.0)] {
                let far = if turn == 0.0 || turn == 180.0 { between.x } else { between.y } / 2.0;
                for i in 0..count {
                    number += 1;
                    let along = (i as f64 - (count as f64 - 1.0) / 2.0) * pitch;
                    let mut q = Pad::smd(number.to_string(), p(-far, along).rot(turn), pad);
                    if turn == 90.0 || turn == 270.0 {
                        q.size = p(pad.y, pad.x);
                    }
                    pads.push(q);
                }
            }
            thermal = add_middle(&n, pins, &mut pads)?;
            (pads, body)
        }
        "two_row" => {
            n.known(&["pins", "pitch", "body", "span", "lead", "ep", "skip", "pad", "between"])?;
            let (pins, pitch, body) = (n.must("pins")? as usize, n.must("pitch")?, n.must_two("body")?);
            if pins % 2 != 0 {
                return Err("'pins' must be even; name the places without a pin in 'skip'".into());
            }
            let span = n.one("span")?.unwrap_or(body.x);
            let (pad, between) = land(&n, p(span, span), 0.35, 0.35, 0.03)?;
            let skip: Vec<u64> = v["skip"].as_array().into_iter().flatten().filter_map(Value::as_u64).collect();
            let half = pins / 2;
            let mut pads = Vec::new();
            let mut number = 0;
            for i in 0..pins {
                if skip.contains(&(i as u64 + 1)) {
                    continue;
                }
                number += 1;
                let row = if i < half { i } else { pins - 1 - i };
                let y = (row as f64 - (half as f64 - 1.0) / 2.0) * pitch;
                let x = if i < half { -between.x / 2.0 } else { between.x / 2.0 };
                pads.push(Pad::smd(number.to_string(), p(x, y), pad));
            }
            thermal = add_middle(&n, number, &mut pads)?;
            (pads, body)
        }
        "chip" => {
            n.known(&["body", "terminal", "pad", "between"])?;
            let body = n.must_two("body")?;
            let toe = if body.x < 1.1 { 0.15 } else if body.x < 1.7 { 0.25 } else { 0.35 };
            let (pad, between) = match (n.two("pad")?, n.one("between")?) {
                (Some(pad), Some(b)) => (pad, b),
                _ => {
                    let long = n.must("terminal")? + toe;
                    (p(long, body.y), body.x + 2.0 * toe - long)
                }
            };
            ([("1", -0.5), ("2", 0.5)].map(|(k, f)| Pad::smd(k, p(between * f, 0.0), pad)).to_vec(), body)
        }
        "header" => {
            n.known(&["rows", "columns", "pitch", "drill", "pad", "body"])?;
            let (rows, columns) = (n.must("rows")? as usize, n.one("columns")?.unwrap_or(1.0) as usize);
            let (pitch, drill) = (n.one("pitch")?.unwrap_or(2.54), n.one("drill")?.unwrap_or(1.0));
            let size = n.one("pad")?.unwrap_or(drill + 0.7);
            let mut pads = Vec::new();
            for i in 0..rows * columns {
                let at = p((i % columns) as f64 * pitch, (i / columns) as f64 * pitch);
                let shape = if i == 0 { Shape::Rect } else { Shape::Circle };
                pads.push(Pad { number: (i + 1).to_string(), kind: Kind::Thru, shape, at, angle: 0.0, size: p(size, size), drill: p(drill, drill) });
            }
            (pads, n.two("body")?.unwrap_or(p(columns as f64 * pitch, rows as f64 * pitch)))
        }
        "pads" => {
            n.known(&["body", "pads"])?;
            let mut pads = Vec::new();
            for one in v["pads"].as_array().into_iter().flatten() {
                let q = Numbers(one);
                q.known(&["number", "at", "size", "shape", "drill", "angle"])?;
                let number = one["number"].as_str().map(String::from).or_else(|| one["number"].as_u64().map(|k| k.to_string())).unwrap_or_default();
                let drill = match &one["drill"] {
                    Value::Array(_) => q.must_two("drill")?,
                    _ => q.one("drill")?.map_or(p(0.0, 0.0), |d| p(d, d)),
                };
                let size = match q.two("size")? {
                    Some(size) => size,
                    None if drill.x > 0.0 => drill,
                    None => return Err(format!("pad '{number}' has no size")),
                };
                let shape = match one["shape"].as_str().unwrap_or("rect") {
                    "rect" => Shape::Rect,
                    "round" => Pad::smd("", size, size).shape,
                    "oval" => Shape::Oval,
                    "circle" => Shape::Circle,
                    other => return Err(format!("there is no pad shape '{other}'")),
                };
                let kind = if drill.x == 0.0 { Kind::Smd } else if number.is_empty() { Kind::Npth } else { Kind::Thru };
                pads.push(Pad { number, kind, shape, at: q.must_two("at")?, angle: one["angle"].as_f64().unwrap_or(0.0), size, drill });
            }
            (pads, n.must_two("body")?)
        }
        other => return Err(format!("there is no family '{other}'. Families: {FAMILIES}")),
    };
    if pads.is_empty() || pads.len() > 2000 || pads.iter().any(|q| q.size.x <= 0.0 || q.size.y <= 0.0) {
        return Err("these numbers give no useful pads; look at the unit (mm) and the names".into());
    }
    let middle = if family == "header" { Rect::around(pads.iter().map(|q| q.at)).map_or(p(0.0, 0.0), Rect::centre) } else { p(0.0, 0.0) };
    let foot = Foot {
        name: name.into(),
        about: v["about"].as_str().unwrap_or("").into(),
        tags: family.into(),
        pads,
        body: Rect { a: middle - body * 0.5, b: middle + body * 0.5 },
        thermal,
        model: None,
    };
    touching(&foot.pads)?;
    Ok(foot)
}

/// Pads of different pins must not touch: that shows a wrong number at once.
/// Two pins on exactly the same pad are meant so: USB-C has them.
pub fn touching(pads: &[Pad]) -> Res<()> {
    for (i, a) in pads.iter().enumerate() {
        for b in &pads[i + 1..] {
            if (a.at - b.at).len() < 1e-6 && (a.size - b.size).len() < 1e-6 {
                continue;
            }
            if a.number != b.number && a.angle % 90.0 == 0.0 && b.angle % 90.0 == 0.0 && a.area().meets(b.area()) {
                return Err(format!("pad {} touches pad {}; one of the numbers is wrong", a.number, b.number));
            }
        }
    }
    Ok(())
}

/// Pad size (length, width) and the distance of the rows: from the land pattern, or from the leads with room for the solder.
fn land(n: &Numbers, outside: P, toe: f64, heel: f64, side: f64) -> Res<(P, P)> {
    if let Some(pad) = n.two("pad")? {
        let between = match &n.0["between"] {
            Value::Array(_) => n.must_two("between")?,
            _ => {
                let b = n.must("between")?;
                p(b, b + outside.y - outside.x)
            }
        };
        return Ok((pad, between));
    }
    let lead = n.must_two("lead")?;
    let long = lead.x + toe + heel;
    let between = p(outside.x + 2.0 * toe - long, outside.y + 2.0 * toe - long);
    Ok((p(long, lead.y + 2.0 * side), between))
}

fn add_middle(n: &Numbers, pins: usize, pads: &mut Vec<Pad>) -> Res<Option<String>> {
    let Some(size) = n.two("ep")? else { return Ok(None) };
    let number = (pins + 1).to_string();
    let mut pad = Pad::smd(number.as_str(), p(0.0, 0.0), size);
    pad.shape = Shape::Rect;
    pads.push(pad);
    Ok(Some(number))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_qfn_from_its_leads_is_the_one_of_kicad() {
        let f = from_numbers("Q", &json!({ "family": "qfn", "pins": 56, "pitch": 0.4, "body": [7, 7], "lead": [0.4, 0.2], "ep": [3.2, 3.2] })).unwrap();
        assert_eq!(f.pads.len(), 57);
        // Pin 1 at the top of the left side, 15 at the left of the bottom, 29 at the bottom of the right side.
        assert!((f.pads[0].at - p(-3.425, -2.6)).len() < 0.02, "{:?}", f.pads[0]);
        assert!((f.pads[14].at - p(-2.6, 3.425)).len() < 0.02);
        assert!((f.pads[28].at - p(3.425, 2.6)).len() < 0.02);
        let back = read(&f.write().unwrap());
        assert_eq!(back.len(), 57);
        assert_eq!(back[56].number, "57");
    }

    #[test]
    fn two_rows_count_down_and_up_again() {
        let f = from_numbers("S", &json!({ "family": "two_row", "pins": 6, "pitch": 0.95, "body": [1.6, 2.9], "span": 2.8, "lead": [0.45, 0.4], "skip": [5] })).unwrap();
        let at: Vec<(&str, bool, bool)> = f.pads.iter().map(|q| (q.number.as_str(), q.at.x < 0.0, q.at.y < 0.0)).collect();
        assert_eq!(at, [("1", true, true), ("2", true, false), ("3", true, false), ("4", false, false), ("5", false, true)]);
    }

    #[test]
    fn a_wrong_number_is_refused() {
        let e = from_numbers("S", &json!({ "family": "two_row", "pins": 8, "pitch": 0.2, "body": [4, 5], "span": 6, "lead": [0.6, 0.4] })).unwrap_err();
        assert!(e.contains("touches"), "{e}");
        assert!(from_numbers("S", &json!({ "family": "two_row", "pin": 8 })).unwrap_err().contains("no 'pin'"));
    }
}

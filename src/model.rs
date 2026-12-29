//! 3D bodies: made as simple solids with `solidcraft-cli`, or loaded.

use crate::Res;
use crate::foot::{Foot, Kind, Shape};
use crate::geo::{Rect, p};
use serde_json::{Value, json};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub fn cache() -> Res<PathBuf> {
    if let Some(dir) = std::env::var_os("KICAD_AGENT_CACHE") {
        return Ok(dir.into());
    }
    Ok(std::env::home_dir().ok_or("no home folder; set KICAD_AGENT_CACHE")?.join(".cache/kicad-agent"))
}

fn program() -> Res<PathBuf> {
    if let Some(path) = std::env::var_os("SOLIDCRAFT_CLI") {
        return Ok(path.into());
    }
    let dir = cache()?.join("solidcraft");
    let name = if cfg!(windows) { "solidcraft-cli.exe" } else { "solidcraft-cli" };
    let mut found: Vec<PathBuf> = std::fs::read_dir(&dir).into_iter().flatten().flatten().map(|e| e.path().join(name)).filter(|f| f.is_file()).collect();
    found.sort();
    found.pop().ok_or(format!("solidcraft-cli is not in {}; load a release of tangency-labs/solidcraft there or set SOLIDCRAFT_CLI", dir.display()))
}

#[derive(Default)]
pub struct Script {
    commands: Vec<Value>,
    colors: Vec<(String, Vec<String>)>,
    bodies: usize,
}

impl Script {
    #[cfg(test)]
    pub fn count(&self) -> usize {
        self.bodies
    }
    fn body(&mut self, command: &str, params: Value, color: &str) {
        self.commands.push(json!({ "command": command, "params": params }));
        self.bodies += 1;
        let name = format!("Body{}", self.bodies);
        match self.colors.iter_mut().find(|c| c.0 == color) {
            Some(c) => c.1.push(name),
            None => self.colors.push((color.into(), vec![name])),
        }
    }
    /// A box from corner to corner; Y up, as in the model.
    pub fn block(&mut self, a: [f64; 3], b: [f64; 3], color: &str) {
        let r = |v: f64| (v * 1e4).round() / 1e4;
        let (l, w, h) = (r(b[0] - a[0]), r(b[1] - a[1]), r(b[2] - a[2]));
        if l > 0.005 && w > 0.005 && h > 0.005 {
            self.body("solid.box", json!({ "length": l, "width": w, "height": h, "corner": [r(a[0]), r(a[1]), r(a[2])], "operation": "new_body" }), color);
        }
    }
    fn round(&mut self, x: f64, y: f64, z: f64, diameter: f64, height: f64, color: &str) {
        self.rod([x, y, z], "Z", diameter, height, color);
    }
    /// A cylinder from the middle of its first face along `axis`: X, Y or Z.
    pub fn rod(&mut self, base: [f64; 3], axis: &str, diameter: f64, length: f64, color: &str) {
        let r = |v: f64| (v * 1e4).round() / 1e4;
        let base = base.map(r);
        self.body("solid.cylinder", json!({ "diameter": r(diameter), "height": r(length), "base": base, "axis": axis, "operation": "new_body" }), color);
    }
    /// Takes material away from the body that was made last.
    fn cut(&mut self, command: &str, mut params: Value) {
        params["operation"] = json!("cut");
        params["targets"] = json!([format!("Body{}", self.bodies)]);
        self.commands.push(json!({ "command": command, "params": params }));
    }
    pub fn cut_block(&mut self, a: [f64; 3], b: [f64; 3]) {
        let r = |v: f64| (v * 1e4).round() / 1e4;
        self.cut("solid.box", json!({ "length": r(b[0] - a[0]), "width": r(b[1] - a[1]), "height": r(b[2] - a[2]), "corner": a.map(r) }));
    }
    pub fn cut_rod(&mut self, base: [f64; 3], axis: &str, diameter: f64, length: f64) {
        let r = |v: f64| (v * 1e4).round() / 1e4;
        self.cut("solid.cylinder", json!({ "diameter": r(diameter), "height": r(length), "base": base.map(r), "axis": axis }));
    }
    /// The profile `points` (x, z) on the plane at `y`, for an extrusion towards the front.
    fn profile(&mut self, points: &[[f64; 2]], y: f64) {
        let r = |v: f64| (v * 1e4).round() / 1e4;
        let mut line: Vec<[f64; 2]> = points.iter().map(|q| q.map(r)).collect();
        line.push(line[0]);
        self.commands.push(json!({ "command": "sketch.create", "params": { "plane": { "origin": [0, r(y), 0], "x_dir": [1, 0, 0], "y_dir": [0, 0, 1] } } }));
        self.commands.push(json!({ "command": "sketch.line", "params": { "points": line } }));
        self.commands.push(json!({ "command": "sketch.finish", "params": {} }));
    }
    /// A solid with the profile `points` (x, z) from `front` to `back`.
    pub fn prism(&mut self, points: &[[f64; 2]], front: f64, back: f64, color: &str) {
        self.profile(points, back);
        self.body("solid.extrude", json!({ "distance": back - front, "operation": "new_body" }), color);
    }
    pub fn cut_prism(&mut self, points: &[[f64; 2]], front: f64, back: f64) {
        self.profile(points, back);
        self.cut("solid.extrude", json!({ "distance": back - front }));
    }
}

pub const BLACK: &str = "#26282b";
pub const METAL: &str = "#c8c8c8";
pub const GOLD: &str = "#d4b04a";
const MARK: &str = "#9a9a9a";
const BROWN: &str = "#b08a5b";

/// The kind of body, from what the caller says or from the pads.
pub fn guess(foot: &Foot) -> &'static str {
    if let Some(kind) = crate::shapes::guess(&foot.name) {
        return kind;
    }
    let name = foot.name.to_uppercase();
    let has = |words: &[&str]| words.iter().any(|w| name.contains(w));
    if foot.tags == "header" || has(&["HDR", "HEADER"]) {
        "header"
    } else if has(&["CRYSTAL", "SMD3225", "OSC", "USB", "SW-", "CONN"]) {
        "metal"
    } else if foot.tags == "chip" || foot.pads.len() == 2 {
        "chip"
    } else {
        "ic"
    }
}

/// Makes a body for the footprint: right in size and place, simple in its looks.
pub fn make(foot: &Foot, kind: &str, height: f64, to: &Path) -> Res<()> {
    if !(0.05..=100.0).contains(&height) {
        return Err("'height' must be the height of the part in mm".into());
    }
    let mut s = Script { commands: Vec::new(), colors: Vec::new(), bodies: 0 };
    let b = Rect { a: p(foot.body.a.x, -foot.body.b.y), b: p(foot.body.b.x, -foot.body.a.y) };
    let pads: Vec<Rect> = foot.pads.iter().filter(|q| q.kind == Kind::Smd).map(|q| q.area()).map(|r| Rect { a: p(r.a.x, -r.b.y), b: p(r.b.x, -r.a.y) }).collect();
    let own = crate::shapes::draw(&mut s, foot, b, kind, height)?;
    match kind {
        _ if own => {}
        "chip" => {
            let long = b.b.x - b.a.x;
            let end = (long * 0.22).min(0.6);
            s.block([b.a.x + end, b.a.y, 0.01], [b.b.x - end, b.b.y, height], BROWN);
            s.block([b.a.x, b.a.y, 0.0], [b.a.x + end, b.b.y, height], METAL);
            s.block([b.b.x - end, b.a.y, 0.0], [b.b.x, b.b.y, height], METAL);
        }
        "header" => {
            s.block([b.a.x, b.a.y, 0.0], [b.b.x, b.b.y, 2.54], BLACK);
            for q in foot.pads.iter().filter(|q| q.kind == Kind::Thru) {
                let (x, y) = (q.at.x, -q.at.y);
                s.block([x - 0.32, y - 0.32, 2.54], [x + 0.32, y + 0.32, height.max(3.0)], GOLD);
                s.block([x - 0.32, y - 0.32, -3.0], [x + 0.32, y + 0.32, 0.0], GOLD);
            }
            // Without holes: two rows of pins, each with a foot on its pad.
            for (q, r) in foot.pads.iter().filter(|q| q.kind == Kind::Smd).zip(&pads) {
                let (x, out) = (q.at.x, (-q.at.y).signum());
                let y = out * 1.27;
                s.block([x - 0.32, y - 0.32, 2.54], [x + 0.32, y + 0.32, height.max(3.0)], GOLD);
                s.block([x - 0.32, y.min(r.a.y + 0.2), 0.0], [x + 0.32, y.max(r.b.y - 0.2), 0.3], GOLD);
            }
        }
        "ic" | "metal" => {
            let color = if kind == "metal" { METAL } else { BLACK };
            let outside = pads.iter().any(|r| r.a.x < b.a.x - 0.5 || r.b.x > b.b.x + 0.5 || r.a.y < b.a.y - 0.5 || r.b.y > b.b.y + 0.5);
            // Leads that go out and down, or flat ones under the body.
            let low = if outside { (height * 0.08).max(0.05) } else { 0.02 };
            s.block([b.a.x, b.a.y, low], [b.b.x, b.b.y, height], color);
            for r in &pads {
                let c = r.centre();
                let (hx, hy) = ((r.b.x - r.a.x) / 2.0, (r.b.y - r.a.y) / 2.0);
                let away = |lo: f64, hi: f64, v: f64| (lo - v).max(v - hi).max(0.0);
                let (dx, dy) = (away(b.a.x, b.b.x, c.x), away(b.a.y, b.b.y, c.y));
                if !outside || (dx == 0.0 && dy == 0.0) {
                    let (ax, bx) = ((c.x - hx).max(b.a.x), (c.x + hx).min(b.b.x));
                    let (ay, by) = ((c.y - hy).max(b.a.y), (c.y + hy).min(b.b.y));
                    s.block([ax, ay, 0.0], [bx, by, 0.02], METAL);
                    continue;
                }
                let (thick, mid) = (0.15_f64.min(height / 4.0), height * 0.5);
                if dx > 0.0 {
                    let (w, sign) = (hy * 0.75, if c.x < b.a.x { -1.0 } else { 1.0 });
                    let edge = if sign < 0.0 { b.a.x } else { b.b.x };
                    let (tip, knee) = (c.x + sign * hx * 0.6, c.x - sign * hx * 0.1);
                    let mut bar = |x0: f64, x1: f64, z0: f64, z1: f64| s.block([x0.min(x1), c.y - w, z0], [x0.max(x1), c.y + w, z1], METAL);
                    bar(knee, tip, 0.0, thick);
                    bar(knee, knee + sign * thick, thick, mid);
                    bar(edge, knee + sign * thick, mid, mid + thick);
                } else {
                    let (w, sign) = (hx * 0.75, if c.y < b.a.y { -1.0 } else { 1.0 });
                    let edge = if sign < 0.0 { b.a.y } else { b.b.y };
                    let (tip, knee) = (c.y + sign * hy * 0.6, c.y - sign * hy * 0.1);
                    let mut bar = |y0: f64, y1: f64, z0: f64, z1: f64| s.block([c.x - w, y0.min(y1), z0], [c.x + w, y0.max(y1), z1], METAL);
                    bar(knee, tip, 0.0, thick);
                    bar(knee, knee + sign * thick, thick, mid);
                    bar(edge, knee + sign * thick, mid, mid + thick);
                }
            }
            if let Some(q) = foot.pads.iter().find(|q| q.number == "1").filter(|_| kind == "ic") {
                let d = ((b.b.x - b.a.x).min(b.b.y - b.a.y) * 0.12).clamp(0.15, 1.0);
                let inside = |v: f64, lo: f64, hi: f64| v.clamp(lo + d * 1.1, hi - d * 1.1);
                s.round(inside(q.at.x, b.a.x, b.b.x), inside(-q.at.y, b.a.y, b.b.y), height, d, 0.01, MARK);
            }
        }
        other => return Err(format!("there is no body '{other}'; there are ic, chip, header, metal, {}", crate::shapes::KINDS.join(", "))),
    }
    for q in foot.pads.iter().filter(|q| q.kind == Kind::Thru && !own && kind != "header" && q.shape == Shape::Circle) {
        s.block([q.at.x - 0.25, -q.at.y - 0.25, -2.0], [q.at.x + 0.25, -q.at.y + 0.25, 0.0], METAL);
    }
    let colors: Vec<Value> = s.colors.iter().map(|(color, bodies)| json!({ "command": "appearance.assign", "params": { "bodies": bodies, "color": color } })).collect();
    s.commands.extend(colors);
    run(&json!({ "commands": s.commands }), to)
}

fn run(script: &Value, to: &Path) -> Res<()> {
    // Not written in place: the undo history shares the files.
    let new = to.with_extension("new.step");
    let mut child = Command::new(program()?)
        .args(["run", "-", "--param-check", "warn", "--out"])
        .arg(&new)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot start solidcraft-cli: {e}"))?;
    let mut pipe = child.stdin.take().ok_or("no input for solidcraft-cli")?;
    let text = script.to_string();
    // In a thread of its own: a full pipe on one side must not stop the other one.
    let writer = std::thread::spawn(move || pipe.write_all(text.as_bytes()));
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    let _ = writer.join();
    let size = std::fs::metadata(&new).map_or(0, |m| m.len());
    if out.status.success() && size > 500 {
        return std::fs::rename(&new, to).map_err(|e| format!("{}: {e}", to.display()));
    }
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    Err(format!("solidcraft-cli made no body: {}", said.chars().take(600).collect::<String>()))
}

/// KiCad's own body for `${KICAD10_3DMODEL_DIR}/LIB.3dshapes/NAME.step`, loaded once.
pub fn official(name: &str) -> Res<PathBuf> {
    let rest = name.strip_prefix("${KICAD10_3DMODEL_DIR}/").ok_or(format!("{name} is not of KiCad"))?;
    if rest.contains("..") {
        return Err("not a model name".into());
    }
    let to = cache()?.join("3dmodels").join(rest);
    if !to.is_file() {
        crate::net::file(&format!("https://gitlab.com/kicad/libraries/kicad-packages3D/-/raw/10.0.9/{rest}"), &to)?;
    }
    Ok(to)
}

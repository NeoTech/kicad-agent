//! A small router for two copper layers. It keeps the distances of the project, or says which net it cannot do.

use crate::geo::{P, Rect, p, point_to_segment};
use crate::pcb::{self, Pad};
use crate::sexpr::Node;
use crate::{Res, search};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Mutex;

pub struct Rules {
    /// Corners of the space where new tracks may run, such as one side of an isolated board; empty: the whole board.
    pub within: Vec<P>,
    pub clearance: f64,
    pub width: f64,
    pub via: f64,
    pub drill: f64,
    edge: f64,
    hole: f64,
    hole_to_hole: f64,
}

impl Rules {
    pub fn read(settings: &Value, width: Option<f64>) -> Res<Rules> {
        let class = &settings["net_settings"]["classes"][0];
        let limits = &settings["board"]["design_settings"]["rules"];
        let get = |v: &Value, name: &str, default: f64| v[name].as_f64().unwrap_or(default);
        let least = get(limits, "min_track_width", 0.0);
        let width = width.unwrap_or(get(class, "track_width", 0.25)).max(least);
        if !(0.05..=10.0).contains(&width) {
            return Err("width: 0.05 to 10 mm".into());
        }
        Ok(Rules {
            within: Vec::new(),
            clearance: get(class, "clearance", 0.2).max(get(limits, "min_clearance", 0.0)),
            width,
            via: get(class, "via_diameter", 0.6).max(get(limits, "min_via_diameter", 0.0)),
            drill: get(class, "via_drill", 0.3).max(get(limits, "min_through_hole_diameter", 0.0)),
            edge: get(limits, "min_copper_edge_clearance", 0.5),
            hole: get(limits, "min_hole_clearance", 0.25),
            hole_to_hole: get(limits, "min_hole_to_hole", 0.25),
        })
    }
}

#[derive(Clone)]
pub struct Track {
    pub net: String,
    pub a: P,
    pub b: P,
    pub width: f64,
    pub layer: usize,
}

#[derive(Clone)]
pub struct Via {
    pub net: String,
    pub at: P,
    size: f64,
    drill: f64,
}

#[derive(Default, Clone)]
pub struct Done {
    /// The pieces of each failed net that found no way to each other.
    pub stuck: Vec<(String, Vec<P>)>,
    pub tracks: Vec<Track>,
    pub vias: Vec<Via>,
    pub failed: Vec<String>,
}

struct Grid {
    origin: P,
    step: f64,
    w: usize,
    h: usize,
}

impl Grid {
    fn at(&self, cell: usize) -> P {
        self.origin + p((cell % self.w) as f64, (cell / self.w) as f64) * self.step
    }
    fn near(&self, q: P) -> Option<usize> {
        let d = (q - self.origin) * (1.0 / self.step);
        let (x, y) = (d.x.round(), d.y.round());
        (x >= 0.0 && y >= 0.0 && x < self.w as f64 && y < self.h as f64).then(|| y as usize * self.w + x as usize)
    }
    /// All cells in a box.
    fn cells(&self, r: Rect) -> impl Iterator<Item = usize> + '_ {
        let lo = |v: f64, o: f64, n: usize| (((v - o) / self.step).floor().max(0.0) as usize).min(n);
        let hi = |v: f64, o: f64, n: usize| (((v - o) / self.step).ceil().max(-1.0) + 1.0).min(n as f64) as usize;
        let (x0, x1) = (lo(r.a.x, self.origin.x, self.w), hi(r.b.x, self.origin.x, self.w));
        let (y0, y1) = (lo(r.a.y, self.origin.y, self.h), hi(r.b.y, self.origin.y, self.h));
        (y0..y1).flat_map(move |y| (x0..x1).map(move |x| y * self.w + x))
    }
}

/// Copper of one net that hangs together.
struct Island {
    /// (layer, cell, exact point)
    points: Vec<(usize, usize, P)>,
    plated: bool,
    pads: usize,
}

struct Job<'a> {
    grid: Grid,
    rules: &'a Rules,
    pads: Vec<Pad>,
    outside: Vec<bool>,
    outside_via: Vec<bool>,
    areas: Vec<(String, usize)>,
    /// Whose small copper area lies on each place, front and back: 0 is nobody, else one more than the place in `owners`.
    power: [Vec<u8>; 2],
    owners: Vec<String>,
    /// Where the last try of a net ended: the start and what it did not reach.
    stuck: Mutex<BTreeMap<String, Vec<P>>>,
}

/// Where a net may not go: tracks on both layers, and vias.
type Blocked = ([Vec<bool>; 2], Vec<bool>);

/// So many nets are drawn at the same time.
const HANDS: usize = 4;

const DIRECTIONS: [(i64, i64); 8] = [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1)];

fn job<'a>(board: &Node, rules: &'a Rules) -> Res<Job<'a>> {
    let edge = pcb::edge(board);
    let r = Rect::around(edge.iter().map(|e| e.0)).ok_or("the board has no outline; use pcb_outline first")?;
    let pads: Vec<Pad> = board.all("footprint").flat_map(pcb::pads).collect();
    let size = r.b - r.a;
    let mut step = 0.1;
    let cells = |s: f64| ((size.x / s) as usize + 1) * ((size.y / s) as usize + 1);
    while cells(step) > 1_000_000 {
        step += 0.05;
    }
    let grid = Grid { origin: r.a, step, w: (size.x / step) as usize + 1, h: (size.y / step) as usize + 1 };
    let border = pcb::ring(&rules.within);
    let far = |cell: usize, need: f64| {
        let q = grid.at(cell);
        if !border.is_empty() && !pcb::inside(&border, q) {
            return true;
        }
        !pcb::inside(&edge, q) || pcb::edge_distance(&edge, q) < need
    };
    let all = grid.w * grid.h;
    let outside = (0..all).map(|c| far(c, rules.edge + rules.width / 2.0 + 0.01)).collect();
    let outside_via = (0..all).map(|c| far(c, rules.edge + rules.via / 2.0 + 0.01)).collect();
    let areas: Vec<(String, usize)> =
        board.all("zone").filter(|z| pcb::whole(z, if border.is_empty() { &edge } else { &border })).map(|z| (z.value("net").to_string(), level(z))).collect();
    // The shape of a ground area over most of the board is not meant: tracks may cut that.
    let mut power = [vec![0; all], vec![0; all]];
    let mut owners: Vec<String> = Vec::new();
    for z in board.all("zone").filter(|z| level(z) != INNER && !areas.iter().any(|a| a.0 == z.value("net"))) {
        let net = z.value("net");
        let points: Vec<P> = z.get("polygon").and_then(|q| q.get("pts")).map(|q| q.all("xy").map(|c| p(c.num(1), c.num(2))).collect()).unwrap_or_default();
        let shape: Vec<(P, P)> = (0..points.len()).map(|i| (points[i], points[(i + 1) % points.len()])).collect();
        let who = owners.iter().position(|o| o == net).unwrap_or_else(|| {
            owners.push(net.to_string());
            owners.len() - 1
        });
        let Ok(who) = u8::try_from(who + 1) else { continue };
        let layer = &mut power[usize::from(z.value("layer") == "B.Cu")];
        (0..all).filter(|c| pcb::inside(&shape, grid.at(*c))).for_each(|c| layer[c] = who);
    }
    Ok(Job { grid, rules, pads, outside, outside_via, areas, power, owners, stuck: Mutex::default() })
}

/// An inner layer of a board with four: it holds an area of one net, and every via of that net is joined.
const INNER: usize = 2;

fn level(n: &Node) -> usize {
    match n.value("layer") {
        "F.Cu" => 0,
        l if l.starts_with("In") => INNER,
        _ => 1,
    }
}

/// A filled piece of a copper area.
struct Fill {
    layer: usize,
    edge: Vec<(P, P)>,
    /// Where a track may end on it.
    ends: Vec<P>,
}

impl Fill {
    /// Places so far inside the edge that a track which ends there does not stick out: the edge itself has only just the clearance.
    fn inside(&mut self, far: f64) {
        let turn: f64 = self.edge.iter().map(|(a, b)| a.x * b.y - b.x * a.y).sum::<f64>().signum();
        let n = self.edge.len();
        self.ends = (0..n)
            .filter_map(|i| {
                let ((a, q), (_, b)) = (self.edge[i], self.edge[(i + 1) % n]);
                let across = |v: P| p(-v.y, v.x) * (turn / v.len().max(1e-9));
                let way = across(q - a) + across(b - q);
                (way.len() > 0.1).then(|| q + way * (far / way.len()))
            })
            .collect();
    }
}

fn fills(board: &Node, net: &str) -> Vec<Fill> {
    board
        .all("zone")
        .filter(|z| z.value("net") == net)
        .flat_map(|z| z.all("filled_polygon"))
        .filter_map(|f| {
            let q: Vec<P> = f.get("pts")?.all("xy").map(|c| p(c.num(1), c.num(2))).collect();
            let edge = (0..q.len()).map(|i| (q[i], q[(i + 1) % q.len()])).collect();
            Some(Fill { layer: level(f), edge, ends: q })
        })
        .collect()
}

/// How the copper of a net hangs together.
pub struct Copper {
    /// Of each piece with pads, the largest first: its pads and one place on it.
    pub pieces: Vec<(usize, P)>,
    /// Filled pieces, tracks or vias that touch no pad.
    pub loose: usize,
    pub vias: usize,
    pub length: f64,
    /// Width and place of the narrowest track.
    pub narrowest: Option<(f64, P)>,
}

pub fn copper(board: &Node, net: &str, rules: &Rules) -> Res<Copper> {
    let job = job(board, rules)?;
    let done = drawn(board);
    let islands = job.islands_with(net, &done, &fills(board, net));
    let loose = islands.iter().filter(|i| i.pads == 0).count();
    let mut pieces: Vec<(usize, P)> = islands.iter().filter(|i| i.pads > 0).filter_map(|i| Some((i.pads, i.points.first()?.2))).collect();
    pieces.sort_by_key(|q| std::cmp::Reverse(q.0));
    let tracks = || done.tracks.iter().filter(|t| t.net == net);
    Ok(Copper {
        pieces,
        loose,
        vias: done.vias.iter().filter(|v| v.net == net).count(),
        length: tracks().map(|t| (t.b - t.a).len()).sum(),
        narrowest: tracks().min_by(|a, b| a.width.total_cmp(&b.width)).map(|t| (t.width, t.a)),
    })
}

/// Tracks between the pieces of a net whose copper areas do not hang together, and how many pieces stay alone.
pub fn join(board: &Node, net: &str, rules: &Rules) -> Res<(Done, Vec<P>)> {
    let job = job(board, rules)?;
    let mut fills = fills(board, net);
    if fills.is_empty() {
        return Err(format!("the areas of {net} are not filled yet; run check first"));
    }
    let mut done = drawn(board);
    let (tracks, vias) = (done.tracks.len(), done.vias.len());
    let (track_map, via_map) = job.blocked(net, &done);
    for f in fills.iter_mut().filter(|f| f.layer < 2) {
        f.inside(rules.width / 2.0);
        // The middle of a free cell: then the whole end of the track has its clearance.
        f.ends = f.ends.iter().filter_map(|q| job.grid.near(*q)).filter(|c| !track_map[f.layer][*c]).map(|c| job.grid.at(c)).collect();
    }
    let n = job.grid.w * job.grid.h;
    let free = Crowd { used: vec![0; n * 3], past: vec![0; n * 3], now: 0 };
    let mut alone = Vec::new();
    loop {
        let mut islands: Vec<Island> = job.islands_with(net, &done, &fills).into_iter().filter(|i| i.pads > 0).collect();
        islands.sort_by_key(|i| i.points.len());
        let Some(at) = islands.iter().position(|i| !i.points.iter().any(|q| alone.contains(&q.2))) else { break };
        if at + 1 == islands.len() {
            break;
        }
        let start = islands.remove(at);
        trace(|| format!("join: {} pieces, from one with {} pads at {:?}", islands.len() + 1, start.pads, start.points[0].2));
        let new_vias: Vec<P> = done.vias[vias..].iter().map(|v| v.at).collect();
        let before = done.tracks.len() + done.vias.len();
        if let Some((path, first, last)) = job.way(net, &start, &islands, None, &track_map, &via_map, &new_vias, &free) {
            job.draw(net, &path, first, last, &mut done);
        }
        // A way that does not touch the other piece would be drawn again without end.
        let same = |i: &Island| i.points.iter().any(|q| q.0 == start.points[0].0 && q.2 == start.points[0].2) && i.pads == start.pads;
        if done.tracks.len() + done.vias.len() == before || job.islands_with(net, &done, &fills).iter().any(same) {
            alone.push(start.points[0].2);
        }
    }
    done.tracks.drain(..tracks);
    done.vias.drain(..vias);
    Ok((done, alone))
}

/// Vias of one net in each square of `pitch` mm that has none and has room: they join its areas on both sides.
pub fn stitch(board: &Node, net: &str, pitch: f64, rules: &Rules) -> Res<Vec<Via>> {
    let job = job(board, rules)?;
    let old = drawn(board);
    let (_, blocked) = job.blocked(net, &old);
    let g = &job.grid;
    let square = |q: P| (((q.x - g.origin.x) / pitch) as usize, ((q.y - g.origin.y) / pitch) as usize);
    let have: Vec<_> = old.vias.iter().filter(|v| v.net == net).map(|v| square(v.at)).collect();
    let mut best: BTreeMap<(usize, usize), (f64, P)> = BTreeMap::new();
    for q in (0..g.w * g.h).filter(|c| !blocked[*c]).map(|c| g.at(c)) {
        let s = square(q);
        let middle = g.origin + p((s.0 as f64 + 0.5) * pitch, (s.1 as f64 + 0.5) * pitch);
        let far = (q - middle).len();
        // Not at the side of a square: the via of the next one could stand there.
        let inside = (q.x - middle.x).abs().max((q.y - middle.y).abs()) < pitch / 2.0 - (rules.via + rules.hole_to_hole) / 2.0;
        if inside && !have.contains(&s) && best.get(&s).is_none_or(|b| far < b.0) {
            best.insert(s, (far, q));
        }
    }
    Ok(best.into_values().map(|(_, at)| Via { net: net.into(), at, size: rules.via, drill: rules.drill }).collect())
}

/// So many rounds without a better result, then the rest is told and not drawn.
const STALE: usize = 12;
/// What a step through the power area of another net costs more; a step of its own costs 10.
const THROUGH_POWER: u32 = 80;
/// So many looks at each net after all have a way.
const TIDY: usize = 3;

pub fn route(board: &Node, only: &[String], rules: &Rules) -> Res<Done> {
    let job = job(board, rules)?;
    let r = Rect { a: job.grid.origin, b: job.grid.at(job.grid.w * job.grid.h - 1) };
    let mut nets: BTreeMap<String, Vec<P>> = BTreeMap::new();
    for q in job.pads.iter().filter(|q| !q.net.is_empty()) {
        if only.is_empty() || only.contains(&q.net) {
            nets.entry(q.net.clone()).or_default().push(q.at);
        }
    }
    nets.retain(|_, q| q.len() > 1);
    let old = drawn(board);
    // Short nets first; nets with a copper area last, they need least.
    let mut order: Vec<String> = nets.keys().cloned().collect();
    order.sort_by_cached_key(|n| {
        let r = Rect::around(nets[n].iter().copied()).unwrap_or(r);
        (job.areas.iter().any(|a| a.0 == *n), ((r.b.x - r.a.x + r.b.y - r.a.y) * 1000.0) as i64)
    });
    // Nets may cross at first. Each round a crossing costs more, until every net has a way of its own.
    let n = job.grid.w * job.grid.h;
    let mut crowd = Crowd { used: vec![0; n * 3], past: vec![0; n * 3], now: 4 };
    let mut ways: BTreeMap<&String, Option<Done>> = BTreeMap::new();
    let mut halos: BTreeMap<&String, Vec<usize>> = BTreeMap::new();
    let mut todo: Vec<&String> = order.iter().collect();
    let maps: BTreeMap<&String, Blocked> = at_once(&order.iter().collect::<Vec<_>>(), |net| job.blocked(net, &old)).into_iter().collect();
    let (mut least, mut still, mut stale) = (usize::MAX, 0, 0);
    let mut best_ways = ways.clone();
    for round in 0..60 {
        // Neighbours in the list are neighbours on the board: they do not go in the same group.
        // The last few stand in each other's way: one by one.
        let groups = if todo.len() > 3 * HANDS { todo.len().div_ceil(HANDS) } else { todo.len() };
        for first in 0..groups {
            let group: Vec<&String> = todo.iter().skip(first).step_by(groups).copied().collect();
            for net in &group {
                halos.remove(net).into_iter().flatten().for_each(|c| crowd.used[c] -= 1);
            }
            for (net, way) in at_once(&group, |net| job.net(net, &old, &crowd, &maps[&net])) {
                if let Some(way) = &way {
                    let halo = job.halo(way);
                    halo.iter().for_each(|c| crowd.used[*c] += 1);
                    halos.insert(net, halo);
                }
                ways.insert(net, way);
            }
        }
        let bad = clashes(&ways, rules);
        trace(|| format!("round {round}: {} nets drawn, {} crossings", todo.len(), bad.len()));
        if bad.len() < 20 {
            trace(|| bad.iter().map(|(a, b)| format!("  {a} x {b} {}", place(&ways, a, b, rules))).collect::<Vec<_>>().join("\n"));
        }
        stale = if bad.len() < least { 0 } else { stale + 1 };
        if stale == 0 {
            best_ways.clone_from(&ways);
        }
        if bad.is_empty() || stale >= STALE {
            break;
        }
        (0..n * 3).filter(|c| crowd.used[*c] > 1).for_each(|c| crowd.past[c] = (crowd.past[c] + 3).min(400));
        crowd.now = (crowd.now * 5 / 4 + 1).min(2000);
        still = if bad.len() < least { 0 } else { still + 1 };
        least = least.min(bad.len());
        // The same few keep crossing: the others must make room, so everything is drawn again with what was learned.
        todo = if still >= 4 {
            still = 0;
            order.iter().collect()
        } else {
            order.iter().filter(|net| bad.iter().any(|(a, b)| *a == *net || *b == *net)).collect()
        };
    }
    ways = best_ways;
    // What still crosses is taken out, the net with the most crossings first, and gets a last try around the rest.
    let mut late: Vec<&String> = order.iter().filter(|net| ways[net].is_none()).collect();
    loop {
        let bad = clashes(&ways, rules);
        let count = |net: &String| bad.iter().filter(|(a, b)| *a == net || *b == net).count();
        let Some(worst) = order.iter().filter(|net| count(net) > 0).max_by_key(|net| count(net)) else { break };
        ways.insert(worst, None);
        late.push(worst);
    }
    let free = Crowd { used: vec![0; n * 3], past: vec![0; n * 3], now: 0 };
    for net in late {
        let mut fixed = old.clone();
        ways.values().flatten().for_each(|w| fixed.add(w));
        ways.insert(net, job.net(net, &fixed, &free, &job.blocked(net, &fixed)));
    }
    tidy(&job, &order, &old, &free, &mut ways);
    let mut best = Done::default();
    ways.values().flatten().for_each(|w| best.add(w));
    best.failed = order.iter().filter(|net| ways[net].is_none()).cloned().collect();
    let stuck = job.stuck.into_inner().unwrap_or_default();
    best.stuck = best.failed.iter().filter_map(|n| Some((n.clone(), stuck.get(n)?.clone()))).collect();
    Ok(best)
}

/// Length of the copper; a via counts as much as the search counts it.
fn effort(way: &Done, step: f64) -> f64 {
    way.tracks.iter().map(|t| (t.b - t.a).len()).sum::<f64>() + 15.0 * step * way.vias.len() as f64
}

/// While the nets fight for room they take detours. Now each one is drawn again between the others as they stand, and the
/// new way stays only when it is shorter. So a finished board stays finished.
fn tidy<'a>(job: &Job, order: &'a [String], old: &Done, free: &Crowd, ways: &mut BTreeMap<&'a String, Option<Done>>) {
    let total = |ways: &BTreeMap<&String, Option<Done>>| {
        let all: Vec<&Done> = ways.values().flatten().collect();
        let length: f64 = all.iter().flat_map(|w| &w.tracks).map(|t| (t.b - t.a).len()).sum();
        format!("{length:.0} mm, {} vias", all.iter().map(|w| w.vias.len()).sum::<usize>())
    };
    trace(|| format!("before the last look: {}", total(ways)));
    for _ in 0..TIDY {
        let mut shorter = 0;
        for net in order {
            let Some(before) = ways.get(net).and_then(|w| w.as_ref()).map(|w| effort(w, job.grid.step)) else { continue };
            let mut fixed = old.clone();
            ways.iter().filter(|(n, _)| **n != net).filter_map(|(_, w)| w.as_ref()).for_each(|w| fixed.add(w));
            if let Some(way) = job.net(net, &fixed, free, &job.blocked(net, &fixed))
                && effort(&way, job.grid.step) < before - job.grid.step
            {
                ways.insert(net, Some(way));
                shorter += 1;
            }
        }
        trace(|| format!("{shorter} nets are shorter: {}", total(ways)));
        if shorter == 0 {
            break;
        }
    }
}

fn trace(line: impl Fn() -> String) {
    if std::env::var_os("KICAD_AGENT_TRACE").is_some() {
        eprintln!("{}", line());
    }
}

fn at_once<'a, T: Send>(nets: &[&'a String], work: impl Fn(&'a String) -> T + Sync) -> Vec<(&'a String, T)> {
    let work = &work;
    let mut out = Vec::new();
    for some in nets.chunks(HANDS) {
        out.extend(std::thread::scope(|s| {
            let runs: Vec<_> = some.iter().map(|net| (*net, s.spawn(move || work(net)))).collect();
            // A thread that ends early stops the program, as without threads.
            runs.into_iter().map(|(net, run)| (net, run.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))).collect::<Vec<_>>()
        }));
    }
    out
}

impl Done {
    fn add(&mut self, more: &Done) {
        self.tracks.extend(more.tracks.iter().cloned());
        self.vias.extend(more.vias.iter().cloned());
    }
}

/// How many nets want each place: the front, the back, then the vias.
struct Crowd {
    used: Vec<u16>,
    past: Vec<u32>,
    now: u32,
}

impl Crowd {
    fn cost(&self, place: usize) -> u32 {
        self.past[place] + self.now * u32::from(self.used[place])
    }
}

/// The distance of two tracks; 0 when they cross.
fn between(a: &Track, b: &Track) -> f64 {
    let side = |p: P, q: P, r: P| ((q - p).x * (r - p).y - (q - p).y * (r - p).x).signum();
    if side(a.a, a.b, b.a) * side(a.a, a.b, b.b) < 0.0 && side(b.a, b.b, a.a) * side(b.a, b.b, a.b) < 0.0 {
        return 0.0;
    }
    let ends = [point_to_segment(a.a, b.a, b.b), point_to_segment(a.b, b.a, b.b), point_to_segment(b.a, a.a, a.b), point_to_segment(b.b, a.a, a.b)];
    ends.into_iter().fold(f64::MAX, f64::min)
}

fn clash(a: &Done, b: &Done, r: &Rules) -> bool {
    let least = r.clearance - 1e-4;
    let via_track = |v: &Via, t: &Track| point_to_segment(v.at, t.a, t.b) - (v.size + t.width) / 2.0 < least;
    a.tracks.iter().any(|t| {
        b.tracks.iter().any(|u| t.layer == u.layer && between(t, u) - (t.width + u.width) / 2.0 < least) || b.vias.iter().any(|v| via_track(v, t))
    }) || a.vias.iter().any(|v| {
        b.tracks.iter().any(|t| via_track(v, t))
            || b.vias.iter().any(|w| {
                let d = (v.at - w.at).len();
                d - (v.size + w.size) / 2.0 < least || d - (v.drill + w.drill) / 2.0 < r.hole_to_hole - 1e-4
            })
    })
}

/// Where two nets are too near to each other, for the trace.
fn place(ways: &BTreeMap<&String, Option<Done>>, a: &String, b: &String, rules: &Rules) -> String {
    let one = |t: &Track| Done { tracks: vec![t.clone()], ..Done::default() };
    let via = |v: &Via| Done { vias: vec![v.clone()], ..Done::default() };
    let (Some(Some(a)), Some(Some(b))) = (ways.get(a), ways.get(b)) else { return String::new() };
    let track = a.tracks.iter().find(|t| clash(&one(t), b, rules)).map(|t| (t.a, "track"));
    let (at, what) = track.or_else(|| a.vias.iter().find(|v| clash(&via(v), b, rules)).map(|v| (v.at, "via"))).unwrap_or_default();
    format!("{what} at {:.1},{:.1}", at.x, at.y)
}

fn clashes<'a>(ways: &BTreeMap<&'a String, Option<Done>>, rules: &Rules) -> Vec<(&'a String, &'a String)> {
    let all: Vec<(&String, &Done)> = ways.iter().filter_map(|(n, w)| Some((*n, w.as_ref()?))).collect();
    let pairs = (0..all.len()).flat_map(|i| (0..i).map(move |j| (i, j)));
    pairs.filter(|(i, j)| clash(all[*i].1, all[*j].1, rules)).map(|(i, j)| (all[i].0, all[j].0)).collect()
}

/// Makes tracks wider where there is room, in pieces. Gives the new pieces and how many reached the full width.
pub fn widen(board: &Node, nets: &[String], want: f64, rules: &Rules) -> (Vec<Track>, usize) {
    let edge = pcb::edge(board);
    let pads: Vec<Pad> = board.all("footprint").flat_map(pcb::pads).collect();
    let all = drawn(board);
    let (mut out, mut full) = (Vec::new(), 0);
    for t in all.tracks.iter().filter(|t| nets.contains(&t.net)) {
        let n = ((t.b - t.a).len() / 0.5).ceil().max(1.0);
        for i in 0..n as usize {
            let at = |i: usize| t.a + (t.b - t.a) * (i as f64 / n);
            let piece = Track { a: at(i), b: at(i + 1), ..t.clone() };
            let points: Vec<P> = (0..=10).map(|k| piece.a + (piece.b - piece.a) * (f64::from(k) / 10.0)).collect();
            let to = |far: &dyn Fn(P) -> f64| points.iter().map(|q| far(*q)).fold(f64::MAX, f64::min);
            // Half the width that the nearest foreign thing leaves.
            let mut half = to(&|q| pcb::edge_distance(&edge, q)) - rules.edge;
            for pad in &pads {
                if pad.net != t.net && pad.layers[t.layer] && pad.copper.a != pad.copper.b {
                    half = half.min(to(&|q| pcb::distance(q, pad.copper)) - rules.clearance);
                }
                if pad.net != t.net && pad.hole > 0.0 {
                    half = half.min(to(&|q| (q - pad.at).len()) - pad.hole / 2.0 - rules.hole);
                }
            }
            // Also the pieces of other nets that are wider by now.
            for u in all.tracks.iter().chain(&out).filter(|u| u.net != t.net && u.layer == t.layer) {
                half = half.min(between(&piece, u) - u.width / 2.0 - rules.clearance);
            }
            for v in all.vias.iter().filter(|v| v.net != t.net) {
                half = half.min(point_to_segment(v.at, piece.a, piece.b) - v.size / 2.0 - rules.clearance);
            }
            let width = ((half * 2.0 - 0.005) * 20.0).floor() / 20.0;
            let width = width.min(want).max(t.width);
            full += usize::from(width >= want - 1e-9);
            match out.last_mut() {
                Some(Track { net, b, width: w, layer, .. }) if i > 0 && *net == piece.net && *layer == piece.layer && *w == width => *b = piece.b,
                _ => out.push(Track { width, ..piece }),
            }
        }
    }
    (out, full)
}

/// The tracks and vias that are on the board.
fn drawn(board: &Node) -> Done {
    let mut old = Done::default();
    let q = |n: &Node, name: &str| n.get(name).map_or(p(0.0, 0.0), |n| p(n.num(1), n.num(2)));
    let value = |n: &Node, name: &str| n.get(name).map_or(0.0, |v| v.num(1));
    for s in board.items().iter().filter(|n| n.is("segment") || n.is("arc")) {
        let layer = usize::from(s.value("layer") == "B.Cu");
        let points = if s.is("arc") { vec![q(s, "start"), q(s, "mid"), q(s, "end")] } else { vec![q(s, "start"), q(s, "end")] };
        for w in points.windows(2) {
            old.tracks.push(Track { net: s.value("net").into(), a: w[0], b: w[1], width: value(s, "width"), layer });
        }
    }
    for v in board.all("via") {
        old.vias.push(Via { net: v.value("net").into(), at: p(v.at().0, v.at().1), size: value(v, "size"), drill: value(v, "drill") });
    }
    old
}

impl Job<'_> {
    /// Places where another net would come too near to this one.
    fn halo(&self, done: &Done) -> Vec<usize> {
        let (g, r) = (&self.grid, self.rules);
        let (n, slack) = (g.w * g.h, g.step * 0.36);
        let mut out = Vec::new();
        let mut mark = |kind: usize, around: Rect, need: f64, far: &dyn Fn(P) -> f64| {
            out.extend(g.cells(around.grow(need)).filter(|c| far(g.at(*c)) < need).map(|c| kind * n + c));
        };
        for t in &done.tracks {
            if let Some(b) = Rect::around([t.a, t.b]) {
                let far = |q: P| point_to_segment(q, t.a, t.b);
                mark(t.layer, b, r.clearance + (t.width + r.width) / 2.0 + slack, &far);
                mark(2, b, r.clearance + (t.width + r.via) / 2.0, &far);
            }
        }
        for v in &done.vias {
            let far = |q: P| (q - v.at).len();
            let b = Rect { a: v.at, b: v.at };
            (0..2).for_each(|l| mark(l, b, r.clearance + (v.size + r.width) / 2.0 + slack, &far));
            mark(2, b, (r.clearance + (v.size + r.via) / 2.0).max(r.hole_to_hole + (v.drill + r.drill) / 2.0), &far);
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Cells where the middle of a track or a via of this net must not be.
    fn blocked(&self, net: &str, done: &Done) -> Blocked {
        let g = &self.grid;
        let r = self.rules;
        // Between two grid points a track comes a little nearer than at the points.
        let slack = g.step * 0.36;
        let mut track = [self.outside.clone(), self.outside.clone()];
        let mut via = self.outside_via.clone();
        let mark = |map: &mut Vec<bool>, around: Rect, need: f64, far: &dyn Fn(P) -> f64| {
            for c in g.cells(around.grow(need)) {
                if !map[c] && far(g.at(c)) < need {
                    map[c] = true;
                }
            }
        };
        for pad in &self.pads {
            let far = |q: P| pcb::distance(q, pad.copper);
            let from_hole = |q: P| (q - pad.at).len() - pad.hole / 2.0;
            let around = Rect { a: pad.at, b: pad.at }.grow(pad.hole / 2.0);
            if pad.net != net || pad.net.is_empty() {
                let copper = |side: usize| pad.layers[side] && pad.copper.a != pad.copper.b;
                for (side, map) in track.iter_mut().enumerate() {
                    if copper(side) {
                        mark(map, pad.copper, r.clearance + r.width / 2.0 + slack, &far);
                    }
                    if pad.hole > 0.0 {
                        mark(map, around, r.hole + r.width / 2.0 + slack, &from_hole);
                    }
                }
                if copper(0) || copper(1) {
                    mark(&mut via, pad.copper, r.clearance + r.via / 2.0, &far);
                }
                if pad.hole > 0.0 {
                    mark(&mut via, around, r.hole + r.via / 2.0, &from_hole);
                }
            } else {
                // No via in a pad: the solder would run away.
                mark(&mut via, pad.copper, r.via / 2.0 + 0.1, &far);
            }
            if pad.hole > 0.0 {
                mark(&mut via, around, r.hole_to_hole + r.drill / 2.0, &from_hole);
            }
        }
        for t in &done.tracks {
            if t.net != net && let Some(b) = Rect::around([t.a, t.b]) {
                let far = |q: P| point_to_segment(q, t.a, t.b);
                mark(&mut track[t.layer], b, r.clearance + (t.width + r.width) / 2.0 + slack, &far);
                mark(&mut via, b, r.clearance + (t.width + r.via) / 2.0, &far);
            }
        }
        for v in &done.vias {
            let b = Rect { a: v.at, b: v.at };
            let far = |q: P| (q - v.at).len();
            if v.net != net {
                for map in &mut track {
                    mark(map, b, r.clearance + (v.size + r.width) / 2.0 + slack, &far);
                }
                mark(&mut via, b, r.clearance + (v.size + r.via) / 2.0, &far);
            }
            mark(&mut via, b, r.hole_to_hole + (v.drill + r.drill) / 2.0, &far);
        }
        (track, via)
    }

    fn islands(&self, net: &str, done: &Done) -> Vec<Island> {
        self.islands_with(net, done, &[])
    }

    /// The same, where the filled copper of the areas joins too.
    fn islands_with(&self, net: &str, done: &Done, fills: &[Fill]) -> Vec<Island> {
        enum Thing<'a> {
            Fill(&'a Fill),
            Pad(&'a Pad),
            Track(&'a Track),
            Via(&'a Via),
        }
        let mut things: Vec<Thing> = self.pads.iter().filter(|q| q.net == net).map(Thing::Pad).collect();
        things.extend(done.tracks.iter().filter(|t| t.net == net).map(Thing::Track));
        things.extend(done.vias.iter().filter(|v| v.net == net).map(Thing::Via));
        things.extend(fills.iter().map(Thing::Fill));
        // As KiCad sees it: the end of one track lies on the copper of the other.
        let on = |width: f64| (width / 2.0 - 0.005).max(1e-3);
        let touch = |a: &Thing, b: &Thing| match (a, b) {
            (Thing::Pad(q), Thing::Track(t)) | (Thing::Track(t), Thing::Pad(q)) => {
                q.layers[t.layer] && [t.a, t.b].iter().any(|e| pcb::distance(*e, q.copper) < 1e-6)
            }
            (Thing::Track(t), Thing::Track(u)) => {
                t.layer == u.layer
                    && ([t.a, t.b].iter().any(|e| point_to_segment(*e, u.a, u.b) < on(u.width))
                        || [u.a, u.b].iter().any(|e| point_to_segment(*e, t.a, t.b) < on(t.width)))
            }
            (Thing::Via(v), Thing::Track(t)) | (Thing::Track(t), Thing::Via(v)) => {
                point_to_segment(v.at, t.a, t.b) < on(t.width) || [t.a, t.b].iter().any(|e| (*e - v.at).len() < on(v.size))
            }
            (Thing::Fill(f), Thing::Pad(q)) | (Thing::Pad(q), Thing::Fill(f)) => {
                // The spokes of an area end in the pad.
                q.layers.get(f.layer).copied().unwrap_or(q.hole > 0.0) && (pcb::inside(&f.edge, q.at) || f.edge.iter().any(|e| pcb::distance(e.0, q.copper) < 0.01))
            }
            (Thing::Fill(f), Thing::Track(t)) | (Thing::Track(t), Thing::Fill(f)) => {
                t.layer == f.layer && [t.a, t.b].iter().any(|e| pcb::inside(&f.edge, *e) || f.edge.iter().any(|s| point_to_segment(*e, s.0, s.1) < on(t.width)))
            }
            (Thing::Fill(f), Thing::Via(v)) | (Thing::Via(v), Thing::Fill(f)) => pcb::inside(&f.edge, v.at),
            // USB-C has two pins on one pad, a chip has vias in its middle pad.
            (Thing::Pad(q), Thing::Pad(o)) => (0..2).any(|l| q.layers[l] && o.layers[l]) && q.copper.meets(o.copper),
            (Thing::Via(v), Thing::Pad(q)) | (Thing::Pad(q), Thing::Via(v)) => pcb::distance(v.at, q.copper) < 1e-6,
            _ => false,
        };
        let mut group: Vec<usize> = (0..things.len()).collect();
        for i in 0..things.len() {
            for j in 0..i {
                if group[i] != group[j] && touch(&things[i], &things[j]) {
                    let (from, to) = (group[i], group[j]);
                    group.iter_mut().filter(|g| **g == from).for_each(|g| *g = to);
                }
            }
        }
        let mut out: BTreeMap<usize, Island> = BTreeMap::new();
        for (thing, g) in things.iter().zip(&group) {
            let island = out.entry(*g).or_insert(Island { points: Vec::new(), plated: false, pads: 0 });
            let mut add = |layer: usize, q: P| {
                if let Some(c) = self.grid.near(q) {
                    island.points.push((layer, c, q));
                }
            };
            match thing {
                Thing::Pad(q) => {
                    island.pads += 1;
                    (0..2).filter(|l| q.layers[*l]).for_each(|l| add(l, q.at));
                    island.plated |= q.layers == [true, true] && q.hole > 0.0;
                }
                Thing::Track(t) => {
                    let n = ((t.b - t.a).len() / self.grid.step).ceil().max(1.0);
                    (0..=n as usize).for_each(|i| add(t.layer, t.a + (t.b - t.a) * (i as f64 / n)));
                }
                Thing::Fill(f) if f.layer == INNER => (),
                Thing::Fill(f) => f.ends.iter().for_each(|e| add(f.layer, *e)),
                Thing::Via(v) => {
                    (0..2).for_each(|l| add(l, v.at));
                    island.plated = true;
                }
            }
        }
        out.into_values().collect()
    }

    /// Joins all copper of one net: gives what is new, or nothing when there is no way.
    fn net(&self, net: &str, fixed: &Done, crowd: &Crowd, (track_map, via_map): &Blocked) -> Option<Done> {
        let area = self.areas.iter().filter(|a| a.0 == net).map(|a| a.1).max();
        let mut done = Done::default();
        done.tracks.extend(fixed.tracks.iter().filter(|t| t.net == net).cloned());
        done.vias.extend(fixed.vias.iter().filter(|v| v.net == net).cloned());
        let (tracks, vias) = (done.tracks.len(), done.vias.len());
        let began = std::time::Instant::now();
        let mut before = usize::MAX;
        loop {
            let mut islands = self.islands(net, &done);
            let left = islands.iter().filter(|i| area.is_none() || !i.plated).count();
            if left >= before {
                // The last way joined nothing: more tries would draw the same way for ever.
                trace(|| format!("{net}: a way joined nothing, {left} pieces left"));
                return None;
            }
            before = left;
            let start = match area {
                // An island with a plated hole is joined by the copper area.
                Some(_) => match islands.iter().position(|i| !i.plated) {
                    None => break,
                    Some(i) => islands.swap_remove(i),
                },
                None if islands.len() < 2 => break,
                None => islands.swap_remove(0),
            };
            let new_vias: Vec<P> = done.vias[vias..].iter().map(|v| v.at).collect();
            // To an inner area: any via will do, so the goal is the other side.
            let area = area.map(|l| if l == INNER { 1 - start.points.first().map_or(0, |q| q.0) } else { l });
            let Some((path, first, last)) = self.way(net, &start, &islands, area, track_map, via_map, &new_vias, crowd) else {
                let ends = std::iter::once(&start).chain(&islands).filter_map(|i| i.points.first()).map(|q| q.2).take(6).collect();
                if let Ok(mut stuck) = self.stuck.lock() {
                    stuck.insert(net.to_string(), ends);
                }
                return None;
            };
            self.draw(net, &path, first, last, &mut done);
        }
        if began.elapsed().as_secs() >= 5 {
            trace(|| format!("{net}: {} s", began.elapsed().as_secs()));
        }
        done.tracks.drain(..tracks);
        done.vias.drain(..vias);
        Some(done)
    }

    #[allow(clippy::type_complexity, clippy::too_many_arguments)]
    fn way(
        &self,
        net: &str,
        start: &Island,
        others: &[Island],
        area: Option<usize>,
        track_map: &[Vec<bool>; 2],
        via_map: &[bool],
        new_vias: &[P],
        crowd: &Crowd,
    ) -> Option<(Vec<(usize, usize)>, P, Option<P>)> {
        let g = &self.grid;
        let n = g.w * g.h;
        let near = |c: usize, d: (i64, i64)| {
            let (x, y) = ((c % g.w) as i64 + d.0, (c / g.w) as i64 + d.1);
            (x >= 0 && y >= 0 && x < g.w as i64 && y < g.h as i64).then(|| y as usize * g.w + x as usize)
        };
        // Tracks on the back cut its copper area apart.
        let back = [0, if self.areas.iter().any(|a| a.1 == 1) { 5 } else { 0 }];
        // Copper that carries much current stays whole when there is any other way.
        let own = self.owners.iter().position(|o| o == net).map_or(0, |i| i + 1);
        let through = |layer: usize, c: usize| {
            let who = usize::from(self.power[layer][c]);
            if who == 0 || who == own { 0 } else { THROUGH_POWER }
        };
        // 0 is no goal, else one more than the place in `ends`: zeros cost no time on a large board.
        let mut goal = vec![0u32; n * 2];
        let mut ends = Vec::new();
        let mut bounds = Vec::new();
        for (l, c, q) in others.iter().flat_map(|i| &i.points) {
            ends.push(*q);
            goal[l * n + c] = ends.len() as u32;
            bounds.push(g.at(*c));
        }
        let target = Rect::around(bounds);
        let rest = |s: usize| match (area, target) {
            (None, Some(t)) => {
                let q = g.at(s / 8 % n);
                let dx = (t.a.x - q.x).max(q.x - t.b.x).max(0.0) / g.step;
                let dy = (t.a.y - q.y).max(q.y - t.b.y).max(0.0) / g.step;
                (10.0 * dx.max(dy) + 4.0 * dx.min(dy)).floor() as u32
            }
            _ => 0,
        };
        let starts: Vec<usize> = start.points.iter().flat_map(|(l, c, _)| (0..8).map(move |d| (l * n + c) * 8 + d)).collect();
        let path = search::way(
            n * 16,
            &starts,
            |s| goal[s / 8] != 0 || area.is_some_and(|l| s / 8 / n == l),
            rest,
            |s, out| {
                let (d, layer, c) = (s % 8, s / 8 / n, s / 8 % n);
                for (k, step) in DIRECTIONS.iter().enumerate() {
                    let bend = (k + 8 - d) % 8;
                    let bend = bend.min(8 - bend);
                    if bend > 2 {
                        continue;
                    }
                    if let Some(to) = near(c, *step)
                        && (!track_map[layer][to] || goal[layer * n + to] != 0)
                    {
                        let step = if k % 2 == 0 { 10 } else { 14 } + [0, 8, 24][bend];
                        out.push(((layer * n + to) * 8 + k, step + back[layer] + through(layer, to) + crowd.cost(layer * n + to)));
                    }
                }
                let q = g.at(c);
                let apart = self.rules.hole_to_hole + self.rules.drill;
                if !via_map[c] && !track_map[1 - layer][c] && !new_vias.iter().any(|v| (*v - q).len() < apart) {
                    let via = 150 + 4 * crowd.cost(2 * n + c) + 10 * (through(0, c) + through(1, c));
                    out.extend((0..8).map(|k| (((1 - layer) * n + c) * 8 + k, via)));
                }
            },
        )?;
        let cells: Vec<(usize, usize)> = path.iter().map(|s| (s / 8 / n, s / 8 % n)).collect();
        let first = start.points.iter().find(|(l, c, _)| (*l, *c) == cells[0])?.2;
        let last = cells.last().and_then(|(l, c)| ends.get((goal[l * n + c] as usize).wrapping_sub(1)).copied());
        Some((cells, first, last))
    }

    fn draw(&self, net: &str, path: &[(usize, usize)], first: P, last: Option<P>, done: &mut Done) {
        let g = &self.grid;
        let mut line = |a: P, b: P, layer: usize| {
            if a.key() != b.key() {
                done.tracks.push(Track { net: net.into(), a, b, width: self.rules.width, layer });
            }
        };
        let at = |i: usize| g.at(path[i].1);
        line(first, at(0), path[0].0);
        let mut from = 0;
        for i in 1..path.len() {
            let layer_change = path[i].0 != path[i - 1].0;
            let end = i + 1 == path.len();
            if layer_change {
                line(at(from), at(i - 1), path[i - 1].0);
                done.vias.push(Via { net: net.into(), at: at(i), size: self.rules.via, drill: self.rules.drill });
                from = i;
            } else if end || path[i + 1].0 != path[i].0 || (at(i + 1) - at(i)).key() != (at(i) - at(i - 1)).key() {
                line(at(from), at(i), path[i].0);
                from = i;
            }
        }
        if let (Some(q), Some((layer, cell))) = (last, path.last()) {
            line(g.at(*cell), q, *layer);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sexpr::make;

    fn rules() -> Rules {
        Rules { within: Vec::new(), clearance: 0.2, width: 0.25, via: 0.6, drill: 0.3, edge: 0.3, hole: 0.25, hole_to_hole: 0.25 }
    }

    fn board(more: &str) -> Node {
        let pad = |x: f64, y: f64, net: &str| {
            format!("(footprint \"a\" (at {x} {y}) (pad \"1\" smd rect (at 0 0) (size 1 1) (layers \"F.Cu\") (net \"{net}\")))")
        };
        make(&format!(
            "(kicad_pcb (gr_rect (start 0 0) (end 20 10) (layer \"Edge.Cuts\")) {} {} {} {} {more})",
            pad(2.0, 5.0, "A"),
            pad(18.0, 5.0, "A"),
            pad(10.0, 2.0, "B"),
            pad(10.0, 8.0, "B")
        ))
    }

    fn gap(done: &Done) -> f64 {
        let mut least = f64::MAX;
        for t in &done.tracks {
            for u in done.tracks.iter().filter(|u| u.net != t.net && u.layer == t.layer) {
                for i in 0..=100 {
                    let q = t.a + (t.b - t.a) * (f64::from(i) / 100.0);
                    least = least.min(point_to_segment(q, u.a, u.b) - (t.width + u.width) / 2.0);
                }
            }
        }
        least
    }

    #[test]
    fn two_crossing_nets_get_a_way_with_the_clearance() {
        let done = route(&board(""), &[], &rules()).unwrap();
        assert!(done.failed.is_empty());
        assert!(gap(&done) >= 0.2 - 1e-6, "{}", gap(&done));
    }

    /// A way with a detour and two vias, on a board with nothing between the pads.
    #[test]
    fn the_last_look_takes_a_detour_out_and_keeps_a_good_way() {
        let board = board("");
        let rules = rules();
        let job = job(&board, &rules).unwrap();
        let order: Vec<String> = job.pads.iter().map(|q| q.net.clone()).filter(|n| !n.is_empty()).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
        let n = job.grid.w * job.grid.h;
        let free = Crowd { used: vec![0; n * 3], past: vec![0; n * 3], now: 0 };
        let good = route(&board, &[], &rules).unwrap();
        let net = &order[0];
        let mut long = Done { tracks: good.tracks.iter().filter(|t| t.net == *net).cloned().collect(), vias: good.vias.iter().filter(|v| v.net == *net).cloned().collect(), ..Done::default() };
        let best = effort(&long, job.grid.step);
        let first = long.tracks[0].clone();
        long.tracks.push(Track { b: p(first.a.x, first.a.y + 9.0), ..first });
        let mut ways = BTreeMap::from([(net, Some(long))]);
        tidy(&job, &order, &Done::default(), &free, &mut ways);
        let now = effort(ways[net].as_ref().unwrap(), job.grid.step);
        assert!(now < best + 1.0, "{now} mm, the good way has {best} mm");
    }

    #[test]
    fn a_wall_on_both_layers_is_reported_and_not_crossed() {
        let wall = "(segment (start 10 0.1) (end 10 9.9) (width 0.5) (layer \"F.Cu\") (net \"W\")) \
                    (segment (start 10 0.1) (end 10 9.9) (width 0.5) (layer \"B.Cu\") (net \"W\"))";
        let done = route(&board(wall), &["A".into()], &rules()).unwrap();
        assert_eq!(done.failed, ["A"]);
        assert!(done.tracks.is_empty() && done.vias.is_empty());
    }

    #[test]
    fn a_pad_goes_to_its_copper_area_with_a_via() {
        let done = route(&board("(zone (net \"A\") (layer \"B.Cu\"))"), &["A".into()], &rules()).unwrap();
        assert!(done.failed.is_empty());
        assert_eq!(done.vias.len(), 2);
    }

    #[test]
    fn two_nets_that_grow_keep_their_distance() {
        let line = |net: &str, y: f64| format!("(segment (start 5 {y}) (end 9 {y}) (width 0.25) (layer \"F.Cu\") (net \"{net}\"))");
        let board = board(&(line("C", 5.0) + &line("D", 5.6)));
        let (tracks, _) = widen(&board, &["C".into(), "D".into()], 0.5, &rules());
        let done = Done { tracks, ..Done::default() };
        assert!(done.tracks.iter().any(|t| t.width > 0.3) && gap(&done) >= 0.2 - 1e-3, "{}", gap(&done));
    }

    #[test]
    fn a_track_goes_around_the_power_copper_of_another_net() {
        let zone = "(zone (net \"W\") (layer \"F.Cu\") (polygon (pts (xy 9 2) (xy 11 2) (xy 11 8) (xy 9 8))))";
        let through = |text: &str| {
            let done = route(&board(text), &["A".into()], &rules()).unwrap();
            assert!(done.failed.is_empty());
            let on = |t: &Track, i: i32| t.a + (t.b - t.a) * (f64::from(i) / 50.0);
            let inside = |q: P| q.x > 9.05 && q.x < 10.95 && q.y > 2.05 && q.y < 7.95;
            done.tracks.iter().any(|t| t.layer == 0 && (0..=50).any(|i| inside(on(t, i))))
        };
        assert!(through(""));
        assert!(!through(zone));
    }

    #[test]
    fn copper_tells_pieces_and_joins_end() {
        let track = |a: f64, b: f64| format!("(segment (start {a} 5) (end {b} 5) (width 0.4) (layer \"F.Cu\") (net \"A\"))");
        let pieces = |tracks: String| copper(&board(&tracks), "A", &rules()).unwrap().pieces.len();
        assert_eq!(pieces(String::new()), 2);
        assert_eq!(pieces(track(2.0, 18.0)), 1);
        // The ends lie on each other's copper, the middles do not meet.
        assert_eq!(pieces(track(2.0, 9.0) + &track(9.15, 18.0)), 1);
        assert_eq!(pieces(track(2.0, 9.0) + &track(9.45, 18.0)), 2);
    }

    #[test]
    fn a_net_stays_inside_its_space() {
        for (top, bottom) in [(0.5, 6.5), (3.5, 9.5)] {
            let rules = Rules { within: vec![p(0.5, top), p(19.5, top), p(19.5, bottom), p(0.5, bottom)], ..rules() };
            let done = route(&board(""), &["A".into()], &rules).unwrap();
            assert!(done.failed.is_empty());
            assert!(done.tracks.iter().flat_map(|t| [t.a.y, t.b.y]).all(|y| y > top && y < bottom));
        }
        let rules = Rules { within: vec![p(0.5, 0.5), p(9.5, 0.5), p(9.5, 9.5), p(0.5, 9.5)], ..rules() };
        assert_eq!(route(&board(""), &["A".into()], &rules).unwrap().failed, ["A"]);
    }

    #[test]
    fn vias_that_join_two_areas_keep_away_from_other_nets() {
        let wall = "(segment (start 10 3) (end 10 7) (width 0.5) (layer \"F.Cu\") (net \"W\"))";
        let vias = stitch(&board(wall), "GND", 5.0, &rules()).unwrap();
        assert_eq!(vias.len(), 8);
        assert!(vias.iter().all(|v| point_to_segment(v.at, p(10.0, 3.0), p(10.0, 7.0)) >= 0.2 + 0.3 + 0.25 - 1e-6));
    }

    #[test]
    fn an_area_that_a_track_cuts_apart_is_joined_around_it() {
        let fill = |a: f64, b: f64| format!("(filled_polygon (layer \"F.Cu\") (pts (xy {a} 0.5) (xy {b} 0.5) (xy {b} 9.5) (xy {a} 9.5)))");
        let wall = "(segment (start 6 0.1) (end 6 9.9) (width 0.5) (layer \"F.Cu\") (net \"W\"))";
        let cut = board(&format!("{wall} (zone (net \"A\") (layer \"F.Cu\") {} {})", fill(0.5, 5.4), fill(6.6, 19.5)));
        let (done, alone) = join(&cut, "A", &rules()).unwrap();
        assert!(alone.is_empty() && done.vias.len() == 2, "{} {}", alone.len(), done.vias.len());
        let whole = board(&format!("(zone (net \"A\") (layer \"F.Cu\") {})", fill(0.5, 19.5)));
        assert!(join(&whole, "A", &rules()).unwrap().0.tracks.is_empty());
    }

    /// An area comes as near to other copper as it may. A track that ends on its edge would come nearer.
    #[test]
    fn a_track_that_joins_areas_keeps_the_clearance() {
        let fill = |a: f64, b: f64| format!("(filled_polygon (layer \"F.Cu\") (pts (xy {a} 3) (xy {b} 3) (xy {b} 7) (xy {a} 7)))");
        let via = |q: P| format!("(via (at {} {}) (size 0.6) (drill 0.3) (layers \"F.Cu\" \"B.Cu\") (net \"W\"))", q.x, q.y);
        let mut joined = 0;
        for angle in (180..=360).step_by(5) {
            // Beside each of the four corners that look at each other a via of another net, 0.21 mm away.
            let (y, x) = f64::from(angle).to_radians().sin_cos();
            let vias = [(5.43, 3.0, 1.0, 1.0), (6.57, 3.0, -1.0, 1.0), (5.43, 7.0, 1.0, -1.0), (6.57, 7.0, -1.0, -1.0)].map(|c| p(c.0 + 0.51 * x * c.2, c.1 + 0.51 * y * c.3));
            let cut = board(&format!("{} (zone (net \"A\") (layer \"F.Cu\") {} {})", vias.map(via).concat(), fill(0.5, 5.43), fill(6.57, 19.5)));
            let (done, _) = join(&cut, "A", &rules()).unwrap();
            joined += usize::from(!done.tracks.is_empty());
            for t in &done.tracks {
                for v in vias {
                    let gap = point_to_segment(v, t.a, t.b) - 0.3 - t.width / 2.0;
                    assert!(gap > 0.2 - 1e-6, "{angle} degrees: {gap} mm from the via at {v:?} to {:?} {:?}", t.a, t.b);
                }
            }
        }
        assert!(joined > 30, "{joined}");
    }

    #[test]
    fn two_pins_on_one_pad_are_joined_already() {
        let pad = |n: &str, x: f64| format!("(pad \"{n}\" smd rect (at {x} 5) (size 1 1) (layers \"F.Cu\") (net \"GND\"))");
        let zone = "(zone (net \"GND\") (layer \"B.Cu\"))";
        for (zone, vias) in [("", 0), (zone, 1)] {
            let both = format!("(footprint \"usb\" (at 0 0) {} {} {})", pad("A1", 5.0), pad("B12", 5.0), pad("A12", 8.0));
            let done = route(&board(&(both + zone)), &["GND".into()], &rules()).unwrap();
            assert!(done.failed.is_empty() && done.vias.len() == vias, "{:?} {}", done.failed, done.vias.len());
        }
    }

    #[test]
    fn a_chip_with_fine_pins_gets_all_its_ways() {
        // Twelve pins of 0.4 mm pitch, joined to a row of pads in another order.
        let mut board = String::from("(kicad_pcb (gr_rect (start 0 0) (end 24 20) (layer \"Edge.Cuts\"))");
        for i in 0..12_u32 {
            let far = (i * 5) % 12;
            board += &format!(
                "(footprint \"a\" (at 0 0) (pad \"1\" smd rect (at {:.1} 5) (size 0.2 0.8) (layers \"F.Cu\") (net \"N{i}\")) \
                 (pad \"2\" smd rect (at {} 16) (size 0.8 0.8) (layers \"F.Cu\") (net \"N{i}\")))",
                9.0 + f64::from(i) * 0.4,
                3.0 + f64::from(far) * 1.5
            );
        }
        let rules = Rules { clearance: 0.15, width: 0.2, via: 0.5, ..rules() };
        let done = route(&make(&(board + ")")), &[], &rules).unwrap();
        assert!(done.failed.is_empty(), "{:?}", done.failed);
        assert!(gap(&done) >= 0.15 - 1e-3, "{}", gap(&done));
    }
}

//! KiCad 10 for agents: one call, JSON in, JSON out.
//!
//! `kicad-agent tools` lists the calls. `kicad-agent NAME '{...}'` runs one; `-` reads the JSON from standard input.

mod check;
mod easyeda;
mod field;
mod foot;
mod geo;
mod kicad;
mod library;
mod logo;
mod model;
mod net;
mod pair;
mod parts;
mod pcb;
mod project;
mod route;
mod sch;
mod search;
mod sexpr;
mod shapes;
mod sheet;
mod shop;
mod symbol;
mod update;
mod verify;

use geo::{P, p};
use project::Project;
use serde_json::{Map, Value, json};
use std::io::{Read, Write};

pub type Res<T> = Result<T, String>;

/// Name, text, fields. A field: name, kind, needed, text.
type Field = (&'static str, &'static str, bool, &'static str);
struct Tool {
    name: &'static str,
    about: &'static str,
    /// Works on a project that is there.
    project: bool,
    /// Changes the project: can be undone and has `dry_run`.
    changes: bool,
    fields: &'static [Field],
}

const REF: Field = ("ref", "string", true, "Name of the part, such as R1");
const PART: Field = ("part", "string", true, "LCSC number, such as C2040");
const AT: Field = ("at", "point", true, "[x, y] in mm, Y down");
const BACK: Field = ("back", "boolean", false, "On the back of the board, mirrored, so that it reads right there");
const SHEET: Field = ("sheet", "string", false, "Name of the subsheet to work on; default the first sheet");

const TOOLS: &[Tool] = &[
    Tool { name: "symbol_search", about: "Find schematic symbols by words, the best hit first", project: false, changes: false, fields: &[("query", "string", true, "Words, such as 'LED' or 'STM32 LQFP'"), ("limit", "number", false, "Default 10")] },
    Tool { name: "symbol_show", about: "Pins and standard footprint of one symbol", project: false, changes: false, fields: &[("symbol", "string", true, "LIBRARY:NAME")] },
    Tool { name: "footprint_search", about: "Find footprints by words, the best hit first", project: false, changes: false, fields: &[("query", "string", true, "Words, such as '0805 resistor_smd'"), ("limit", "number", false, "Default 10")] },
    Tool { name: "project_new", about: "Make an empty project with schematic and two-layer board", project: false, changes: false, fields: &[("dir", "string", true, "Folder; it is made when it is missing"), ("name", "string", true, "Name of the project"), ("paper", "string", false, "Sheet of the schematic: A4 (default), A3, A2")] },
    Tool { name: "sch_read", about: "All parts, pins and nets of the schematic", project: true, changes: false, fields: &[SHEET] },
    Tool { name: "part_search", about: "Find parts to buy: JLCPCB/LCSC, and Mouser and DigiKey when their keys are set. Tells stock, price, package, datasheet", project: false, changes: false, fields: &[("query", "string", true, "Words that must all be there, such as '100nF 0402 X7R' or 'RP2040'"), ("limit", "number", false, "For each shop, default 10"), ("basic", "boolean", false, "Only parts of JLCPCB without a loading fee")] },
    Tool { name: "part_show", about: "All about one LCSC part: stock now, prices, datasheet, pins and pads of its drawing", project: false, changes: false, fields: &[PART] },
    Tool { name: "sheet_read", about: "The text of a datasheet: search it with 'find', or read 'pages'; without both the first lines of each page", project: false, changes: false, fields: &[("source", "string", true, "LCSC number, address or file of a PDF"), ("find", "string", false, "Words that stand in one line"), ("pages", "string", false, "Such as 3-5,9; at most 8 pages of text"), ("around", "number", false, "Lines beside each found line, default 2")] },
    Tool { name: "parts_update", about: "Load the part list of JLCPCB again, about 500 MB", project: false, changes: false, fields: &[] },
    Tool { name: "part_add", about: "Bring a part into the project: symbol, footprint, 3D body, order number. KiCad's own drawings first, compared pin by pin and pad by pad with EasyEDA's; else EasyEDA's", project: true, changes: true, fields: &[PART, ("symbol", "string", false, "Take this symbol"), ("footprint", "string", false, "Take this footprint"), ("model", "string", false, "made (default): a simple 3D body; shop: the one of EasyEDA. Only when KiCad has no footprint"), ("height", "number", false, "Height of the part in mm, for the made body")] },
    Tool { name: "part_check", about: "Compare a part of the project with what you read in its datasheet, and note the result", project: true, changes: true, fields: &[PART, ("pins", "objects", false, "[{\"number\": \"1\", \"name\": \"VCC\"}, ...]"), ("numbers", "object", false, "The land pattern, as for footprint_make"), ("page", "string", false, "Where it stands in the datasheet")] },
    Tool { name: "footprint_families", about: "The package families of footprint_make and their numbers", project: false, changes: false, fields: &[] },
    Tool { name: "body_make", about: "Draw the 3D body of parts on the board again, with the real height and a kind that looks like the part: plug, terminal, socket, stack, stack-short, usb-c, usb-a, hdmi, vga, rj45, button, dip, slide, knob, electrolytic, diode (band at pad 1), header, ic, chip, metal", project: true, changes: true, fields: &[("refs", "strings", true, "Parts with the same footprint, such as [\"J1\"]"), ("height", "number", true, "Height of the part above the board in mm, from the drawing of its maker"), ("kind", "string", false, "Default: by the name of the footprint"), ("name", "string", false, "Name of the file in the folder 3d; default: the name of the footprint")] },
    Tool { name: "footprint_copy", about: "Copy a library footprint into the project (parts:NAME), with no hole smaller than 'least_hole': small holes cost more; or with a 3D body of its own", project: true, changes: true, fields: &[("footprint", "string", true, "LIBRARY:NAME"), ("least_hole", "number", false, "mm, default 0.3"), ("name", "string", false, "Default: the same name"), ("height", "number", false, "Give it a simple 3D body of this height, mm")] },
    Tool { name: "footprint_make", about: "Draw a footprint from the numbers of a datasheet, with a 3D body when 'height' is given; it is parts:NAME", project: true, changes: true, fields: &[("name", "string", true, "Name"), ("numbers", "object", true, "Family and dimensions in mm; see footprint_families"), ("height", "number", false, "Height of the body, mm"), ("about", "string", false, "Description, with the page of the datasheet")] },
    Tool { name: "symbol_make", about: "Draw a schematic symbol from a pin list; it is parts:NAME", project: true, changes: true, fields: &[("name", "string", true, "Name"), ("pins", "objects", true, "[{\"number\", \"name\", \"type\"?, \"side\"?}, ...]"), ("letter", "string", false, "Reference letter, default U"), ("about", "string", false, "Description"), ("datasheet", "string", false, "Link")] },
    Tool { name: "sch_sheet", about: "Add a subsheet. Give its name as 'sheet' to the other sch calls. Nets between sheets: sch_connect with style global, or sch_power", project: true, changes: true, fields: &[("name", "string", true, "Such as motor1; also the name of its file"), ("paper", "string", false, "A4 (default), A3, A2")] },
    Tool { name: "sch_add", about: "Add a part. Without 'at' it gets a free place", project: true, changes: true, fields: &[("part", "string", false, "LCSC number, such as C2040: brings symbol, footprint and order number"), ("symbol", "string", false, "LIBRARY:NAME; needed without 'part'"), ("ref", "string", false, "Default: the next free one"), ("value", "string", false, "Such as 330"), ("footprint", "string", false, "LIBRARY:NAME; its pads are compared with the pins"), ("at", "point", false, "[x, y] on the sheet in mm, Y down"), ("angle", "number", false, "0, 90, 180 or 270"), ("unit", "number", false, "For symbols with several units"), ("order", "string", false, "LCSC number for the order, when 'symbol' is given in place of 'part'"), SHEET] },
    Tool { name: "sch_connect", about: "Connect pins with a wire or labels. KiCad's netlist must then have exactly the wanted net, else nothing changes", project: true, changes: true, fields: &[("pins", "strings", true, "Such as [\"R1.2\", \"D1.A\"], by number or name"), ("net", "string", false, "Name for the net"), ("style", "string", false, "auto (default), wire, label, or global: a label that joins all sheets"), SHEET] },
    Tool { name: "sch_power", about: "Connect pins to a power net with power symbols", project: true, changes: true, fields: &[("net", "string", true, "Such as GND or +5V"), ("pins", "strings", true, "The pins"), ("source", "boolean", false, "true when the power comes in from outside at the first pin, such as a connector: adds a PWR_FLAG"), SHEET] },
    Tool { name: "sch_source", about: "Tell KiCad that a net with a label gets its power from outside, such as from a terminal", project: true, changes: true, fields: &[("net", "string", true, "Name of the net"), SHEET] },
    Tool { name: "sch_no_connect", about: "Mark pins that stay open", project: true, changes: true, fields: &[("pins", "strings", true, "The pins"), SHEET] },
    Tool { name: "sch_set", about: "Change value, footprint or other fields of a part", project: true, changes: true, fields: &[REF, ("fields", "object", true, "Such as {\"value\": \"1k\"}"), SHEET] },
    Tool { name: "sch_remove", about: "Remove a part and the wires that only it used", project: true, changes: true, fields: &[REF, SHEET] },
    Tool { name: "sch_check", about: "KiCad's electrical rules check", project: true, changes: false, fields: &[] },
    Tool { name: "pcb_sync", about: "Bring parts and nets of the schematic to the board; placed parts stay", project: true, changes: true, fields: &[] },
    Tool { name: "pcb_read", about: "Outline, parts, pads, nets, tracks and areas of the board", project: true, changes: false, fields: &[] },
    Tool { name: "pcb_outline", about: "Set a rectangular board edge", project: true, changes: true, fields: &[("at", "point", false, "Corner at the top left, default [100, 100]"), ("width", "number", true, "mm"), ("height", "number", true, "mm"), ("radius", "number", false, "Round corners, mm")] },
    Tool { name: "pcb_place", about: "Move a part. Refused when it meets another part or the edge. Tracks of its nets go away", project: true, changes: true, fields: &[REF, AT, ("angle", "number", false, "Degrees against the clock"), ("over_edge", "boolean", false, "Allow a connector to stand over the edge")] },
    Tool { name: "pcb_hole", about: "Add a mounting hole", project: true, changes: true, fields: &[AT, ("size", "string", false, "M2, M2.5, M3 (default), M4 or M5")] },
    Tool { name: "pcb_text", about: "Add a text on the silkscreen", project: true, changes: true, fields: &[("text", "string", true, "The text"), AT, ("size", "number", false, "Height in mm, default 1"), BACK] },
    Tool { name: "pcb_logo", about: "Print a drawing on the silkscreen. The SVG must have paths only", project: true, changes: true, fields: &[("file", "string", true, "The SVG file"), AT, ("width", "number", true, "mm; 'at' is its middle"), BACK] },
    Tool { name: "pcb_area", about: "Fill a copper layer with one net, or only the shape 'points': for the power of a motor", project: true, changes: true, fields: &[("net", "string", true, "Such as GND"), ("layer", "string", false, "B.Cu (default) or F.Cu"), ("clearance", "number", false, "Distance to other nets, mm, default 0.3"), ("points", "points", false, "[[x, y], ...]: corners of a small area; default the whole board"), ("spokes", "boolean", false, "With 'points': a ground area in place of the one over the whole layer; pads join with spokes")] },
    Tool { name: "pcb_route", about: "Draw the missing tracks on two layers; lists the nets that found no way", project: true, changes: true, fields: &[("nets", "strings", false, "Default: all"), ("width", "number", false, "Track width in mm, default from the project"), ("within", "points", false, "[[x, y], ...]: corners of the space where these nets may run, for one side of an isolated board")] },
    Tool { name: "pcb_copper", about: "How the copper of a net hangs together: its pieces, vias and narrowest track. For supply nets: a clean check says nothing about current. Run check first, it fills the areas", project: true, changes: false, fields: &[("nets", "strings", true, "Such as [\"GND\", \"+5V\"]")] },
    Tool { name: "pcb_join", about: "Tracks between the pieces of a copper area that other tracks cut apart. The areas must be filled: run check first", project: true, changes: true, fields: &[("net", "string", true, "Such as GND")] },
    Tool { name: "pcb_layers", about: "Give the board four copper layers: the two inner ones each hold one net over the whole board. Pads of these nets then need only one via", project: true, changes: true, fields: &[("inner", "strings", true, "The two nets from the top, such as [\"GND\", \"+3V3\"]")] },
    Tool { name: "pcb_pair", about: "Draw two lines that carry one signal (HDMI, Ethernet, USB) side by side along a centre line, from pad to pad, and make them equal in length with small bumps. Before pcb_route: the router goes around them", project: true, changes: true, fields: &[("nets", "strings", true, "The two nets"), ("points", "points", true, "Centre line of the pair: start between the two pads"), ("layer", "string", false, "F.Cu or B.Cu; default F.Cu"), ("width", "number", false, "mm; default 0.2"), ("gap", "number", false, "mm between the two; default 0.15. Width and gap decide the impedance: take them from the calculator of the board maker"), ("equal", "number", false, "Bumps from this difference on, in mm; default 0.1"), ("tail1", "points", false, "How the first line goes on alone after the last point, to a pin that stands apart; ends at the pin"), ("tail2", "points", false, "The same for the second line")] },
    Tool { name: "pair_impedance", about: "Impedance of a pair in ohm, from the electric field of its cross-section: HDMI and Ethernet need 100, USB 90. The calculator of the board maker has the last word", project: false, changes: false, fields: &[("width", "number", true, "Width of a line in mm"), ("gap", "number", true, "Between the two lines"), ("height", "number", true, "From the lines down to the next ground layer"), ("er", "number", false, "Of the board material; default 4.4"), ("copper", "number", false, "Thickness of the lines; default 0.035"), ("mask", "number", false, "Thickness of the solder mask; default 0.02"), ("beside", "number", false, "From a line to the ground copper beside it; default: none there")] },
    Tool { name: "pcb_track", about: "Draw one track by hand, before pcb_route: the router goes around it. Run check afterwards", project: true, changes: true, fields: &[("net", "string", true, "Such as GND"), ("points", "points", true, "[[x, y], ...]: the corners of the track"), ("layer", "string", false, "B.Cu (default) or F.Cu"), ("width", "number", false, "mm, default 0.5")] },
    Tool { name: "pcb_solid", about: "Join pads to their copper area without spokes: for power pads, or where tracks leave no room for two spokes", project: true, changes: true, fields: &[("pads", "strings", true, "Such as U5.7")] },
    Tool { name: "pcb_stitch", about: "Vias that join the areas of one net on both sides, after routing", project: true, changes: true, fields: &[("net", "string", true, "Such as GND"), ("pitch", "number", false, "One via for each square of this size in mm, default 5")] },
    Tool { name: "pcb_widen", about: "Make tracks of power nets wider wherever there is room", project: true, changes: true, fields: &[("nets", "strings", true, "The nets"), ("width", "number", false, "Wanted width in mm, default 0.5")] },
    Tool { name: "pcb_rules", about: "Set clearance, track width and vias of the project; without values it shows them. Do it before routing", project: true, changes: true, fields: &[("clearance", "number", false, "mm; 0.15 for chips with 0.4 mm pitch"), ("width", "number", false, "Track width, mm"), ("via", "number", false, "Diameter, mm"), ("drill", "number", false, "Drill of the via, mm")] },
    Tool { name: "pcb_unroute", about: "Remove tracks and vias", project: true, changes: true, fields: &[("nets", "strings", false, "Default: all")] },
    Tool { name: "check", about: "All checks of KiCad: electrical, design rules, open connections, board against schematic", project: true, changes: false, fields: &[] },
    Tool { name: "export", about: "Gerbers, drill files, part list and places in fab/. Only when the check has no errors", project: true, changes: false, fields: &[] },
    Tool { name: "pictures", about: "PDF and SVG of the schematic, PNG of both board sides", project: true, changes: false, fields: &[] },
    Tool { name: "undo", about: "Take back the last change", project: true, changes: false, fields: &[] },
];

fn schema(tool: &Tool) -> Value {
    let kind = |k: &str| match k {
        "point" => json!({ "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2 }),
        "points" => json!({ "type": "array", "items": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2 } }),
        "strings" => json!({ "type": "array", "items": { "type": "string" } }),
        "objects" => json!({ "type": "array", "items": { "type": "object" } }),
        k => json!({ "type": k }),
    };
    let mut properties = Map::new();
    let mut needed = Vec::new();
    if tool.project {
        properties.insert("project".into(), json!({ "type": "string", "description": "Folder of the project or its .kicad_pro file" }));
        needed.push("project");
    }
    for (name, k, need, about) in tool.fields {
        let mut v = kind(k);
        v["description"] = json!(about);
        properties.insert((*name).into(), v);
        if *need {
            needed.push(name);
        }
    }
    if tool.changes {
        properties.insert("dry_run".into(), json!({ "type": "boolean", "description": "Try it and tell the result, but change nothing" }));
    }
    json!({
        "name": tool.name, "description": tool.about,
        "input_schema": { "type": "object", "properties": properties, "required": needed, "additionalProperties": false },
    })
}

struct Args(Map<String, Value>);

impl Args {
    /// All names and kinds are checked here, before anything runs.
    fn new(tool: &Tool, value: Value) -> Res<Args> {
        let Value::Object(map) = value else { return Err("the input must be a JSON object".into()) };
        let schema = schema(tool);
        let known = &schema["input_schema"]["properties"];
        for (name, v) in &map {
            let field = known.get(name).ok_or_else(|| {
                let names: Vec<&String> = known.as_object().into_iter().flat_map(|o| o.keys()).collect();
                format!("{} has no field '{name}'; it has {names:?}", tool.name)
            })?;
            let good = match field["type"].as_str().unwrap_or("") {
                "string" => v.is_string(),
                "number" => v.is_number(),
                "boolean" => v.is_boolean(),
                "object" => v.is_object(),
                _ if field.get("minItems").is_some() => v.as_array().is_some_and(|a| a.len() == 2 && a.iter().all(Value::is_number)),
                _ if field["items"]["type"] == "array" => v.as_array().is_some_and(|a| {
                    a.iter().all(|q| q.as_array().is_some_and(|q| q.len() == 2 && q.iter().all(Value::is_number)))
                }),
                _ if field["items"]["type"] == "object" => v.as_array().is_some_and(|a| a.iter().all(Value::is_object)),
                _ => v.as_array().is_some_and(|a| a.iter().all(Value::is_string)),
            };
            if !good {
                return Err(format!("'{name}' has the wrong kind; wanted {field}"));
            }
        }
        for name in schema["input_schema"]["required"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            if !map.contains_key(name) {
                return Err(format!("{} needs '{name}'", tool.name));
            }
        }
        Ok(Args(map))
    }
    fn text(&self, name: &str) -> Option<String> {
        self.0.get(name)?.as_str().map(String::from)
    }
    fn need(&self, name: &str) -> String {
        self.text(name).unwrap_or_default()
    }
    fn number(&self, name: &str) -> Option<f64> {
        self.0.get(name)?.as_f64()
    }
    fn flag(&self, name: &str) -> bool {
        self.0.get(name).and_then(Value::as_bool).unwrap_or(false)
    }
    fn point(&self, name: &str) -> Option<P> {
        let v = self.0.get(name)?;
        Some(p(v[0].as_f64()?, v[1].as_f64()?))
    }
    fn points(&self, name: &str) -> Vec<P> {
        self.0.get(name).and_then(Value::as_array).into_iter().flatten().filter_map(|v| Some(p(v[0].as_f64()?, v[1].as_f64()?))).collect()
    }
    fn texts(&self, name: &str) -> Vec<String> {
        self.0.get(name).and_then(Value::as_array).into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect()
    }
}

fn wish(a: &Args) -> parts::Wish {
    parts::Wish { symbol: a.text("symbol"), footprint: a.text("footprint"), model: a.text("model"), height: a.number("height") }
}

/// A library footprint with larger holes, for a shop that asks more for small ones.
fn footprint_copy(project: &Project, a: &Args) -> Res<Value> {
    let from = a.need("footprint");
    let least = a.number("least_hole").unwrap_or(0.3);
    if !(0.1..=2.0).contains(&least) {
        return Err("least_hole: 0.1 to 2 mm".into());
    }
    let mut node = library::footprint(&from)?;
    let mut changed = 0;
    for pad in node.items_mut().iter_mut().filter(|n| n.is("pad") && n.arg(2) == "thru_hole") {
        let drill = pad.get("drill").map_or(0.0, |d| d.num(1));
        if drill > 0.0 && drill < least {
            let ring = |v: f64| sexpr::num(v.max(least + 0.2));
            let size = pad.get("size").map_or((0.0, 0.0), |s| (s.num(1), s.num(2)));
            pad.set(sexpr::make(&format!("(size {} {})", ring(size.0), ring(size.1))));
            pad.set(sexpr::make(&format!("(drill {})", sexpr::num(least))));
            changed += 1;
        }
    }
    // The holes in a large pad take its copper: spokes there leave no way for the heat.
    let large: Vec<String> = node.all("pad").filter(|n| n.arg(2) == "smd").map(|n| n.arg(1).to_string()).collect();
    for pad in node.items_mut().iter_mut().filter(|n| n.is("pad") && n.arg(2) == "thru_hole") {
        if !pad.arg(1).is_empty() && large.iter().any(|l| l == pad.arg(1)) {
            pad.set(sexpr::make("(zone_connect 2)"));
        }
    }
    let name = easyeda::clean(&a.text("name").unwrap_or_else(|| from.split_once(':').map_or(from.as_str(), |x| x.1).to_string()));
    if let Some(height) = a.number("height") {
        let body = outline_of(&node, &from)?;
        let shape = foot::Foot { name: from.clone(), about: String::new(), tags: String::new(), pads: foot::read(&node), body, thermal: None, model: None };
        let dir = project.dir.join("3d");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        model::make(&shape, model::guess(&shape), height, &dir.join(format!("{name}.step")))?;
        node.set(sexpr::make(&format!("(model {} (offset (xyz 0 0 0)) (scale (xyz 1 1 1)) (rotate (xyz 0 0 0)))", sexpr::quote(&format!("${{KIPRJMOD}}/3d/{name}.step")))));
    }
    Ok(json!({ "footprint": library::put_footprint(&project.dir, &name, node)?, "holes_changed": changed }))
}

/// The outline of a footprint on the layer of the assembly drawing.
fn outline_of(node: &sexpr::Node, name: &str) -> Res<geo::Rect> {
    let lines = node.items().iter().filter(|n| n.value("layer") == "F.Fab" && matches!(n.head(), "fp_line" | "fp_rect"));
    let ends = lines.flat_map(|n| ["start", "end"].map(|e| n.get(e).map_or(p(0.0, 0.0), |q| p(q.num(1), q.num(2)))));
    let shapes = node.items().iter().filter(|n| n.is("fp_poly") && n.value("layer") == "F.Fab").filter_map(|n| n.get("pts"));
    let corners = shapes.flat_map(|n| n.all("xy").map(|q| p(q.num(1), q.num(2))).collect::<Vec<_>>());
    geo::Rect::around(ends.chain(corners)).ok_or(format!("{name} has no body on F.Fab"))
}

/// A new 3D body for parts that stand on the board already; tracks and places stay.
fn body_make(project: &Project, a: &Args) -> Res<Value> {
    let refs = a.texts("refs");
    let mut board = project.load("kicad_pcb")?;
    let find = |n: &sexpr::Node| n.is("footprint") && refs.iter().any(|r| r == n.property("Reference"));
    let found: Vec<&sexpr::Node> = board.items().iter().filter(|n| find(n)).collect();
    let first = found.first().ok_or(format!("the board has no part {}", refs.join(", ")))?;
    if found.len() != refs.len() {
        return Err(format!("the board has only {} of the {} parts", found.len(), refs.len()));
    }
    let id = first.arg(1).to_string();
    if found.iter().any(|n| n.arg(1) != id) {
        return Err("these parts do not have the same footprint".into());
    }
    if found.iter().any(|n| n.value("layer") != "F.Cu") {
        return Err("a part on the back: its pads are mirrored; not possible yet".into());
    }
    let own = id.split_once(':').map_or(id.as_str(), |x| x.1).to_string();
    // The board keeps the angle of a pad with the angle of its part in it.
    let turn = first.at().2;
    let mut pads = foot::read(first);
    pads.iter_mut().for_each(|q| q.angle = (q.angle - turn).rem_euclid(360.0));
    let shape = foot::Foot { name: own.clone(), about: String::new(), tags: String::new(), pads, body: outline_of(first, &id)?, thermal: None, model: None };
    let kind = a.text("kind").unwrap_or_else(|| model::guess(&shape).to_string());
    let name = easyeda::clean(&a.text("name").unwrap_or(own.clone()));
    let dir = project.dir.join("3d");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    model::make(&shape, &kind, a.number("height").unwrap_or(0.0), &dir.join(format!("{name}.step")))?;
    let line = sexpr::make(&format!("(model {} (offset (xyz 0 0 0)) (scale (xyz 1 1 1)) (rotate (xyz 0 0 0)))", sexpr::quote(&format!("${{KIPRJMOD}}/3d/{name}.step"))));
    let mut set = 0;
    for n in board.items_mut().iter_mut().filter(|n| find(n)) {
        while n.get("model").is_some() {
            n.remove("model");
        }
        n.set(line.clone());
        set += 1;
    }
    project.save("kicad_pcb", &board)?;
    if id.starts_with("parts:") {
        let mut node = library::footprint_in(&project.dir, &own)?;
        node.remove("model");
        node.set(line);
        library::put_footprint(&project.dir, &own, node)?;
    }
    Ok(json!({ "body": format!("3d/{name}.step"), "kind": kind, "parts": set }))
}

fn footprint_make(project: &Project, a: &Args) -> Res<Value> {
    let name = easyeda::clean(&a.need("name"));
    let mut made = foot::from_numbers(&name, &a.0["numbers"])?;
    if let Some(about) = a.text("about") {
        made.about = about;
    }
    let mut out = json!({ "pads": parts::pads_json(&made.pads) });
    if let Some(height) = a.number("height") {
        let file = format!("{name}.step");
        let dir = project.dir.join("3d");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        model::make(&made, model::guess(&made), height, &dir.join(&file))?;
        made.model = Some(foot::Model { file, offset: [0.0; 3], rotate: [0.0; 3] });
    }
    out["footprint"] = json!(library::put_footprint(&project.dir, &name, made.write()?)?);
    Ok(out)
}

/// A part of a shop brings its symbol, footprint, order number and datasheet with it.
fn sch_add(project: &Project, a: &Args) -> Res<Value> {
    let mut new = sch::Add {
        symbol: a.need("symbol"),
        reference: a.text("ref"),
        value: a.text("value"),
        footprint: a.text("footprint"),
        at: a.point("at"),
        angle: a.number("angle").unwrap_or(0.0),
        unit: a.number("unit").unwrap_or(1.0) as u32,
    };
    let order = a.text("order").map(|o| parts::number(&o).map(|n| format!("C{n}"))).transpose()?;
    let Some(part) = a.text("part") else {
        if new.symbol.is_empty() {
            return Err("sch_add needs 'symbol' or 'part'".into());
        }
        let out = sch::add(project, &new)?;
        if let Some(order) = order {
            sch::set(project, out["ref"].as_str().unwrap_or(""), &Map::from_iter([("LCSC".into(), json!(order))]))?;
        }
        return Ok(out);
    };
    if order.is_some() {
        return Err("'part' brings its own order number; give 'order' only with 'symbol'".into());
    }
    let known = parts::records(project)[&part].clone();
    let record = if known.is_null() { parts::add(project, &part, &wish(a))? } else { known };
    let text = |v: &Value| v.as_str().unwrap_or("").to_string();
    if new.symbol.is_empty() {
        new.symbol = text(&record["symbol"]["id"]);
    }
    new.footprint = new.footprint.or(Some(text(&record["footprint"]["id"])));
    // A part that came in before can still have a symbol that lacks pins.
    let footprint = text(&json!(new.footprint));
    let symbol = library::symbol(&new.symbol)?;
    parts::without_pin(&new.symbol, &symbol, &library::footprint(&footprint)?)?;
    let pins = library::pins(&symbol, 1);
    if parts::reversed(&footprint, pins.iter().map(|q| (q.number.as_str(), q.name.as_str()))) {
        return Err(format!("{} has not the cathode (or plus) on pin 1, as {footprint} has it on pad 1; run part_add with {part} again", new.symbol));
    }
    new.value = new.value.or(Some(text(&record["mpn"])));
    let mut out = sch::add(project, &new)?;
    let mut fields = Map::new();
    for (name, value) in [("Datasheet", &record["datasheet"]), ("MPN", &record["mpn"]), ("Manufacturer", &record["manufacturer"]), ("LCSC", &record["part"])] {
        if !text(value).is_empty() {
            fields.insert(name.into(), json!(text(value)));
        }
    }
    sch::set(project, &text(&out["ref"]), &fields)?;
    out["part"] = record["part"].clone();
    out["checked"] = record["checked"].clone();
    Ok(out)
}

fn call(name: &str, input: Value) -> Res<Value> {
    let tool = TOOLS.iter().find(|t| t.name == name).ok_or(format!("there is no call '{name}'; see: kicad-agent tools"))?;
    let a = Args::new(tool, input)?;
    if !tool.project {
        let limit = a.number("limit").unwrap_or(10.0) as usize;
        return match name {
            "part_search" => parts::search(&a.need("query"), limit, a.flag("basic")),
            "part_show" => parts::show(&a.need("part")),
            "sheet_read" => sheet::read(&a.need("source"), a.text("find").as_deref(), a.text("pages").as_deref(), a.number("around").unwrap_or(2.0).clamp(0.0, 40.0) as usize),
            "parts_update" => parts::update(),
            "footprint_families" => Ok(json!(foot::FAMILIES)),
            "pair_impedance" => {
            let get = |name: &str, default: f64| a.number(name).unwrap_or(default);
            let s = field::Section { width: get("width", 0.0), gap: get("gap", 0.0), height: get("height", 0.0), copper: get("copper", 0.035), er: get("er", 4.4), mask: get("mask", 0.02), beside: a.number("beside") };
            return Ok(json!({ "ohm": (field::pair(&s)? * 10.0).round() / 10.0 }));
        }
        "symbol_search" => Ok(library::search_symbols(&a.need("query"), limit)?.into_iter().map(|(id, about)| json!({ "symbol": id, "about": about })).collect()),
            "footprint_search" => Ok(json!(library::search_footprints(&a.need("query"), limit)?)),
            "symbol_show" => {
                let s = library::symbol(&a.need("symbol"))?;
                let units: Vec<Value> = (1..=library::units(&s))
                    .map(|u| library::pins(&s, u).iter().map(|q| json!({ "pin": q.number, "name": q.name, "type": q.kind })).collect())
                    .collect();
                Ok(json!({ "about": s.property("Description"), "datasheet": s.property("Datasheet"), "footprint": s.property("Footprint"), "units": units }))
            }
            _ => {
                let made = Project::create(&a.need("dir"), &a.need("name"), a.text("paper").as_deref().unwrap_or("A4"))?;
                let files = ["kicad_pro", "kicad_sch", "kicad_pcb"].map(|k| made.file(k));
                Ok(json!({ "project": made.dir, "files": files }))
            }
        };
    }
    let mut project = Project::open(&a.need("project"))?;
    if let Some(sheet) = a.text("sheet") {
        project.choose(&sheet)?;
    }
    library::use_project(&project.dir);
    let at = a.point("at");
    let work = || match name {
        "sch_read" => sch::read(&project),
        "part_add" => parts::add(&project, &a.need("part"), &wish(&a)),
        "part_check" => parts::check(&project, &a.need("part"), a.0.get("pins").and_then(Value::as_array).map(Vec::as_slice), a.0.get("numbers"), &a.need("page")),
        "symbol_make" => {
            let pins = symbol::from_json(a.0["pins"].as_array().map_or(&[], Vec::as_slice))?;
            let letter = a.text("letter");
            let about = symbol::About {
                name: &a.need("name"),
                letter: letter.as_deref().unwrap_or("U"),
                about: &a.need("about"),
                datasheet: &a.need("datasheet"),
                footprint: "",
            };
            Ok(json!({ "symbol": library::put_symbol(&project.dir, symbol::write(&about, &pins)?)?, "pins": pins.len() }))
        }
        "footprint_make" => footprint_make(&project, &a),
        "body_make" => body_make(&project, &a),
        "footprint_copy" => footprint_copy(&project, &a),
        "sch_sheet" => sch::sheet(&project, &a.need("name"), a.text("paper").as_deref().unwrap_or("A4")),
        "sch_add" => sch_add(&project, &a),
        "sch_connect" => sch::connect(&project, &a.texts("pins"), a.text("net").as_deref(), a.text("style").as_deref().unwrap_or("auto")),
        "sch_power" => sch::power(&project, &a.need("net"), &a.texts("pins"), a.flag("source")),
        "sch_source" => sch::source(&project, &a.need("net")),
        "sch_no_connect" => sch::no_connect(&project, &a.texts("pins")),
        "sch_set" => sch::set(&project, &a.need("ref"), a.0["fields"].as_object().unwrap_or(&Map::new())),
        "sch_remove" => sch::remove(&project, &a.need("ref")),
        "sch_check" => check::erc(&project),
        "pcb_sync" => pcb::sync(&project),
        "pcb_read" => pcb::read(&project),
        "pcb_outline" => pcb::outline(
            &project,
            at.unwrap_or(p(100.0, 100.0)),
            a.number("width").unwrap_or(0.0),
            a.number("height").unwrap_or(0.0),
            a.number("radius").unwrap_or(0.0),
        ),
        "pcb_place" => pcb::place(&project, &a.need("ref"), at.unwrap_or(p(0.0, 0.0)), a.number("angle").unwrap_or(0.0), a.flag("over_edge")),
        "pcb_hole" => pcb::hole(&project, at.unwrap_or(p(0.0, 0.0)), a.text("size").as_deref().unwrap_or("M3")),
        "pcb_text" => pcb::text(&project, &a.need("text"), at.unwrap_or(p(0.0, 0.0)), a.number("size").unwrap_or(1.0), a.flag("back")),
        "pcb_logo" => pcb::logo(&project, &a.need("file"), at.unwrap_or(p(0.0, 0.0)), a.number("width").unwrap_or(0.0), a.flag("back")),
        "pcb_area" => pcb::area(&project, &a.need("net"), a.text("layer").as_deref().unwrap_or("B.Cu"), a.number("clearance").unwrap_or(0.3), &a.points("points"), a.flag("spokes")),
        "pcb_route" => pcb::route(&project, &a.texts("nets"), a.number("width"), a.points("within")),
        "pcb_copper" => pcb::copper(&project, &a.texts("nets")),
        "pcb_join" => pcb::join(&project, &a.need("net")),
        "pcb_layers" => pcb::layers(&project, &a.texts("inner")),
        "pcb_pair" => {
            let layer = a.text("layer");
            let wish = pcb::PairWish { tails: [a.points("tail1"), a.points("tail2")], layer: layer.as_deref().unwrap_or("F.Cu"), width: a.number("width").unwrap_or(0.2), gap: a.number("gap").unwrap_or(0.15), equal: a.number("equal").unwrap_or(0.1) };
            pcb::pair(&project, &a.texts("nets"), &a.points("points"), &wish)
        }
        "pcb_track" => pcb::track(&project, &a.need("net"), a.text("layer").as_deref().unwrap_or("B.Cu"), a.number("width").unwrap_or(0.5), &a.points("points")),
        "pcb_solid" => pcb::solid(&project, &a.texts("pads")),
        "pcb_stitch" => pcb::stitch(&project, &a.need("net"), a.number("pitch").unwrap_or(5.0)),
        "pcb_widen" => pcb::widen(&project, &a.texts("nets"), a.number("width").unwrap_or(0.5)),
        "pcb_rules" => pcb::rules(&project, &["clearance", "width", "via", "drill"].map(|n| (n, a.number(n)))),
        "pcb_unroute" => pcb::unroute(&project, &a.texts("nets")),
        "check" => check::check(&project),
        "export" => check::export(&project),
        "pictures" => check::pictures(&project),
        "undo" => project.undo(),
        other => Err(format!("'{other}' is not built")),
    };
    if tool.changes { project.change(name, a.flag("dry_run"), work) } else { work() }
}

/// Prints a line. A reader that has enough, such as `head`, closes the pipe: that is no fault.
fn say(line: impl std::fmt::Display) {
    if writeln!(std::io::stdout(), "{line}").is_err() {
        std::process::exit(0);
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("--version" | "-V") => {
            say(format!("kicad-agent {}", env!("CARGO_PKG_VERSION")));
            return;
        }
        None | Some("help" | "--help" | "-h") => {
            say(format!("kicad-agent {}: KiCad 10 for agents\n\n  kicad-agent tools            all calls with their fields, as JSON\n  kicad-agent NAME '{{...}}'     run one call\n  kicad-agent NAME -           the same, JSON from standard input\n  kicad-agent self-update      install the newest release; --check only looks for one\n", env!("CARGO_PKG_VERSION")));
            for t in TOOLS {
                say(format!("  {:<17} {}", t.name, t.about));
            }
            return;
        }
        Some("self-update") => match args.get(1).map(String::as_str) {
            None => update::update(false),
            Some("--check") => update::update(true),
            Some(_) => Err("self-update takes only --check".into()),
        },
        Some("tools") => Ok(TOOLS.iter().map(schema).collect()),
        Some(name) => {
            let mut text = args.get(1).cloned().unwrap_or_else(|| "{}".into());
            if text == "-" {
                text.clear();
                if let Err(e) = std::io::stdin().read_to_string(&mut text) {
                    text = e.to_string();
                }
            }
            serde_json::from_str(&text).map_err(|e| format!("the input is not JSON: {e}")).and_then(|v| call(name, v))
        }
    };
    let (out, code) = match result {
        Ok(v) => (json!({ "ok": true, "result": v }), 0),
        Err(e) => (json!({ "ok": false, "error": e }), 1),
    };
    say(out);
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrong_input_is_refused_before_anything_runs() {
        let bad = |name, v| call(name, v).unwrap_err();
        assert!(bad("nothing", json!({})).contains("no call"));
        assert!(bad("sch_remove", json!({ "project": "x" })).contains("needs 'ref'"));
        assert!(bad("sch_add", json!({ "project": "x", "symbol": 3 })).contains("wrong kind"));
        assert!(bad("sch_read", json!({ "project": "x", "color": "red" })).contains("no field"));
    }

    #[test]
    fn sch_add_takes_an_order_number_and_refuses_a_symbol_without_pins() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/test-sch-add");
        std::fs::create_dir_all(dir.join("parts.pretty")).unwrap();
        std::fs::write(dir.join("t.kicad_pro"), "{}").unwrap();
        std::fs::write(dir.join("t.kicad_sch"), "(kicad_sch (version 20260306) (uuid \"0\") (lib_symbols))").unwrap();
        let symbol = symbol::write(&symbol::About { name: "E", letter: "U", about: "", datasheet: "", footprint: "" }, &[]).unwrap();
        library::put_symbol(&dir, symbol).unwrap();
        let foot = sexpr::parse("(footprint \"f\" (pad \"1\" smd rect (at 0 0) (size 1 1) (layers \"F.Cu\")))").unwrap();
        library::put_footprint(&dir, "f", foot).unwrap();
        let add = |order: &str| call("sch_add", json!({ "project": dir, "symbol": "parts:E", "footprint": "parts:f", "order": order })).unwrap_err();
        let e = add("C1");
        assert!(e.contains("no pins"), "{e}");
        assert!(add("R5").contains("LCSC number"));
    }
}

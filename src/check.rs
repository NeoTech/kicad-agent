//! The checks and exports of KiCad.

use std::collections::BTreeMap;
use crate::project::Project;
use crate::sexpr::Node;
use crate::{Res, kicad, pcb};
use serde_json::{Value, json};
use std::io::Write;

fn finding(v: &Value) -> Value {
    let items: Vec<Value> = v["items"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|i| json!({ "what": i["description"], "at": [i["pos"]["x"], i["pos"]["y"]] }))
        .collect();
    json!({ "severity": v["severity"], "type": v["type"], "text": v["description"], "items": items })
}

fn report(findings: Vec<Value>) -> Value {
    let count = |s: &str| findings.iter().filter(|f| f["severity"] == s).count();
    json!({ "errors": count("error"), "warnings": count("warning"), "findings": findings })
}

fn json_of(text: &str) -> Res<Value> {
    serde_json::from_str(text).map_err(|e| format!("the report of KiCad cannot be read: {e}"))
}

pub fn erc(project: &Project) -> Res<Value> {
    let file = project.file("kicad_sch");
    let args = ["sch", "erc", "--format", "json", "--units", "mm", "--severity-all", &file];
    let v = json_of(&kicad::run_to_text(&project.dir, "erc.json", &args)?)?;
    let list = v["sheets"].as_array().ok_or("the report of KiCad has no sheets")?;
    Ok(report(list.iter().flat_map(|s| s["violations"].as_array().into_iter().flatten()).map(finding).collect()))
}

/// Fills the copper areas in the file, then checks.
pub fn drc(project: &Project) -> Res<Value> {
    let file = project.file("kicad_pcb");
    let args = [
        "pcb", "drc", "--format", "json", "--units", "mm", "--schematic-parity", "--all-track-errors", "--severity-all",
        "--refill-zones", "--save-board", &file,
    ];
    let v = json_of(&kicad::run_to_text(&project.dir, "drc.json", &args)?)?;
    let mut all = Vec::new();
    for part in ["violations", "unconnected_items", "schematic_parity"] {
        all.extend(v[part].as_array().ok_or(format!("the report of KiCad has no {part}"))?.iter().map(finding));
    }
    Ok(report(all))
}

pub fn check(project: &Project) -> Res<Value> {
    let (erc, drc) = (erc(project)?, drc(project)?);
    let other = pcb::nets_match(project)?;
    let parts = project.load("kicad_pcb")?.all("footprint").count();
    // An empty board has no errors, but it is not good.
    let clean = erc["errors"] == 0 && drc["errors"] == 0 && other.is_empty() && parts > 0;
    Ok(json!({ "clean": clean, "schematic": erc, "board": drc, "board_differs_at": other, "look_at_the_datasheet": crate::parts::unchecked(project) }))
}

/// Gerbers, drill files, part list and places in `fab/`, with a zip for the board maker.
pub fn export(project: &Project) -> Res<Value> {
    let result = check(project)?;
    if result["clean"] != true {
        return Err(format!("not exported, the check is not clean: {result}"));
    }
    let io = |e: std::io::Error| e.to_string();
    let (board, sheet) = (project.file("kicad_pcb"), project.file("kicad_sch"));
    let gerbers = project.dir.join("fab/gerbers");
    if gerbers.exists() {
        std::fs::remove_dir_all(&gerbers).map_err(io)?;
    }
    std::fs::create_dir_all(&gerbers).map_err(io)?;
    let four = project.load("kicad_pcb")?.get("layers").is_some_and(|l| l.items().iter().any(|n| n.arg(1) == "In1.Cu"));
    let layers = format!("F.Cu,{}B.Cu,F.Paste,B.Paste,F.SilkS,B.SilkS,F.Mask,B.Mask,Edge.Cuts", if four { "In1.Cu,In2.Cu," } else { "" });
    let run = |args: &[&str]| kicad::run(&project.dir, args);
    run(&["pcb", "export", "gerbers", "--layers", &layers, "-o", "fab/gerbers/", &board])?;
    run(&["pcb", "export", "drill", "--excellon-separate-th", "-o", "fab/gerbers/", &board])?;
    run(&["pcb", "export", "pos", "--format", "csv", "--units", "mm", "-o", "fab/places.csv", &board])?;
    run(&["sch", "export", "bom", "-o", "fab/parts.csv", &sheet])?;
    let mut names: Vec<_> = std::fs::read_dir(&gerbers).map_err(io)?.flatten().map(|f| f.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    let inner: &[&str] = if four { &["In1_Cu", "In2_Cu"] } else { &[] };
    for need in ["F_Cu", "B_Cu", "F_Mask", "B_Mask", "Edge_Cuts", ".drl"].iter().chain(inner) {
        if !names.iter().any(|n| n.contains(need)) {
            return Err(format!("the export has no {need} file"));
        }
    }
    let zip_name = format!("fab/{}-gerbers.zip", project.name);
    let mut zip = zip::ZipWriter::new(std::fs::File::create(project.dir.join(&zip_name)).map_err(io)?);
    for name in &names {
        zip.start_file(name.as_str(), zip::write::SimpleFileOptions::default()).map_err(|e| e.to_string())?;
        zip.write_all(&std::fs::read(gerbers.join(name)).map_err(io)?).map_err(io)?;
    }
    zip.finish().map_err(|e| e.to_string())?;
    let missing = jlcpcb(project)?;
    Ok(json!({
        "zip": zip_name, "gerbers": names, "places": "fab/places.csv", "parts": "fab/parts.csv",
        "jlcpcb": ["fab/jlcpcb-parts.csv", "fab/jlcpcb-places.csv"], "without_order_number": missing,
        "look_at_the_datasheet": crate::parts::unchecked(project),
        "note": "look at the turn of each part in the preview of the shop before you order"
    }))
}

pub fn pictures(project: &Project) -> Res<Value> {
    std::fs::create_dir_all(project.dir.join("pictures")).map_err(|e| e.to_string())?;
    let (board, sheet) = (project.file("kicad_pcb"), project.file("kicad_sch"));
    let mut out = vec!["pictures/schematic.pdf", "pictures/schematic-svg/"];
    kicad::run(&project.dir, &["sch", "export", "pdf", "-o", out[0], &sheet])?;
    kicad::run(&project.dir, &["sch", "export", "svg", "-o", out[1], &sheet])?;
    let layout = project.load("kicad_pcb")?;
    let mut without_body = Vec::new();
    if layout.all("footprint").next().is_some_and(|f: &Node| !f.items().is_empty()) {
        for name in own_bodies(&layout) {
            if crate::model::official(&name).is_err() {
                without_body.push(name);
            }
        }
        for (side, file) in [("top", "pictures/top.png"), ("bottom", "pictures/bottom.png")] {
            kicad::run(&project.dir, &["pcb", "render", "--side", side, "--quality", "high", "-w", "1600", "--height", "1200", "-o", file, &board])?;
            out.push(file);
        }
    }
    Ok(json!({ "files": out, "without_body": without_body }))
}

/// The bodies of the board that come with KiCad, each one time.
fn own_bodies(board: &Node) -> std::collections::BTreeSet<String> {
    let models = board.all("footprint").flat_map(|f| f.all("model"));
    models.map(|m| m.arg(1).to_string()).filter(|m| m.starts_with("${KICAD10_3DMODEL_DIR}/")).collect()
}

/// The two files that JLCPCB wants for assembly. Gives the parts that have no order number.
fn jlcpcb(project: &Project) -> Res<Vec<String>> {
    let sheets = project.each_sheet()?.iter().map(|q| q.load("kicad_sch")).collect::<Res<Vec<Node>>>()?;
    let board = project.load("kicad_pcb")?;
    let field = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
    let mut groups: BTreeMap<(String, String, String), Vec<String>> = BTreeMap::new();
    let mut places = String::from("Designator,Mid X,Mid Y,Layer,Rotation\n");
    let mut missing = Vec::new();
    for f in board.all("footprint") {
        let reference = f.property("Reference");
        let Some(part) = sheets.iter().flat_map(|q| q.all("symbol")).find(|s| s.property("Reference") == reference) else { continue };
        if part.value("in_bom") == "no" || part.value("dnp") == "yes" {
            continue;
        }
        let number = part.property("LCSC");
        if number.is_empty() {
            missing.push(reference.to_string());
            continue;
        }
        let package = f.arg(1).rsplit(':').next().unwrap_or("").to_string();
        groups.entry((number.into(), part.property("Value").into(), package)).or_default().push(reference.into());
        let (x, y, angle) = f.at();
        let side = if f.value("layer") == "B.Cu" { "bottom" } else { "top" };
        places += &format!("{},{:.3}mm,{:.3}mm,{side},{}\n", field(reference), x, -y, angle.rem_euclid(360.0));
    }
    let mut parts = String::from("Comment,Designator,Footprint,LCSC Part #\n");
    for ((number, value, package), mut refs) in groups {
        refs.sort();
        parts += &format!("{},{},{},{number}\n", field(&value), field(&refs.join(",")), field(&package));
    }
    for (name, text) in [("jlcpcb-parts.csv", parts), ("jlcpcb-places.csv", places)] {
        std::fs::write(project.dir.join("fab").join(name), text).map_err(|e| e.to_string())?;
    }
    Ok(missing)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bodies_of_kicad_are_listed_once_and_own_ones_are_not() {
        let part = |path: &str| format!("(footprint \"x\" (model \"{path}\"))");
        let (own, kicad) = ("${KIPRJMOD}/parts.3dshapes/a.step", "${KICAD10_3DMODEL_DIR}/Lib.3dshapes/b.step");
        let board = crate::sexpr::parse(&format!("(kicad_pcb {} {} {})", part(kicad), part(own), part(kicad))).unwrap();
        assert_eq!(own_bodies(&board).into_iter().collect::<Vec<_>>(), [kicad]);
    }
}

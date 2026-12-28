//! Runs `kicad-cli` of KiCad 10: the one on this machine or in this container, else the one in the Docker image.

use crate::Res;
use crate::sexpr::{Node, parse};
use std::path::Path;
use std::process::Command;

const IMAGE: &str = "kicad/kicad:10.0.9";

fn image() -> String {
    std::env::var("KICAD_AGENT_IMAGE").unwrap_or_else(|_| IMAGE.into())
}

/// Is there a `kicad-cli` of KiCad 10 in the PATH? So it is in the container of KiCad.
fn in_path() -> bool {
    static FOUND: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FOUND.get_or_init(|| Command::new("kicad-cli").arg("version").output().is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim().starts_with("10.")))
}

/// Takes the libraries out of the image into `to`. Needed once on a machine that has only Docker.
pub fn libraries(to: &Path) -> Res<()> {
    let part = to.with_extension("part");
    let _ = std::fs::remove_dir_all(&part);
    std::fs::create_dir_all(&part).map_err(|e| format!("{}: {e}", part.display()))?;
    let mut c = Command::new("docker");
    c.args(["run", "--rm", "--network", "none"]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::metadata(&part).map_err(|e| e.to_string())?;
        c.arg("--user").arg(format!("{}:{}", m.uid(), m.gid()));
    }
    c.arg("-v").arg(format!("{}:/out", part.display()));
    c.args([image().as_str(), "sh", "-c", "cd /usr/share/kicad && cp -r symbols footprints template /out/"]);
    let out = c.output().map_err(|e| format!("no KiCad 10 and no Docker here: {e}"))?;
    if !out.status.success() {
        return Err(format!("the libraries did not come out of the image: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    std::fs::rename(&part, to).map_err(|e| format!("{}: {e}", to.display()))
}

/// The program to call. `KICAD_CLI` names a local one; without it KiCad 10 on Windows or in the PATH is used, else Docker.
fn command(dir: &Path) -> Res<Command> {
    if let Some(path) = std::env::var_os("KICAD_CLI") {
        let mut c = Command::new(path);
        c.current_dir(dir);
        return Ok(c);
    }
    let windows = Path::new(r"C:\Program Files\KiCad\10.0\bin\kicad-cli.exe");
    if windows.is_file() {
        let mut c = Command::new(windows);
        c.current_dir(dir);
        return Ok(c);
    }
    // KiCad knows its libraries only through the tables in its settings folder.
    let (config, models) = (crate::model::cache()?.join("config"), crate::model::cache()?.join("3dmodels"));
    std::fs::create_dir_all(config.join("10.0")).and_then(|()| std::fs::create_dir_all(&models)).map_err(|e| e.to_string())?;
    for table in ["sym-lib-table", "fp-lib-table"] {
        let to = config.join("10.0").join(table);
        if !to.is_file() {
            std::fs::copy(crate::library::share()?.join("template").join(table), &to).map_err(|e| format!("{table}: {e}"))?;
        }
    }
    if in_path() {
        let mut c = Command::new("kicad-cli");
        c.current_dir(dir).env("KICAD_CONFIG_HOME", &config).env("KICAD10_3DMODEL_DIR", &models);
        return Ok(c);
    }
    let mut c = Command::new("docker");
    c.args(["run", "--rm", "--network", "none", "-e", "HOME=/tmp"]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::metadata(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        c.arg("--user").arg(format!("{}:{}", m.uid(), m.gid()));
    }
    // The project keeps its own path in the box, so that the reports name real files.
    c.arg("-v").arg(format!("{0}:{0}", dir.display()));
    c.arg("-w").arg(dir);
    c.args(["-e", "KICAD_CONFIG_HOME=/config", "-e", "KICAD10_3DMODEL_DIR=/models"]);
    c.arg("-v").arg(format!("{}:/config", config.display()));
    c.arg("-v").arg(format!("{}:/models:ro", models.display()));
    c.args([image().as_str(), "kicad-cli"]);
    Ok(c)
}

/// Runs one command in the project folder. File names are relative to it.
pub fn run(dir: &Path, args: &[&str]) -> Res<String> {
    let out = command(dir)?.args(args).output().map_err(|e| format!("cannot start kicad-cli: {e}"))?;
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    if out.status.success() {
        Ok(text)
    } else {
        Err(format!("kicad-cli {} failed ({}): {}", args.join(" "), out.status, text.trim()))
    }
}

/// Runs a command that writes one file, and gives back the text of that file.
pub fn run_to_text(dir: &Path, name: &str, args: &[&str]) -> Res<String> {
    let work = dir.join(".kicad-agent");
    std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
    let file = work.join(name);
    let _ = std::fs::remove_file(&file);
    let target = format!(".kicad-agent/{name}");
    let mut all = args.to_vec();
    let input = all.pop().unwrap_or("");
    all.extend(["-o", &target, input]);
    let said = run(dir, &all)?;
    std::fs::read_to_string(&file).map_err(|_| format!("kicad-cli wrote no result: {}", said.trim()))
}

pub fn netlist(dir: &Path, schematic: &str) -> Res<Node> {
    parse(&run_to_text(dir, "netlist.net", &["sch", "export", "netlist", "--format", "kicadsexpr", schematic])?)
}

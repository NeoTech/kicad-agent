//! One KiCad project: its files, the undo history, and the guard against a KiCad that has it open.

use crate::Res;
use crate::sexpr::{Node, parse};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub struct Project {
    pub dir: PathBuf,
    pub name: String,
    /// The subsheet that the calls work on; none is the first sheet.
    pub sheet: Option<String>,
}

const KINDS: [&str; 3] = ["kicad_pro", "kicad_sch", "kicad_pcb"];

/// The part library of the project goes along with `undo`.
const MORE: [&str; 6] = ["parts.json", "parts.kicad_sym", "sym-lib-table", "fp-lib-table", "parts.pretty", "3d"];

fn copy(from: &Path, to: &Path) -> Res<()> {
    if from.is_dir() {
        io(to, std::fs::create_dir_all(to))?;
        for e in io(from, std::fs::read_dir(from))?.flatten() {
            copy(&e.path(), &to.join(e.file_name()))?;
        }
    } else if from.is_file() {
        // The history shares the data: files here are always replaced whole, never written into.
        if std::fs::hard_link(from, to).is_err() {
            io(from, std::fs::copy(from, to))?;
        }
    }
    Ok(())
}

fn io<T>(path: &Path, r: std::io::Result<T>) -> Res<T> {
    r.map_err(|e| format!("{}: {e}", path.display()))
}

/// Writes beside the file first, so that a stop in the middle leaves the old file whole.
fn write(path: &Path, text: &str) -> Res<()> {
    let new = path.with_extension("tmp-kicad-agent");
    io(&new, std::fs::write(&new, text))?;
    io(path, std::fs::rename(&new, path))
}

impl Project {
    /// `path`: the folder of the project, or its `.kicad_pro` file.
    pub fn open(path: &str) -> Res<Project> {
        let path = PathBuf::from(path);
        let path = io(&path, path.canonicalize())?;
        if path.extension().is_some_and(|e| e == "kicad_pro") {
            let dir = path.parent().ok_or("no folder")?.to_path_buf();
            let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            return Ok(Project { dir, name, sheet: None });
        }
        let mut names: Vec<String> = io(&path, std::fs::read_dir(&path))?
            .flatten()
            .filter_map(|f| f.file_name().to_string_lossy().strip_suffix(".kicad_pro").map(String::from))
            .collect();
        match names.len() {
            1 => Ok(Project { dir: path, name: names.remove(0), sheet: None }),
            0 => Err(format!("{} has no .kicad_pro file; make one with project_new", path.display())),
            _ => Err(format!("{} has more than one project: {}; name the .kicad_pro file", path.display(), names.join(", "))),
        }
    }

    pub fn create(dir: &str, name: &str, paper: &str) -> Res<Project> {
        let good = |c: char| c.is_ascii_alphanumeric() || "-_".contains(c);
        if !["A4", "A3", "A2"].contains(&paper) {
            return Err("paper: A4, A3 or A2".into());
        }
        if name.is_empty() || !name.chars().all(good) {
            return Err("name: use letters, digits, '-' and '_' only".into());
        }
        let dir = PathBuf::from(dir);
        io(&dir, std::fs::create_dir_all(&dir))?;
        let dir = io(&dir, dir.canonicalize())?;
        let project = Project { dir, name: name.into(), sheet: None };
        if KINDS.iter().any(|k| project.path(k).exists()) {
            return Err(format!("the project {name} is there already in {}", project.dir.display()));
        }
        write(&project.path("kicad_pro"), include_str!("new.kicad_pro").replace("@NAME@", name).as_str())?;
        project.save("kicad_sch", &crate::sch::empty(paper))?;
        project.save("kicad_pcb", &crate::pcb::empty())?;
        Ok(project)
    }

    pub fn file(&self, kind: &str) -> String {
        format!("{}.{kind}", self.name)
    }

    pub fn path(&self, kind: &str) -> PathBuf {
        self.dir.join(self.file(kind))
    }

    /// The file that a change works on: for a schematic the chosen sheet.
    fn here(&self, kind: &str) -> PathBuf {
        match &self.sheet {
            Some(sheet) if kind == "kicad_sch" => self.dir.join(format!("{sheet}.{kind}")),
            _ => self.path(kind),
        }
    }

    /// The same project with another sheet chosen.
    pub fn on(&self, sheet: Option<&str>) -> Project {
        Project { dir: self.dir.clone(), name: self.name.clone(), sheet: sheet.map(String::from) }
    }

    /// Names and ids of the subsheets. They stand on the first sheet, one level deep.
    pub fn sheets(&self) -> Res<Vec<(String, String)>> {
        let root = self.on(None).load("kicad_sch")?;
        Ok(root.all("sheet").filter_map(|s| Some((s.property("Sheetfile").strip_suffix(".kicad_sch")?.to_string(), s.value("uuid").to_string()))).collect())
    }

    /// The project once for each sheet, the first sheet first.
    pub fn each_sheet(&self) -> Res<Vec<Project>> {
        Ok(std::iter::once(self.on(None)).chain(self.sheets()?.iter().map(|s| self.on(Some(&s.0)))).collect())
    }

    /// Works on this subsheet from now on.
    pub fn choose(&mut self, sheet: &str) -> Res<()> {
        let known: Vec<String> = self.sheets()?.into_iter().map(|s| s.0).collect();
        if !known.iter().any(|s| s == sheet) {
            return Err(format!("there is no sheet {sheet}; it has {known:?}. Make one with sch_sheet"));
        }
        self.sheet = Some(sheet.into());
        Ok(())
    }

    pub fn load(&self, kind: &str) -> Res<Node> {
        let path = self.here(kind);
        let node = parse(&io(&path, std::fs::read_to_string(&path))?).map_err(|e| format!("{}: {e}", path.display()))?;
        if !node.is(kind) {
            return Err(format!("{} is not a {kind} file", path.display()));
        }
        // A newer or older file has other fields. This program knows KiCad 10.
        let version: u32 = node.value("version").parse().unwrap_or(0);
        if !(20250901..=20260306).contains(&version) {
            return Err(format!("{} has the format {version}, not the one of KiCad 10; open and save it in KiCad 10 first", path.display()));
        }
        Ok(node)
    }

    pub fn save(&self, kind: &str, node: &Node) -> Res<()> {
        write(&self.here(kind), &node.write())
    }

    pub fn write_settings(&self, text: &str) -> Res<()> {
        write(&self.path("kicad_pro"), text)
    }
    pub fn settings(&self) -> Res<Value> {
        let path = self.path("kicad_pro");
        serde_json::from_str(&io(&path, std::fs::read_to_string(&path))?).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// KiCad writes `~NAME.lck` while it has a file open.
    fn refuse_when_open(&self) -> Res<()> {
        let sheets = self.sheets().unwrap_or_default().into_iter().map(|s| format!("{}.kicad_sch", s.0));
        for file in KINDS.map(|k| self.file(k)).into_iter().chain(sheets) {
            let lock = self.dir.join(format!("~{file}.lck"));
            if lock.exists() {
                return Err(format!(
                    "{} is open in KiCad (lock file {}); close it there first",
                    file,
                    lock.display()
                ));
            }
        }
        Ok(())
    }

    fn history(&self) -> Res<Vec<PathBuf>> {
        let dir = self.dir.join(".kicad-agent/history");
        io(&dir, std::fs::create_dir_all(&dir))?;
        let mut steps: Vec<PathBuf> = io(&dir, std::fs::read_dir(&dir))?.flatten().map(|e| e.path()).collect();
        steps.sort();
        Ok(steps)
    }

    fn restore(&self, step: &Path) -> Res<()> {
        let now = self.sheets().unwrap_or_default();
        for kind in KINDS {
            let saved = step.join(self.file(kind));
            if saved.is_file() {
                write(&self.path(kind), &io(&saved, std::fs::read_to_string(&saved))?)?;
            }
        }
        // Subsheets: the old ones come back, a new one goes.
        for (sheet, _) in now {
            if !step.join(format!("{sheet}.kicad_sch")).is_file() && !self.sheets()?.iter().any(|s| s.0 == sheet) {
                let file = self.dir.join(format!("{sheet}.kicad_sch"));
                io(&file, std::fs::remove_file(&file))?;
            }
        }
        for (sheet, _) in self.sheets()? {
            let name = format!("{sheet}.kicad_sch");
            let saved = step.join(&name);
            if saved.is_file() {
                write(&self.dir.join(&name), &io(&saved, std::fs::read_to_string(&saved))?)?;
            }
        }
        // Steps of an older version of this program say nothing about the part library.
        if step.join("more").is_dir() {
            for name in MORE {
                let (saved, here) = (step.join("more").join(name), self.dir.join(name));
                if here.is_dir() {
                    io(&here, std::fs::remove_dir_all(&here))?;
                } else if here.exists() {
                    io(&here, std::fs::remove_file(&here))?;
                }
                copy(&saved, &here)?;
            }
        }
        io(step, std::fs::remove_dir_all(step))
    }

    /// Runs one change. The old files are kept for `undo`. An error or a dry run brings them back at once.
    pub fn change(&self, what: &str, dry_run: bool, work: impl FnOnce() -> Res<Value>) -> Res<Value> {
        // Two calls at the same time would write over each other: the second one waits.
        io(&self.dir, std::fs::create_dir_all(self.dir.join(".kicad-agent")))?;
        let gate = self.dir.join(".kicad-agent/lock");
        let lock = io(&gate, std::fs::File::create(&gate))?;
        io(&gate, lock.lock())?;
        self.refuse_when_open()?;
        let next = self
            .history()?
            .last()
            .and_then(|l| l.file_name()?.to_string_lossy().split('-').next()?.parse::<u32>().ok())
            .unwrap_or(0)
            + 1;
        let step = self.dir.join(format!(".kicad-agent/history/{next:05}-{what}"));
        io(&step, std::fs::create_dir_all(&step))?;
        for kind in KINDS {
            let path = self.path(kind);
            if path.is_file() {
                io(&path, std::fs::copy(&path, step.join(self.file(kind))))?;
            }
        }
        for (sheet, _) in self.sheets()? {
            let name = format!("{sheet}.kicad_sch");
            let path = self.dir.join(&name);
            io(&path, std::fs::copy(&path, step.join(&name)))?;
        }
        io(&step, std::fs::create_dir_all(step.join("more")))?;
        for name in MORE {
            copy(&self.dir.join(name), &step.join("more").join(name))?;
        }
        match work() {
            Ok(mut value) => {
                if dry_run {
                    self.restore(&step)?;
                    value["dry_run"] = json!(true);
                }
                Ok(value)
            }
            Err(e) => {
                self.restore(&step)?;
                Err(format!("{e} (nothing changed)"))
            }
        }
    }

    pub fn undo(&self) -> Res<Value> {
        self.refuse_when_open()?;
        let last = self.history()?.pop().ok_or("nothing to undo")?;
        let what = last.file_name().unwrap_or_default().to_string_lossy().into_owned();
        self.restore(&last)?;
        Ok(json!({ "undone": what, "steps_left": self.history()?.len() }))
    }
}

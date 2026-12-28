//! `kicad-agent self-update`: puts the newest release in the place of this program.
//!
//! The new file is loaded beside this program, compared with the checksum of the release, and started once.
//! Only then it takes the place, in one step.

use crate::{Res, net};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Command;

const REPO: &str = env!("CARGO_PKG_REPOSITORY");
const HERE: &str = env!("CARGO_PKG_VERSION");

/// The file of a release for this machine, as `.github/workflows/release.yml` names it.
fn file_name() -> Res<&'static str> {
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Ok("kicad-agent-linux-x86_64")
    } else {
        Err("the releases have no program for this system; build it with cargo, see README.md".into())
    }
}

/// Only plain versions: a release has no other ones.
fn version(text: &str) -> Option<[u64; 3]> {
    text.split('.').map(|p| p.parse().ok()).collect::<Option<Vec<u64>>>()?.try_into().ok()
}

/// The version in the address to which `releases/latest` leads.
fn version_in(address: &str) -> Option<&str> {
    let (_, tag) = address.trim().rsplit_once("/releases/tag/v")?;
    version(tag).map(|_| tag)
}

fn sum_of<'a>(sums: &'a str, name: &str) -> Option<&'a str> {
    sums.lines().find_map(|line| {
        let (sum, file) = line.split_once(char::is_whitespace)?;
        (file.trim_start().trim_start_matches('*') == name).then_some(sum)
    })
}

fn sha256(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

/// A private folder beside the program, so that the last step is only a new name.
struct Folder(PathBuf);

impl Folder {
    fn beside(program: &Path) -> Res<Folder> {
        let parent = program.parent().ok_or("this program is in no folder")?;
        let path = parent.join(format!(".kicad-agent-update-{}", std::process::id()));
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut new = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut new, 0o700);
        new.create(&path).map_err(|e| format!("cannot write in {}: {e}", parent.display()))?;
        Ok(Folder(path))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Checks the new file and puts it in the place of `program`.
fn put(new: &Path, sum: &str, version: &str, program: &Path) -> Res<()> {
    let data = std::fs::read(new).map_err(|e| format!("cannot read the new program: {e}"))?;
    if !sha256(&data).eq_ignore_ascii_case(sum) {
        return Err("the checksum of the new program is wrong (nothing changed)".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(new, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    }
    let out = Command::new(new).arg("--version").output().map_err(|e| format!("the new program does not start here: {e} (nothing changed)"))?;
    if !out.status.success() || String::from_utf8_lossy(&out.stdout).trim() != format!("kicad-agent {version}") {
        return Err(format!("the new program does not say that it is {version} (nothing changed)"));
    }
    std::fs::rename(new, program).map_err(|e| format!("cannot replace {}: {e}", program.display()))
}

pub fn update(only_check: bool) -> Res<Value> {
    let address = net::leads_to(&format!("{REPO}/releases/latest"))?;
    let newest = version_in(&address).ok_or(format!("there is no release at {REPO}/releases yet"))?;
    if version(HERE) >= version(newest) {
        return Ok(json!({ "version": HERE, "newest": newest, "up_to_date": true }));
    }
    if only_check {
        return Ok(json!({ "version": HERE, "newest": newest, "up_to_date": false, "to_install": "kicad-agent self-update" }));
    }
    let name = file_name()?;
    // The file, not a link to it.
    let program = std::env::current_exe().and_then(|p| p.canonicalize()).map_err(|e| format!("cannot find this program: {e}"))?;
    let folder = Folder::beside(&program)?;
    let from = format!("{REPO}/releases/download/v{newest}");
    let (sums, new) = (folder.0.join("sums"), folder.0.join("new"));
    net::file(&format!("{from}/SHA256SUMS"), &sums)?;
    let sums = std::fs::read_to_string(&sums).map_err(|e| e.to_string())?;
    let sum = sum_of(&sums, name).ok_or(format!("the release has no checksum for {name}"))?;
    net::file(&format!("{from}/{name}"), &new)?;
    put(&new, sum, newest, &program)?;
    Ok(json!({ "version": newest, "before": HERE, "program": program }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_and_their_address() {
        assert!(version("0.10.0") > version("0.9.9"));
        for bad in ["", "1.0", "1.0.0.0", "1.0.0-rc1", "1.0.x"] {
            assert_eq!(version(bad), None, "{bad}");
        }
        assert!(version(HERE).is_some());
        let at = |end: &str| format!("https://github.com/o/r/releases{end}");
        assert_eq!(version_in(&at("/tag/v1.2.3")), Some("1.2.3"));
        assert_eq!(version_in(&at("")), None);
        assert_eq!(version_in(&at("/tag/v1.2.3/../x")), None);
    }

    #[test]
    fn checksums() {
        let sums = "aa  kicad-agent-linux-x86_64\nbb *other\n";
        assert_eq!(sum_of(sums, "kicad-agent-linux-x86_64"), Some("aa"));
        assert_eq!(sum_of(sums, "linux-x86_64"), None);
        assert_eq!(sha256(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    /// A program that is not the right one never takes the place of the old one.
    #[cfg(unix)]
    #[test]
    fn puts_only_the_right_program() {
        let dir = std::env::temp_dir().join(format!("kicad-agent-put-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let folder = Folder(dir);
        let (new, program) = (folder.0.join("new"), folder.0.join("kicad-agent"));
        let text = "#!/bin/sh\necho kicad-agent 9.8.7\n";
        // Another process writes it: a file that this one has open cannot be started.
        let write = |file: &Path, text: &str| Command::new("sh").args(["-c", "printf %s \"$1\" > \"$2\"", "sh", text]).arg(file).status().unwrap();
        write(&program, "old");
        write(&new, text);
        let sum = sha256(text.as_bytes());
        let now = || std::fs::read_to_string(&program).unwrap();
        assert!(put(&new, "00", "9.8.7", &program).is_err_and(|e| e.contains("checksum")));
        assert!(put(&new, &sum, "9.8.8", &program).is_err_and(|e| e.contains("9.8.8")));
        assert_eq!(now(), "old");
        put(&new, &sum, "9.8.7", &program).unwrap();
        assert_eq!(now(), text);
    }
}

//! The text of a datasheet, page by page: which page says what.

use crate::{Res, model, net, parts};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// The datasheet of a part, or a PDF of one's own; with its name in the cache.
fn place(source: &str) -> Res<PathBuf> {
    if source.to_lowercase().ends_with(".pdf") && !source.contains("://") {
        return Ok(source.into());
    }
    let dir = model::cache()?.join("sheets");
    let (name, url) = if source.contains("://") {
        let name: String = source.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
        (name.chars().rev().take(80).collect::<String>().chars().rev().collect(), source.to_string())
    } else {
        let info = parts::row(source)?;
        let url = info["datasheet"].as_str().filter(|u| u.contains("://")).ok_or(format!("{source} has no datasheet in the part list; give its address"))?;
        (info["part"].as_str().unwrap_or(source).to_string(), url.to_string())
    };
    let to = dir.join(format!("{name}.pdf"));
    if !to.is_file() {
        net::file(&url, &to)?;
    }
    if std::fs::read(&to).is_ok_and(|b| !b.starts_with(b"%PDF")) {
        std::fs::remove_file(&to).map_err(|e| e.to_string())?;
        return Err(format!("{source}: the address of the datasheet gives no PDF"));
    }
    Ok(to)
}

fn pages(pdf: &Path) -> Res<Vec<String>> {
    let text = pdf.with_extension("json");
    if let Some(old) = std::fs::read_to_string(&text).ok().and_then(|t| serde_json::from_str(&t).ok()) {
        return Ok(old);
    }
    let name = pdf.display().to_string();
    let from = pdf.to_path_buf();
    // The reader stops hard on some files: that must not end this program. It also needs a large stack.
    let read = std::thread::Builder::new().stack_size(256 << 20).spawn(move || pdf_extract::extract_text_by_pages(&from).map_err(|e| e.to_string()));
    let found = read.map_err(|e| e.to_string())?.join().map_err(|_| format!("{name}: its text cannot be read; look at the PDF"))??;
    let found: Vec<String> = found.iter().map(|p| p.lines().map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n")).collect();
    if found.iter().all(String::is_empty) {
        return Err(format!("{name} has pictures only; look at the PDF"));
    }
    std::fs::write(&text, json!(found).to_string()).map_err(|e| e.to_string())?;
    Ok(found)
}

/// `3-5,9` as page numbers.
fn numbers(list: &str, last: usize) -> Res<Vec<usize>> {
    let mut out = Vec::new();
    for piece in list.split(',').map(str::trim) {
        let (a, b) = piece.split_once('-').unwrap_or((piece, piece));
        let read = |s: &str| s.trim().parse::<usize>().map_err(|_| format!("pages: '{piece}' is no page; such as 3-5,9"));
        out.extend((read(a)?..=read(b)?).filter(|n| (1..=last).contains(n)));
    }
    Ok(out)
}

/// The lines with all the words of `find`, each with `around` lines beside it, joined where they touch.
fn hits(page: &str, find: &str, around: usize) -> Vec<String> {
    let words: Vec<String> = find.to_lowercase().split_whitespace().map(String::from).collect();
    let lines: Vec<&str> = page.lines().collect();
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        let l = l.to_lowercase();
        if words.iter().all(|w| l.contains(w)) {
            let (a, b) = (i.saturating_sub(around), (i + around + 1).min(lines.len()));
            match spans.last_mut() {
                Some(s) if s.1 >= a => s.1 = b,
                _ => spans.push((a, b)),
            }
        }
    }
    spans.into_iter().map(|(a, b)| lines[a..b].join("\n")).collect()
}

pub fn read(source: &str, find: Option<&str>, list: Option<&str>, around: usize) -> Res<Value> {
    let pdf = place(source)?;
    let all = pages(&pdf)?;
    let mut out = json!({ "file": pdf, "pages": all.len() });
    match (find, list) {
        (Some(find), _) => {
            let within = list.map(|l| numbers(l, all.len())).transpose()?;
            let found: Vec<Value> = all
                .iter()
                .enumerate()
                .filter(|(i, _)| within.as_ref().is_none_or(|w| w.contains(&(i + 1))))
                .map(|(i, p)| (i + 1, hits(p, find, around)))
                .filter(|(_, h)| !h.is_empty())
                .map(|(n, h)| json!({ "page": n, "lines": h }))
                .collect();
            out["found_on_pages"] = json!(found.len());
            out["found"] = json!(found.into_iter().take(12).collect::<Vec<_>>());
        }
        (None, Some(list)) => {
            let text: Vec<Value> = numbers(list, all.len())?.into_iter().take(8).map(|n| json!({ "page": n, "text": all[n - 1] })).collect();
            out["text"] = json!(text);
        }
        (None, None) => out["first_lines"] = json!(all.iter().enumerate().map(|(i, p)| format!("{}: {}", i + 1, p.lines().take(2).collect::<Vec<_>>().join(" / "))).collect::<Vec<_>>()),
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_and_lines() {
        assert_eq!(numbers("3-5, 9, 40", 10), Ok(vec![3, 4, 5, 9]));
        assert!(numbers("x", 10).is_err());
        let page = "one\nSupply Voltage VM\n8 to 55 V\nfour\nfive\nsix\nvm supply voltage";
        assert_eq!(hits(page, "voltage supply", 1), ["one\nSupply Voltage VM\n8 to 55 V", "six\nvm supply voltage"]);
        assert!(hits(page, "current", 1).is_empty());
    }
}

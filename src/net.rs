//! Reads from the web.

use crate::Res;
use serde_json::Value;
use std::path::Path;
use std::time::Duration;

const NAME: &str = "Mozilla/5.0 (compatible; kicad-agent)";
const LARGEST: u64 = 1 << 30;

fn agent(seconds: u64) -> ureq::Agent {
    ureq::Agent::config_builder().user_agent(NAME).timeout_global(Some(Duration::from_secs(seconds))).build().into()
}

/// The address without its query: a key can stand there.
fn plain(url: &str) -> &str {
    url.split('?').next().unwrap_or(url)
}

fn fault(url: &str, e: ureq::Error) -> String {
    match e {
        ureq::Error::StatusCode(code) => format!("{} answered {code}", plain(url)),
        // The text of other errors can hold the whole address.
        e => format!("{}: {}", plain(url), e.to_string().replace(url, plain(url))),
    }
}

pub fn json(url: &str) -> Res<Value> {
    let mut r = agent(30).get(url).call().map_err(|e| fault(url, e))?;
    r.body_mut().with_config().limit(64 << 20).read_json().map_err(|e| fault(url, e))
}

pub fn post(url: &str, headers: &[(&str, &str)], body: &Value) -> Res<Value> {
    let mut q = agent(30).post(url);
    for (k, v) in headers {
        q = q.header(*k, *v);
    }
    q.send_json(body).map_err(|e| fault(url, e))?.body_mut().read_json().map_err(|e| fault(url, e))
}

pub fn post_form(url: &str, fields: &[(&str, &str)]) -> Res<Value> {
    agent(30).post(url).send_form(fields.iter().copied()).map_err(|e| fault(url, e))?.body_mut().read_json().map_err(|e| fault(url, e))
}

/// Loads a file; the name appears only when it is whole.
pub fn file(url: &str, to: &Path) -> Res<()> {
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let mut r = agent(1200).get(url).call().map_err(|e| fault(url, e))?;
    let part = to.with_extension("part");
    let io = |e: std::io::Error| format!("{}: {e}", part.display());
    let mut out = std::fs::File::create(&part).map_err(io)?;
    std::io::copy(&mut r.body_mut().with_config().limit(LARGEST).reader(), &mut out).map_err(io)?;
    std::fs::rename(&part, to).map_err(io)
}

/// Text for the query of an address.
pub fn escape(text: &str) -> String {
    text.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// The address where this one ends after all redirects.
pub fn leads_to(url: &str) -> Res<String> {
    use ureq::ResponseExt;
    Ok(agent(30).get(url).call().map_err(|e| fault(url, e))?.get_uri().to_string())
}

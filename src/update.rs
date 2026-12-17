//! Keeps the app current by itself. It only looks at CurvePaw's own releases
//! page, checks the file is the one published there, and never does any of it
//! during a game.

use crate::engine::{Shared, lock};
use serde::Deserialize;
use std::time::{Duration, Instant};

#[cfg_attr(not(windows), allow(dead_code))]
const LIST: &str = "https://api.github.com/repos/catshapedloser/curvepaw/releases?per_page=10";
const FILES: &str = "https://github.com/catshapedloser/curvepaw/releases/download";
const AGAIN: Duration = Duration::from_secs(3 * 3600);
/// Minutes without a game first, so it never lands between two matches.
const CALM: u32 = 3;

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    digest: Option<String>,
}

#[derive(Debug, PartialEq)]
pub struct Found {
    pub version: String,
    pub url: String,
    pub sha256: String,
}

/// The newest release after `have`. Anything that doesn't look right is skipped.
pub fn newest(list: &str, have: &str) -> Result<Option<Found>, String> {
    let all: Vec<Release> = serde_json::from_str(list).map_err(|e| e.to_string())?;
    let mut best: Option<Found> = None;
    for r in all.into_iter().filter(|r| !r.draft) {
        let Some(v) = r.tag_name.strip_prefix('v') else { continue };
        let plain = v.split('.').count() == 3 && v.split('.').all(|p| p.parse::<u32>().is_ok() && p.bytes().all(|b| b.is_ascii_digit()));
        let sha = r.assets.iter().find(|a| a.name == "CurvePaw.exe").and_then(|a| a.digest.as_deref()?.strip_prefix("sha256:"));
        let Some(sha) = sha.filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())) else { continue };
        if plain && crate::install::newer(v, best.as_ref().map_or(have, |b| &b.version)) {
            best = Some(Found { version: v.to_owned(), url: format!("{FILES}/v{v}/CurvePaw.exe"), sha256: sha.to_lowercase() });
        }
    }
    Ok(best)
}

/// Gets a newer version and starts it. It closes this copy, takes its place and
/// opens again. True if there was one.
#[cfg(windows)]
pub fn now() -> Result<bool, String> {
    use crate::install::{fetch, sha256};
    let temp = |what: &str| std::env::temp_dir().join(format!("curvepaw-{what}-{}", std::process::id()));
    // Windows keeps old answers unless the address is new.
    let time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let list = temp("releases.json");
    fetch(&format!("{LIST}&now={time}"), &list)?;
    let text = std::fs::read_to_string(&list).map_err(|e| e.to_string());
    std::fs::remove_file(&list).ok();
    let Some(new) = newest(&text?, env!("CARGO_PKG_VERSION"))? else { return Ok(false) };
    let exe = temp("update").with_extension("exe");
    fetch(&new.url, &exe)?;
    let right = std::fs::read(&exe).is_ok_and(|b| sha256(&b).as_deref() == Some(&new.sha256));
    if !right {
        std::fs::remove_file(&exe).ok();
        return Err("The download wasn't the file that was published.".into());
    }
    std::process::Command::new(&exe).args(["--minimized", "--updated"]).spawn().map_err(|e| e.to_string())?;
    Ok(true)
}

#[cfg(not(windows))]
pub fn now() -> Result<bool, String> {
    Ok(false)
}

/// Removes what an earlier update left behind. The file can't remove itself.
fn tidy() {
    let Ok(dir) = std::fs::read_dir(std::env::temp_dir()) else { return };
    for f in dir.flatten() {
        let name = f.file_name().to_string_lossy().into_owned();
        if name.starts_with("curvepaw-update-") && name.ends_with(".exe") {
            std::fs::remove_file(f.path()).ok();
        }
    }
}

pub fn start(shared: Shared) {
    if cfg!(not(windows)) || !crate::install::installed() {
        return;
    }
    std::thread::spawn(move || {
        crate::windows::run_quietly();
        let (mut calm, mut last) = (0, None::<Instant>);
        loop {
            std::thread::sleep(Duration::from_secs(60));
            let free = {
                let e = lock(&shared);
                e.profile.prefs.auto_update && e.profile.setup_done && !e.in_game && !e.practice
            };
            let free = free && !crate::windows::in_use();
            calm = if free { calm + 1 } else { 0 };
            if calm < CALM || last.is_some_and(|t| t.elapsed() < AGAIN) {
                continue;
            }
            if last.is_none() {
                tidy();
            }
            last = Some(Instant::now());
            // No internet, or the page is busy: it tries again later.
            now().ok();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str, digest: &str) -> String {
        format!(r#"{{"tag_name":"{tag}","draft":false,"prerelease":true,"assets":[{{"name":"CurvePaw.exe","digest":{digest},"browser_download_url":"https://example.test/x"}}]}}"#)
    }

    #[test]
    fn it_takes_the_newest_and_nothing_odd() {
        let good = format!("\"sha256:{}\"", "a1".repeat(32));
        let list = |r: &[String]| format!("[{}]", r.join(","));
        let all = list(&[release("v0.4.2", &good), release("v0.10.0", &good), release("v0.3.0", &good)]);
        let f = newest(&all, "0.4.0").unwrap().unwrap();
        assert_eq!((f.version.as_str(), f.sha256.len()), ("0.10.0", 64));
        assert_eq!(f.url, "https://github.com/catshapedloser/curvepaw/releases/download/v0.10.0/CurvePaw.exe");
        assert_eq!(newest(&all, "0.10.0").unwrap(), None);
        let odd = list(&[release("v9.0.0", "null"), release("v9.0.0/../x", &good), release("v9.0", &good), release("v+9.0.0", &good), release("v9.1.0", "\"md5:1\"")]);
        assert_eq!(newest(&odd, "0.4.0").unwrap(), None);
        assert!(newest("<html>", "0.4.0").is_err());
    }
}

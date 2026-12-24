//! Call of Duty keeps the player's settings in plain text files. This reads the
//! mouse sensitivity and the field of view from them, so nobody has to type them
//! in, and nothing else.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Names the setting has had in different years. Build numbers follow an `@`.
const NAMES: [&str; 4] = ["mousehorizontalsensibility", "mousehorizontalsensitivity", "mousesensibility", "mousesensitivity"];

/// One setting in a settings file. Lines look like
/// `Name@0;12345;67890 = 6.000000 // 0.01 to 100`.
fn setting(text: &str, names: &[&str], fits: std::ops::RangeInclusive<f64>) -> Option<f64> {
    let found = |want: &str| {
        text.lines().find_map(|l| {
            let (name, value) = l.split_once('=')?;
            let name = name.split(['@', ':']).next()?.trim().trim_matches('"').to_lowercase();
            let value = value.split("//").next()?.trim().trim_matches('"').parse::<f64>().ok()?;
            (name == want && fits.contains(&value)).then_some(value)
        })
    };
    names.iter().find_map(|n| found(n))
}

/// Looks in the newest files first, since each year's game has its own and
/// accounts have their own folders.
fn find(dirs: &[PathBuf], names: &[&str], fits: std::ops::RangeInclusive<f64>) -> Option<(f64, SystemTime)> {
    let mut files: Vec<(SystemTime, PathBuf)> = vec![];
    for d in dirs {
        collect(d, 2, &mut files);
    }
    files.sort_by_key(|f| std::cmp::Reverse(f.0));
    files.iter().take(40).find_map(|f| Some((setting(&String::from_utf8_lossy(&std::fs::read(&f.1).ok()?), names, fits.clone())?, f.0)))
}

/// The sensitivity, and when that file last changed.
pub fn find_sensitivity(dirs: &[PathBuf]) -> Option<(f64, SystemTime)> {
    find(dirs, &NAMES, 0.01..=100.0)
}

/// Degrees from side to side on a wide screen.
pub fn find_fov(dirs: &[PathBuf]) -> Option<f64> {
    find(dirs, &["fov"], 50.0..=140.0).map(|f| f.0)
}

fn collect(dir: &Path, deeper: u32, out: &mut Vec<(SystemTime, PathBuf)>) {
    for f in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(m) = f.metadata() else { continue };
        let name = f.file_name().to_string_lossy().to_lowercase();
        if m.is_dir() {
            if deeper > 0 {
                collect(&f.path(), deeper - 1, out);
            }
        } else if name.contains("cod") && name.contains(".txt") && m.len() < 2_000_000 {
            out.push((m.modified().unwrap_or(SystemTime::UNIX_EPOCH), f.path()));
        }
    }
}

/// Where this year's and earlier games keep them.
pub fn folders() -> Vec<PathBuf> {
    let at = |var: &str, rest: &[&str]| std::env::var_os(var).map(|v| rest.iter().fold(PathBuf::from(v), |p, r| p.join(r)));
    [
        at("LOCALAPPDATA", &["Activision", "Call of Duty", "players"]),
        at("USERPROFILE", &["Documents", "Call of Duty", "players"]),
        at("OneDrive", &["Documents", "Call of Duty", "players"]),
    ]
    .into_iter()
    .flatten()
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_settings_file_wins() {
        let d = std::env::temp_dir().join(format!("curvepaw-cod-{}", std::process::id()));
        let me = d.join("123456");
        std::fs::create_dir_all(&me).unwrap();
        std::fs::write(d.join("s.1.0.cod24.txt0"), "MouseHorizontalSensibility:0.0 = \"3.5\"\n").unwrap();
        let old = SystemTime::now() - std::time::Duration::from_secs(9000);
        std::fs::File::options().write(true).open(d.join("s.1.0.cod24.txt0")).unwrap().set_modified(old).unwrap();
        assert_eq!(find_sensitivity(&[d.clone()]).map(|f| f.0), Some(3.5));
        std::fs::write(me.join("g.cod26.1.0.l.txt"), "// Mouse\r\nMouseInvert@0;1;2 = false\r\nMouseHorizontalSensibility@0;4;5 = 6.250000 // 0.01 to 100\r\n").unwrap();
        assert_eq!(find_sensitivity(&[d.clone()]).map(|f| f.0), Some(6.25));
        assert_eq!(find_fov(&[d.clone()]), None);
        std::fs::write(d.join("s.1.0.cod24.txt1"), "Fov@0;1;2 = 105.000000 // 60 to 120\nFovAds@0 = 1\n").unwrap();
        assert_eq!(find_fov(&[d.clone()]), Some(105.0));
        // Files without it, or with nonsense, are passed over.
        std::fs::write(me.join("g.cod26.1.0.l.txt"), "MouseHorizontalSensibility@0 = lots\n").unwrap();
        assert_eq!(find_sensitivity(&[d.clone()]).map(|f| f.0), Some(3.5));
        std::fs::remove_dir_all(d).ok();
    }
}

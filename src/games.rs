//! Finds what someone plays and at what sensitivity, from the plain settings
//! files their games keep, so nobody has to know or type it. It only reads
//! those files. It never opens, starts or changes a game.

use crate::tuner::Game;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Found {
    pub game: Game,
    pub sens: f64,
    /// Games write these files when they close, so the newest was played last.
    pub changed: SystemTime,
}

/// Where each game's files are on this PC.
#[derive(Clone, Debug, Default)]
pub struct Places {
    pub cod: Vec<PathBuf>,
    pub valorant: Option<PathBuf>,
    pub steam: Option<PathBuf>,
    pub apex: Option<PathBuf>,
}

impl Places {
    pub fn here() -> Self {
        let at = |var: &str, rest: &str| std::env::var_os(var).map(|v| PathBuf::from(v).join(rest));
        Self {
            cod: crate::cod::folders(),
            valorant: at("LOCALAPPDATA", "VALORANT/Saved/Config"),
            steam: crate::install::steam_folder(),
            apex: at("USERPROFILE", "Saved Games/Respawn/Apex/local"),
        }
    }

    /// Every game whose sensitivity could be read, last played first.
    pub fn look(&self) -> Vec<Found> {
        let one = |dir: &Option<PathBuf>, deep, file: &str, key: &str| newest(dir.as_deref()?, deep, file, key);
        let mut all: Vec<Found> = [
            (Game::CallOfDuty, crate::cod::find_sensitivity(&self.cod)),
            (Game::Valorant, one(&self.valorant, 3, "RiotUserSettings.ini", "EAresFloatSettingName::MouseSensitivity")),
            (Game::CounterStrike, one(&self.steam.as_ref().map(|s| s.join("userdata")), 5, "cs2_user_convars_0_slot0.vcfg", "sensitivity")),
            (Game::Apex, one(&self.apex, 0, "settings.cfg", "mouse_sensitivity")),
        ]
        .into_iter()
        .filter_map(|(game, f)| f.map(|(sens, changed)| Found { game, sens, changed }))
        .collect();
        all.sort_by_key(|f| std::cmp::Reverse(f.changed));
        all
    }
}

/// The value in the newest file of this name that has one. Each account on the
/// PC keeps its own.
fn newest(dir: &Path, deep: u32, file: &str, key: &str) -> Option<(f64, SystemTime)> {
    let mut files = vec![];
    collect(dir, deep, file, &mut files);
    files.sort_by_key(|f: &(SystemTime, PathBuf)| std::cmp::Reverse(f.0));
    files.iter().take(20).find_map(|(when, f)| Some((value(&String::from_utf8_lossy(&std::fs::read(f).ok()?), key)?, *when)))
}

fn collect(dir: &Path, deep: u32, file: &str, out: &mut Vec<(SystemTime, PathBuf)>) {
    for f in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(kind) = f.file_type() else { continue };
        if kind.is_dir() {
            if deep > 0 {
                collect(&f.path(), deep - 1, file, out);
            }
        } else if f.file_name().eq_ignore_ascii_case(file)
            && let Ok(m) = f.metadata()
            && m.len() < 2_000_000
        {
            out.push((m.modified().unwrap_or(SystemTime::UNIX_EPOCH), f.path()));
        }
    }
}

/// `key=0.35`, `key "0.35"` and `"key"  "0.35"` all count. Names that only
/// start or end the same don't.
fn value(text: &str, key: &str) -> Option<f64> {
    text.lines().find_map(|l| {
        let l = l.trim().trim_start_matches('"');
        // Byte for byte, so a line in any language is safe to cut.
        let rest = l.get(..key.len()).filter(|k| k.eq_ignore_ascii_case(key)).map(|_| &l[key.len()..])?;
        if !rest.starts_with(['=', '"', ' ', '\t']) {
            return None;
        }
        let v: f64 = rest.trim_matches(|c: char| c.is_whitespace() || c == '=' || c == '"').parse().ok()?;
        (0.001..=200.0).contains(&v).then_some(v)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn every_way_of_writing_it_is_read() {
        assert_eq!(value("a=1\r\nEAresFloatSettingName::MouseSensitivity=0.350000\r\n", "EAresFloatSettingName::MouseSensitivity"), Some(0.35));
        assert_eq!(value("\t\t\"sensitivity_x\"\t\t\"9\"\n\t\t\"sensitivity\"\t\t\"1.250000\"\n", "sensitivity"), Some(1.25));
        assert_eq!(value("mouse_sensitivity_zoomed \"1.0\"\nmouse_sensitivity \"1.6\"", "mouse_sensitivity"), Some(1.6));
        assert_eq!(value("sensitivity \"\"\nsénsitivity 3\nsensitivity=-4\nsensitivity=lots", "sensitivity"), None);
    }

    #[test]
    fn the_game_played_last_comes_first() {
        let d = std::env::temp_dir().join(format!("curvepaw-games-{}", std::process::id()));
        let put = |path: &str, text: &str, days_ago: u64| {
            let f = d.join(path);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(&f, text).unwrap();
            let when = SystemTime::now() - Duration::from_secs(days_ago * 86_400);
            std::fs::File::options().write(true).open(f).unwrap().set_modified(when).unwrap();
        };
        let val = "EAresFloatSettingName::MouseSensitivity";
        put("val/me/Windows/RiotUserSettings.ini", &format!("{val}=0.2"), 9);
        put("val/brother/Windows/RiotUserSettings.ini", &format!("{val}=0.5"), 5);
        put("steam/userdata/77/730/local/cfg/cs2_user_convars_0_slot0.vcfg", "\"sensitivity\" \"1.1\"", 2);
        put("cod/g.cod26.txt", "MouseHorizontalSensibility@0 = 6.0", 7);
        let p = Places { cod: vec![d.join("cod")], valorant: Some(d.join("val")), steam: Some(d.join("steam")), apex: Some(d.join("nothing")) };
        let got: Vec<_> = p.look().iter().map(|f| (f.game, f.sens)).collect();
        assert_eq!(got, [(Game::CounterStrike, 1.1), (Game::Valorant, 0.5), (Game::CallOfDuty, 6.0)]);
        assert!(Places::default().look().is_empty());
        std::fs::remove_dir_all(d).ok();
    }
}

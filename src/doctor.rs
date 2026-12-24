//! The doctor: looks at everything CurvePaw needs, says what is wrong in plain
//! words, and fixes what it can. It also runs on its own, in plain Windows
//! message boxes, for when the app's window won't open.

use crate::clicks::Fault;
use crate::install::{self, Driver};
use crate::{driver, engine, windows};
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Health {
    Good,
    /// Worth knowing, but nothing is broken.
    Note,
    Bad,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Fix {
    Shortcuts,
    Startup,
    Driver,
    Restart,
    Pointer,
}

impl Fix {
    pub fn name(self) -> &'static str {
        match self {
            Fix::Shortcuts => "Put it back",
            Fix::Startup => "Turn it on",
            Fix::Driver => "Install it",
            Fix::Restart => "Restart now",
            Fix::Pointer => "Turn it off",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Finding {
    pub health: Health,
    pub what: String,
    /// What it means and what to do. Empty when there is nothing to add.
    pub detail: String,
    pub fix: Option<Fix>,
}

fn good(what: impl Into<String>) -> Finding {
    Finding { health: Health::Good, what: what.into(), detail: String::new(), fix: None }
}
fn note(what: impl Into<String>, detail: impl Into<String>, fix: Option<Fix>) -> Finding {
    Finding { health: Health::Note, what: what.into(), detail: detail.into(), fix }
}
fn bad(what: impl Into<String>, detail: impl Into<String>, fix: Option<Fix>) -> Finding {
    Finding { health: Health::Bad, what: what.into(), detail: detail.into(), fix }
}

/// Looks at everything. Takes up to a second, so not on the window's thread.
pub fn examine(dir: &Path) -> Vec<Finding> {
    let mut all = vec![];
    let (major, build) = windows::version();
    all.push(if major < 10 || build < 16299 {
        bad("Windows is too old", "CurvePaw needs Windows 10 version 1709 or newer.", None)
    } else if !install::is_x64() {
        note("This PC has an ARM processor", "Practice works. Raw Accel's driver download doesn't support ARM, so games can't feel the curve.", None)
    } else {
        good(format!("Windows {} (build {build})", if build >= 22000 { 11 } else { 10 }))
    });

    all.push(match install::not_installed() {
        Some(why) => bad("CurvePaw couldn't install itself", format!("It still runs from where you opened it. Windows said: {why}"), None),
        None if !install::installed() => note("This copy isn't installed", "Open CurvePaw.exe normally and it installs itself.", None),
        None if !install::has_shortcut() => bad("The Start menu entry is gone", "Windows needs it to find CurvePaw and to pin it.", Some(Fix::Shortcuts)),
        None => good("CurvePaw is installed"),
    });
    if install::installed() {
        all.push(if windows::starts_with_windows() {
            good("It starts with Windows")
        } else {
            note("It doesn't start with Windows", "After a restart your curve is off until you open CurvePaw.", Some(Fix::Startup))
        });
    }

    all.push(graphics(windows::graphics()));
    if install::is_x64() {
        driver_findings(&mut all);
    }
    if windows::custom_curve_open() {
        all.push(bad("Custom Curve is open too", "It has its own driver, so two curves stack. In Custom Curve, set a flat line at 1.00 and press Apply, then close it.", None));
    }
    all.push(if windows::windows_acceleration_on() {
        bad("Windows pointer acceleration is on", "It adds a second curve on the desktop and in some older games.", Some(Fix::Pointer))
    } else {
        good("Windows pointer acceleration is off")
    });

    let profile = engine::load_profile(&dir.join("profile.json"));
    all.push(match crate::mouse::read_any() {
        Some(m) => good(format!("Your {} mouse says it's at {:.0} DPI", m.brand, m.dpi)),
        None => note("Your mouse doesn't tell its DPI", "Logitech and Razer mice do, unless they are asleep. For others, use Measure it in Options, Mouse and game.", None),
    });
    if profile.as_ref().is_ok_and(|p| !p.prefs.watch || !p.prefs.learn_in_games) {
        all.push(note("Watching your game is off", "You can turn it on in Options. It learns from the mouse either way.", None));
    } else if windows::strict_game_open() {
        // Trying it takes a picture, and an anti-cheat is watching for that.
        all.push(note("Watching wasn't tried", "Call of Duty is open, and its anti-cheat looks for programs that read the screen. Close it and look again.", None));
    } else {
        all.push(match crate::watch::try_screen() {
            Ok(_) => good("It can see the screen"),
            Err(code) => note("It can't see the screen right now", format!("It still learns from the mouse. Close other screen recorders, and update your graphics driver if this stays. (code {code:#x})"), None),
        });
    }

    if profile.as_ref().is_ok_and(|p| p.prefs.watch && p.prefs.learn_in_games && p.prefs.watch_strict) {
        all.push(note(
            "It reads the screen in Call of Duty",
            "You turned that on. Its anti-cheat looks for programs that read the screen, and a ban can be permanent. To be safe, untick Watch Call of Duty too in Options. It still learns there from the mouse.",
            None,
        ));
    }

    all.push(match profile {
        Ok(p) if !p.setup_done => note("You haven't answered the questions yet", "Open CurvePaw and go through them once.", None),
        Ok(p) => good(format!("Your profile is fine, {} moves learned", p.habits.strokes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => note("No profile yet", "Open CurvePaw and answer the questions once.", None),
        Err(e) => bad("Your profile can't be read", format!("CurvePaw goes back to the last good copy when it opens. ({e})"), None),
    });
    if let Err(e) = can_write(dir) {
        all.push(bad("CurvePaw can't save", format!("Check that your disk isn't full, and that your virus scanner allows CurvePaw. Windows said: {e}"), None));
    }
    let faults = std::fs::read_to_string(dir.join("clicks.log")).unwrap_or_default();
    let (n, last) = recent_clicks(&faults, crate::tuner::unix_now());
    if n > 0 {
        all.push(bad(format!("{n} mouse clicks went wrong this week"), format!("Send this report so it can be looked into. Last ones: {last}"), None));
    }
    if let Some(which) = worn_switch(&faults, crate::tuner::unix_now()) {
        all.push(note(
            format!("The {which} button on your mouse may be wearing out"),
            "It let go and pressed again by itself, faster than a finger can. That fires twice or drops a held shot. A longer debounce time in your mouse's software helps, and a new switch or mouse fixes it.",
            None,
        ));
    }
    if install::custom_curve_driver() {
        all.push(note("Custom Curve's mouse driver is loaded too", "Every movement and click goes through two drivers. If clicks stick or come late, uninstall Custom Curve and restart.", None));
    }
    if let Some(line) = last_crash(dir) {
        all.push(note("Something went wrong earlier", line, None));
    }
    all
}

fn driver_findings(all: &mut Vec<Finding>) {
    all.push(match install::driver_state() {
        Driver::Ready => good("The Raw Accel driver is running"),
        Driver::Missing => bad("The Raw Accel driver isn't installed", "Games can only feel your curve through this free, signed driver. Windows asks for permission, then it needs one restart.", Some(Fix::Driver)),
        Driver::Restart => bad("Restart your PC to finish", "The Raw Accel driver is in place and starts with the next restart. Use Restart, not Shut down.", Some(Fix::Restart)),
        Driver::Stuck => bad("Windows isn't loading the Raw Accel driver", "Use Restart once, not Shut down. If this stays, install it again. A security program or an anti-cheat may be blocking it.", Some(Fix::Driver)),
        Driver::Other => bad("A different Raw Accel version is installed", "CurvePaw needs version 1.7. Installing it replaces the one you have, then your PC needs one restart.", Some(Fix::Driver)),
    });
    if let Ok(now) = driver::read() {
        all.push(if driver::is_ours(&now) {
            good("Your curve is in the driver")
        } else {
            note("The driver isn't using your curve", "Open CurvePaw and press Apply. If it happens again, close Raw Accel's own window.", None)
        });
    }
}

/// The window needs OpenGL 2 or newer. Without a real graphics driver, Windows
/// only has a very old one.
fn graphics(found: Option<(String, String)>) -> Finding {
    const HELP: &str = "The window may not open. Install the newest driver from NVIDIA, AMD or Intel.";
    match found {
        Some((v, name)) if v.split('.').next().and_then(|m| m.trim().parse::<u32>().ok()).is_some_and(|m| m >= 2) => good(format!("Graphics: {name}")),
        Some((v, name)) => bad("Your graphics driver is missing or too old", format!("{HELP} ({name} {v})"), None),
        None => bad("Your graphics driver isn't answering", HELP, None),
    }
}

fn can_write(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let f = dir.join("doctor-test.tmp");
    std::fs::write(&f, b"ok")?;
    std::fs::remove_file(f)
}

/// The last note in the crash log, if it is from this version and this week.
fn last_crash(dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(dir.join("crash.log")).ok()?;
    recent_crash(&text, crate::tuner::unix_now())
}

/// How many faults this version wrote down in the last week, and the newest few.
fn recent_clicks(text: &str, now: u64) -> (usize, String) {
    let mark = format!(" v{}: ", env!("CARGO_PKG_VERSION"));
    let all: Vec<_> = text
        .lines()
        .filter_map(|l| l.split_once(&mark))
        .filter(|(when, _)| when.parse::<u64>().is_ok_and(|w| now.saturating_sub(w) < 7 * 86_400))
        .map(|(_, what)| what)
        .filter(|what| !what.contains(Fault::Bounce.name()))
        .collect();
    (all.len(), all[all.len().saturating_sub(5)..].join("; "))
}

/// The button that bounced at least twice in a month. That is the mouse, so
/// which version saw it doesn't matter.
fn worn_switch(text: &str, now: u64) -> Option<&'static str> {
    crate::clicks::NAMES.into_iter().find(|b| {
        let (button, bounce) = (format!(": {b} button"), Fault::Bounce.name());
        text.lines()
            .filter(|l| l.contains(&button) && l.contains(bounce))
            .filter(|l| l.split(' ').next().and_then(|w| w.parse::<u64>().ok()).is_some_and(|w| now.saturating_sub(w) < 30 * 86_400))
            .count()
            >= 2
    })
}

fn recent_crash(text: &str, now: u64) -> Option<String> {
    let mark = format!(" v{}: ", env!("CARGO_PKG_VERSION"));
    text.lines().rev().find_map(|l| {
        let (when, what) = l.split_once(&mark)?;
        (now.saturating_sub(when.parse::<u64>().ok()?) < 7 * 86_400).then(|| what.chars().take(200).collect())
    })
}

/// Fixes one thing. Says what happened.
pub fn repair(fix: Fix, step: impl Fn(&str)) -> Result<&'static str, String> {
    match fix {
        Fix::Shortcuts => install::start_menu().map(|()| "The Start menu entry is back.").map_err(|e| e.to_string()),
        Fix::Startup => windows::set_start_with_windows(true).map(|()| "It starts with Windows now.").map_err(|e| e.to_string()),
        Fix::Driver => install::get_driver(step).map(|()| "The driver is in place. Restart your PC to finish."),
        Fix::Restart => install::restart().map(|()| "Restarting...").map_err(|e| e.to_string()),
        Fix::Pointer if windows::turn_off_windows_acceleration() => Ok("Windows pointer acceleration is off."),
        Fix::Pointer => Err("Windows wouldn't change that. Turn off Enhance pointer precision in mouse settings.".into()),
    }
}

/// Plain text for sending to someone who helps. Leaves out the account name.
pub fn report(all: &[Finding]) -> String {
    let mut out = format!("CurvePaw {} doctor\r\n", env!("CARGO_PKG_VERSION"));
    for f in all {
        let mark = match f.health {
            Health::Good => "OK  ",
            Health::Note => "NOTE",
            Health::Bad => "FIX ",
        };
        out += &format!("{mark}  {}\r\n", f.what);
        if !f.detail.is_empty() {
            out += &format!("      {}\r\n", f.detail);
        }
    }
    out += &format!("Taskbar pin: {}\r\n", install::pin_note());
    match std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")) {
        Ok(home) if home.len() > 3 => out.replace(&home, "~"),
        _ => out,
    }
}

/// `--doctor`: works without the app's own window. `--report file` writes the
/// result there and shows nothing.
pub fn run(dir: &Path, args: &[String]) -> i32 {
    let all = examine(dir);
    let broken = |all: &[Finding]| i32::from(all.iter().any(|f| f.health == Health::Bad));
    if let Some(file) = args.iter().position(|a| a == "--report").and_then(|i| args.get(i + 1)) {
        return if std::fs::write(file, report(&all)).is_ok() { broken(&all) } else { 2 };
    }
    let short = |all: &[Finding]| {
        let lines: Vec<String> = all
            .iter()
            .filter(|f| f.health != Health::Good)
            .map(|f| format!("{} {}\n{}", if f.health == Health::Bad { "\u{2717}" } else { "\u{2022}" }, f.what, f.detail))
            .collect();
        let fine = all.len() - lines.len();
        if lines.is_empty() { format!("Everything looks good. I checked {fine} things.") } else { format!("{}\n\n{fine} other things are fine.", lines.join("\n\n")) }
    };
    // Restarting is asked about on its own, last.
    let fixes: Vec<Fix> = all.iter().filter(|f| f.health == Health::Bad).filter_map(|f| f.fix).filter(|f| *f != Fix::Restart).collect();
    let mut all = all;
    if fixes.is_empty() {
        if !all.iter().any(|f| f.fix == Some(Fix::Restart)) {
            windows::inform(&short(&all));
        }
    } else if windows::ask(&format!("{}\n\nFix what I can now?", short(&all))) {
        let failed: Vec<String> = fixes.into_iter().filter_map(|f| repair(f, |_| {}).err()).collect();
        if !failed.is_empty() {
            windows::alert(&failed.join("\n\n"));
        }
        all = examine(dir);
        if !all.iter().any(|f| f.fix == Some(Fix::Restart)) {
            windows::inform(&short(&all));
        }
    }
    if all.iter().any(|f| f.fix == Some(Fix::Restart))
        && windows::ask("The Raw Accel driver is in place. Your PC needs one restart before games feel your curve.\n\nSave your work first. Restart now?")
    {
        install::restart().ok();
    }
    broken(&all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_graphics_are_caught() {
        let of = |v: &str| graphics(Some((v.into(), "x".into()))).health;
        assert_eq!(of("1.1.0"), Health::Bad);
        assert_eq!(of(""), Health::Bad);
        assert_eq!(of("4.6.0 NVIDIA 571.96"), Health::Good);
        assert_eq!(graphics(None).health, Health::Bad);
    }

    #[test]
    fn only_new_crashes_from_this_version_count() {
        let v = env!("CARGO_PKG_VERSION");
        let text = format!("1000 v0.0.1: old\n2000000 v{v}: boom\nsecond line\n");
        assert_eq!(recent_crash(&text, 2_000_100).as_deref(), Some("boom"));
        assert_eq!(recent_crash(&text, 9_000_000), None);
        assert_eq!(recent_crash("", 5), None);
    }

    #[test]
    fn a_worn_switch_is_not_a_fault_of_the_app() {
        let v = env!("CARGO_PKG_VERSION");
        let line = |t: u64, v: &str, b: &str, f: Fault| format!("{t} v{v}: {b} button, {}, in a game, watching the screen, 9.0 s after the last curve change\n", f.name());
        let text = line(5_000_000, "0.4.0", "left", Fault::Bounce) + &line(5_100_000, v, "left", Fault::Bounce) + &line(5_100_001, v, "right", Fault::Stuck);
        assert_eq!(worn_switch(&text, 5_200_000), Some("left"));
        assert_eq!(recent_clicks(&text, 5_200_000).0, 1);
        assert_eq!(worn_switch(&text, 9_000_000), None);
        assert_eq!(worn_switch(&line(5_100_000, v, "left", Fault::Bounce), 5_200_000), None);
    }

    #[test]
    fn report_has_every_finding_and_no_home_folder() {
        let home = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")).unwrap();
        let text = report(&[good("fine"), bad("broken", format!("see {home}/x"), None)]);
        assert!(text.contains("OK    fine") && text.contains("FIX   broken") && !text.contains(&home));
    }

    #[test]
    fn a_fresh_folder_is_checked_without_leaving_anything() {
        let dir = std::env::temp_dir().join(format!("curvepaw-doctor-{}", std::process::id()));
        let all = examine(&dir);
        assert!(all.iter().any(|f| f.what == "No profile yet"));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        std::fs::remove_dir(&dir).ok();
    }
}

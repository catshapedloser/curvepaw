//! Watches the game the way a coach beside you would: how far the view turns
//! for each bit of mouse movement, and whether a shot landed. It goes by what
//! the game itself says, a hit marker or a kill badge, and never guesses from
//! what else is on screen. It shows nothing, never moves the mouse, and drops
//! every picture within a second.

use crate::learn::{V2, len};
use crate::sight::{Matcher, Seen, badge, hit_marker};
use std::collections::VecDeque;

pub const CENTRE: usize = 96;
/// How long screens can trail the mouse, in 8 ms steps.
const LAGS: usize = 16;
const LAG_STEP: f64 = 8.0;
const KEEP_MS: f64 = 900.0;
/// How long after a shot a hit marker may show up.
const MARKER_MS: f64 = 280.0;
/// How long after a shot the badge for a kill may show up, and how much longer
/// it takes to be sure of one.
const KILL_MS: f64 = 400.0;
const SURE_MS: f64 = 260.0;

/// Notices kills from the badge some games show low in the middle, such as
/// Valorant's. One badge often covers the next kill too. The picture in it then
/// starts again, which shows as a short dip about 170 ms in.
#[derive(Default)]
struct Badge {
    recent: VecDeque<(f64, f32, bool)>,
    on: bool,
    steady_since: Option<f64>,
    dipped: Option<f64>,
    low: f32,
}

impl Badge {
    /// Takes the newest score and says when a kill happened, once it is sure.
    fn push(&mut self, t: f64, (score, full): (f32, bool)) -> Option<f64> {
        self.recent.push_back((t, score, full));
        while self.recent.front().is_some_and(|p| p.0 < t - SURE_MS) {
            self.recent.pop_front();
        }
        if !self.on {
            // Two good pictures in a row to start, and it has to stay.
            let (first, next) = (self.recent.front()?, self.recent.get(1)?);
            let enough = self.recent.len() >= 5 && t - first.0 > SURE_MS - 60.0;
            let stays = self.recent.iter().filter(|p| p.1 > 0.35).count() * 5 >= self.recent.len() * 4;
            // It opens from the middle, so it only has to fill out later.
            let full = self.recent.iter().filter(|p| p.2).count() * 5 >= self.recent.len() * 2;
            if full && enough && first.1 >= 0.5 && next.1 >= 0.5 && stays && score > 0.35 {
                (self.on, self.steady_since, self.dipped) = (true, None, None);
                return Some(first.0);
            }
            return None;
        }
        // Gone, or faded into something that happens to look a little alike.
        let newest = self.recent.iter().rev().take(12).map(|p| p.1).sum::<f32>() / self.recent.len().min(12) as f32;
        if newest < 0.45 || self.recent.iter().rev().take(4).all(|p| p.1 < 0.3) {
            self.on = false;
            self.recent.clear();
            return None;
        }
        if let Some(d) = self.dipped {
            self.low = self.low.min(score);
            if t - d > 250.0 || self.low < 0.15 {
                (self.dipped, self.steady_since) = (None, None);
            } else if score > 0.75 {
                (self.dipped, self.steady_since) = (None, None);
                return Some(d - 170.0);
            }
        } else if score > 0.72 {
            self.steady_since.get_or_insert(t);
        } else if self.steady_since.is_some_and(|s| t - s > 350.0) {
            (self.dipped, self.low) = (Some(t), score);
        } else {
            self.steady_since = None;
        }
        None
    }
}

/// Mouse movement against view movement, at one guess of the screen's delay.
#[derive(Clone, Copy, Default)]
struct Link {
    mm: f64,
    mv: f64,
    vv: f64,
}

impl Link {
    fn add(&mut self, m: V2, v: V2, keep: f64) {
        self.mm = self.mm * keep + m[0] * m[0] + m[1] * m[1];
        self.mv = self.mv * keep + m[0] * v[0] + m[1] * v[1];
        self.vv = self.vv * keep + v[0] * v[0] + v[1] * v[1];
    }
    fn agree(&self) -> f64 {
        if self.mm > 0.0 && self.vv > 0.0 { self.mv / (self.mm * self.vv).sqrt() } else { 0.0 }
    }
    fn size(&self) -> f64 {
        self.mv / self.mm.max(1e-12)
    }
}

/// What watching has shown so far.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct View {
    /// Whether the view is turning with the mouse. False in menus, replays and
    /// while watching someone else. `None` until there is enough to tell.
    pub following: Option<bool>,
    /// Screen widths the world slides for each mouse count, when not zoomed in.
    pub per_count: Option<f64>,
    /// Aiming down a scope or sights that turn slower.
    pub zoomed: bool,
    /// How far the screen trails the mouse, in milliseconds.
    pub delay: f64,
}

impl View {
    /// Degrees turned for each count, given the game's field of view.
    pub fn degrees_per_count(&self, fov: f64) -> Option<f64> {
        let focal = 0.5 / (fov / 2.0).to_radians().tan();
        self.per_count.map(|k| (k / focal).to_degrees())
    }
}

/// How one shot went.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Verdict {
    /// When the button went down.
    pub t: f64,
    /// `None` when it couldn't be told.
    pub hit: Option<bool>,
    pub sure: f64,
}

#[derive(Default)]
struct Picture {
    t: f64,
    centre: Vec<u8>,
}

pub struct Watcher {
    eyes: Matcher,
    /// Running total of mouse movement, with the time of each step.
    trail: VecDeque<(f64, V2)>,
    total: V2,
    slow: [Link; LAGS],
    fast: [Link; LAGS],
    /// Pictures with real turning in them.
    turns: u32,
    /// How long the view has turned at a different rate than usual.
    unusual: u32,
    usual: Option<f64>,
    pics: VecDeque<Picture>,
    spare: Vec<Picture>,
    last_t: Option<f64>,
    shots: VecDeque<f64>,
    /// Shots already judged, in case a kill has to go to the last one fired.
    fired: VecDeque<f64>,
    badge: Badge,
    kills: VecDeque<f64>,
    judged: u32,
    markers: u32,
    /// Kills that came without a hit marker.
    unmarked: u32,
    view: View,
}

impl Default for Watcher {
    fn default() -> Self {
        Self {
            eyes: Matcher::new(128, 64),
            trail: VecDeque::new(),
            total: [0.0; 2],
            slow: Default::default(),
            fast: Default::default(),
            turns: 0,
            unusual: 0,
            usual: None,
            pics: VecDeque::new(),
            spare: vec![],
            last_t: None,
            shots: VecDeque::new(),
            fired: VecDeque::new(),
            badge: Badge::default(),
            kills: VecDeque::new(),
            judged: 0,
            markers: 0,
            unmarked: 0,
            view: View::default(),
        }
    }
}

impl Watcher {
    pub fn view(&self) -> View {
        self.view
    }

    /// When kills showed on screen, newest last.
    pub fn kills(&self) -> &VecDeque<f64> {
        &self.kills
    }

    /// This game shows hit markers, so no marker means a miss. A few odd
    /// sparks over a long evening don't make it one, and neither does a game
    /// where kills come without a marker.
    pub fn marks_hits(&self) -> bool {
        self.markers >= 4 && self.markers * 8 >= self.judged && self.unmarked * 3 < self.markers
    }

    pub fn mouse(&mut self, t: f64, by: V2) {
        self.total = [self.total[0] + by[0], self.total[1] + by[1]];
        self.trail.push_back((t, self.total));
        while self.trail.front().is_some_and(|p| p.0 < t - 1500.0) {
            self.trail.pop_front();
        }
    }

    pub fn shot(&mut self, t: f64) {
        self.shots.push_back(t);
        self.fired.push_back(t);
        while self.fired.front().is_some_and(|p| *p < t - 2000.0) {
            self.fired.pop_front();
        }
    }

    /// Total mouse movement up to a moment.
    fn moved_by(&self, t: f64) -> V2 {
        let i = self.trail.partition_point(|p| p.0 <= t);
        if i == 0 { self.trail.front().map_or(self.total, |p| p.1) } else { self.trail[i - 1].1 }
    }

    /// Takes a picture that was on screen at time `t`. `small` is the whole
    /// screen shrunk, `centre` the middle at full size, four bytes a pixel.
    pub fn picture(&mut self, t: f64, small: &[u8], w: usize, h: usize, centre: &[u8]) -> Vec<Verdict> {
        let gap = self.last_t.map(|l| t - l);
        let seen = self.eyes.push(small, w, h, w * 4, 4);
        let slid = match seen {
            Seen::Moved(s) if s.clear > 0.05 && gap.is_some_and(|g| g < 120.0) => Some([s.x * w as f64, s.y * h as f64]),
            Seen::Repeat => Some([0.0; 2]),
            _ => None,
        };
        if let (Some(s), Some(l)) = (slid, self.last_t) {
            self.compare(l, t, [-s[0] / w as f64, -s[1] / w as f64]);
        }
        self.last_t = Some(t);
        if let Some(k) = self.badge.push(t, badge(small, w, h)) {
            self.kills.push_back(k);
            if self.kills.len() > 8 {
                self.kills.pop_front();
            }
        }
        let mut p = self.spare.pop().unwrap_or_default();
        p.t = t;
        p.centre.clear();
        p.centre.extend_from_slice(centre);
        self.pics.push_back(p);
        while self.pics.front().is_some_and(|p| p.t < t - KEEP_MS) {
            self.spare.extend(self.pics.pop_front());
        }
        let mut out = vec![];
        while let Some(shot) = self.shots.front().copied() {
            if t < shot + self.view.delay + KILL_MS + SURE_MS {
                break;
            }
            self.shots.pop_front();
            out.push(self.judge(shot));
        }
        out
    }

    fn compare(&mut self, from: f64, to: f64, turned: V2) {
        let (mut moving, mut best) = (false, (0.0, 0));
        for i in 0..LAGS {
            let late = i as f64 * LAG_STEP;
            let (a, b) = (self.moved_by(from - late), self.moved_by(to - late));
            let m = [b[0] - a[0], b[1] - a[1]];
            if len(m) < 2.0 && len(turned) < 0.002 {
                continue;
            }
            moving = true;
            self.slow[i].add(m, turned, 0.998);
            self.fast[i].add(m, turned, 0.94);
        }
        for (i, l) in self.slow.iter().enumerate() {
            if l.agree() > best.0 {
                best = (l.agree(), i);
            }
        }
        if !moving {
            return;
        }
        self.turns = self.turns.saturating_add(1);
        let (agree, i) = best;
        let now = self.fast[i];
        if self.usual.is_none() && self.turns > 90 && agree > 0.8 {
            self.usual = Some(self.slow[i].size());
        }
        let Some(usual) = self.usual else { return };
        self.view.delay = i as f64 * LAG_STEP;
        if now.mm > 1600.0 {
            let follows = now.agree() > 0.45;
            self.view.following = Some(follows);
            if follows && now.agree() > 0.75 {
                let ratio = now.size() / usual;
                self.view.zoomed = ratio < 0.8;
                if (0.8..1.25).contains(&ratio) {
                    self.usual = Some(usual * ratio.powf(0.01));
                    self.unusual = 0;
                } else {
                    // Hip fire turns fastest, so a faster rate is believed
                    // sooner than a slower one, which may be a scope.
                    self.unusual += 1;
                    if self.unusual > if ratio > 1.0 { 240 } else { 3000 } {
                        self.usual = Some(now.size());
                        self.unusual = 0;
                    }
                }
            }
        }
        self.view.per_count = self.usual;
    }

    /// Whether a kill followed, and no later shot is a better match for it.
    fn killed(&self, shot: f64) -> bool {
        let from = shot + self.view.delay;
        self.kills.iter().any(|k| {
            (from + 5.0..from + KILL_MS).contains(k) && !self.fired.iter().any(|f| *f > shot && f + self.view.delay + 5.0 < *k)
        })
    }

    fn judge(&mut self, shot: f64) -> Verdict {
        let nothing = Verdict { t: shot, hit: None, sure: 0.0 };
        // The picture that shows the moment of the shot.
        let on_screen = shot + self.view.delay;
        let Some(i) = self.pics.iter().position(|p| p.t >= on_screen - 4.0) else { return nothing };
        if self.pics[i].t > on_screen + 60.0 {
            return nothing;
        }
        let marked = self.pics.iter().skip(i + 1).take_while(|p| p.t < on_screen + MARKER_MS).any(|p| {
            p.centre.len() == CENTRE * CENTRE * 4
                && self.pics[i].centre.len() == p.centre.len()
                && hit_marker(&self.pics[i].centre, &p.centre, CENTRE)
        });
        let killed = self.killed(shot);
        self.judged += 1;
        if self.judged > 400 {
            // What this game did lately counts most.
            (self.judged, self.markers, self.unmarked) = (self.judged / 2, self.markers / 2, self.unmarked / 2);
        }
        self.markers += u32::from(marked);
        self.unmarked += u32::from(killed && !marked);
        if killed || (marked && self.marks_hits()) {
            return Verdict { t: shot, hit: Some(true), sure: 0.95 };
        }
        if !marked && self.marks_hits() {
            return Verdict { t: shot, hit: Some(false), sure: 0.8 };
        }
        nothing
    }
}

/// How long to leave a busy graphics card alone.
#[cfg(windows)]
const REST: std::time::Duration = std::time::Duration::from_secs(300);

/// Notices when reading the screen takes the graphics card long enough for a
/// game to feel it, as late clicks or dropped frames.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Default)]
struct Load {
    n: u32,
    ms: f64,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl Load {
    fn add(&mut self, ms: f64) {
        self.n += 1;
        // One hitch, such as a loading screen, isn't a trend.
        self.ms += (ms.min(40.0) - self.ms) / f64::from(self.n.min(40));
    }
    fn too_much(&self) -> bool {
        self.n >= 30 && self.ms > 5.0
    }
}

#[cfg(windows)]
pub use live::start;
#[cfg(not(windows))]
pub fn start(_: crate::engine::Shared) {}
#[cfg(not(windows))]
pub fn try_screen() -> Result<(usize, usize), i32> {
    Ok((1920, 1080))
}
#[cfg(windows)]
pub use live::try_screen;

#[cfg(windows)]
mod live {
    use super::*;
    use crate::engine::{Shared, lock};
    use std::ffi::c_void;
    use std::time::{Duration, Instant};

    unsafe extern "C" {
        fn cp_open(monitor: *mut c_void, w: *mut u32, h: *mut u32, full_w: *mut u32, error: *mut i32) -> *mut c_void;
        fn cp_grab(eye: *mut c_void, wait_ms: u32, small: *mut u8, centre: *mut u8, age_ms: *mut f64, work_ms: *mut f64) -> i32;
        fn cp_close(eye: *mut c_void);
    }

    struct Eye {
        raw: *mut c_void,
        w: usize,
        h: usize,
        small: Vec<u8>,
        centre: Vec<u8>,
        load: Load,
    }

    impl Eye {
        fn open(monitor: *mut c_void) -> Result<Self, i32> {
            let (mut w, mut h, mut full, mut why) = (0, 0, 0, 0);
            // SAFETY: plain out-parameters. A null result means it failed.
            let raw = unsafe { cp_open(monitor, &mut w, &mut h, &mut full, &mut why) };
            if raw.is_null() {
                return Err(why);
            }
            let (w, h) = (w as usize, h as usize);
            Ok(Self { raw, w, h, small: vec![0; w * h * 4], centre: vec![0; CENTRE * CENTRE * 4], load: Load::default() })
        }
        /// Age of the new picture in milliseconds, if there was one.
        fn grab(&mut self) -> Result<Option<f64>, ()> {
            let (mut age, mut work) = (0.0, 0.0);
            // SAFETY: both buffers have the sizes `cp_open` gave.
            match unsafe { cp_grab(self.raw, 100, self.small.as_mut_ptr(), self.centre.as_mut_ptr(), &mut age, &mut work) } {
                1 => {
                    self.load.add(work);
                    Ok(Some(age))
                }
                0 => Ok(None),
                _ => Err(()),
            }
        }
    }

    impl Drop for Eye {
        fn drop(&mut self) {
            // SAFETY: made by `cp_open` and closed once.
            unsafe { cp_close(self.raw) }
        }
    }

    /// For the doctor: opens the main screen the way a game is read, then lets go.
    pub fn try_screen() -> Result<(usize, usize), i32> {
        use windows_sys::Win32::Foundation::POINT;
        use windows_sys::Win32::Graphics::Gdi::{MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint};
        // SAFETY: only looks up the main monitor.
        let monitor = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
        let mut eye = Eye::open(monitor.cast())?;
        // A still screen gives no new picture, which is fine.
        eye.grab().map(|_| (eye.w, eye.h)).map_err(|()| 0)
    }

    /// Watches whenever a game has the mouse. Sleeps the rest of the time.
    pub fn start(shared: Shared) {
        std::thread::spawn(move || {
            crate::windows::run_quietly();
            let mut watcher = Watcher::default();
            let mut playing = String::new();
            let mut wait = Duration::from_secs(1);
            loop {
                let Some(front) = lock(&shared).to_watch() else {
                    std::thread::sleep(Duration::from_millis(300));
                    continue;
                };
                if front.title != playing {
                    // Another game has its own sensitivity and markers.
                    watcher = Watcher::default();
                    playing.clone_from(&front.title);
                }
                let mut eye = match Eye::open(front.monitor as *mut c_void) {
                    Ok(e) => e,
                    Err(why) => {
                        lock(&shared).watch_failed(why);
                        std::thread::sleep(wait);
                        wait = (wait * 2).min(Duration::from_secs(60));
                        continue;
                    }
                };
                wait = Duration::from_secs(1);
                watcher.last_t = None;
                watcher.eyes.forget();
                loop {
                    let began = Instant::now();
                    let age = match eye.grab() {
                        Ok(a) => a,
                        // Changed resolution, Alt+Tab, or a lock screen.
                        Err(()) => break,
                    };
                    let (now, moves, shots, go_on) = {
                        let mut e = lock(&shared);
                        let (moves, shots) = e.take_trail();
                        (e.now_ms(), moves, shots, e.to_watch().is_some_and(|f| f == front))
                    };
                    moves.into_iter().for_each(|(t, by)| watcher.mouse(t, by));
                    shots.into_iter().for_each(|t| watcher.shot(t));
                    if let Some(age) = age {
                        let found = watcher.picture(now - age, &eye.small, eye.w, eye.h, &eye.centre);
                        lock(&shared).on_look(watcher.view(), found);
                    }
                    if !go_on {
                        break;
                    }
                    if eye.load.too_much() {
                        // The game comes first. Let go of the screen for a while.
                        drop(eye);
                        lock(&shared).watch_busy();
                        std::thread::sleep(REST);
                        break;
                    }
                    // 60 pictures a second is plenty, whatever the game runs at.
                    std::thread::sleep(Duration::from_micros(15_500).saturating_sub(began.elapsed()));
                }
                lock(&shared).stopped_watching();
                std::thread::sleep(Duration::from_millis(200));
            }
        });
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A made-up shooter: a wall with detail, someone walking, a crosshair, a
    /// gun, and hit markers.
    pub struct FakeGame {
        pub w: usize,
        pub h: usize,
        pub view: V2,
        pub enemy: Option<V2>,
        pub marker: bool,
        pub badge: bool,
    }

    fn speck(x: i64, y: i64, k: i64) -> f64 {
        let mut v = (x.wrapping_mul(0x9E37_79B9) ^ y.wrapping_mul(0x85EB_CA6B) ^ k.wrapping_mul(0xC2B2_AE35)) as u64;
        v = (v ^ (v >> 15)).wrapping_mul(0x2545_F491_4F6C_DD1D);
        ((v >> 40) & 0xFFFF) as f64 / 65535.0 - 0.5
    }

    fn wall(x: f64, y: f64) -> f64 {
        let mut v = 115.0;
        for (k, size) in [4.0, 13.0, 37.0].into_iter().enumerate() {
            let (u, w) = (x / size, y / size);
            let (i, j) = (u.floor(), w.floor());
            let (f, g) = (u - i, w - j);
            let c = |a: i64, b: i64| speck(i as i64 + a, j as i64 + b, k as i64);
            v += 70.0 * ((c(0, 0) * (1.0 - f) + c(1, 0) * f) * (1.0 - g) + (c(0, 1) * (1.0 - f) + c(1, 1) * f) * g);
        }
        v.clamp(0.0, 255.0)
    }

    impl FakeGame {
        pub fn draw(&self) -> (Vec<u8>, Vec<u8>) {
            let (w, h) = (self.w, self.h);
            let mut px = vec![255u8; w * h * 4];
            for y in 0..h {
                for x in 0..w {
                    let (wx, wy) = (x as f64 + self.view[0], y as f64 + self.view[1]);
                    let mut c = [wall(wx, wy) as u8; 3];
                    if let Some(e) = self.enemy {
                        let (dx, dy) = ((wx - e[0]).abs(), (wy - e[1]).abs());
                        if dx < 7.0 && dy < 16.0 {
                            c = if dx > 5.0 || dy > 14.0 { [50, 40, 235] } else { [60, 70, 60] };
                        }
                    }
                    if x > w * 62 / 100 && y > h * 70 / 100 {
                        c = [70, 70, 75];
                    }
                    let (bx, by) = (x as f64 - w as f64 / 2.0 + 0.5, y as f64 - h as f64 * 0.803);
                    if self.badge && ((bx.hypot(by) - 17.0).abs() < 1.2 || (bx.abs() + by.abs() - 9.0).abs() < 1.5) {
                        c = [245; 3];
                    }
                    if x.abs_diff(w / 2) + y.abs_diff(h / 2) < 2 {
                        c = [0, 255, 0];
                    }
                    px[(y * w + x) * 4..(y * w + x) * 4 + 3].copy_from_slice(&c);
                }
            }
            let mut mid = vec![110u8; CENTRE * CENTRE * 4];
            if self.marker {
                for r in 8..22 {
                    for (sx, sy) in [(1, 1), (1, -1), (-1, 1), (-1, -1)] {
                        for k in 0..2 {
                            let i = ((48 + sy * r) * 96 + 48 + sx * r + k) as usize * 4;
                            mid[i..i + 3].fill(250);
                        }
                    }
                }
            }
            (px, mid)
        }
    }

    /// Plays for a while: sweeps the view about and returns the watcher.
    fn play(scale: f64, delay: f64, follow: bool) -> (Watcher, FakeGame, f64) {
        let mut g = FakeGame { w: 480, h: 270, view: [0.0; 2], enemy: None, marker: false, badge: false };
        let mut w = Watcher::default();
        let mut moves: Vec<(f64, V2)> = vec![];
        let mut at: V2 = [0.0; 2];
        let mut t = 0.0f64;
        for f in 0..220 {
            for _ in 0..16 {
                t += 1.0;
                let by = [((t / 160.0).sin() * 9.0).round(), ((t / 230.0).cos() * 3.0).round()];
                w.mouse(t, by);
                moves.push((t, by));
            }
            let shown: V2 = moves.iter().filter(|m| m.0 <= t - delay).fold([0.0; 2], |s, m| [s[0] + m.1[0], s[1] + m.1[1]]);
            at = if follow { shown } else { [f as f64 * 4.0 * (f as f64 / 9.0).sin(), 0.0] };
            g.view = [at[0] * scale, at[1] * scale];
            let (px, mid) = g.draw();
            w.picture(t, &px, g.w, g.h, &mid);
        }
        let _ = at;
        (w, g, t)
    }

    #[test]
    fn sensitivity_and_delay_are_measured_from_the_screen() {
        for (scale, delay) in [(0.10, 24.0), (0.22, 56.0)] {
            let (w, ..) = play(scale, delay, true);
            let v = w.view();
            let k = v.per_count.expect("should have locked on") * 480.0;
            assert!((k / scale - 1.0).abs() < 0.04, "{k} for {scale}");
            assert!((v.delay - delay).abs() <= 8.0, "{} for {delay}", v.delay);
            assert_eq!((v.following, v.zoomed), (Some(true), false));
        }
    }

    #[test]
    fn a_busy_graphics_card_is_left_alone() {
        let mut l = Load::default();
        (0..200).for_each(|i| l.add(if i % 50 == 49 { 60.0 } else { 1.5 }));
        assert!(!l.too_much(), "{}", l.ms);
        (0..60).for_each(|_| l.add(9.0));
        assert!(l.too_much());
    }

    #[test]
    fn a_view_the_mouse_does_not_turn_is_not_mine() {
        let (w, ..) = play(0.15, 24.0, false);
        assert_ne!(w.view().following, Some(true), "{:?}", w.view());
    }

    /// Fires at someone and shows what the game would.
    fn fire(w: &mut Watcher, g: &mut FakeGame, t: &mut f64, marker: bool, kill: bool) -> Verdict {
        let mut e = [g.view[0] + 232.0, g.view[1] + 135.0];
        let mut got = None;
        let shot = *t + 5.0 * 16.0 - w.view().delay;
        for f in 0..70 {
            *t += 16.0;
            e[0] += if f < 5 { 1.6 } else { 0.0 };
            g.enemy = Some(e);
            g.marker = marker && (7..13).contains(&f);
            g.badge = kill && (9..50).contains(&f);
            if f == 4 {
                w.shot(shot);
            }
            let (px, mid) = g.draw();
            got = got.or(w.picture(*t, &px, g.w, g.h, &mid).pop());
        }
        (g.enemy, g.marker, g.badge) = (None, false, false);
        got.expect("every shot gets an answer")
    }

    #[test]
    fn no_marker_is_a_miss_only_where_hits_are_marked() {
        let (mut w, mut g, mut t) = play(0.2, 24.0, true);
        assert_eq!(fire(&mut w, &mut g, &mut t, false, false).hit, None);
        for _ in 0..4 {
            fire(&mut w, &mut g, &mut t, true, false);
        }
        assert!(w.marks_hits());
        assert_eq!(fire(&mut w, &mut g, &mut t, true, false).hit, Some(true));
        assert_eq!(fire(&mut w, &mut g, &mut t, false, false).hit, Some(false));
    }

    #[test]
    fn a_kill_badge_is_a_hit_and_its_absence_says_nothing() {
        let (mut w, mut g, mut t) = play(0.2, 24.0, true);
        for _ in 0..3 {
            assert_eq!(fire(&mut w, &mut g, &mut t, false, true).hit, Some(true));
            assert_eq!(fire(&mut w, &mut g, &mut t, false, false).hit, None);
        }
        // A few odd sparks that look like markers don't turn the rest to misses.
        for _ in 0..4 {
            fire(&mut w, &mut g, &mut t, true, false);
            fire(&mut w, &mut g, &mut t, false, true);
            fire(&mut w, &mut g, &mut t, false, true);
        }
        assert!(!w.marks_hits());
        assert_eq!(fire(&mut w, &mut g, &mut t, false, false).hit, None);
    }

    #[test]
    fn a_kill_goes_to_the_last_shot_before_it() {
        let (mut w, mut g, mut t) = play(0.2, 24.0, true);
        let (d, start) = (w.view().delay, t);
        let (a, b) = (start + 64.0 - d, start + 208.0 - d);
        let mut got = vec![];
        for f in 0..75 {
            t += 16.0;
            if f == 3 {
                w.shot(a);
            }
            if f == 12 {
                w.shot(b);
            }
            g.badge = (17..60).contains(&f);
            let (px, mid) = g.draw();
            got.extend(w.picture(t, &px, g.w, g.h, &mid));
        }
        assert_eq!(got.iter().map(|v| (v.t, v.hit)).collect::<Vec<_>>(), [(a, None), (b, Some(true))]);
    }
}

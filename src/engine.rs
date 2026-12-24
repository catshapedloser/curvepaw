//! The part that never stops: takes in mouse movement, learns from it, and
//! changes the curve when there is reason to. Runs on its own threads, so it
//! keeps going while the window is minimized.

use crate::curve::Curve;
use crate::driver::{self, Problem};
use crate::clicks::Fault;
use crate::mouse::{self, Reading};
use crate::learn::{Evidence, Source, Splitter, Stroke, V2, judge_chain, judge_seen, len, total};
use crate::rewards::Grade;
use crate::potential::Try;
use crate::skills::usual_ms;
use crate::tuner::{Change, Freedom, Game, Mode, Profile};
use crate::watch::{Verdict, View};
use crate::windows::Front;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// A pause longer than this means the next move is a new aim, not a correction.
const NEW_AIM_MS: f64 = 350.0;
/// Longest hold still before a shot for the move before it to count.
const LONGEST_HOLD_MS: f64 = 800.0;
/// Steps are too small to feel, so they can follow each other closely.
const BETWEEN_CHANGES: Duration = Duration::from_secs(45);
/// Quiet needed before a change: no shots for this long.
const AFTER_A_FIGHT: Duration = Duration::from_millis(2500);

#[derive(Clone, Copy, Debug, Default)]
pub struct MouseEvent {
    pub t_ms: f64,
    /// Dots straight from the mouse. When `curved`, the engine works them out.
    pub raw: V2,
    /// Dots after the driver's curve.
    pub out: V2,
    /// True when the driver's curve changed this movement.
    pub curved: bool,
    pub left: Option<bool>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DriverState {
    Checking,
    /// The driver is running the active curve.
    Live,
    Sending,
    Off(Problem),
}

/// Works out how fast the hand moved from how fast the pointer did. The curve
/// in between is known, so nothing has to be added to the mouse's own packets.
#[derive(Default)]
struct Uncurve {
    last: f64,
    /// Speed after the curve and before it, in dots per millisecond.
    out: f64,
    hand: f64,
}

impl Uncurve {
    fn undo(&mut self, t: f64, out: V2, curve: &Curve) -> V2 {
        // Long enough to see a speed in slow movement, short enough for a flick.
        const MEMORY_MS: f64 = 6.0;
        if out == [0.0; 2] {
            return out;
        }
        let gap = (t - self.last).max(0.0);
        self.last = t;
        if gap > 60.0 {
            // A new move. Slow until it shows otherwise.
            (self.out, self.hand) = (0.0, 0.1);
        }
        let keep = (-gap / MEMORY_MS).exp();
        self.out = self.out * keep + len(out) / MEMORY_MS;
        // Closes in on the hand speed that gives this pointer speed.
        let mut g = curve.eval(self.hand);
        for _ in 0..6 {
            let was = self.hand.max(1e-3);
            self.hand = (was * self.out / g).sqrt();
            g = curve.eval(self.hand);
            if (self.hand - was).abs() < 1e-3 * was {
                break;
            }
        }
        [out[0] / g, out[1] / g]
    }
}

pub struct Engine {
    pub profile: Profile,
    pub driver: DriverState,
    pub suggestion: Option<Change>,
    pub save_error: Option<String>,
    /// Hand speed for the display, easing down so it can be read.
    pub shown_speed: f64,
    /// True while a game has the mouse.
    pub in_game: bool,
    pub practice: bool,
    /// Which curve the current practice target uses: 1 is the one being tested.
    side: usize,
    /// View movement the practice screen hasn't used yet.
    turned: V2,
    /// Clicks it hasn't used yet.
    presses: Vec<Press>,
    /// When the practice target appeared.
    shown_at: f64,
    /// The first click at it, until the target is hit.
    first_try: Option<(f64, Try)>,
    splitter: Splitter,
    before: Uncurve,
    chain: Vec<Stroke>,
    held: bool,
    last_t: f64,
    last_change: Instant,
    last_shot: Instant,
    ignore_until: Option<Instant>,
    /// The curve changed again while the driver was busy.
    resend: bool,
    /// Times another program replaced our settings in the driver.
    taken: u32,
    /// Evidence count when a change was last looked for.
    looked_at: u32,
    dirty: bool,
    dir: PathBuf,
    clock: Instant,

    // Watching the game.
    front: Option<Front>,
    /// The game in front, when it is one I know.
    pub playing: Option<Game>,
    /// Sensitivities read from the games' own settings, last played first.
    pub sens_found: Vec<crate::games::Found>,
    /// Call of Duty's field of view, from the same place.
    pub fov_found: Option<f64>,
    /// What the mouse last said about itself.
    pub mouse: Option<Reading>,
    /// Measuring with a bank card: sideways counts since the button went down.
    pub measuring: Option<f64>,
    /// The DPI that gave, until the window has shown it.
    pub measured: Option<f64>,
    watching: bool,
    pub view: View,
    pub watch_note: Option<String>,
    trail: Vec<(f64, V2)>,
    clicks: Vec<f64>,
    /// Shots waiting for the screen to show how they went.
    waiting: VecDeque<(f64, Vec<Stroke>)>,
    /// The last shot that didn't land as far as anyone could tell, and whether
    /// it is known to have missed. The next one may show what it needed.
    missed: Option<(f64, Vec<Stroke>, bool)>,
    matches: u32,
}

pub type Shared = Arc<Mutex<Engine>>;

/// Turning at least this far sideways between two shots means the first was
/// off. Someone across a room is about this wide.
const SHIFT_DEGREES: f64 = 1.0;

/// Takes the lock even if another thread crashed while holding it.
pub fn lock(e: &Shared) -> MutexGuard<'_, Engine> {
    e.lock().unwrap_or_else(|p| p.into_inner())
}

impl Engine {
    pub fn new(profile: Profile, dir: PathBuf) -> Self {
        Self {
            profile,
            driver: DriverState::Checking,
            suggestion: None,
            save_error: None,
            shown_speed: 0.0,
            in_game: false,
            practice: false,
            side: 0,
            turned: [0.0; 2],
            presses: vec![],
            shown_at: 0.0,
            first_try: None,
            splitter: Splitter::default(),
            before: Uncurve::default(),
            chain: vec![],
            held: false,
            last_t: 0.0,
            last_change: Instant::now(),
            last_shot: Instant::now(),
            ignore_until: None,
            resend: false,
            taken: 0,
            looked_at: 0,
            dirty: false,
            dir,
            clock: Instant::now(),
            front: None,
            playing: None,
            sens_found: vec![],
            fov_found: None,
            measured: None,
            mouse: None,
            measuring: None,
            watching: false,
            view: View::default(),
            watch_note: None,
            trail: vec![],
            clicks: vec![],
            waiting: VecDeque::new(),
            missed: None,
            matches: 0,
        }
    }

    pub fn sens_of(&self, g: Game) -> Option<f64> {
        self.sens_found.iter().find(|f| f.game == g).map(|f| f.sens)
    }

    /// New answers. What counts as a move depends on the mouse's DPI.
    pub fn set_prefs(&mut self, p: crate::tuner::Prefs) {
        self.splitter.set_dpi(p.dpi);
        self.profile.prefs = p;
        self.profile.dpi_changed();
        self.dirty = true;
    }

    /// The DPI it is set to right now, whoever set it.
    pub fn mouse_says(&mut self, r: Option<Reading>) {
        if let Some(r) = r {
            self.use_dpi(r.dpi);
            self.mouse = Some(r);
        }
    }

    fn use_dpi(&mut self, dpi: f64) {
        let was = self.profile.prefs.dpi;
        if (dpi - was).abs() < 1.0 {
            return;
        }
        self.profile.prefs.dpi = dpi;
        self.splitter.set_dpi(dpi);
        self.chain.clear();
        self.profile.dpi_changed();
        self.dirty = true;
    }

    /// Writes down a button that stayed held, for the doctor. On its own thread,
    /// so the mouse never waits for the disk.
    pub fn click_fault(&mut self, button: usize, fault: Fault) {
        // Windows doesn't pass on what happens over some other windows, so
        // outside games a release that never came means nothing.
        if fault == Fault::Lost && !self.in_game {
            return;
        }
        let since = |t: Instant| t.elapsed().as_secs_f64();
        let line = format!(
            "{} v{}: {} button {}, {}, {}, {:.1} s after the last curve change\n",
            crate::tuner::unix_now(),
            env!("CARGO_PKG_VERSION"),
            crate::clicks::NAMES[button.min(4)],
            fault.name(),
            if self.in_game { "in a game" } else { "outside games" },
            if self.watching { "watching the screen" } else { "not watching" },
            since(self.last_change),
        );
        let path = self.dir.join("clicks.log");
        std::thread::spawn(move || {
            use std::io::Write;
            if std::fs::metadata(&path).map_or(0, |m| m.len()) < 200_000
                && let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path)
            {
                f.write_all(line.as_bytes()).ok();
            }
        });
    }

    /// Starts or stops measuring the DPI by hand.
    pub fn measure(&mut self, on: bool) {
        self.measuring = on.then_some(0.0);
    }

    fn measure_step(&mut self, ev: &MouseEvent) {
        let Some(far) = &mut self.measuring else { return };
        if ev.left == Some(true) {
            *far = 0.0;
        } else if self.held {
            *far += ev.raw[0];
        }
        if ev.left == Some(false) {
            // A plain click measures nothing and leaves it waiting.
            if let Some(dpi) = mouse::from_card(*far) {
                self.measuring = None;
                self.measured = Some(dpi);
                self.use_dpi(dpi);
            }
        }
    }

    pub fn now_ms(&self) -> f64 {
        self.clock.elapsed().as_secs_f64() * 1000.0
    }

    /// The clock mouse packets are timed with.
    pub fn clock(&self) -> Instant {
        self.clock
    }

    /// Games only teach something when the curve is really being applied, and
    /// when the view is the person's own.
    fn learning_from_games(&self) -> bool {
        self.in_game
            && self.profile.prefs.learn_in_games
            && self.driver == DriverState::Live
            && self.view.following != Some(false)
    }

    /// The curve in use, which in a practice test may be the variation.
    fn curve(&self) -> &Curve {
        match &self.profile.test {
            Some(t) if self.practice && self.side == 1 => &t.curve,
            _ => &self.profile.active,
        }
    }

    pub fn learning(&self) -> bool {
        self.profile.setup_done && (self.practice || self.learning_from_games())
    }

    pub fn on_mouse(&mut self, mut ev: MouseEvent) {
        if ev.curved {
            ev.raw = self.before.undo(ev.t_ms, ev.out, &self.profile.active);
        }
        self.measure_step(&ev);
        if ev.raw != [0.0; 2] || ev.out != [0.0; 2] {
            let dt = (ev.t_ms - self.last_t).clamp(0.0625, 100.0);
            self.last_t = ev.t_ms;
            if self.practice && !(ev.curved && self.side == 0) {
                // Practice applies the curve itself when the driver hasn't, so it
                // works without one and can switch curves in an instant.
                let g = self.curve().eval(len(ev.raw) / dt);
                ev.out = [ev.raw[0] * g, ev.raw[1] * g];
            } else if !self.practice && !ev.curved {
                ev.out = ev.raw;
            }
            if self.practice {
                self.turned[0] += ev.out[0];
                self.turned[1] += ev.out[1];
            }
        }
        if self.in_game && !self.practice && !ev.curved && ev.raw != [0.0; 2] {
            // This mouse isn't going through the curve, so it can't teach us
            // anything about it.
            self.splitter.clear();
            self.chain.clear();
            return;
        }
        if self.watching && ev.out != [0.0; 2] {
            let full = self.trail.len() >= 4000;
            match self.trail.last_mut() {
                // A fast mouse sends far more than the watcher needs.
                Some(l) if ev.t_ms - l.0 < 1.0 => l.1 = [l.1[0] + ev.out[0], l.1[1] + ev.out[1]],
                _ if !full => self.trail.push((ev.t_ms, ev.out)),
                _ => {}
            }
        }
        // While the button is held the hand is spraying or dragging, not aiming.
        if !self.held {
            let mut done = vec![];
            let curve = match &self.profile.test {
                Some(t) if self.practice && self.side == 1 => &t.curve,
                _ => &self.profile.active,
            };
            self.splitter.push(ev.t_ms, ev.raw, ev.out, curve, &mut done);
            self.collect(done);
        }
        if self.practice && ev.left == Some(true) {
            self.presses.push(Press { t: ev.t_ms, turned: self.turned });
        }
        self.shown_speed = self.shown_speed.max(self.splitter.speed);
        if let Some(down) = ev.left
            && !self.practice
        {
            if down && !self.held {
                self.game_click(ev.t_ms);
            }
            self.held = down;
            self.last_shot = Instant::now();
        }
    }

    fn settled(&self) -> bool {
        self.ignore_until.is_none_or(|t| Instant::now() > t)
    }

    fn collect(&mut self, strokes: Vec<Stroke>) {
        if strokes.is_empty() || !self.learning() || !self.settled() {
            return;
        }
        for s in strokes {
            self.profile.observe_stroke(&s);
            if !self.practice
                && self.chain.last().is_some_and(|p| s.at - (p.at + p.ms) > NEW_AIM_MS)
            {
                self.chain.clear();
            }
            if self.chain.len() < 40 {
                self.chain.push(s);
            }
        }
        self.dirty = true;
    }

    fn finish_stroke(&mut self) {
        let mut done = vec![];
        let curve = self.curve().clone();
        self.splitter.finish(&curve, &mut done);
        self.collect(done);
    }

    fn game_click(&mut self, t: f64) {
        let still = self.splitter.still_ms();
        self.finish_stroke();
        let chain = std::mem::take(&mut self.chain);
        self.splitter.clear();
        if !self.learning() || !self.settled() {
            return;
        }
        if self.watching {
            self.clicks.push(t);
            let chain = if still > LONGEST_HOLD_MS { vec![] } else { chain };
            self.waiting.push_back((t, chain));
        } else if still <= LONGEST_HOLD_MS {
            self.judge_blind(&chain);
        }
    }

    /// Learns from a shot without knowing whether it hit.
    fn judge_blind(&mut self, chain: &[Stroke]) {
        self.profile.observe_shot(chain, Source::Game);
        let mut found = vec![];
        judge_chain(chain, self.profile.prefs.dpi, &mut found);
        self.keep(found);
    }

    // Watching the game.

    /// What to watch now, if anything.
    pub fn to_watch(&self) -> Option<Front> {
        let p = &self.profile;
        (p.setup_done && p.prefs.may_watch(self.playing) && self.in_game && !self.practice && self.driver == DriverState::Live)
            .then(|| self.front.clone())
            .flatten()
            .filter(|f| f.fills)
    }

    /// Mouse movement and shots since the last call.
    pub fn take_trail(&mut self) -> (Vec<(f64, V2)>, Vec<f64>) {
        self.watching = true;
        self.watch_note = None;
        (std::mem::take(&mut self.trail), std::mem::take(&mut self.clicks))
    }

    pub fn watch_failed(&mut self, code: i32) {
        self.watch_note = Some(format!("Windows wouldn't share the screen (error {code:#x}), so I'm learning from the mouse alone."));
        self.stopped_watching();
    }

    /// The graphics card has no room to spare next to this game.
    pub fn watch_busy(&mut self) {
        self.stopped_watching();
        self.watch_note = Some("Your graphics card is busy with the game, so I stopped watching for five minutes and only use the mouse.".into());
    }

    pub fn stopped_watching(&mut self) {
        self.watching = false;
        self.view = View::default();
        self.trail.clear();
        self.clicks.clear();
        if let Some((_, chain, false)) = self.missed.take() {
            self.judge_blind(&chain);
        }
        for (_, chain) in std::mem::take(&mut self.waiting) {
            self.judge_blind(&chain);
        }
    }

    pub fn on_look(&mut self, view: View, found: Vec<Verdict>) {
        self.view = view;
        for v in found {
            let Some(i) = self.waiting.iter().position(|w| w.0 == v.t) else { continue };
            let (_, chain) = self.waiting.remove(i).unwrap_or_default();
            self.judge_shot(v, chain);
        }
        // The screen never answered for these.
        let late = self.now_ms() - 1200.0;
        while self.waiting.front().is_some_and(|w| w.0 < late) {
            if let Some((_, chain)) = self.waiting.pop_front() {
                self.judge_blind(&chain);
            }
        }
        // Nothing came after it, so it stands alone.
        let old = self.now_ms() - 2500.0;
        if let Some((_, chain, known)) = self.missed.take_if(|m| m.0 < old)
            && !known
        {
            self.judge_blind(&chain);
        }
        self.check_sensitivity();
    }

    fn judge_shot(&mut self, v: Verdict, mut chain: Vec<Stroke>) {
        // Not the person's own view: a replay, a menu, someone else's game.
        if self.view.following == Some(false) {
            self.missed = None;
            return;
        }
        if let Some(hit) = v.hit.filter(|_| v.sure >= 0.6) {
            self.profile.saw_shot(hit);
            self.dirty = true;
        }
        // Through a scope the same hand movement turns less, so it says nothing
        // about the curve without one.
        if self.view.zoomed {
            self.missed = None;
            return;
        }
        let mut sure = v.sure;
        if let Some((t, before, known)) = self.missed.take() {
            let follows = chain.first().is_some_and(|s| s.at - t < 600.0) && before.len() + chain.len() <= 8;
            let fix = total(&chain).map(|c| c.abs() * self.profile.prefs.degrees_per_count());
            if follows && known {
                // A miss and then a fix: the first move needed to reach all the way.
                chain = before.into_iter().chain(chain).collect();
            } else if follows && v.hit == Some(true) && fix[0] >= SHIFT_DEGREES && fix[0] > fix[1] {
                // It took a step sideways to land the next one, so this one was
                // off by that much. Up and down doesn't count, because pulling
                // against recoil looks the same. They may have moved too.
                self.profile.saw_shot(false);
                sure *= 0.65;
                chain = before.into_iter().chain(chain).collect();
            } else if !known {
                self.judge_blind(&before);
            }
        }
        if chain.is_empty() {
            return;
        }
        match v.hit {
            Some(true) => {
                self.profile.observe_shot(&chain, Source::Game);
                let e = judge_seen(&chain, sure, self.profile.prefs.dpi);
                self.keep(e.into_iter().collect());
            }
            hit => self.missed = Some((v.t, chain, hit.is_some())),
        }
    }

    /// Corrects the in-game sensitivity when the screen shows a different one.
    fn check_sensitivity(&mut self) {
        // Its own settings file knows better than a picture.
        if self.sens_of(self.profile.prefs.game).is_some() {
            return;
        }
        let p = &mut self.profile.prefs;
        // Call of Duty's view is as wide as the player sets it, so the picture
        // can't tell. Its settings file can.
        if p.game == Game::CallOfDuty {
            return;
        }
        let Some(seen) = self.view.degrees_per_count(p.game.fov()) else { return };
        let off = (seen / p.degrees_per_count()).ln().abs();
        // Small differences are measuring error.
        self.matches = if off > 0.08 && self.view.following == Some(true) && !self.view.zoomed { self.matches + 1 } else { 0 };
        if self.matches > 600 {
            p.set_degrees_per_count(seen);
            self.matches = 0;
            self.dirty = true;
        }
    }

    /// Which window has the screen, and whether a game has the mouse.
    pub fn set_front(&mut self, front: Option<Front>, hidden: bool) {
        let game = front.as_ref().and_then(|f| Game::from_window(&f.title, &f.exe)).filter(|_| front.as_ref().is_some_and(|f| !f.ours));
        let gaming = hidden && front.as_ref().is_some_and(|f| !f.ours && (f.fills || game.is_some()));
        if gaming != self.in_game {
            self.in_game = gaming;
            self.chain.clear();
        }
        // A program's own name is certain, so its menus count too. A title isn't:
        // a web page about a game has the same one.
        let certain = front.as_ref().is_some_and(|f| crate::tuner::is_cod(&f.exe));
        if (gaming || certain)
            && let Some(g) = game
            && g != self.profile.prefs.game
        {
            self.profile.prefs.play(g);
            self.matches = 0;
            self.dirty = true;
        }
        self.playing = game;
        self.front = front;
    }

    fn keep(&mut self, found: Vec<Evidence>) {
        for e in found {
            self.profile.observe(e);
            self.dirty = true;
        }
    }

    // Practice screen.

    pub fn practice_on(&mut self, on: bool) {
        self.practice = on;
        self.side = 0;
        self.turned = [0.0; 2];
        self.presses.clear();
        self.first_try = None;
        self.chain.clear();
        self.held = false;
        self.splitter.set_dpi(self.profile.prefs.dpi);
        self.splitter.set_target(None);
    }

    pub fn take_turn(&mut self) -> V2 {
        std::mem::take(&mut self.turned)
    }

    /// Clicks since the last call, each with the view movement before it that
    /// `take_turn` is about to return.
    pub fn take_presses(&mut self) -> Vec<Press> {
        std::mem::take(&mut self.presses)
    }

    /// Side to side on a wide screen, in degrees, as in the person's game.
    pub fn fov(&self) -> f64 {
        let g = self.profile.prefs.game;
        self.fov_found.filter(|_| g == Game::CallOfDuty).unwrap_or(g.fov())
    }

    /// Splits the time up to a click into its parts, and keeps the first click
    /// at each target. Returns that one once the target is hit.
    pub fn practice_click(&mut self, t: f64, first: bool, hit: bool, kind: usize, far: f64) -> Option<Try> {
        if first {
            self.first_try = self.parts(t).map(|parts| (t, Try { kind: kind as u8, parts, usual: usual_ms(far) as f32, hit, extra: 0.0 }));
        }
        if !hit {
            return None;
        }
        self.end_try(t)
    }

    /// Seconds from when the target appeared to a click.
    pub fn since_shown(&self, t: f64) -> f64 {
        (t - self.shown_at) / 1000.0
    }

    /// The target is gone, hit or not.
    pub fn end_try(&mut self, t: f64) -> Option<Try> {
        let (at, mut done) = self.first_try.take()?;
        done.extra = if done.hit { 0.0 } else { (t - at).max(0.0) as f32 };
        self.profile.potential.add(done);
        self.dirty = true;
        Some(done)
    }

    /// Before moving, the first move, fixing it, and before the click.
    fn parts(&self, click: f64) -> Option<[f32; 4]> {
        let moves: Vec<(f64, f64)> = self
            .chain
            .iter()
            .map(|s| (s.at, s.ms))
            .chain(self.splitter.unfinished().filter(|s| s.1 >= 20.0))
            .filter(|s| s.0 < click)
            .map(|(at, ms)| (at, (at + ms).min(click)))
            .collect();
        let (first, last) = (moves.first()?, moves.last()?);
        let wait = first.0 - self.shown_at;
        // Nobody reacts this fast. The hand was still busy with the last target.
        if wait < 90.0 {
            return None;
        }
        Some([wait, first.1 - first.0, last.1 - first.1, click - last.1].map(|x| x.max(0.0) as f32))
    }

    /// A new target, and which curve to aim at it with.
    pub fn practice_target(&mut self, offset: Option<V2>, side: usize) {
        self.side = side;
        self.shown_at = self.now_ms();
        self.first_try = None;
        self.chain.clear();
        self.splitter.set_target(offset);
    }

    /// The target was hit. Says what was good about it.
    pub fn practice_hit(&mut self, seconds: f64, far: f64) -> Grade {
        self.finish_stroke();
        let chain = std::mem::take(&mut self.chain);
        let pace = seconds * 1000.0 / usual_ms(far);
        let usual = self.profile.habits.pace;
        let grade = Grade { clean: chain.len() == 1, quick: usual > 0.0 && pace < usual * 0.85 };
        if !self.learning() {
            return grade;
        }
        self.profile.habits.hit(seconds, pace);
        self.profile.rewards.clean += u32::from(grade.clean);
        self.dirty = true;
        if self.side == 0 {
            self.profile.observe_shot(&chain, Source::Practice);
        }
        self.learn_practice(&chain);
        grade
    }

    fn learn_practice(&mut self, chain: &[Stroke]) {
        let dpi = self.profile.prefs.dpi;
        // Only the first move. The ones after it depend on what it left over.
        let found = chain.first().and_then(|s| s.judge(s.needed?, Source::Practice, dpi));
        // Under the tested curve a stroke still shows which sensitivity fits,
        // but it is no mark for or against the curve in use.
        match found {
            Some(e) if self.side == 1 => self.profile.memory.push(e),
            Some(e) => self.profile.observe(e),
            None => {}
        }
        self.dirty = true;
    }

    /// The person clicked and missed. Replays their first move at other speeds:
    /// the result is what to multiply the curve by for it to have hit, and 1
    /// means no curve would have fixed it.
    pub fn practice_miss(&self, radius: f64) -> Option<Replay> {
        let s = self.chain.first()?;
        let needed = s.needed?;
        let d = len(needed);
        if d < 3.0 {
            return None;
        }
        let along = (s.out[0] * needed[0] + s.out[1] * needed[1]) / d;
        let side = (s.out[0] * needed[1] - s.out[1] * needed[0]).abs() / d;
        let by = d / along.max(1.0);
        Some(Replay {
            landed: along / d,
            // Off to the side, or so far out that it was another kind of move.
            fix: (side * by <= radius && (0.7..1.4).contains(&by) && (along - d).abs() > radius).then_some(by),
        })
    }

    /// Between rounds is a fair time to change the curve.
    pub fn practice_break(&mut self) -> Option<Change> {
        self.practice_target(None, 0);
        if !self.profile.prefs.on || self.profile.prefs.mode == Mode::Off {
            return None;
        }
        let c = match self.profile.end_test() {
            Some(c) => c,
            None if self.last_change.elapsed() > BETWEEN_CHANGES => self.profile.next_change()?,
            None => return None,
        };
        if self.profile.prefs.mode == Mode::Ask {
            self.suggestion = Some(c);
            return None;
        }
        Some(c)
    }

    // Changing the curve.

    /// Looks for a change worth making now. Returns it if it should be applied.
    fn tick(&mut self) -> Option<Change> {
        let now = self.now_ms();
        if !self.held {
            let mut done = vec![];
            let curve = match &self.profile.test {
                Some(t) if self.practice && self.side == 1 => &t.curve,
                _ => &self.profile.active,
            };
            self.splitter.advance(now, curve, &mut done);
            self.collect(done);
        }
        self.shown_speed *= 0.6;
        let p = &self.profile;
        if !p.setup_done || !p.prefs.on || p.prefs.mode == Mode::Off || self.practice || self.driver == DriverState::Sending {
            return None;
        }
        // Never in a fight or in the middle of a movement, and spaced out enough
        // for the hand to settle into each step.
        let quiet = !self.held && self.last_shot.elapsed() > AFTER_A_FIGHT && self.splitter.still_ms() > 400.0;
        if !quiet || self.last_change.elapsed() < BETWEEN_CHANGES || self.suggestion.is_some() || p.evidence() == self.looked_at {
            return None;
        }
        self.looked_at = p.evidence();
        let c = p.next_change()?;
        if p.prefs.mode == Mode::Ask {
            self.suggestion = Some(c);
            return None;
        }
        Some(c)
    }

    /// What to write to disk, if anything changed. Writing happens without the
    /// lock, so the mouse never waits for the disk.
    fn to_save(&mut self) -> Option<(Profile, PathBuf)> {
        std::mem::take(&mut self.dirty).then(|| (self.profile.clone(), self.dir.join("profile.json")))
    }

    pub fn save(&mut self) -> std::io::Result<()> {
        self.dirty = false;
        save_profile(&self.profile, &self.dir.join("profile.json"))
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn touch(&mut self) {
        self.dirty = true;
    }

    fn backup(&self) -> PathBuf {
        self.dir.join("raw-accel-before.bin")
    }

    pub fn status(&self) -> String {
        let p = &self.profile;
        if let Some(s) = &self.suggestion {
            return format!("Suggested change. {}", s.why);
        }
        if let DriverState::Off(why) = &self.driver {
            return why.to_string();
        }
        if self.driver == DriverState::Sending {
            return "Sending the curve to your mouse...".into();
        }
        if p.prefs.mode == Mode::Off {
            return "Tuning is off. Your curve stays as it is.".into();
        }
        if self.practice
            && let Some(t) = &p.test
        {
            return format!("Testing {} against your curve.", t.trial.about());
        }
        match p.strokes_to_go() {
            0 => "Always learning. Your curve fits what I've seen so far.".into(),
            n => format!("Always learning. {n} more shots until the next check."),
        }
    }
}

/// Makes a change and sends it to the mouse driver.
pub fn accept(shared: &Shared, c: Change) {
    let mut e = lock(shared);
    e.profile.accept(c);
    e.suggestion = None;
    drop(e);
    send(shared);
}

/// Uses a curve the person set by hand.
pub fn set_curve(shared: &Shared, c: Curve, why: &str) {
    let mut e = lock(shared);
    e.profile.set_wanted(c, why);
    e.suggestion = None;
    drop(e);
    send(shared);
}

/// Goes back to an earlier curve without forgetting anything.
pub fn go_back(shared: &Shared, c: Curve) {
    let mut e = lock(shared);
    e.profile.go_back(c);
    e.suggestion = None;
    drop(e);
    send(shared);
}

/// Sends the active curve on its own thread, since the driver takes a second.
pub fn send(shared: &Shared) {
    let mut e = lock(shared);
    e.last_change = Instant::now();
    e.dirty = true;
    e.chain.clear();
    e.splitter.clear();
    let dpi = e.profile.prefs.dpi;
    e.splitter.set_dpi(dpi);
    if matches!(e.driver, DriverState::Off(Problem::Missing | Problem::Version(..))) {
        return;
    }
    e.profile.prefs.on = true;
    e.ignore_until = Some(Instant::now() + Duration::from_millis(1300));
    if e.driver == DriverState::Sending {
        e.resend = true;
        return;
    }
    e.driver = DriverState::Sending;
    let shared = shared.clone();
    drop(e);
    std::thread::spawn(move || {
        loop {
            let (curve, backup) = {
                let mut e = lock(&shared);
                e.resend = false;
                (e.profile.active.clone(), e.backup())
            };
            let result = keep_backup(&backup).and_then(|()| driver::apply(&curve));
            let mut e = lock(&shared);
            // Changed again while the driver was busy: send the newer one.
            if e.resend {
                continue;
            }
            e.driver = match result {
                Ok(()) => DriverState::Live,
                Err(why) => DriverState::Off(why),
            };
            e.ignore_until = Some(Instant::now() + Duration::from_millis(200));
            return;
        }
    });
}

/// The person pressed Apply: look for the driver again and take it back if
/// another program has it. Returns false when there is no driver to use.
pub fn apply(shared: &Shared, curve: Option<Curve>) -> bool {
    let state = driver::check();
    {
        let mut e = lock(shared);
        e.taken = 0;
        if e.driver != DriverState::Sending {
            e.driver = match &state {
                Ok(()) => DriverState::Checking,
                Err(why) => DriverState::Off(why.clone()),
            };
        }
    }
    match curve {
        Some(c) => set_curve(shared, c, "You set this curve yourself."),
        None => send(shared),
    }
    state.is_ok()
}

/// Keeps the curve in the driver without anyone having to look: finds the
/// driver when it gets installed, tries again after a failure, and puts the
/// curve back if something replaced it.
fn look_after_driver(shared: &Shared) {
    let (state, on, curve) = {
        let e = lock(shared);
        if e.last_change.elapsed() < Duration::from_secs(5) {
            return;
        }
        (e.driver.clone(), e.profile.prefs.on && e.profile.setup_done, e.profile.active.clone())
    };
    match state {
        DriverState::Live => {
            let Ok(now) = driver::read() else {
                lock(shared).driver = DriverState::Off(Problem::Missing);
                return;
            };
            if now == driver::encode(&curve) {
                return;
            }
            let give_up = {
                let mut e = lock(shared);
                if e.driver != DriverState::Live || e.profile.active != curve {
                    return; // changed while we were looking
                }
                e.taken += 1;
                if e.taken > 3 {
                    e.driver = DriverState::Off(Problem::Taken);
                }
                e.taken > 3
            };
            if !give_up {
                resend(shared);
            }
        }
        DriverState::Off(Problem::Missing | Problem::Version(..) | Problem::Failed(_)) if on && driver::check().is_ok() => {
            lock(shared).driver = DriverState::Checking;
            resend(shared);
        }
        _ => {}
    }
}

/// Sends the same curve again, which is no reason to delay the next change.
fn resend(shared: &Shared) {
    let before = lock(shared).last_change;
    send(shared);
    lock(shared).last_change = before;
}

/// Saves whatever Raw Accel was doing before this app first changed it.
fn keep_backup(path: &Path) -> Result<(), Problem> {
    let now = driver::read()?;
    if !driver::is_ours(&now) && driver::is_whole(&now) {
        write_safely(path, &now).map_err(|e| Problem::Failed(format!("couldn't back up your old settings ({e})")))?;
    }
    Ok(())
}

/// Puts Raw Accel back how it was and stops tuning.
pub fn give_back(shared: &Shared) {
    let shared = shared.clone();
    std::thread::spawn(move || {
        let path = lock(&shared).backup();
        let old = std::fs::read(path).ok();
        let result = driver::restore(old.as_deref());
        let mut e = lock(&shared);
        e.profile.prefs.on = false;
        e.dirty = true;
        e.driver = DriverState::Off(match result {
            Ok(()) => Problem::TurnedOff,
            Err(why) => why,
        });
    });
}

/// Starts the background work: driver setup, the mouse listener, the game
/// watcher, and the clock that looks for changes four times a second.
/// Call it after the window system has started: on Windows, the last one to ask
/// for raw mouse input gets it.
pub fn start(shared: &Shared) {
    let s = shared.clone();
    std::thread::spawn(move || {
        let state = driver::check();
        let ready = {
            let mut e = lock(&s);
            let dpi = e.profile.prefs.dpi;
            e.splitter.set_dpi(dpi);
            match state {
                Ok(()) if !e.profile.prefs.on => {
                    e.driver = DriverState::Off(Problem::TurnedOff);
                    false
                }
                Ok(()) => e.profile.setup_done,
                Err(why) => {
                    e.driver = DriverState::Off(why);
                    false
                }
            }
        };
        if ready {
            resend(&s);
        }
        loop {
            std::thread::sleep(Duration::from_secs(15));
            look_after_driver(&s);
        }
    });
    crate::windows::listen(shared.clone());
    keep_settings_right(shared.clone());
    crate::watch::start(shared.clone());
    crate::update::start(shared.clone());
    let s = shared.clone();
    std::thread::spawn(move || {
        let mut saved = Instant::now();
        loop {
            std::thread::sleep(Duration::from_millis(250));
            let (front, hidden) = (crate::windows::front(), crate::windows::pointer_hidden());
            let change = {
                let mut e = lock(&s);
                e.set_front(front, hidden);
                e.tick()
            };
            if let Some(c) = change {
                accept(&s, c);
            }
            if saved.elapsed() > Duration::from_secs(30) {
                saved = Instant::now();
                let job = lock(&s).to_save();
                if let Some((p, path)) = job {
                    let result = save_profile(&p, &path);
                    let mut e = lock(&s);
                    e.dirty |= result.is_err();
                    e.save_error = result.err().map(|why| why.to_string());
                }
            }
        }
    });
}

/// Keeps the DPI and the in-game sensitivity what they really are, whatever
/// program or menu they were changed in. Rests during a game, so the mouse has
/// nothing to do but aim.
fn keep_settings_right(shared: Shared) {
    std::thread::spawn(move || {
        crate::windows::run_quietly();
        loop {
            let (busy, game) = {
                let e = lock(&shared);
                (e.in_game || e.practice, e.profile.prefs.game)
            };
            if !busy {
                let (said, can_ask) = (mouse::read(), mouse::can_ask());
                let at = crate::games::Places::here();
                let found = at.look();
                let fov = (game == Game::CallOfDuty).then(|| crate::cod::find_fov(&at.cod)).flatten();
                let mut e = lock(&shared);
                e.mouse_says(said);
                if !can_ask {
                    // Another mouse now, of a kind that keeps it to itself.
                    e.mouse = None;
                }
                e.sens_found = found;
                if let Some(s) = e.sens_of(game)
                    && e.profile.prefs.game == game
                    && (s - e.profile.prefs.game_sens).abs() > 1e-4
                {
                    e.profile.prefs.set_sens(s);
                    e.dirty = true;
                }
                e.fov_found = fov;
            }
            // The first packet says which mouse it is, so look again soon.
            let known = lock(&shared).mouse.is_some();
            std::thread::sleep(Duration::from_secs(if known { 20 } else { 3 }));
        }
    });
}

/// Writes to a spare file first and waits for it to reach the disk, so neither
/// a crash nor a power cut can leave half a file.
fn write_safely(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let spare = path.with_extension("new");
    let mut f = std::fs::File::create(&spare)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(spare, path)
}

/// Saves, keeping the last good copy beside it.
pub fn save_profile(p: &Profile, path: &Path) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(p)?;
    if path.exists() {
        std::fs::copy(path, path.with_extension("previous.json")).ok();
    }
    write_safely(path, &bytes)
}

pub fn load_profile(path: &Path) -> std::io::Result<Profile> {
    let mut p: Profile = serde_json::from_slice(&std::fs::read(path)?)?;
    p.check();
    Ok(p)
}

/// The saved profile, or the copy before it, or a fresh one. A file that can't
/// be read is set aside, not overwritten.
pub fn load_or_new(dir: &Path) -> Profile {
    use std::io::ErrorKind;
    let path = dir.join("profile.json");
    let mut result = load_profile(&path);
    // Virus scanners can hold a file for a moment just after sign-in.
    for _ in 0..10 {
        match &result {
            Err(e) if !matches!(e.kind(), ErrorKind::NotFound | ErrorKind::InvalidData | ErrorKind::UnexpectedEof) => {
                std::thread::sleep(Duration::from_millis(200));
                result = load_profile(&path);
            }
            _ => break,
        }
    }
    let Err(e) = result else { return result.unwrap_or_default() };
    if e.kind() != ErrorKind::NotFound {
        std::fs::rename(&path, dir.join(format!("profile-unreadable-{}.json", crate::tuner::unix_now()))).ok();
    }
    load_profile(&path.with_extension("previous.json")).unwrap_or_default()
}

/// Resets what was learned but keeps the person's answers and curve. A copy of
/// everything is left in the data folder.
pub fn forget(shared: &Shared) -> std::io::Result<()> {
    let mut e = lock(shared);
    save_profile(&e.profile, &e.dir.join("before-forgetting.json"))?;
    clear(&mut e.profile);
    e.dirty = true;
    Ok(())
}

fn clear(p: &mut Profile) {
    let curve = p.active.clone();
    let mut fresh = Profile::default();
    fresh.setup_done = p.setup_done;
    fresh.prefs = p.prefs.clone();
    *p = fresh;
    p.set_wanted(curve, "Started learning from scratch.");
}

pub fn describe(f: Freedom) -> (&'static str, &'static str) {
    match f {
        Freedom::Best => ("Find my best curve", "Up to 35% from where you start. When a variation wins a fair test, the limit moves with it."),
        Freedom::Wide => ("Within 40% of mine", "Plenty of room, but it stays in reach of your shape."),
        Freedom::Some => ("Within 20% of mine", "Keeps your shape and fixes the clear misses."),
        Freedom::Close => ("Within 10% of mine", "Small touches only."),
    }
}

/// A click on the practice screen, at the moment the mouse said so. The screen
/// only looks once a frame, and a flick turns several degrees in that time.
#[derive(Clone, Copy, Debug)]
pub struct Press {
    pub t: f64,
    /// How much of the view movement not used yet came before it.
    pub turned: V2,
}

/// A missed practice shot, replayed.
#[derive(Clone, Copy, Debug)]
pub struct Replay {
    /// Share of the distance the first move covered.
    pub landed: f64,
    /// What to multiply the curve by at that speed for it to have hit.
    pub fix: Option<f64>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curve::Preset;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("curvepaw-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_broken_profile_is_set_aside() {
        let d = temp("broken");
        std::fs::write(d.join("profile.json"), "{ nope").unwrap();
        assert!(!load_or_new(&d).setup_done);
        assert_eq!(std::fs::read_dir(&d).unwrap().filter(|f| f.as_ref().unwrap().file_name().to_string_lossy().starts_with("profile-unreadable")).count(), 1);
        // With an earlier good copy, that one is used.
        let mut good = Profile::default();
        good.setup_done = true;
        save_profile(&good, &d.join("profile.json")).unwrap();
        save_profile(&good, &d.join("profile.json")).unwrap();
        std::fs::write(d.join("profile.json"), "").unwrap();
        assert!(load_or_new(&d).setup_done);
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn games_teach_only_while_the_curve_is_live() {
        let mut p = Profile::default();
        p.setup_done = true;
        for (state, learns) in [(DriverState::Live, true), (DriverState::Off(Problem::Missing), false)] {
            let mut e = Engine::new(p.clone(), temp("live"));
            e.driver = state;
            e.in_game = true;
            let mut t = 0.0;
            for _ in 0..5 {
                for (dist, ms) in [(400.0, 120), (40.0, 80)] {
                    let mut sent = 0.0;
                    for i in 1..=ms {
                        let u = f64::from(i) / f64::from(ms);
                        let pos = (dist * u * u * u * (10.0 - 15.0 * u + 6.0 * u * u) as f64).round();
                        t += 1.0;
                        e.on_mouse(MouseEvent { t_ms: t, raw: [pos - sent, 0.0], out: [pos - sent, 0.0], curved: learns, left: None });
                        sent = pos;
                    }
                }
                e.on_mouse(MouseEvent { t_ms: t, left: Some(true), ..Default::default() });
                // A spray while held must not count.
                for _ in 0..200 {
                    t += 1.0;
                    e.on_mouse(MouseEvent { t_ms: t, raw: [0.0, 3.0], out: [0.0, 3.0], curved: learns, left: None });
                }
                e.on_mouse(MouseEvent { t_ms: t, left: Some(false), ..Default::default() });
                t += 600.0;
            }
            assert_eq!(e.profile.memory.len(), if learns { 5 } else { 0 });
            assert_eq!(e.profile.habits.clicks, if learns { 5 } else { 0 });
        }
    }

    #[test]
    fn a_shot_is_split_into_its_parts() {
        let mut p = Profile::default();
        p.setup_done = true;
        let mut e = Engine::new(p, temp("parts"));
        e.driver = DriverState::Live;
        e.practice_on(true);
        // The clock runs from when the engine was made, so play a little ahead.
        for (fix, wait, late) in [(0.0, 200.0, 60.0), (60.0, 320.0, 20.0)] {
            e.practice_target(Some([480.0, 0.0]), 0);
            let mut t = (e.shown_at + wait).round();
            let began = t;
            flick(&mut e, &mut t, 480.0);
            if fix > 0.0 {
                flick(&mut e, &mut t, fix);
            }
            for _ in 0..late as u32 {
                t += 1.0;
                e.on_mouse(MouseEvent { t_ms: t, curved: true, ..Default::default() });
            }
            e.on_mouse(MouseEvent { t_ms: t, left: Some(true), curved: true, ..Default::default() });
            assert_eq!(e.take_presses().len(), 1);
            let got = e.practice_click(t, true, true, 1, 480.0).unwrap();
            let [react, travel, fixing, settle] = got.parts.map(f64::from);
            assert!((react - wait).abs() < 45.0, "{got:?}");
            assert!((70.0..=135.0).contains(&travel) && (settle - late).abs() < 40.0, "{got:?}");
            assert_eq!(fixing > 40.0, fix > 0.0, "{got:?}");
            assert!((f64::from(got.ms()) - (wait + t - began)).abs() < 1.5);
            e.practice_target(None, 0);
        }
        assert_eq!(e.profile.potential.hits(), 2);
    }

    #[test]
    fn a_much_later_shot_is_not_a_fix() {
        // Turning 80 counts right after a miss is the fix for it. A good while
        // later it is a new target.
        for (gap, landed) in [(200.0, true), (900.0, false)] {
            let mut e = watched();
            let (mut t, view) = (30_000.0, e.view);
            flick(&mut e, &mut t, 400.0);
            let a = shoot(&mut e, &mut t);
            e.on_look(view, vec![Verdict { t: a, hit: Some(false), sure: 0.7 }]);
            t += gap;
            flick(&mut e, &mut t, 80.0);
            let b = shoot(&mut e, &mut t);
            e.on_look(view, vec![Verdict { t: b, hit: Some(true), sure: 0.95 }]);
            let got = e.profile.memory.items();
            assert_eq!(got.len(), 1);
            assert_eq!((got[0].landed - 400.0 / 480.0).abs() < 0.04, landed, "{}", got[0].landed);
        }
    }

    #[test]
    fn practice_applies_the_curve_without_the_driver() {
        let mut p = Profile::default();
        p.setup_done = true;
        p.set_wanted(Curve::flat(2.0), "test");
        let mut e = Engine::new(p, temp("practice"));
        e.driver = DriverState::Off(Problem::Missing);
        e.practice_on(true);
        for i in 0..100 {
            // The same with the driver on: its own result is not used twice.
            let curved = i % 2 == 0;
            e.on_mouse(MouseEvent { t_ms: f64::from(i), raw: [3.0, 0.0], out: [if curved { 6.0 } else { 3.0 }, 0.0], curved, left: None });
        }
        assert_eq!(e.take_turn(), [600.0, 0.0]);
        assert_eq!(e.take_turn(), [0.0, 0.0]);
    }

    /// Plays eased moves into an engine that is in a live, watched game.
    fn watched() -> Engine {
        let mut p = Profile::default();
        p.setup_done = true;
        let mut e = Engine::new(p, temp("watched"));
        (e.driver, e.in_game, e.watching) = (DriverState::Live, true, true);
        e.view.following = Some(true);
        e
    }

    fn flick(e: &mut Engine, t: &mut f64, dist: f64) {
        let mut sent = 0.0;
        for i in 1..=120 {
            let u = f64::from(i) / 120.0;
            let pos = (dist * u * u * u * (10.0 - 15.0 * u + 6.0 * u * u)).round();
            *t += 1.0;
            e.on_mouse(MouseEvent { t_ms: *t, raw: [pos - sent, 0.0], out: [pos - sent, 0.0], curved: true, left: None });
            sent = pos;
        }
    }

    fn shoot(e: &mut Engine, t: &mut f64) -> f64 {
        let at = *t;
        e.on_mouse(MouseEvent { t_ms: at, left: Some(true), ..Default::default() });
        *t += 60.0;
        e.on_mouse(MouseEvent { t_ms: *t, left: Some(false), ..Default::default() });
        at
    }

    #[test]
    fn a_kill_shows_how_far_off_the_shot_before_it_was() {
        for (step, misses) in [(80.0, 1), (6.0, 0)] {
            let mut e = watched();
            let (mut t, view) = (0.0, e.view);
            e.profile.prefs.set_degrees_per_count(0.03);
            flick(&mut e, &mut t, 400.0);
            let a = shoot(&mut e, &mut t);
            e.on_look(view, vec![Verdict { t: a, hit: None, sure: 0.0 }]);
            assert_eq!(e.profile.memory.len(), 0);
            flick(&mut e, &mut t, step);
            let b = shoot(&mut e, &mut t);
            e.on_look(view, vec![Verdict { t: b, hit: Some(true), sure: 0.95 }]);
            assert_eq!((e.profile.rewards.game_hits, e.profile.rewards.game_misses), (1, misses));
            if misses == 1 {
                let got = e.profile.memory.items();
                assert_eq!(got.len(), 1);
                assert!(got[0].seen && (got[0].landed - 400.0 / 480.0).abs() < 0.04, "{}", got[0].landed);
            }
        }
    }

    #[test]
    fn a_miss_then_a_hit_is_one_lesson() {
        let mut e = watched();
        let (mut t, view) = (0.0, e.view);
        flick(&mut e, &mut t, 400.0);
        let a = shoot(&mut e, &mut t);
        e.on_look(view, vec![Verdict { t: a, hit: Some(false), sure: 0.7 }]);
        assert_eq!(e.profile.memory.len(), 0);
        flick(&mut e, &mut t, 80.0);
        let b = shoot(&mut e, &mut t);
        e.on_look(view, vec![Verdict { t: b, hit: Some(true), sure: 0.95 }]);
        let got = e.profile.memory.items();
        assert_eq!(got.len(), 1);
        assert!((got[0].landed - 400.0 / 480.0).abs() < 0.04, "{}", got[0].landed);
        assert_eq!((e.profile.rewards.game_hits, e.profile.rewards.game_misses), (1, 1));
    }

    #[test]
    fn scopes_and_other_peoples_views_teach_nothing() {
        for (following, zoomed) in [(Some(false), false), (Some(true), true)] {
            let mut e = watched();
            let mut t = 0.0;
            flick(&mut e, &mut t, 400.0);
            let at = shoot(&mut e, &mut t);
            let view = View { following, zoomed, ..View::default() };
            e.on_look(view, vec![Verdict { t: at, hit: Some(true), sure: 0.9 }]);
            assert_eq!(e.profile.memory.len(), 0);
        }
    }

    #[test]
    fn no_change_lands_in_a_fight() {
        let mut e = watched();
        let mut t = 0.0;
        let long_ago = Instant::now().checked_sub(Duration::from_secs(3600)).unwrap();
        flick(&mut e, &mut t, 400.0);
        shoot(&mut e, &mut t);
        e.last_change = long_ago;
        let before = e.looked_at;
        // Evidence is waiting, but a shot was just fired.
        e.profile.touch_evidence(50);
        e.tick();
        assert_eq!(e.looked_at, before);
        e.held = true;
        e.last_shot = long_ago;
        e.tick();
        assert_eq!(e.looked_at, before);
    }

    #[test]
    fn games_are_known_by_their_windows() {
        let mut e = watched();
        let f = |title: &str, fills, ours| Some(Front { title: title.into(), exe: String::new(), monitor: 1, fills, ours });
        e.set_front(f("Counter-Strike 2", true, false), true);
        assert!(e.in_game && e.profile.prefs.game == Game::CounterStrike);
        e.set_front(f("Notes", false, false), true);
        assert!(!e.in_game);
        e.set_front(f("Some new shooter", true, false), true);
        assert!(e.in_game && e.profile.prefs.game == Game::CounterStrike);
        e.set_front(f("CurvePaw", true, true), true);
        assert!(!e.in_game);
    }

    #[test]
    fn call_of_duty_is_found_by_its_program_and_left_alone() {
        let mut e = watched();
        let f = |exe: &str| Some(Front { title: "Anything".into(), exe: exe.into(), monitor: 1, fills: true, ours: false });
        for exe in ["cod.exe", "COD26-COD.exe", "sp26-cod.exe", "cod25-cod.exe"] {
            e.set_front(f("notes.exe"), false);
            e.profile.prefs.play(Game::Valorant);
            e.set_front(f(exe), true);
            assert!(e.in_game && e.profile.prefs.game == Game::CallOfDuty, "{exe}");
            // No pictures unless they said so, but the mouse still teaches.
            assert!(e.to_watch().is_none() && e.learning());
        }
        // Its menus count too, though nothing there is learned as aim.
        e.set_front(f("notes.exe"), false);
        e.profile.prefs.play(Game::Valorant);
        e.set_front(f("cod.exe"), false);
        assert!(!e.in_game && e.profile.prefs.game == Game::CallOfDuty);
        e.set_front(f("cod.exe"), true);
        for exe in ["codex.exe", "code.exe", "cod26-cod.exe.txt", "xcod-cod.exe"] {
            assert_eq!(Game::from_window("Anything", exe), None, "{exe}");
        }
        assert_eq!(Game::from_window("Call of Duty\u{ae} HQ", ""), Some(Game::CallOfDuty));
        e.profile.prefs.watch_strict = true;
        assert!(e.to_watch().is_some());
    }

    #[test]
    fn hand_speed_is_worked_out_from_the_pointer() {
        let curve = Preset::SlowThenFast.curve();
        // A flick that speeds up and slows down, through a driver that keeps the
        // part of a dot it couldn't send.
        for (hz, dist) in [(1000.0, 60.0), (1000.0, 900.0), (4000.0, 900.0)] {
            let mut u = Uncurve::default();
            let (mut t, mut left, mut sent, mut hand, mut found) = (1000.0, 0.0, 0.0, 0.0, 0.0);
            let n = (0.15 * hz) as usize;
            for i in 0..n {
                t += 1000.0 / hz;
                let x = (i + 1) as f64 / n as f64;
                let want = (dist * x * x * (3.0 - 2.0 * x)).round();
                let raw = want - sent;
                sent = want;
                let moved = raw * curve.eval(raw * hz / 1000.0) + left;
                let out = moved.trunc();
                left = moved - out;
                hand += raw;
                found += u.undo(t, [out, 0.0], &curve)[0];
            }
            assert!((found / hand - 1.0).abs() < 0.08, "{hz} {dist}: {found:.0} for {hand:.0}");
        }
    }

    #[test]
    fn the_mouse_decides_its_own_dpi() {
        let mut e = watched();
        e.mouse_says(Some(Reading { dpi: 1600.0, brand: "Logitech" }));
        assert_eq!(e.profile.prefs.dpi, 1600.0);
        // Asleep: keep what it said.
        e.mouse_says(None);
        assert!(e.profile.prefs.dpi == 1600.0 && e.mouse.is_some());
        // By hand, with a card: 800 DPI is 2696 counts.
        e.measure(true);
        let go = |e: &mut Engine, t, x, left| e.on_mouse(MouseEvent { t_ms: t, raw: [x, 0.0], out: [x, 0.0], left, ..Default::default() });
        go(&mut e, 1.0, 500.0, None);
        go(&mut e, 2.0, 0.0, Some(true));
        (0..10).for_each(|i| go(&mut e, 3.0 + f64::from(i), 270.0, None));
        go(&mut e, 20.0, 0.0, Some(false));
        assert!(e.profile.prefs.dpi == 800.0 && e.measuring.is_none());
    }
}


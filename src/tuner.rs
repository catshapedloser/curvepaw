//! Decides when to change the curve, by how much, and whether a change helped.

use crate::curve::{Curve, Preset};
use crate::potential::Potential;
use crate::learn::{self, Evidence, Memory, Source, Stroke, Zone, at_knots, cm_per_s, knot_speed};
use crate::rewards::Rewards;
use crate::skills::{Drill, Skills, usual_ms};
use crate::video::{Clip, Found};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    Auto,
    Ask,
    Off,
}

/// How far tuning may go from the curve the person asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Freedom {
    Close,
    Some,
    Wide,
    /// A wide limit that moves: when a variation wins a fair test in Practice,
    /// the limit is drawn around the winner.
    Best,
}

impl Freedom {
    pub const ALL: [Freedom; 4] = [Freedom::Best, Freedom::Wide, Freedom::Some, Freedom::Close];
    pub fn percent(self) -> f64 {
        match self {
            Freedom::Close => 10.0,
            Freedom::Some => 20.0,
            Freedom::Wide => 40.0,
            Freedom::Best => 35.0,
        }
    }
    pub fn reach(self) -> f64 {
        (1.0 + self.percent() / 100.0).ln()
    }
    /// Largest single change. Small enough to get used to as you play.
    pub fn step(self) -> f64 {
        (self.reach() / 10.0).min(0.01)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Focus {
    Small,
    Tracking,
    Turns,
    Everything,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Game {
    Valorant,
    CounterStrike,
    Apex,
    Overwatch,
    Fortnite,
    Siege,
    CallOfDuty,
    Other,
}

impl Game {
    pub const ALL: [Game; 8] = [
        Game::Valorant,
        Game::CounterStrike,
        Game::Apex,
        Game::Overwatch,
        Game::Fortnite,
        Game::Siege,
        Game::CallOfDuty,
        Game::Other,
    ];
    /// From the window in front: the program's file name, or else its title.
    pub fn from_window(title: &str, exe: &str) -> Option<Game> {
        if is_cod(exe) { Some(Game::CallOfDuty) } else { Game::from_title(title) }
    }

    /// Its makers say their anti-cheat looks for cheats that read the screen.
    /// CurvePaw isn't one, but it can't prove that to them, so it doesn't look
    /// at these games unless the person says otherwise.
    pub fn is_strict(self) -> bool {
        self == Game::CallOfDuty
    }

    /// From a window title.
    pub fn from_title(title: &str) -> Option<Game> {
        let t = title.trim().to_lowercase();
        [
            ("valorant", Game::Valorant),
            ("counter-strike", Game::CounterStrike),
            ("apex legends", Game::Apex),
            ("overwatch", Game::Overwatch),
            ("fortnite", Game::Fortnite),
            ("rainbow six", Game::Siege),
            ("call of duty", Game::CallOfDuty),
        ]
        .into_iter()
        .find(|(name, _)| t.starts_with(name) || (*name == "rainbow six" && t.contains(name)))
        .map(|g| g.1)
    }
    pub fn name(self) -> &'static str {
        match self {
            Game::Valorant => "Valorant",
            Game::CounterStrike => "Counter-Strike 2",
            Game::Apex => "Apex Legends",
            Game::Overwatch => "Overwatch 2",
            Game::Fortnite => "Fortnite",
            Game::Siege => "Rainbow Six Siege",
            Game::CallOfDuty => "Call of Duty",
            Game::Other => "Something else",
        }
    }
    /// Degrees turned per mouse count at in-game sensitivity 1.
    fn yaw(self) -> f64 {
        match self {
            Game::Valorant => 0.07,
            Game::CounterStrike | Game::Apex => 0.022,
            Game::Overwatch | Game::CallOfDuty => 0.0066,
            Game::Fortnite => 0.005555,
            Game::Siege => 0.00572958,
            Game::Other => 0.022,
        }
    }
    /// Usual horizontal field of view on a wide screen, for reading clips.
    pub fn fov(self) -> f64 {
        match self {
            Game::CounterStrike | Game::Apex => 106.0,
            Game::Fortnite | Game::CallOfDuty => 80.0,
            Game::Siege => 91.0,
            _ => 103.0,
        }
    }
    pub fn usual_sens(self) -> f64 {
        match self {
            Game::Valorant => 0.4,
            Game::CounterStrike | Game::Apex => 1.2,
            Game::Overwatch => 4.5,
            Game::Fortnite => 7.0,
            Game::Siege => 10.0,
            Game::CallOfDuty => 6.0,
            Game::Other => 1.2,
        }
    }
}

/// `cod.exe`, and one for each year: `cod26-cod.exe`, and `sp26-cod.exe` for its
/// campaign.
pub fn is_cod(exe: &str) -> bool {
    let e = exe.to_lowercase();
    let year = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    e == "cod.exe"
        || e.strip_suffix("-cod.exe").is_some_and(|s| ["cod", "sp", "mp"].iter().any(|k| s.strip_prefix(k).is_some_and(year)))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// False after the person hands the mouse back to Raw Accel.
    pub on: bool,
    pub game: Game,
    pub game_sens: f64,
    pub dpi: f64,
    pub focus: Focus,
    pub shape: Preset,
    pub slow: f64,
    pub fast: f64,
    pub mode: Mode,
    pub freedom: Freedom,
    pub learn_in_games: bool,
    /// Watch the game's picture to see hits, misses and the real sensitivity.
    pub watch: bool,
    /// Watch even games whose anti-cheat looks for programs that read the screen.
    pub watch_strict: bool,
    /// Try small variations against the current curve in Practice.
    pub experiments: bool,
    /// Mouse button that shoots: 0 left, 1 right, 2 middle, 3 and 4 the sides.
    pub fire: u8,
    pub keep_running: bool,
    pub auto_update: bool,
    /// Sensitivity last used in each game.
    pub senses: Vec<(Game, f64)>,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            on: true,
            game: Game::Valorant,
            game_sens: Game::Valorant.usual_sens(),
            dpi: 800.0,
            focus: Focus::Everything,
            shape: Preset::SlowThenFast,
            slow: 0.505,
            fast: 1.51,
            mode: Mode::Auto,
            freedom: Freedom::Best,
            learn_in_games: true,
            watch: true,
            watch_strict: false,
            experiments: true,
            fire: 0,
            keep_running: true,
            auto_update: true,
            senses: vec![],
        }
    }
}

impl Prefs {
    /// Whether to watch this game's picture.
    pub fn may_watch(&self, g: Option<Game>) -> bool {
        self.watch && self.learn_in_games && (self.watch_strict || !g.is_some_and(Game::is_strict))
    }

    /// Takes over a sensitivity read from the game's own settings.
    pub fn set_sens(&mut self, sens: f64) {
        self.game_sens = sens.clamp(0.001, 200.0);
        self.remember_sens();
    }

    pub fn degrees_per_count(&self) -> f64 {
        (self.game.yaw() * self.game_sens).clamp(1e-4, 2.0)
    }

    /// Switches to another game and the sensitivity last used in it.
    pub fn play(&mut self, g: Game) {
        if g == self.game {
            return;
        }
        self.remember_sens();
        // A new game most likely turns at the same real speed as the last one.
        let same = self.degrees_per_count() / g.yaw();
        self.game_sens = self.senses.iter().find(|s| s.0 == g).map_or(same, |s| s.1);
        self.game = g;
    }

    /// Sets the sensitivity from what the screen showed.
    pub fn set_degrees_per_count(&mut self, degrees: f64) {
        self.game_sens = (degrees / self.game.yaw()).clamp(0.001, 200.0);
        self.remember_sens();
    }

    fn remember_sens(&mut self) {
        let (g, s) = (self.game, self.game_sens);
        self.senses.retain(|x| x.0 != g);
        self.senses.push((g, s));
    }
}

/// Running mean and spread of landing errors.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct Tally {
    pub n: f64,
    mean: f64,
    m2: f64,
}

impl Tally {
    fn push(&mut self, v: f64) {
        self.n += 1.0;
        let d = v - self.mean;
        self.mean += d / self.n;
        self.m2 += d * (v - self.mean);
    }
    fn var_of_mean(&self) -> f64 {
        if self.n < 2.0 { 1.0 } else { self.m2 / (self.n - 1.0) / self.n }
    }
    fn join(&mut self, o: &Tally) {
        if o.n > 0.0 {
            let n = self.n + o.n;
            let d = o.mean - self.mean;
            self.m2 += o.m2 + d * d * self.n * o.n / n;
            self.mean += d * o.n / n;
            self.n = n;
        }
    }
}

type Cells = [[Tally; 3]; 2];

/// Difference between two sets of results and its precision, comparing only
/// like with like.
fn difference(new: &Cells, old: &Cells) -> Option<(f64, f64)> {
    let (mut sum, mut weight) = (0.0, 0.0);
    for (a, b) in new.iter().flatten().zip(old.iter().flatten()) {
        if a.n >= 12.0 && b.n >= 12.0 {
            let w = 1.0 / (a.var_of_mean() + b.var_of_mean()).max(1e-9);
            sum += w * (a.mean - b.mean);
            weight += w;
        }
    }
    (weight > 0.0).then(|| (sum / weight, sum / weight.sqrt()))
}

/// A small variation to test against the current curve.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Trial {
    FastUp,
    SlowDown,
    RampLater,
    FastDown,
    SlowUp,
    RampEarlier,
}

impl Trial {
    const ALL: [Trial; 6] = [
        Trial::FastUp,
        Trial::SlowDown,
        Trial::RampLater,
        Trial::FastDown,
        Trial::SlowUp,
        Trial::RampEarlier,
    ];
    pub fn about(self) -> &'static str {
        match self {
            Trial::FastUp => "quicker fast turns",
            Trial::SlowDown => "slower small moves",
            Trial::RampLater => "a later ramp",
            Trial::FastDown => "slower fast turns",
            Trial::SlowUp => "quicker small moves",
            Trial::RampEarlier => "an earlier ramp",
        }
    }
    /// The variation, changing no speed by more than `cap` (a log ratio).
    fn apply(self, c: &Curve, dpi: f64, cap: f64) -> Curve {
        // Where small moves hand over to fast ones, about 25 cm/s.
        let mid = 25.0 * dpi / 2540.0;
        let fast = |x: f64| x / (x + mid);
        let want = match self {
            Trial::FastUp => c.scaled(|x| (cap * fast(x)).exp()),
            Trial::FastDown => c.scaled(|x| (-cap * fast(x)).exp()),
            Trial::SlowUp => c.scaled(|x| (cap * (1.0 - fast(x))).exp()),
            Trial::SlowDown => c.scaled(|x| (cap * (fast(x) - 1.0)).exp()),
            Trial::RampLater => c.ramp_moved(1.08),
            Trial::RampEarlier => c.ramp_moved(1.0 / 1.08),
        };
        // Sliding a steep ramp sideways changes the speeds on it by a lot, so
        // the result is redrawn on the same points within the cap.
        let goal: Vec<_> = goal_speeds()
            .map(|s| {
                let now = c.eval(s);
                (s, now * (want.eval(s) / now).ln().clamp(-cap, cap).exp(), 1.0)
            })
            .collect();
        c.fitted(&goal)
    }
}

/// A variation being tested. Targets in Practice switch between the current
/// curve and this one in an A B B A pattern, so warming up, getting tired and
/// getting better affect both the same.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Test {
    pub trial: Trial,
    pub curve: Curve,
    /// Time to hit against the usual for the distance, as a log, for the current
    /// curve and for the variation. Misses cost time, so this covers both speed
    /// and accuracy.
    score: [Tally; 2],
}

/// Targets on each side before a test can end, and when it must.
const TEST_LEAST: f64 = 60.0;
const TEST_MOST: f64 = 240.0;

impl Test {
    /// Which curve a target uses: 0 the current one, 1 the variation.
    pub fn side(shot: u32) -> usize {
        [0, 1, 1, 0][shot as usize % 4]
    }
    /// How much quicker the variation was, as a share, and how sure that is.
    pub fn gain(&self) -> Option<(f64, f64)> {
        let [a, b] = &self.score;
        (a.n >= 12.0 && b.n >= 12.0).then(|| {
            let gain = a.mean - b.mean;
            (gain, gain / (a.var_of_mean() + b.var_of_mean()).sqrt().max(1e-9))
        })
    }
    pub fn to_go(&self) -> u32 {
        (TEST_LEAST - self.score[1].n).max(0.0) as u32
    }
    /// `Some(true)` to keep it, `Some(false)` to drop it, `None` to go on. The
    /// bar is high because it is checked after every round.
    fn result(&self) -> Option<bool> {
        let (gain, sure) = self.gain()?;
        if self.score[1].n < TEST_LEAST {
            return None;
        }
        if sure > 2.6 && gain > 0.01 {
            return Some(true);
        }
        (sure < -0.5 || self.score[1].n >= TEST_MOST).then_some(false)
    }
}

/// How a version of the curve came to be.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Origin {
    #[default]
    ByHand,
    Tuned,
    Undone,
    Tested,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Version {
    pub curve: Curve,
    /// Plain-language reason, shown in the history.
    pub why: String,
    pub unix: u64,
    #[serde(default)]
    pub origin: Origin,
    /// Landing error by source and zone, so practice is never compared with
    /// games, or small moves with flicks.
    #[serde(default)]
    landing: Cells,
    /// Time from first movement to click, by source and distance.
    #[serde(default)]
    pace: Cells,
    /// Shots in games seen to hit or miss.
    #[serde(default)]
    hits: Tally,
    #[serde(default)]
    skip: u32,
}

/// Shots after a change before they count. The hand needs a few to catch up.
const SETTLE: u32 = 25;

impl Version {
    fn new(curve: Curve, why: String, origin: Origin) -> Self {
        Self { curve, why, unix: unix_now(), origin, landing: Default::default(), pace: Default::default(), hits: Tally::default(), skip: SETTLE }
    }
    pub fn strokes(&self) -> f64 {
        self.landing.iter().flatten().map(|t| t.n).sum()
    }
    pub fn hit_rate(&self) -> Option<f64> {
        (self.hits.n >= 10.0).then_some(self.hits.mean)
    }
}

pub fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

pub const SPEED_BARS: usize = 28;

/// Long-run habits, for the "My aim" page.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Habits {
    /// Distance moved at each speed, spaced by ratio.
    pub speed: [f64; SPEED_BARS],
    pub strokes: u64,
    pub flick_cm: f64,
    pub flick_peak: f64,
    pub wobble: f64,
    pub clicks: u64,
    pub strokes_per_click: f64,
    pub practice_hits: u64,
    pub practice_shots: u64,
    pub time_to_hit: f64,
    /// Time to hit against the usual for the distance.
    pub pace: f64,
    pub on_target: f64,
}

impl Default for Habits {
    fn default() -> Self {
        Self {
            speed: [0.0; SPEED_BARS],
            strokes: 0,
            flick_cm: 0.0,
            flick_peak: 0.0,
            wobble: 0.0,
            clicks: 0,
            strokes_per_click: 0.0,
            practice_hits: 0,
            practice_shots: 0,
            time_to_hit: 0.0,
            pace: 0.0,
            on_target: 0.0,
        }
    }
}

/// Average over roughly the last `n` values, without storing them.
fn drift(avg: &mut f64, v: f64, n: f64) {
    if *avg == 0.0 { *avg = v } else { *avg += (v - *avg) / n }
}

impl Habits {
    /// Bars run from 0.5 to 250 cm/s.
    pub fn bar_speed(i: usize) -> f64 {
        0.5 * 500f64.powf(i as f64 / (SPEED_BARS - 1) as f64)
    }
    fn stroke(&mut self, s: &Stroke, dpi: f64) {
        self.strokes += 1;
        let cm = learn::len(s.raw) / dpi * 2.54;
        let peak = cm_per_s(s.peak, dpi);
        let bar = ((peak / 0.5).max(1.0).ln() / 500f64.ln() * (SPEED_BARS - 1) as f64).round();
        self.speed.iter_mut().for_each(|v| *v *= 0.9995);
        self.speed[(bar as usize).min(SPEED_BARS - 1)] += 1.0;
        match Zone::of(s.peak, dpi) {
            Zone::Fast => {
                drift(&mut self.flick_cm, cm, 60.0);
                drift(&mut self.flick_peak, peak, 60.0);
            }
            Zone::Fine => {
                let straight = learn::len(s.raw);
                if straight > 4.0 {
                    drift(&mut self.wobble, (s.path / straight - 1.0).clamp(0.0, 2.0), 60.0);
                }
            }
            Zone::Medium => {}
        }
    }
    pub fn click(&mut self, strokes: usize) {
        self.clicks += 1;
        drift(&mut self.strokes_per_click, strokes as f64, 60.0);
    }
    pub fn hit(&mut self, seconds: f64, pace: f64) {
        self.practice_hits += 1;
        drift(&mut self.pace, pace, 40.0);
        drift(&mut self.time_to_hit, seconds, 40.0);
    }
    pub fn tracked(&mut self, share: f64) {
        drift(&mut self.on_target, share, 5.0);
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    /// Setup ended with a restart to come, so say how it went afterwards.
    pub greet: bool,
    pub setup_done: bool,
    pub prefs: Prefs,
    /// The curve the person asked for.
    pub wanted: Curve,
    /// Where tuning currently starts from. Same as `wanted` unless the person
    /// lets tuning go wherever the results lead.
    home: Curve,
    /// The curve in use.
    pub active: Curve,
    pub memory: Memory,
    pub versions: Vec<Version>,
    pub habits: Habits,
    pub skills: Skills,
    pub potential: Potential,
    pub rewards: Rewards,
    /// Levels reached since the person last looked.
    #[serde(skip)]
    pub unlocked: Vec<(usize, usize)>,
    since_change: u32,
    /// Strokes to wait before trying again after a change was undone.
    hold: u32,
    pub test: Option<Test>,
    /// Times each variation was tested without a gain.
    failed: [u32; 6],
    pub trials_run: u32,
    pub trials_kept: u32,
    pub last_test: String,
    /// Advice the person said no to, and when.
    pub declined: Vec<(Advice, u64)>,
    pub clips: Vec<Clip>,
}

impl Default for Profile {
    fn default() -> Self {
        let c = Curve::default();
        Self {
            greet: false,
            setup_done: false,
            prefs: Prefs::default(),
            wanted: c.clone(),
            home: c.clone(),
            active: c.clone(),
            memory: Memory::default(),
            versions: vec![Version::new(c, "Your starting curve.".into(), Origin::ByHand)],
            habits: Habits::default(),
            skills: Skills::default(),
            potential: Potential::default(),
            rewards: Rewards::default(),
            unlocked: vec![],
            since_change: 0,
            hold: 0,
            test: None,
            failed: [0; 6],
            trials_run: 0,
            trials_kept: 0,
            last_test: String::new(),
            declined: vec![],
            clips: vec![],
        }
    }
}

#[derive(Clone, Debug)]
pub struct Change {
    pub curve: Curve,
    pub why: String,
    pub kind: ChangeKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    /// A step toward what the strokes show.
    Tune,
    /// The last step made things worse.
    Undo,
    /// A variation won its test.
    TestWon,
}

/// A choice from setup that the results argue against.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Advice {
    /// The best curve is past the limit the person set.
    MoreRoom,
    /// Another shape than the one they asked for lands more.
    OwnCurve,
    /// Something other than their focus is holding them back.
    Focus,
    /// The in-game sensitivity is far outside where people aim best.
    Sensitivity,
}

pub struct Tip {
    pub about: Advice,
    pub title: String,
    pub why: String,
    /// Label for the button that does it. `None` when only the game can.
    pub fix: Option<&'static str>,
}

/// Speeds the curve is fitted at, spaced by ratio.
fn goal_speeds() -> impl Iterator<Item = f64> {
    let (lo, hi) = (knot_speed(0), knot_speed(learn::KNOTS - 1));
    let n = learn::KNOTS * 3;
    (0..n).map(move |k| lo * (hi / lo).powf(k as f64 / (n - 1) as f64))
}

const MIN_STROKES: u32 = 12;
/// How far off the curve has to be before it moves, against how far off the
/// answer itself may be.
const SURE: f64 = 0.5;
/// Shots one entry in the history covers while the curve is followed in small
/// steps, and how far it may drift in that time.
const STRETCH: f64 = 80.0;
const STRETCH_GAP: f64 = 0.04;

/// Average difference between two curves, as a log ratio.
pub fn gap(a: &Curve, b: &Curve) -> f64 {
    let (sum, n) = goal_speeds().fold((0.0, 0.0), |(s, n), x| (s + (a.eval(x) / b.eval(x)).ln().abs(), n + 1.0));
    sum / n
}

fn clip_id(name: &str) -> u32 {
    // FNV-1a. Never zero, which means "not from a clip".
    name.bytes().fold(0x811C_9DC5u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193)) | 1
}


impl Profile {
    /// What the next round should bring out. Every third is mixed, so the hand
    /// learns to use it and not just to do it.
    pub fn drill(&self) -> Drill {
        use crate::potential::{Pace, WORTH_IT};
        if self.rewards.rounds % 3 == 2 {
            return Drill::Mixed;
        }
        if self.potential.balance().is_some_and(|b| b.pace == Pace::Slower) {
            return Drill::Control;
        }
        match self.potential.hidden() {
            Some(h) if h.saved[h.most()] >= WORTH_IT => [Drill::Start, Drill::Speed, Drill::Control, Drill::Trust][h.most()],
            _ => self.skills.drill(),
        }
    }

    pub fn observe_stroke(&mut self, s: &Stroke) {
        self.habits.stroke(s, self.prefs.dpi);
    }

    /// Records one finished shot: how far, how long, and how many strokes.
    pub fn observe_shot(&mut self, chain: &[Stroke], source: Source) {
        let (Some(first), Some(last)) = (chain.first(), chain.last()) else { return };
        let mut far = [0.0; 2];
        chain.iter().for_each(|s| {
            far[0] += s.out[0];
            far[1] += s.out[1];
        });
        let far = learn::len(far);
        let ms = last.at + last.ms - first.at;
        self.habits.click(chain.len());
        self.skills.shot(chain, source);
        if far < 5.0 || ms < 30.0 || ms > 3000.0 {
            return;
        }
        // Longer shots take longer, so compare with what the distance predicts.
        let bin = if far < 60.0 { 0 } else if far < 300.0 { 1 } else { 2 };
        if let Some(v) = self.versions.last_mut()
            && v.skip == 0
        {
            v.pace[source as usize][bin].push((ms / usual_ms(far)).ln());
        }
    }

    pub fn observe(&mut self, e: Evidence) {
        self.since_change = self.since_change.saturating_add(1);
        self.hold = self.hold.saturating_sub(1);
        let habits = self.memory.habits();
        if let Some(v) = self.versions.last_mut() {
            if v.skip > 0 {
                v.skip -= 1;
            } else if e.source != Source::Video {
                v.landing[e.source as usize][e.zone as usize].push(e.miss(&habits).abs());
            }
        }
        // Only practice knows where the target was, so only practice sets levels.
        if e.source == Source::Practice {
            let score = f32::from((e.landed - 1.0).abs() < 0.10);
            self.skill(e.zone as usize, score, 20);
        }
        self.memory.push(e);
    }

    /// A shot in a game that was seen to hit or miss.
    pub fn saw_shot(&mut self, hit: bool) {
        self.rewards.game_shot(hit);
        if let Some(v) = self.versions.last_mut()
            && v.skip == 0
        {
            v.hits.push(f64::from(u8::from(hit)));
        }
    }

    pub fn skill(&mut self, which: usize, score: f32, needed: usize) {
        if let Some(level) = self.skills.list[which].add(score, needed) {
            self.unlocked.push((which, level));
        }
    }

    /// Learns from a recording. It joins the evidence but not the score of the
    /// current curve, since it was played before that curve existed.
    pub fn learn_from_clip(&mut self, mut f: Found) {
        if f.clip.mine {
            let spare = f.evidence.len().saturating_sub(150);
            f.evidence.drain(..spare);
            // Reading the same clip again replaces what it taught.
            let id = clip_id(&f.clip.name);
            self.memory.forget_clip(id);
            for mut e in f.evidence {
                e.clip = id;
                self.memory.push(e);
            }
        }
        self.clips.retain(|c| c.name != f.clip.name);
        self.clips.push(f.clip);
        if self.clips.len() > 30 {
            self.clips.remove(0);
        }
    }

    pub fn remove_clip(&mut self, name: &str) {
        self.memory.forget_clip(clip_id(name));
        self.clips.retain(|c| c.name != name);
    }

    /// Repairs anything a hand-edited or older file could get wrong.
    pub fn check(&mut self) {
        let redo = |c: &Curve| Curve::new(c.points().to_vec());
        self.wanted = redo(&self.wanted);
        self.home = redo(&self.home);
        self.active = redo(&self.active);
        self.prefs.dpi = self.prefs.dpi.clamp(100.0, 50000.0);
        self.prefs.game_sens = self.prefs.game_sens.clamp(0.001, 200.0);
        self.memory.repair(self.prefs.dpi);
        self.memory.set_dpi(self.prefs.dpi);
        if self.versions.is_empty() {
            self.versions.push(Version::new(self.active.clone(), "Your starting curve.".into(), Origin::ByHand));
        }
    }

    /// The person set the curve themselves. Their choice becomes the new
    /// starting point, and the more it differs from what was in use, the less
    /// older strokes count against it.
    pub fn set_wanted(&mut self, c: Curve, why: &str) {
        let moved = gap(&c, &self.active);
        self.memory.discount(self.memory.len(), (1.0 - 4.0 * moved).clamp(0.3, 1.0) as f32);
        self.wanted = c.clone();
        self.home = c.clone();
        self.record(c, why.into(), Origin::ByHand);
        self.hold = 0;
    }

    /// Back to an earlier curve. What the person asked for and everything
    /// learned stay as they are.
    pub fn go_back(&mut self, c: Curve) {
        if gap(&c, &self.home) > self.prefs.freedom.reach() {
            self.home = c.clone();
        }
        self.record(c, "You went back to this curve.".into(), Origin::ByHand);
        self.hold = 120;
    }

    fn record(&mut self, c: Curve, why: String, origin: Origin) {
        self.active = c.clone();
        // Small steps share one entry until it has enough shots to be compared
        // with the one before it. A step that size needs no getting used to.
        let before = self.versions.len().checked_sub(2).map(|i| self.versions[i].curve.clone());
        match self.versions.last_mut() {
            Some(v)
                if origin == Origin::Tuned
                    && v.origin == Origin::Tuned
                    && v.strokes() < STRETCH
                    && before.is_some_and(|b| gap(&b, &c) < STRETCH_GAP) =>
            {
                (v.curve, v.why) = (c, why);
            }
            _ => {
                let mut v = Version::new(c, why, origin);
                if origin == Origin::Tuned {
                    v.skip = 0;
                }
                self.versions.push(v);
            }
        }
        if self.versions.len() > 60 {
            self.versions.remove(0);
        }
        self.since_change = 0;
        // A test only means something against the curve it started with.
        self.test = None;
    }

    /// Counts mean a different hand speed now, so shots from before say less
    /// until it changes back.
    pub fn dpi_changed(&mut self) {
        self.memory.set_dpi(self.prefs.dpi);
    }

    /// Grows with each new piece of evidence since the last change.
    pub fn evidence(&self) -> u32 {
        self.since_change
    }

    #[cfg(test)]
    pub fn touch_evidence(&mut self, n: u32) {
        self.since_change += n;
    }

    /// Shots still needed before the next change is considered.
    pub fn strokes_to_go(&self) -> u32 {
        MIN_STROKES.saturating_sub(self.since_change).max(self.hold)
    }

    /// The next change worth making, if there is one: tune toward what the
    /// strokes show, or undo a step that made things worse.
    pub fn next_change(&self) -> Option<Change> {
        if self.since_change < MIN_STROKES || self.hold > 0 {
            return None;
        }
        if let Some(c) = self.undo_step() {
            return Some(c);
        }
        let (c, wanted) = self.tune_step()?;
        // A test in progress is thrown away by a change, so only for a real one.
        (self.test.is_none() || wanted > 0.02).then_some(c)
    }

    /// Looks at everything measured on the last curve that differed from this
    /// one. Only tuned steps can be undone, so an undo never undoes itself.
    fn undo_step(&self) -> Option<Change> {
        let now = self.versions.last().filter(|v| v.origin == Origin::Tuned)?;
        let old = self.versions.iter().rev().find(|v| gap(&v.curve, &now.curve) > 0.002)?;
        let (mut landing, mut pace): (Cells, Cells) = Default::default();
        for v in self.versions.iter().filter(|v| gap(&v.curve, &old.curve) < 0.002) {
            for (a, b) in landing.iter_mut().flatten().zip(v.landing.iter().flatten()) {
                a.join(b);
            }
            for (a, b) in pace.iter_mut().flatten().zip(v.pace.iter().flatten()) {
                a.join(b);
            }
        }
        let (miss, sure) = difference(&now.landing, &landing)?;
        let slower = difference(&now.pace, &pace).map_or(0.0, |p| p.0);
        (sure > 2.6 && miss > 0.01 && slower > -0.02).then(|| Change {
            curve: old.curve.clone(),
            why: format!("Undid the last step: you landed {:.0}% further off with it.", (miss * 100.0).max(1.0)),
            kind: ChangeKind::Undo,
        })
    }

    fn limited(&self, c: Curve) -> Curve {
        c.kept_near(&self.home, self.prefs.freedom.reach())
    }

    fn tune_step(&self) -> Option<(Change, f64)> {
        let cap = self.prefs.freedom.step();
        let fit = learn::fit(&self.home, &self.memory, self.prefs.freedom.reach());
        let to_go = |s: f64| at_knots(&fit.shift, s) - (self.active.eval(s) / self.home.eval(s)).ln();
        // Not before the shots, taken together, show a real difference. Chasing
        // every wiggle would keep the curve moving for no reason.
        let doubt: f64 = (0..learn::KNOTS).map(|i| (to_go(knot_speed(i)) / fit.give[i].max(1e-9)).powi(2)).sum();
        if (doubt / learn::KNOTS as f64).sqrt() < SURE {
            return None;
        }
        let goal: Vec<(f64, f64, f64)> = goal_speeds()
            .map(|s| {
                let step = to_go(s).clamp(-cap, cap);
                (s, self.active.eval(s) * step.exp(), 0.3 + at_knots(&fit.sure, s))
            })
            .collect();
        let curve = self.limited(self.active.fitted(&goal));
        let biggest = (0..learn::KNOTS)
            .map(|i| (curve.eval(knot_speed(i)) / self.active.eval(knot_speed(i))).ln().abs())
            .fold(0.0, f64::max);
        // How far the shots say to go in all, of which this is one step.
        let wanted = (0..learn::KNOTS).map(|i| to_go(knot_speed(i)).abs()).fold(0.0, f64::max);
        // Less than this is noise, and at the limit there is nowhere to go.
        if wanted < 0.012 || biggest < 0.003 {
            return None;
        }
        let why = self.explain(&curve);
        Some((Change { curve, why, kind: ChangeKind::Tune }, wanted))
    }

    // Testing variations in Practice.

    /// Starts a test if there is nothing more useful to do. Replays recent shots
    /// on each variation first and tests the most promising one.
    pub fn plan_test(&mut self) {
        if self.test.is_some() || !self.prefs.experiments || self.prefs.mode == Mode::Off || self.habits.practice_hits < 40 {
            return;
        }
        let (now, n) = self.memory.would_land(&self.active);
        if n < 60 {
            return;
        }
        let cap = (self.prefs.freedom.reach() * 0.6).min(0.06);
        let best = Trial::ALL
            .into_iter()
            .map(|t| {
                let c = self.limited(t.apply(&self.active, self.prefs.dpi, cap));
                let (land, _) = self.memory.would_land(&c);
                (land - now - 0.02 * f64::from(self.failed[t as usize]), land - now, t, c)
            })
            // Not worth anyone's time if the replay already says it's worse, or
            // if the limit leaves nothing of it.
            .filter(|(_, by, _, c)| *by > -0.04 && gap(c, &self.active) > 0.004)
            .max_by(|a, b| a.0.total_cmp(&b.0));
        match best {
            Some((_, _, trial, curve)) => {
                self.trials_run += 1;
                self.test = Some(Test { trial, curve, score: Default::default() });
            }
            None => self.failed.iter_mut().for_each(|f| *f /= 2),
        }
    }

    /// A practice target took `seconds` to hit from `far` counts away.
    pub fn test_shot(&mut self, side: usize, seconds: f64, far: f64) {
        if let Some(t) = &mut self.test {
            t.score[side].push((seconds * 1000.0 / usual_ms(far)).max(0.05).ln());
        }
    }

    /// Ends the test if it has an answer. Returns the change if the variation won.
    pub fn end_test(&mut self) -> Option<Change> {
        let t = self.test.as_ref()?;
        let won = t.result()?;
        let (gain, _) = t.gain()?;
        let (trial, curve) = (t.trial, t.curve.clone());
        if won {
            let why = format!("Kept {}: you hit {:.0}% quicker with it in a fair test.", trial.about(), (gain * 100.0).max(1.0));
            self.last_test.clone_from(&why);
            self.failed[trial as usize] = 0;
            return Some(Change { curve, why, kind: ChangeKind::TestWon });
        }
        self.failed[trial as usize] += 1;
        self.last_test = format!("Tested {}. It wasn't clearly better, so nothing changed.", trial.about());
        self.test = None;
        None
    }

    /// The person turned a suggestion down, so leave that idea alone a while.
    pub fn skip(&mut self) {
        self.hold = 120;
        self.test = None;
    }

    pub fn accept(&mut self, c: Change) {
        let origin = match c.kind {
            ChangeKind::Tune => Origin::Tuned,
            ChangeKind::Undo => {
                let n = self.versions.last().map_or(0, |v| v.strokes() as usize);
                self.memory.discount(n, 0.3);
                Origin::Undone
            }
            ChangeKind::TestWon => {
                self.trials_kept += 1;
                // It won a fair test, so older strokes get less say in pulling
                // the curve back, and the limit is drawn around it.
                self.memory.discount(self.memory.len(), 0.5);
                if self.prefs.freedom == Freedom::Best {
                    self.home = c.curve.clone();
                }
                Origin::Tested
            }
        };
        self.record(c.curve, c.why, origin);
        self.hold = if origin == Origin::Undone { 120 } else { 0 };
    }

    // Questioning the setup answers.

    /// The most useful thing to reconsider, if the evidence is strong.
    pub fn tip(&self) -> Option<Tip> {
        let week = 7 * 86400;
        let open = |a: Advice| !self.declined.iter().any(|d| d.0 == a && unix_now().saturating_sub(d.1) < week);
        [Advice::Sensitivity, Advice::MoreRoom, Advice::OwnCurve, Advice::Focus]
            .into_iter()
            .filter(|a| open(*a))
            .find_map(|a| self.weigh(a))
    }

    fn weigh(&self, about: Advice) -> Option<Tip> {
        let (title, why, fix) = match about {
            Advice::Sensitivity => {
                if self.habits.strokes < 200 {
                    return None;
                }
                let cm = self.cm_per_turn(Zone::Medium);
                let target = if cm > 90.0 { 60.0 } else if cm < 17.0 { 30.0 } else { return None };
                let sens = self.prefs.game_sens * cm / target;
                (
                    format!("Try {sens:.2} sensitivity in {}", self.prefs.game.name()),
                    format!("A full turn takes you {cm:.0} cm of mouse. In a study of 13 players, aim was best between 20 and 80 cm. No curve fully makes up for that."),
                    None,
                )
            }
            Advice::MoreRoom => {
                let reach = self.prefs.freedom.reach();
                let wide = learn::fit(&self.home, &self.memory, reach * 1.8);
                let past = (0..learn::KNOTS).filter(|i| wide.sure[*i] > 0.5 && wide.shift[*i].abs() > reach * 1.1).count();
                if past < 2 {
                    return None;
                }
                (
                    "Your best curve is past your limit".into(),
                    format!("Your shots keep asking for more than the {:.0}% you allowed. I can go further, still in small steps.", self.prefs.freedom.percent()),
                    Some("Let it"),
                )
            }
            Advice::OwnCurve => {
                let (mine, n) = self.memory.would_land(&self.active);
                let (asked, _) = self.memory.would_land(&self.wanted);
                if n < 200 || mine - asked < 0.08 || gap(&self.active, &self.wanted) < 0.06 {
                    return None;
                }
                (
                    "You aim better on another curve than you picked".into(),
                    format!("I replayed your last {n} shots. {:.0}% land on the curve you use now, and {:.0}% on the one you asked for.", mine * 100.0, asked * 100.0),
                    Some("Make it mine"),
                )
            }
            Advice::Focus => {
                let weak = self.skills.weakest()?;
                let mine = match self.prefs.focus {
                    Focus::Small => 0,
                    Focus::Turns => 2,
                    Focus::Tracking => 3,
                    Focus::Everything => return None,
                };
                let (low, now) = (self.skills.list[weak].now()?, self.skills.list[mine].now()?);
                if now - low < 0.15 {
                    return None;
                }
                let (w, m) = (crate::skills::SKILLS[weak], crate::skills::SKILLS[mine]);
                (
                    format!("{w} would help you more right now"),
                    format!("You chose to work on {}. That's at {:.0}%, while {} is at {:.0}%.", m.to_lowercase(), now * 100.0, w.to_lowercase(), low * 100.0),
                    Some("Switch Practice"),
                )
            }
        };
        Some(Tip { about, title, why, fix })
    }

    /// Does what a tip suggests.
    pub fn take(&mut self, a: Advice) {
        match a {
            Advice::MoreRoom => match self.prefs.freedom {
                Freedom::Close => self.prefs.freedom = Freedom::Some,
                Freedom::Some => self.prefs.freedom = Freedom::Wide,
                Freedom::Wide => self.prefs.freedom = Freedom::Best,
                // Already the widest, so draw the limit around where it is now.
                Freedom::Best => self.home = self.active.clone(),
            },
            Advice::OwnCurve => (self.wanted, self.home) = (self.active.clone(), self.active.clone()),
            Advice::Focus => self.prefs.focus = Focus::Everything,
            Advice::Sensitivity => {}
        }
        self.decline(a);
    }

    pub fn decline(&mut self, a: Advice) {
        self.declined.retain(|d| d.0 != a);
        self.declined.push((a, unix_now()));
    }

    /// Centimeters of mouse for a full turn at the usual speed of a zone.
    pub fn cm_per_turn(&self, z: Zone) -> f64 {
        360.0 / (self.prefs.degrees_per_count() * self.active.eval(self.zone_speed(z))) / self.prefs.dpi * 2.54
    }

    /// Typical speed for a zone, in dots per millisecond.
    fn zone_speed(&self, z: Zone) -> f64 {
        let cm = match z {
            Zone::Fine => 2.0,
            Zone::Medium => 14.0,
            Zone::Fast => 60.0,
        };
        cm * self.prefs.dpi / 2540.0
    }

    /// Share of strokes in a zone that landed long and short by more than 5%.
    pub fn long_short(&self, z: Zone) -> Option<(f64, f64, usize)> {
        let (mut long, mut short, mut n) = (0.0, 0.0, 0usize);
        for e in self.memory.zone(z) {
            n += 1;
            long += f64::from(e.landed > 1.05);
            short += f64::from(e.landed < 0.95);
        }
        (n >= 10).then(|| (long / n as f64, short / n as f64, n))
    }

    fn explain(&self, next: &Curve) -> String {
        let change = |z: Zone| {
            let s = self.zone_speed(z);
            (next.eval(s) / self.active.eval(s) - 1.0) * 100.0
        };
        let z = Zone::ALL
            .into_iter()
            .max_by(|a, b| change(*a).abs().total_cmp(&change(*b).abs()))
            .unwrap_or(Zone::Medium);
        let by = change(z);
        let dir = if by > 0.0 { "faster" } else { "slower" };
        let mut s = format!("{}: {:.1}% {dir}.", z.name(), by.abs());
        if let Some((long, short, _)) = self.long_short(z) {
            if by > 0.0 && short > long {
                s += &format!(" {:.0}% of them stopped short.", short * 100.0);
            } else if by < 0.0 && long > short {
                s += &format!(" {:.0}% of them went past.", long * 100.0);
            }
        }
        s
    }

    /// A short description of how this person aims, from measured habits.
    pub fn style(&self) -> Option<(String, String)> {
        let h = &self.habits;
        if h.strokes < 60 {
            return None;
        }
        let reach = if h.flick_cm == 0.0 {
            "Small-move"
        } else if h.flick_cm < 2.5 {
            "Wrist"
        } else if h.flick_cm < 7.0 {
            "Wrist and arm"
        } else {
            "Arm"
        };
        let pace = if h.flick_peak > 90.0 { "quick" } else { "steady" };
        let mut notes = vec![];
        for z in Zone::ALL.into_iter().rev() {
            if let Some((long, short, _)) = self.long_short(z) {
                if long > short + 0.15 {
                    notes.push(format!("{} tend to go past the target.", z.name()));
                } else if short > long + 0.15 {
                    notes.push(format!("{} tend to stop short.", z.name()));
                }
            }
        }
        if Zone::ALL.iter().all(|z| self.long_short(*z).is_none()) {
            notes.push("A few rounds of Practice will show where you miss.".into());
        } else if notes.is_empty() {
            notes.push("Your misses are even on both sides, so the curve fits you well.".into());
        }
        Some((format!("{reach} aimer, {pace} flicks"), notes.join(" ")))
    }
}

//! Learns from hand movement.
//!
//! 1. `Splitter` cuts the mouse stream into single strokes (a flick, then each
//!    small correction after it).
//! 2. Every stroke is compared with where it needed to end. Landing long means
//!    the curve was too fast at the speeds that stroke used; short, too slow.
//! 3. `fit` combines those results with the curve the person asked for. With
//!    little evidence the answer stays on their curve, and it moves only where
//!    many strokes agree.

use crate::curve::Curve;
use serde::{Deserialize, Serialize};

/// The fit tracks sensitivity at these many speeds, spaced by ratio.
pub const KNOTS: usize = 14;
const KNOT_LO: f64 = -2.5; // 2^-2.5 = 0.18 dots/ms
const KNOT_STEP: f64 = 0.68; // up to 2^6.3 = 81 dots/ms
const BIN_MS: f64 = 4.0;
/// People land a touch short on purpose, since a nudge forward is quicker than
/// turning back. How short differs by person, so this is only the first guess
/// and `Memory::habits` measures the rest.
pub const USUAL_LANDING: f64 = 0.97;

pub type V2 = [f64; 2];

pub fn len(v: V2) -> f64 {
    v[0].hypot(v[1])
}
fn dot(a: V2, b: V2) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}
fn add(a: &mut V2, b: V2) {
    a[0] += b[0];
    a[1] += b[1];
}

pub fn knot_speed(i: usize) -> f64 {
    (KNOT_LO + KNOT_STEP * i as f64).exp2()
}

/// The two knots around a speed and how much each counts.
fn knot_mix(speed: f64) -> (usize, f64) {
    let u = ((speed.max(1e-6).log2() - KNOT_LO) / KNOT_STEP).clamp(0.0, (KNOTS - 1) as f64);
    let i = (u as usize).min(KNOTS - 2);
    (i, u - i as f64)
}

pub fn at_knots(values: &[f64; KNOTS], speed: f64) -> f64 {
    let (i, f) = knot_mix(speed);
    values[i] * (1.0 - f) + values[i + 1] * f
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Zone {
    Fine,
    Medium,
    Fast,
}

impl Zone {
    pub const ALL: [Zone; 3] = [Zone::Fine, Zone::Medium, Zone::Fast];

    /// By peak hand speed, so it means the same thing at any DPI.
    pub fn of(peak_dots_ms: f64, dpi: f64) -> Zone {
        match cm_per_s(peak_dots_ms, dpi) {
            v if v < 5.0 => Zone::Fine,
            v if v < 30.0 => Zone::Medium,
            _ => Zone::Fast,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Zone::Fine => "Small moves",
            Zone::Medium => "Medium moves",
            Zone::Fast => "Fast flicks",
        }
    }
}

pub fn cm_per_s(dots_ms: f64, dpi: f64) -> f64 {
    dots_ms * 1000.0 / dpi.max(1.0) * 2.54
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    Practice,
    Game,
    /// Read from a recording.
    Video,
}

/// What one stroke says about the curve.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Evidence {
    /// Share of the stroke spent at each knot.
    w: [f32; KNOTS],
    /// Log sensitivity it was made with.
    used: f32,
    /// Distance covered over distance needed. 1 is a perfect landing.
    pub landed: f32,
    /// Distance needed, in mouse counts.
    far: f32,
    pub zone: Zone,
    pub source: Source,
    /// The target was seen on screen, so this is a real hit or miss.
    #[serde(default)]
    pub seen: bool,
    /// Which clip it came from, so a clip can be read again or removed.
    #[serde(default)]
    pub clip: u32,
    /// Lowered when the person changes the curve by hand or a change is undone.
    pub trust: f32,
    /// What the mouse was set to. Zero in profiles from before 0.5.0.
    #[serde(default)]
    dpi: f32,
}

impl Evidence {
    /// How far off the landing was, in log units, next to this person's usual.
    pub fn miss(&self, habits: &Habit) -> f64 {
        f64::from(self.landed).ln() - habits[self.group()]
    }
    /// Evidence with the same kind of target, so the same bias.
    fn group(&self) -> usize {
        if self.seen { 3 } else { self.source as usize }
    }
    fn spread(&self) -> f64 {
        let base: f64 = match self.source {
            Source::Practice => 0.25,
            Source::Game if self.seen => 0.32,
            // No target to measure against, so each stroke counts less.
            Source::Game => 0.45,
            Source::Video => 0.65,
        };
        // A mouse count or two matters a lot on a tiny move.
        base.hypot(2.5 / f64::from(self.far.max(1.0)))
    }
    /// Where it would have landed on another curve.
    fn landed_on(&self, knots: &[f64; KNOTS]) -> f64 {
        let other: f64 = self.w.iter().zip(knots).map(|(w, k)| f64::from(*w) * k).sum();
        f64::from(self.landed) * (other - f64::from(self.used)).exp()
    }
}

#[derive(Clone, Copy, Default)]
struct Bin {
    raw: V2,
    out: V2,
}

#[derive(Clone, Debug)]
pub struct Stroke {
    pub raw: V2,
    pub out: V2,
    /// Length of the path, against `len(raw)` for the straight distance.
    pub path: f64,
    pub peak: f64,
    /// When it began, in milliseconds.
    pub at: f64,
    pub ms: f64,
    /// Offset to the target when the stroke began, if a target is known.
    pub needed: Option<V2>,
    w: [f64; KNOTS],
    used: f64,
}

#[derive(Clone)]
struct Open {
    s: Stroke,
    dir: V2,
    low: f64,
    weight: f64,
}

/// Seven-sample smoothing (28 ms): enough to see speed in slow movement, where
/// the mouse only sends a dot every few milliseconds.
const KERNEL: [f64; 7] = [0.03, 0.11, 0.22, 0.28, 0.22, 0.11, 0.03];
const MID: usize = KERNEL.len() / 2;
/// Slow samples that belong to the stroke they lead into.
const LEAD: usize = 5;

pub struct Splitter {
    /// Counts for the same hand movement, against an 800 DPI mouse.
    fineness: f64,
    bin_start: Option<f64>,
    /// The same clock as the packets, so strokes can be placed among clicks.
    clock: f64,
    cur: Bin,
    ring: [Bin; KERNEL.len()],
    open: Option<Open>,
    /// A finished stroke, held briefly so the slow end of it still counts.
    ended: Option<Open>,
    /// Movement since then, too slow to be a stroke by itself.
    gap: Vec<Bin>,
    still: u32,
    target: Option<V2>,
    /// Speed of the hand right now, for the display.
    pub speed: f64,
}

impl Default for Splitter {
    fn default() -> Self {
        Self {
            fineness: 1.0,
            bin_start: None,
            clock: 0.0,
            cur: Bin::default(),
            ring: [Bin::default(); KERNEL.len()],
            open: None,
            ended: None,
            gap: Vec::new(),
            still: 1000,
            target: None,
            speed: 0.0,
        }
    }
}

impl Splitter {
    /// Forgets the stroke in progress. The hand counts as still only if it was.
    pub fn clear(&mut self) {
        *self = Self { speed: self.speed, fineness: self.fineness, still: self.still, ..Self::default() };
    }

    /// The same hand movement makes more counts on a finer mouse, so what counts
    /// as "moving" has to grow with it.
    pub fn set_dpi(&mut self, dpi: f64) {
        self.fineness = (dpi / 800.0).clamp(0.7, 8.0);
    }

    /// Tells the splitter where the target is, in adjusted mouse counts.
    pub fn set_target(&mut self, offset: Option<V2>) {
        self.clear();
        self.target = offset;
    }

    pub fn still_ms(&self) -> f64 {
        self.still as f64 * BIN_MS
    }

    pub fn push(&mut self, t: f64, raw: V2, out: V2, curve: &Curve, done: &mut Vec<Stroke>) {
        self.advance(t, curve, done);
        add(&mut self.cur.raw, raw);
        add(&mut self.cur.out, out);
    }

    /// Moves time forward. Safe to call with no movement.
    pub fn advance(&mut self, t: f64, curve: &Curve, done: &mut Vec<Stroke>) {
        let start = *self.bin_start.get_or_insert_with(|| {
            self.clock = t;
            t
        });
        if t < start {
            return;
        }
        let steps = ((t - start) / BIN_MS) as u64;
        // After a long gap only enough empty steps to settle are needed.
        for _ in 0..steps.min(120) {
            let bin = std::mem::take(&mut self.cur);
            self.step(bin, curve, done);
        }
        self.clock += steps.saturating_sub(120) as f64 * BIN_MS;
        self.still = self.still.saturating_add(steps.saturating_sub(120).min(1 << 20) as u32);
        self.bin_start = Some(start + steps as f64 * BIN_MS);
    }

    /// Strokes not reported yet: when each began, and its length so far.
    pub fn unfinished(&self) -> impl Iterator<Item = (f64, f64)> + '_ {
        self.ended.iter().chain(&self.open).map(|o| (o.s.at, o.s.ms))
    }

    /// Closes the stroke in progress, as a click does.
    pub fn finish(&mut self, curve: &Curve, done: &mut Vec<Stroke>) {
        // These steps only flush what is already in. No time passes.
        let now = self.clock;
        for _ in 0..=MID {
            let bin = std::mem::take(&mut self.cur);
            self.step(bin, curve, done);
        }
        self.clock = now;
        self.close(done);
        self.settle(0, done);
    }

    fn step(&mut self, bin: Bin, curve: &Curve, done: &mut Vec<Stroke>) {
        self.clock += BIN_MS;
        self.ring.rotate_left(1);
        self.ring[KERNEL.len() - 1] = bin;
        let mut v = [0.0; 2];
        for (b, k) in self.ring.iter().zip(KERNEL) {
            add(&mut v, [b.raw[0] * k / BIN_MS, b.raw[1] * k / BIN_MS]);
        }
        let speed = len(v);
        self.speed = speed;
        let here = self.ring[MID];

        let (start, stop) = (0.10 * self.fineness, 0.05 * self.fineness);
        self.still = if speed > stop { 0 } else { self.still.saturating_add(1) };

        if let Some(o) = &self.open {
            let turned = dot(v, o.dir) < 0.0;
            let slowed_then_sped = o.low < 0.5 * o.s.peak && speed > o.low * 1.5 + stop;
            if speed < stop || turned || slowed_then_sped || o.s.ms > 900.0 {
                self.close(done);
            }
        }
        if self.open.is_none() && speed > start {
            // The last few slow samples were the start of this stroke.
            let lead = self.settle(LEAD, done);
            self.gap.clear();
            let needed = self.target.map(|t| [t[0] + lead.out[0], t[1] + lead.out[1]]);
            self.open = Some(Open {
                s: Stroke {
                    raw: lead.raw,
                    out: lead.out,
                    path: len(lead.raw),
                    peak: 0.0,
                    at: self.clock,
                    ms: 0.0,
                    needed,
                    w: [0.0; KNOTS],
                    used: 0.0,
                },
                dir: v,
                low: speed,
                weight: 0.0,
            });
        }
        if let Some(o) = &mut self.open {
            add(&mut o.s.raw, here.raw);
            add(&mut o.s.out, here.out);
            o.s.ms += BIN_MS;
            o.s.path += speed * BIN_MS;
            if speed >= o.s.peak {
                o.s.peak = speed;
                o.low = speed;
                o.dir = v;
            } else {
                o.low = o.low.min(speed);
            }
            // Count each speed by how much of the distance it covered.
            let sens = curve.eval(speed);
            let share = speed * sens;
            let (i, f) = knot_mix(speed);
            o.s.w[i] += share * (1.0 - f);
            o.s.w[i + 1] += share * f;
            // Read off the same knots the fit uses, so a steep curve between two
            // of them doesn't look like a landing error.
            let at = |k: usize| curve.eval(knot_speed(k)).ln();
            o.s.used += share * (at(i) * (1.0 - f) + at(i + 1) * f);
            o.weight += share;
        } else {
            self.gap.push(here);
            if self.gap.len() > 12 {
                if self.ended.is_some() {
                    self.settle(LEAD, done);
                } else {
                    self.gap.remove(0);
                }
            }
        }
        if let Some(t) = &mut self.target {
            t[0] -= here.out[0];
            t[1] -= here.out[1];
        }
    }

    fn close(&mut self, done: &mut Vec<Stroke>) {
        if let Some(o) = self.open.take() {
            self.settle(0, done);
            self.ended = Some(o);
        }
    }

    /// Adds the slow movement since the last stroke to that stroke and reports
    /// it. Keeps the newest `keep` samples and returns their sum.
    fn settle(&mut self, keep: usize, done: &mut Vec<Stroke>) -> Bin {
        let cut = self.gap.len().saturating_sub(keep);
        let mut lead = Bin::default();
        for b in &self.gap[cut..] {
            add(&mut lead.raw, b.raw);
            add(&mut lead.out, b.out);
        }
        if let Some(mut o) = self.ended.take() {
            for b in &self.gap[..cut] {
                add(&mut o.s.raw, b.raw);
                add(&mut o.s.out, b.out);
                o.s.path += len(b.raw);
            }
            if o.weight > 0.0 && o.s.ms >= 20.0 && len(o.s.raw) >= 2.0 {
                o.s.w.iter_mut().for_each(|w| *w /= o.weight);
                o.s.used /= o.weight;
                done.push(o.s);
            }
        }
        self.gap.drain(..cut);
        lead
    }
}

impl Stroke {
    /// Compares the stroke with the distance it had to cover.
    pub fn judge(&self, needed: V2, source: Source, dpi: f64) -> Option<Evidence> {
        let d = len(needed);
        if d < 3.0 {
            return None;
        }
        let landed = dot(self.out, needed) / (d * d);
        // Outside this range it was a different move (a turn, a swipe in
        // stages), not a landing error.
        if !(0.45..=2.2).contains(&landed) {
            return None;
        }
        Some(Evidence {
            w: self.w.map(|w| w as f32),
            used: self.used as f32,
            landed: landed as f32,
            far: d as f32,
            zone: Zone::of(self.peak, dpi),
            source,
            seen: false,
            clip: 0,
            trust: 1.0,
            dpi: dpi as f32,
        })
    }

    /// How much further or shorter it would have gone on another curve.
    pub fn stretch_on(&self, curve: &Curve) -> f64 {
        let other: f64 = self.w.iter().enumerate().map(|(i, w)| w * curve.eval(knot_speed(i)).ln()).sum();
        (other - self.used).exp()
    }
}

pub fn total(chain: &[Stroke]) -> V2 {
    chain.iter().fold([0.0; 2], |t, s| [t[0] + s.out[0], t[1] + s.out[1]])
}

/// Judges the first move of a shot with no target known: the place the hand
/// settled on is taken as where it meant to go. Only the first move counts. The
/// corrections after it depend on what the person saw, and scoring them too
/// would count one shot several times.
pub fn judge_chain(chain: &[Stroke], dpi: f64, out: &mut Vec<Evidence>) {
    let aim = last_aim(chain);
    let cut = aim.len() < chain.len();
    // One move has nothing to be compared with.
    let [first, second, ..] = aim else { return };
    let (one, two) = (len(first.out), len(second.out));
    // Carrying on the same way with another big move is a turn in stages. Out of
    // a longer run, a big move any way is someone else to aim at.
    if two > 0.5 * one && (cut || dot(first.out, second.out) > 0.0) {
        return;
    }
    let e = first.judge(total(aim), Source::Game, dpi).filter(|e| (0.6..=1.6).contains(&e.landed));
    out.extend(e.map(|e| Evidence { trust: if cut { 0.6 } else { 1.0 }, ..e }));
}

/// In a fight the hand hardly rests between following someone and the shot. The
/// last flick and its corrections are the aim, so a long run is cut to those.
fn last_aim(chain: &[Stroke]) -> &[Stroke] {
    const MOST: usize = 5;
    const LONGEST_MS: f64 = 1500.0;
    let Some(last) = chain.last() else { return chain };
    let end = last.at + last.ms;
    let near = chain.iter().rev().take(MOST).take_while(|s| end - s.at <= LONGEST_MS).count();
    if near == chain.len() {
        return chain;
    }
    // Back from the shot for as long as each move is much bigger than all after
    // it: corrections shrink toward the target.
    let from = chain.len() - near;
    let (mut at, mut most) = (chain.len() - 1, len(last.out));
    while at > from && len(chain[at - 1].out) > 2.0 * most {
        at -= 1;
        most = len(chain[at].out);
    }
    &chain[at..]
}

/// Judges the first move of a shot that was seen to land, so where the hand
/// ended up is known to be right.
pub fn judge_seen(chain: &[Stroke], sure: f64, dpi: f64) -> Option<Evidence> {
    let first = chain.first()?;
    let mut e = first.judge(total(chain), Source::Game, dpi)?;
    e.seen = true;
    e.trust = sure.clamp(0.0, 1.0) as f32;
    Some(e)
}

/// Usual landing, as a log, for each kind of evidence: practice, games, clips,
/// and shots seen on screen.
pub type Habit = [f64; 4];

/// Recent evidence, with separate room for each zone so a long session of
/// flicks can't push out what was learned about small moves.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Memory {
    items: Vec<Evidence>,
    /// What the mouse is set to now.
    #[serde(skip)]
    dpi: f64,
}

const PER_ZONE: usize = 400;
/// Strokes, within a zone, after which evidence counts half.
const HALF_LIFE: f64 = 150.0;

/// What a shot still counts for at another DPI, where the same counts mean
/// another hand speed.
const OTHER_DPI: f64 = 0.3;
/// However often the curve is changed by hand, a shot keeps saying this much.
const LEAST_TRUST: f32 = 0.1;

impl Memory {
    /// Shots made at another DPI count less for as long as it is set to this
    /// one. Nothing is thrown away, so switching between two mice, or a mouse
    /// that starts up on another setting, costs nothing once it is back.
    pub fn set_dpi(&mut self, dpi: f64) {
        self.dpi = dpi;
    }

    fn weight(&self, e: &Evidence) -> f64 {
        let same = self.dpi <= 0.0 || e.dpi <= 0.0 || (0.9..=1.11).contains(&(self.dpi / f64::from(e.dpi)));
        f64::from(e.trust) * if same { 1.0 } else { OTHER_DPI }
    }

    /// Before 0.5.0 every change of DPI took away most of what each shot was
    /// worth, for good, and changing back took it again. This gives it back.
    pub fn repair(&mut self, dpi: f64) {
        for e in self.items.iter_mut().filter(|e| e.dpi <= 0.0) {
            e.dpi = dpi as f32;
            // There and back again was 0.3 twice.
            while e.trust > 0.0 && e.trust < 0.0901 {
                e.trust = (e.trust / 0.09).min(1.0);
            }
        }
    }

    /// Shots' worth of evidence, after everything that lowers what one counts.
    pub fn worth(&self) -> f64 {
        self.items.iter().map(|e| self.weight(e)).sum()
    }

    /// How far this person usually goes before correcting. Each kind of evidence
    /// has its own, because each is off in its own way. Differences from the
    /// habit are what the curve should fix. The habit itself is just how they
    /// aim, and "fixing" it would push the curve one way forever.
    pub fn habits(&self) -> Habit {
        let usual = USUAL_LANDING.ln();
        std::array::from_fn(|g| {
            let mine: Vec<_> = self.items.iter().filter(|e| e.group() == g).collect();
            let mut at = usual;
            for _ in 0..4 {
                let (mut sum, mut weight) = (usual * 25.0, 25.0);
                for e in &mine {
                    let v = f64::from(e.landed).ln();
                    let w = self.weight(e) * (0.15 / (v - at).abs().max(0.15));
                    sum += w * v;
                    weight += w;
                }
                at = sum / weight;
            }
            // Past this it stops being a habit and is a curve that doesn't fit.
            let (lo, hi): (f64, f64) = if g == 0 { (0.90, 1.0) } else { (0.86, 1.02) };
            at.clamp(lo.ln(), hi.ln())
        })
    }

    /// Replays recent strokes on another curve: the share that would land within
    /// 10%, and how many strokes that is based on.
    pub fn would_land(&self, curve: &Curve) -> (f64, usize) {
        let knots: [f64; KNOTS] = std::array::from_fn(|i| curve.eval(knot_speed(i)).ln());
        let habits = self.habits();
        let (mut good, mut all, mut n) = (0.0, 0.0, 0);
        for e in self.items.iter().filter(|e| e.source != Source::Video) {
            let w = self.weight(e) / (e.spread() * e.spread());
            let off = e.landed_on(&knots).ln() - habits[e.group()];
            // A soft edge, so one stroke can't flip the answer.
            good += w / (1.0 + (off.abs() / 0.10).powi(6));
            all += w;
            n += 1;
        }
        (if all > 0.0 { good / all } else { 0.0 }, n)
    }

    /// Drops what came from one clip.
    pub fn forget_clip(&mut self, clip: u32) {
        self.items.retain(|e| e.clip != clip);
    }

    pub fn push(&mut self, e: Evidence) {
        let zone = e.zone;
        self.items.push(e);
        if self.items.iter().filter(|x| x.zone == zone).count() > PER_ZONE
            && let Some(i) = self.items.iter().position(|x| x.zone == zone)
        {
            self.items.remove(i);
        }
    }
    pub fn len(&self) -> usize {
        self.items.len()
    }
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
    pub fn items(&self) -> &[Evidence] {
        &self.items
    }
    pub fn clear(&mut self) {
        self.items.clear();
    }
    pub fn discount(&mut self, last: usize, by: f32) {
        let from = self.items.len().saturating_sub(last);
        self.items[from..].iter_mut().for_each(|e| e.trust = (e.trust * by).max(e.trust.min(LEAST_TRUST)));
    }
    pub fn zone(&self, z: Zone) -> impl Iterator<Item = &Evidence> {
        self.items.iter().filter(move |e| e.zone == z)
    }
}

pub struct Fit {
    /// Log change from the wanted curve at each knot.
    pub shift: [f64; KNOTS],
    /// How sure the fit is, 0 (no evidence) to 1.
    pub sure: [f64; KNOTS],
    /// How far off `shift` may well be, as a log ratio.
    pub give: [f64; KNOTS],
}

/// Best curve given the one the person asked for and what their strokes show.
/// `reach` is the most it may differ from their curve, as a log ratio.
pub fn fit(wanted: &Curve, mem: &Memory, reach: f64) -> Fit {
    let m0: [f64; KNOTS] = std::array::from_fn(|i| wanted.eval(knot_speed(i)).ln());
    let sd = (reach * 0.75).max(0.01);
    // Neighbouring speeds move together, which keeps the curve smooth.
    let prior: Mat = std::array::from_fn(|i| {
        std::array::from_fn(|j| {
            let d = (i as f64 - j as f64) * KNOT_STEP / 1.6;
            sd * sd * ((-0.5 * d * d).exp() + if i == j { 0.01 } else { 0.0 })
        })
    });
    let p_inv = invert(&prior);

    let habits = mem.habits();

    // Recency weight, counted within each zone. Clips are counted apart, so
    // reading one doesn't make what the mouse showed look old.
    let mut seen = [0usize; 6];
    let mut age = vec![0.0; mem.items.len()];
    for (k, e) in mem.items.iter().enumerate().rev() {
        let z = e.zone as usize + if e.source == Source::Video { 3 } else { 0 };
        age[k] = 0.5f64.powf(seen[z] as f64 / HALF_LIFE);
        seen[z] += 1;
    }

    let mut x = [0.0; KNOTS];
    let mut cov = prior;
    // A few rounds so wild strokes lose influence.
    for _ in 0..4 {
        let mut a = p_inv;
        let mut b = [0.0; KNOTS];
        for (e, age) in mem.items.iter().zip(&age) {
            let mut resid = f64::from(e.used) - e.miss(&habits);
            for i in 0..KNOTS {
                resid -= e.w[i] as f64 * m0[i];
            }
            let pred: f64 = (0..KNOTS).map(|i| e.w[i] as f64 * x[i]).sum();
            let s = e.spread();
            let off = ((resid - pred) / s).abs();
            let calm = if off > 1.5 { 1.5 / off } else { 1.0 };
            let g = age * mem.weight(e) * calm / (s * s);
            for i in 0..KNOTS {
                let wi = e.w[i] as f64;
                if wi == 0.0 {
                    continue;
                }
                b[i] += g * wi * resid;
                for j in 0..KNOTS {
                    a[i][j] += g * wi * e.w[j] as f64;
                }
            }
        }
        cov = invert(&a);
        x = std::array::from_fn(|i| (0..KNOTS).map(|j| cov[i][j] * b[j]).sum());
    }
    Fit {
        shift: x.map(|v| v.clamp(-reach, reach)),
        sure: std::array::from_fn(|i| {
            (1.0 - (cov[i][i].max(0.0) / prior[i][i]).sqrt()).clamp(0.0, 1.0)
        }),
        give: std::array::from_fn(|i| cov[i][i].max(0.0).sqrt()),
    }
}

type Mat = [[f64; KNOTS]; KNOTS];

/// Gauss-Jordan with pivoting. The matrices here are small and positive.
fn invert(m: &Mat) -> Mat {
    let mut a = *m;
    let mut inv: Mat = std::array::from_fn(|i| std::array::from_fn(|j| f64::from(i == j)));
    for c in 0..KNOTS {
        let p = (c..KNOTS).max_by(|&i, &j| a[i][c].abs().total_cmp(&a[j][c].abs())).unwrap();
        a.swap(c, p);
        inv.swap(c, p);
        let d = a[c][c];
        for j in 0..KNOTS {
            a[c][j] /= d;
            inv[c][j] /= d;
        }
        for r in 0..KNOTS {
            if r != c {
                let f = a[r][c];
                for j in 0..KNOTS {
                    a[r][j] -= f * a[c][j];
                    inv[r][j] -= f * inv[c][j];
                }
            }
        }
    }
    inv
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inverse_is_right() {
        let m: Mat = std::array::from_fn(|i| {
            std::array::from_fn(|j| (-((i as f64 - j as f64) / 2.0).powi(2)).exp() + f64::from(i == j) * 0.01)
        });
        let n = invert(&m);
        for i in 0..KNOTS {
            for j in 0..KNOTS {
                let v: f64 = (0..KNOTS).map(|k| m[i][k] * n[k][j]).sum();
                assert!((v - f64::from(i == j)).abs() < 1e-8);
            }
        }
    }

    #[test]
    fn no_evidence_means_no_change() {
        let f = fit(&Curve::default(), &Memory::default(), 0.2);
        assert!(f.shift.iter().all(|v| v.abs() < 1e-12));
        assert!(f.sure.iter().all(|v| *v < 1e-6));
    }

    fn shots(n: usize, dpi: f64) -> Memory {
        let mut m = Memory::default();
        let s = Stroke { raw: [100.0, 0.0], out: [90.0, 0.0], path: 100.0, peak: 3.0, at: 0.0, ms: 100.0, needed: None, w: std::array::from_fn(|i| f64::from(i == 5)), used: 0.0 };
        (0..n).for_each(|_| m.push(s.judge([100.0, 0.0], Source::Game, dpi).unwrap()));
        m.set_dpi(dpi);
        m
    }

    #[test]
    fn switching_mice_and_back_forgets_nothing() {
        let mut m = shots(100, 3200.0);
        for _ in 0..20 {
            m.set_dpi(800.0);
            assert!((m.worth() - 30.0).abs() < 1e-3);
            m.set_dpi(3200.0);
            assert!((m.worth() - 100.0).abs() < 1e-3);
        }
        // Changing the curve by hand again and again leaves something too.
        (0..50).for_each(|_| m.discount(100, 0.3));
        assert!(m.worth() > 9.9);
    }

    #[test]
    fn what_older_versions_lost_comes_back() {
        let mut m = shots(4, 3200.0);
        for (e, (was, _)) in m.items.iter_mut().zip([(0.3f32.powi(18), 1.0), (0.6 * 0.3f32.powi(8), 0.6), (0.6, 0.6), (0.3, 0.3)]) {
            (e.trust, e.dpi) = (was, 0.0);
        }
        m.repair(3200.0);
        let got: Vec<f32> = m.items.iter().map(|e| (e.trust * 100.0).round() / 100.0).collect();
        assert_eq!(got, [1.0, 0.6, 0.6, 0.3]);
        // Only once: new shots that count little stay that way.
        m.items[0].trust = 0.05;
        m.repair(3200.0);
        assert_eq!(m.items[0].trust, 0.05);
    }

    #[test]
    fn a_flick_and_its_correction_are_two_strokes() {
        let curve = Curve::flat(1.0);
        let (mut s, mut done) = (Splitter::default(), vec![]);
        let mut t = 0.0;
        let mut go = |s: &mut Splitter, done: &mut Vec<Stroke>, dist: f64, ms: usize| {
            let mut sent = 0.0;
            for i in 1..=ms {
                let u = i as f64 / ms as f64;
                let pos = (dist * u * u * u * (10.0 - 15.0 * u + 6.0 * u * u)).round();
                s.push(t, [pos - sent, 0.0], [pos - sent, 0.0], &curve, done);
                sent = pos;
                t += 1.0;
            }
        };
        go(&mut s, &mut done, 900.0, 150);
        go(&mut s, &mut done, -90.0, 100);
        s.advance(5000.0, &curve, &mut done);
        assert_eq!(done.len(), 2, "{done:?}");
        assert!((done[0].out[0] - 900.0).abs() < 25.0, "{}", done[0].out[0]);
        assert!((done[1].out[0] + 90.0).abs() < 25.0, "{}", done[1].out[0]);
        let mut ev = vec![];
        judge_chain(&done, 800.0, &mut ev);
        assert_eq!(ev.len(), 1);
        assert!((ev[0].landed - 900.0 / 810.0).abs() < 0.05);
    }
}

//! A simulated player with a known "ideal" curve, to check that tuning finds it
//! from mouse data alone. Strokes are sent as 1000 Hz packets, through the curve
//! and the same whole-count rounding the driver does.

use curvepaw::curve::{Curve, Preset};
use curvepaw::learn::{Source, Splitter, Stroke, V2, judge_chain, len};
use curvepaw::skills::usual_ms;
use curvepaw::tuner::{Change, ChangeKind, Freedom, Mode, Profile, Test};

struct Rng(u64);
impl Rng {
    fn unit(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
    fn normal(&mut self) -> f64 {
        (-2.0 * self.unit().max(1e-12).ln()).sqrt() * (std::f64::consts::TAU * self.unit()).cos()
    }
}

struct Player {
    /// The curve their hand expects.
    ideal: Curve,
    rng: Rng,
    noise: f64,
    /// Share of the way their first move usually covers.
    habit: f64,
    t: f64,
    carry: V2,
    last_packet: f64,
    /// Keeps looking around and following people right up to each shot.
    busy: bool,
}

impl Player {
    fn ms(dist: f64) -> usize {
        (90.0 + 22.0 * (1.0 + dist / 12.0).log2()) as usize
    }
    /// Hand distance this player would use to cover `d` adjusted counts along
    /// `dir`, judged by how the mouse really behaves on their ideal curve:
    /// whole dots, at packet times.
    fn plan(&self, d: f64, dir: V2) -> f64 {
        let (mut lo, mut hi) = (0.0, d * 12.0);
        for _ in 0..24 {
            let raw = 0.5 * (lo + hi);
            let ms = Self::ms(d);
            let (mut out, mut pos, mut sent, mut last) = (0.0, 0.0, [0.0; 2], -100i32);
            for i in 0..ms {
                pos += raw / ms as f64 * shape(i as f64 / ms as f64);
                let now = [(dir[0] * pos).round(), (dir[1] * pos).round()];
                let r = [now[0] - sent[0], now[1] - sent[1]];
                sent = now;
                if r != [0.0; 2] {
                    let g = self.ideal.eval(len(r) / f64::from(i as i32 - last).min(100.0));
                    last = i as i32;
                    out += g * (r[0] * dir[0] + r[1] * dir[1]);
                }
            }
            if out < d { lo = raw } else { hi = raw }
        }
        0.5 * (lo + hi)
    }
    /// Moves the hand `raw` dots along `dir`. Returns how far the view went.
    fn swipe(&mut self, raw: f64, dir: V2, ms: usize, p: &Profile, s: &mut Splitter, chain: &mut Vec<Stroke>) -> V2 {
        let (mut sent, mut pos, mut went) = ([0.0; 2], 0.0, [0.0; 2]);
        for i in 0..ms {
            pos += raw / ms as f64 * shape(i as f64 / ms as f64);
            let now = [(dir[0] * pos).round(), (dir[1] * pos).round()];
            let r = [now[0] - sent[0], now[1] - sent[1]];
            sent = now;
            self.t += 1.0;
            if r == [0.0; 2] {
                s.advance(self.t, &p.active, chain);
                continue;
            }
            // The driver divides by the time since the previous packet.
            let dt = (self.t - self.last_packet).clamp(0.0625, 100.0);
            self.last_packet = self.t;
            let g = p.active.eval(len(r) / dt);
            let o = [r[0] * g + self.carry[0], r[1] * g + self.carry[1]];
            let whole = [o[0].trunc(), o[1].trunc()];
            self.carry = [o[0] - whole[0], o[1] - whole[1]];
            s.push(self.t, r, whole, &p.active, chain);
            went = [went[0] + whole[0], went[1] + whole[1]];
        }
        went
    }
    /// One aimed shot at `target`, with corrections. Returns strokes used.
    fn shoot(&mut self, target: V2, p: &mut Profile, s: &mut Splitter, practice: bool) -> f64 {
        let mut left = target;
        let mut chain = vec![];
        let mut first = 0.0;
        if practice {
            s.advance(self.t, &p.active, &mut vec![]);
            s.set_target(Some(target));
        }
        if self.busy {
            for _ in 0..3 + (6.0 * self.rng.unit()) as usize {
                let raw = 20.0 * 20f64.powf(self.rng.unit());
                let a = std::f64::consts::TAU * self.rng.unit();
                self.swipe(raw, [a.cos(), a.sin()], Self::ms(raw), p, s, &mut chain);
                self.t += 60.0 * self.rng.unit();
            }
        }
        for k in 0..6 {
            let d = len(left);
            if d < 6.0 {
                break;
            }
            let aim = self.habit * (1.0 + self.noise * self.rng.normal());
            let ms = Self::ms(d);
            let turn = 0.03 * self.rng.normal();
            let u = [left[0] / d, left[1] / d];
            let dir = [u[0] - u[1] * turn, u[1] + u[0] * turn];
            let raw = self.plan(d * aim.max(0.2), dir);
            let went = self.swipe(raw, dir, ms, p, s, &mut chain);
            left = [left[0] - went[0], left[1] - went[1]];
            if k == 0 {
                first = (went[0] * u[0] + went[1] * u[1]) / d;
            }
            // Short pause to see where it landed.
            self.t += 40.0 + 40.0 * self.rng.unit();
            s.advance(self.t, &p.active, &mut chain);
        }
        s.finish(&p.active, &mut chain);
        for c in &chain {
            p.observe_stroke(c);
        }
        p.observe_shot(&chain, if practice { Source::Practice } else { Source::Game });
        if practice {
            if let Some(e) = chain.first().and_then(|c| c.judge(c.needed?, Source::Practice, p.prefs.dpi)) {
                p.observe(e);
            }
        } else {
            let mut ev = vec![];
            judge_chain(&chain, p.prefs.dpi, &mut ev);
            ev.into_iter().for_each(|e| p.observe(e));
        }
        s.clear();
        self.t += 300.0;
        s.advance(self.t, &p.active, &mut vec![]);
        first
    }
}

/// Bell-shaped speed over a stroke, averaging 1.
fn shape(u: f64) -> f64 {
    30.0 * u * u * (1.0 - u) * (1.0 - u)
}

struct Outcome {
    before: f64,
    after: f64,
    changes: usize,
    undone: usize,
    profile: Profile,
}

fn report(p: &Profile, ideal: &Curve) {
    use curvepaw::learn::Zone;
    for z in Zone::ALL {
        let v: Vec<f64> = p.memory.zone(z).map(|e| (e.landed as f64).ln()).collect();
        let m = v.iter().sum::<f64>() / v.len().max(1) as f64;
        println!("  {}: n {} mean landed {:.3}", z.name(), v.len(), m.exp());
    }
    let l: Vec<String> = [0.3, 0.5, 1.0, 2.0, 4.0, 8.0, 12.0, 20.0, 40.0]
        .iter().map(|s| format!("{s}:{:+.0}%", (p.active.eval(*s) / ideal.eval(*s) - 1.0) * 100.0)).collect();
    println!("  vs ideal {}", l.join(" "));
}

fn curve_gap(a: &Curve, b: &Curve) -> f64 {
    let speeds = [0.5, 1.0, 2.0, 4.0, 8.0, 12.0];
    speeds.iter().map(|s| (a.eval(*s) / b.eval(*s)).ln().abs()).sum::<f64>() / speeds.len() as f64
}

fn play(ideal: Curve, practice: bool, shots: usize, freedom: Freedom, seed: u64) -> Outcome {
    play_as(ideal, 0.97, practice, shots, freedom, seed)
}

fn play_as(ideal: Curve, habit: f64, practice: bool, shots: usize, freedom: Freedom, seed: u64) -> Outcome {
    play_like(ideal, habit, practice, false, shots, freedom, seed)
}

fn play_like(ideal: Curve, habit: f64, practice: bool, busy: bool, shots: usize, freedom: Freedom, seed: u64) -> Outcome {
    let mut p = Profile::default();
    p.prefs.freedom = freedom;
    p.prefs.mode = Mode::Auto;
    let mut s = Splitter::default();
    let mut who = Player { ideal: ideal.clone(), rng: Rng(seed), noise: 0.10, habit, t: 0.0, carry: [0.0; 2], last_packet: 0.0, busy };
    let before = curve_gap(&p.active, &ideal);
    let (mut changes, mut undone) = (0, 0);
    for n in 0..shots {
        let d = 15.0 * 80f64.powf(who.rng.unit());
        let a = std::f64::consts::TAU * who.rng.unit();
        who.shoot([d * a.cos(), d * a.sin()], &mut p, &mut s, practice);
        if n % 10 == 9 && let Some(c) = p.next_change() {
            changes += 1;
            undone += usize::from(c.kind == ChangeKind::Undo);
            p.accept(c);
        }
    }
    Outcome { before, after: curve_gap(&p.active, &ideal), changes, undone, profile: p }
}

#[test]
fn practice_finds_the_players_curve() {
    let base = Curve::default();
    // This player wants slow aim 15% slower and fast aim 15% quicker.
    let ideal = base.scaled(|x| if x < 10.0 { 0.85 } else { 1.15 });
    for seed in 1..=5 {
        let o = play(ideal.clone(), true, 900, Freedom::Some, seed * 7919);
        println!("practice seed {seed}: gap {:.3} -> {:.3}, {} changes, {} undone", o.before, o.after, o.changes, o.undone);
        report(&o.profile, &ideal);
        // This player also stops about 5% shorter on tiny moves. From landings
        // alone that looks the same as a curve that fits, so a few percent is
        // left for the fair tests to find.
        assert!(o.after < o.before * 0.55);
    }
}

#[test]
fn game_play_moves_toward_the_players_curve() {
    let ideal = Curve::default().scaled(|_| 0.84);
    for seed in 1..=5 {
        let o = play(ideal.clone(), false, 1200, Freedom::Some, seed * 104729);
        println!("game seed {seed}: gap {:.3} -> {:.3}, {} changes, {} undone", o.before, o.after, o.changes, o.undone);
        assert!(o.after < o.before * 0.6);
    }
}

/// A fast shooter: the hand never rests before a shot. It has to learn from
/// that too, and not be pulled off a curve that already fits.
#[test]
fn it_learns_in_the_middle_of_a_fight() {
    let ideal = Curve::default().scaled(|_| 0.84);
    for seed in 1..=5 {
        let o = play_like(ideal.clone(), 0.97, false, true, 1500, Freedom::Some, seed * 15485863);
        println!("busy seed {seed}: gap {:.3} -> {:.3}, {} changes, {} undone", o.before, o.after, o.changes, o.undone);
        report(&o.profile, &ideal);
        assert!(o.after < o.before * 0.7);
        let o = play_like(Curve::default(), 0.97, false, true, 1500, Freedom::Some, seed * 15485863);
        println!("  already fits: off by {:.3}, {} changes", o.after, o.changes);
        assert!(o.after < 0.05);
    }
}

/// The default setting, left alone for a long time.
#[test]
fn left_alone_it_gets_closer_and_settles() {
    // Far from the start: 30% slower small moves, 25% quicker fast ones.
    let ideal = Curve::default().scaled(|x| if x < 10.0 { 0.70 } else { 1.25 });
    for seed in 1..=4 {
        let o = play(ideal.clone(), false, 4000, Freedom::Best, seed * 32452843);
        println!("long run seed {seed}: gap {:.3} -> {:.3}, {} changes, {} undone", o.before, o.after, o.changes, o.undone);
        report(&o.profile, &ideal);
        assert!(o.after < o.before * 0.5);
    }
}

/// People stop short by different amounts on purpose. That is how they aim and
/// not a curve that is too slow, so it must not push the curve anywhere.
#[test]
fn a_habit_of_stopping_short_is_left_alone() {
    for habit in [0.90, 0.93, 0.95, 0.97, 1.0] {
        for (practice, seed) in [(true, 11), (false, 12), (false, 13)] {
            let o = play_as(Curve::default(), habit, practice, 3000, Freedom::Best, seed * 49979687);
            let up = [0.5, 1.0, 2.0, 4.0, 8.0, 12.0].iter().map(|s| (o.profile.active.eval(*s) / Curve::default().eval(*s)).ln()).sum::<f64>() / 6.0;
            println!("lands at {habit} (practice {practice}): drift {:.3}, overall {:+.1}%, {} changes", o.after, up * 100.0, o.changes);
            assert!(o.after < 0.08, "drifted {:.3}", o.after);
        }
    }
}

/// How often a fair test of two equal curves ends in "keep it", and how often a
/// real 8% gain is found.
#[test]
fn practice_tests_are_fair() {
    let mut rng = Rng(424242);
    let mut run = |gain: f64| {
        let mut kept = 0;
        for _ in 0..400 {
            let mut p = Profile::default();
            p.habits.practice_hits = 1000;
            // Enough recent shots that don't all land, so there is room to gain.
            for i in 0..80 {
                let s = flat_stroke(if i % 2 == 0 { 300.0 } else { 40.0 }, 0.97 + 0.12 * rng.normal());
                if let Some(e) = s.judge(s.needed.unwrap(), Source::Practice, 800.0) {
                    p.observe(e);
                }
            }
            p.plan_test();
            assert!(p.test.is_some());
            for n in 0..2000u32 {
                let side = Test::side(n);
                // Getting better, then tired, as a session goes on.
                let drift = -0.05 * (f64::from(n) / 80.0).min(1.0) + 0.05 * (f64::from(n) / 400.0);
                let pace = (drift - gain * side as f64 + 0.28 * rng.normal()).exp();
                p.test_shot(side, pace * usual_ms(200.0) / 1000.0, 200.0);
                if n % 24 == 23 {
                    if p.end_test().is_some() {
                        kept += 1;
                        break;
                    }
                    if p.test.is_none() {
                        break;
                    }
                }
            }
        }
        f64::from(kept) / 400.0
    };
    let (none, some) = (run(0.0), run(0.08));
    println!("kept with no real difference: {:.1}%, with an 8% gain: {:.0}%", none * 100.0, some * 100.0);
    assert!(none < 0.04, "{none}");
    assert!(some > 0.5, "{some}");
}

/// One straight move that covers `landed` of `far` counts.
fn flat_stroke(far: f64, landed: f64) -> Stroke {
    let c = Curve::default();
    let (mut s, mut done) = (Splitter::default(), vec![]);
    s.set_target(Some([far, 0.0]));
    let (ms, mut pos, mut sent) = (120, 0.0, 0.0);
    let gain = c.eval(far / 120.0);
    for i in 0..ms {
        pos += far * landed / gain / f64::from(ms) * shape(f64::from(i) / f64::from(ms));
        let r = f64::round(pos) - sent;
        sent += r;
        s.push(f64::from(i), [r, 0.0], [r * gain, 0.0], &c, &mut done);
    }
    s.finish(&c, &mut done);
    done.remove(0)
}

/// Undoing must not bounce between two curves, and must wait before acting.
#[test]
fn undo_happens_once() {
    let mut p = Profile::default();
    let mut s = Splitter::default();
    let mut who = Player { ideal: Curve::default(), rng: Rng(7), noise: 0.08, habit: 0.97, t: 0.0, carry: [0.0; 2], last_packet: 0.0, busy: false };
    let mut round = |p: &mut Profile, n: usize| {
        for _ in 0..n {
            let d = 15.0 * 80f64.powf(who.rng.unit());
            who.shoot([d, 0.0], p, &mut s, true);
        }
    };
    round(&mut p, 120);
    let good = p.active.clone();
    p.accept(Change { curve: good.scaled(|_| 1.3), why: "test".into(), kind: ChangeKind::Tune });
    let mut undone = 0;
    for _ in 0..40 {
        round(&mut p, 20);
        if let Some(c) = p.next_change() {
            undone += usize::from(c.kind == ChangeKind::Undo);
            p.accept(c);
        }
    }
    println!("undone {undone}, gap {:.3}", curve_gap(&p.active, &good));
    assert!(undone <= 1);
    assert!(curve_gap(&p.active, &good) < 0.06);
}

/// Replaying a miss on another curve predicts where it really would have gone.
#[test]
fn replays_match_what_really_happens() {
    let c = Curve::default();
    for by in [0.9, 1.1] {
        let other = c.scaled(|_| by);
        let s = flat_stroke(400.0, 1.0);
        assert!((s.stretch_on(&other) - by).abs() < 0.01, "{}", s.stretch_on(&other));
    }
}

#[test]
fn a_curve_that_already_fits_stays_put() {
    for practice in [true, false] {
        for seed in 1..=5 {
            let o = play(Curve::default(), practice, 800, Freedom::Some, seed * 15485863);
            println!("fits already (practice {practice}) seed {seed}: drift {:.3}, {} changes", o.after, o.changes);
            report(&o.profile, &Curve::default());
            assert!(o.after < 0.06, "drifted {:.3}", o.after);
        }
    }
}

#[test]
fn tuning_never_leaves_the_allowed_range() {
    let ideal = Curve::default().scaled(|_| 0.5);
    for f in [Freedom::Close, Freedom::Some, Freedom::Wide] {
        let o = play(ideal.clone(), true, 500, f, 42);
        let p = &o.profile;
        for i in 0..400 {
            let x = i as f64 * 0.2;
            let moved = (p.active.eval(x) / p.wanted.eval(x)).ln().abs();
            assert!(moved <= f.reach() + 0.03, "{f:?} moved {moved:.3} at {x}");
        }
        assert!(o.after < o.before);
    }
}

#[test]
fn a_bad_change_is_undone() {
    let ideal = Curve::default();
    let mut p = Profile::default();
    let mut s = Splitter::default();
    let mut who = Player { ideal: ideal.clone(), rng: Rng(99), noise: 0.08, habit: 0.97, t: 0.0, carry: [0.0; 2], last_packet: 0.0, busy: false };
    let mut round = |p: &mut Profile, n: usize| {
        for _ in 0..n {
            let d = 15.0 * 80f64.powf(who.rng.unit());
            who.shoot([d, 0.0], p, &mut s, true);
        }
    };
    round(&mut p, 80);
    let good = p.active.clone();
    p.accept(Change { curve: good.scaled(|_| 1.3), why: "test".into(), kind: ChangeKind::Tune });
    round(&mut p, 80);
    let c = p.next_change().expect("a change");
    assert!(c.kind == ChangeKind::Undo, "{}", c.why);
    assert_eq!(c.curve, good);
}

#[test]
fn profiles_survive_saving() {
    let o = play(Preset::Flat.curve(), true, 100, Freedom::Some, 5);
    let text = serde_json::to_string(&o.profile).unwrap();
    let back: Profile = serde_json::from_str(&text).unwrap();
    assert!((0..700).all(|i| (back.active.eval(i as f64 * 0.1) - o.profile.active.eval(i as f64 * 0.1)).abs() < 1e-9));
    assert_eq!(back.memory.len(), o.profile.memory.len());
}

/// With the curve held at the player's ideal, strokes should measure as ideal.
#[test]
fn measuring_is_unbiased() {
    let mut s = Splitter::default();
    let mut p = Profile::default();
    let mut who = Player { ideal: Curve::default(), rng: Rng(77), noise: 0.10, habit: 0.97, t: 0.0, carry: [0.0; 2], last_packet: 0.0, busy: false };
    for &d in &[15.0, 30.0, 60.0, 120.0, 250.0, 500.0, 1000.0] {
        p.memory.clear();
        let mut truth = 0.0;
        for _ in 0..200 {
            let a = std::f64::consts::TAU * who.rng.unit();
            truth += who.shoot([d * a.cos(), d * a.sin()], &mut p, &mut s, true).ln() / 200.0;
        }
        let m: Vec<f64> = p.memory.items().iter().map(|e| f64::from(e.landed).ln()).collect();
        let mean = m.iter().sum::<f64>() / m.len() as f64;
        let mut sorted = m.clone();
        sorted.sort_by(f64::total_cmp);
        println!("d {d}: true first landing {:.3}, n {}, measured {:.3}, median {:.3}", truth.exp(), m.len(), mean.exp(), sorted[m.len() / 2].exp());
        assert!((mean - truth).abs() < 0.04, "measured {mean:.3}, true {truth:.3}");
    }
}

/// Run with `--ignored --nocapture` to see what learning costs.
#[test]
#[ignore]
fn cost() {
    use std::time::Instant;
    let o = play(Curve::default(), true, 900, Freedom::Best, 3);
    let mut p = o.profile;
    println!("{} pieces of evidence", p.memory.len());
    let t = Instant::now();
    for _ in 0..50 {
        std::hint::black_box(p.next_change());
    }
    println!("look for a change: {:.2} ms", t.elapsed().as_secs_f64() * 1000.0 / 50.0);
    let t = Instant::now();
    for _ in 0..50 {
        std::hint::black_box(p.tip());
    }
    println!("look for advice: {:.2} ms", t.elapsed().as_secs_f64() * 1000.0 / 50.0);
    let t = Instant::now();
    for _ in 0..50 {
        p.test = None;
        p.plan_test();
    }
    println!("plan a test: {:.2} ms", t.elapsed().as_secs_f64() * 1000.0 / 50.0);
    let t = Instant::now();
    for _ in 0..50 {
        std::hint::black_box(p.clone());
    }
    println!("copy the profile: {:.2} ms", t.elapsed().as_secs_f64() * 1000.0 / 50.0);
    let mut e = curvepaw::engine::Engine::new(p, std::env::temp_dir());
    e.practice_on(true);
    let t = Instant::now();
    for i in 0..800_000u32 {
        let v = (f64::from(i) / 900.0).sin() * 3.0;
        e.on_mouse(curvepaw::engine::MouseEvent { t_ms: f64::from(i) * 0.125, raw: [v.round(), 0.0], out: [v.round(), 0.0], ..Default::default() });
    }
    println!("8000 Hz mouse: {:.2}% of one core", t.elapsed().as_secs_f64());
}

/// What a curve is really like to aim with, held still: how far off the first
/// move lands (typical, as a log), moves needed a shot, and milliseconds a shot.
fn score(curve: &Curve, ideal: &Curve, seed: u64) -> (f64, f64, f64) {
    let mut p = Profile::default();
    p.active = curve.clone();
    let mut s = Splitter::default();
    let mut who = Player { ideal: ideal.clone(), rng: Rng(seed * 31 + 7), noise: 0.20, habit: 0.93, t: 0.0, carry: [0.0; 2], last_packet: 0.0, busy: false };
    let (mut off, mut n, began) = (0.0, 0.0, who.t);
    for _ in 0..2500 {
        let d = 15.0 * 80f64.powf(who.rng.unit());
        let a = std::f64::consts::TAU * who.rng.unit();
        let first = who.shoot([d * a.cos(), d * a.sin()], &mut p, &mut s, false);
        off += first.max(0.05).ln().powi(2);
        n += 1.0;
    }
    ((off / n).sqrt(), p.habits.strokes as f64 / n, (who.t - began) / n)
}

/// How far the curve wanders for someone it already fits, with the scatter a
/// real player has (landings spread by about 20%), and how far one that is off
/// still has to go. Wander is distance travelled, so back and forth counts.
#[test]
fn a_real_players_scatter_does_not_shake_the_curve() {
    let run = |ideal: Curve, seed: u64| {
        let mut p = Profile::default();
        let mut s = Splitter::default();
        let mut who = Player { ideal: ideal.clone(), rng: Rng(seed), noise: 0.20, habit: 0.93, t: 0.0, carry: [0.0; 2], last_packet: 0.0, busy: false };
        let (mut changes, mut travelled, mut off) = (0, 0.0, vec![]);
        for n in 0..4000 {
            let d = 15.0 * 80f64.powf(who.rng.unit());
            let a = std::f64::consts::TAU * who.rng.unit();
            who.shoot([d * a.cos(), d * a.sin()], &mut p, &mut s, false);
            if n % 10 == 9 && let Some(c) = p.next_change() {
                changes += 1;
                travelled += curve_gap(&c.curve, &p.active);
                p.accept(c);
            }
            if n >= 2000 && n % 10 == 9 {
                off.push(curve_gap(&p.active, &ideal));
            }
        }
        let start = score(&Curve::default(), &ideal, seed);
        let end = score(&p.active, &ideal, seed);
        println!("  aim: start miss {:.4} moves {:.3} ms {:.0} | tuned miss {:.4} moves {:.3} ms {:.0}", start.0, start.1, start.2, end.0, end.1, end.2);
        let signed: Vec<String> = [0.5, 1.0, 2.0, 4.0, 8.0, 12.0, 20.0, 40.0].iter().map(|s| format!("{s}:{:+.0}%", (p.active.eval(*s) / ideal.eval(*s) - 1.0) * 100.0)).collect();
        println!("  ends {} habit {:?}", signed.join(" "), p.memory.habits().map(|h| (h.exp() * 1000.0).round() / 1000.0));
        (changes, travelled, off.iter().sum::<f64>() / off.len() as f64)
    };
    let all: Vec<_> = std::thread::scope(|on| {
        let each: Vec<_> = (1..=6u64)
            .map(|seed| on.spawn(move || (run(Curve::default(), seed * 7919), run(Curve::default().scaled(|x| if x < 10.0 { 0.80 } else { 1.20 }), seed * 104729))))
            .collect();
        each.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let mut sum = [0.0; 5];
    for ((c, t, o), (c2, _, o2)) in all {
        println!("fits: {c} changes, travelled {t:.3}, off {o:.3} | 20% off: {c2} changes, still off {o2:.3}");
        for (s, v) in sum.iter_mut().zip([c as f64, t, o, c2 as f64, o2]) {
            *s += v / 6.0;
        }
    }
    println!("STEADY mean: fits: {:.0} changes, travelled {:.3}, off {:.3} | 20% off: {:.0} changes, still off {:.3}", sum[0], sum[1], sum[2], sum[3], sum[4]);
    // Version 0.4.1 made 120 changes here and travelled 0.19, for the same aim.
    assert!(sum[0] < 105.0 && sum[1] < 0.17, "it fidgets");
    // Standing still must not come at the price of learning.
    assert!(sum[2] < 0.09 && sum[4] < 0.13, "it stopped learning");
}

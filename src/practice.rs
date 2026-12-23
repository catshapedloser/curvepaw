//! The practice screen: targets at known places, so every stroke can be
//! measured against where it had to go.

use crate::engine::{self, MouseEvent, Press, Shared, lock};
use crate::learn::len;
use crate::potential::{CHECK_EACH, CHECK_SIZE, CHECK_TRACK, Check, check_distance};
use crate::rewards::{ENOUGH_MINUTES, Grade, Round, today};
use crate::skills::{Drill, SKILLS, usual_ms};
use crate::tuner::{Focus, Test};
use crate::ui::{AXIS, BG, DIM, FAST, GREEN, GRID, SLOW, Spark, TEXT, YELLOW, bold, fade, lively, mix, orb, sparks};
use eframe::egui::{self, Align2, Color32, FontId, Key, Pos2, Rect, Sense, Stroke, Ui, ViewportCommand, pos2, vec2};
use std::time::Instant;

const GIVE_UP_SECONDS: f64 = 5.0;
/// A click this soon after a target appears was meant for something else.
const TOO_SOON: f64 = 0.06;

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Ready,
    Flicks,
    Track,
    Results,
}

/// An aim check in progress.
#[derive(Default)]
struct Run {
    /// Kind and distance of each target, in a new order every time.
    plan: Vec<(usize, f64)>,
    /// Seconds to hit, for small, medium and wide.
    times: [Vec<f64>; 3],
    first_hits: u32,
}

struct Target {
    /// Small, medium or wide.
    kind: usize,
    /// Yaw and pitch in degrees.
    at: [f64; 2],
    radius: f64,
    speed: f64,
    turn_in: f64,
    /// Mouse counts away when it appeared.
    far: f64,
}

/// A word or two beside the crosshair about the last shot.
struct Callout {
    text: String,
    color: Color32,
    left: f32,
}

pub struct Practice {
    shared: Shared,
    phase: Phase,
    view: [f64; 2],
    /// Side to side on a wide screen, as in the person's game.
    fov: f64,
    check: Option<Run>,
    target: Option<Target>,
    born: Instant,
    began: Instant,
    last: Instant,
    rng: u64,
    done: u32,
    hits: u32,
    shots: u32,
    time: f64,
    on: f64,
    track: f64,
    slice: (f64, f64),
    flash: f32,
    /// Hits in a row.
    streak: u32,
    best_streak: u32,
    points: u64,
    drill: Drill,
    warm_up: bool,
    /// Targets and tracking seconds this round.
    targets: u32,
    track_for: f64,
    /// Which curve the current target uses, when one is being tested.
    side: usize,
    testing: bool,
    /// Seconds to beat for a quick hit.
    par: f64,
    clicked: bool,
    /// Misses that a slower curve, a faster curve, or no curve would have saved.
    misses: [u32; 3],
    /// Seconds on the moving target without leaving it: now, and the longest.
    hold: (f64, f64),
    callout: Option<Callout>,
    away: Option<Instant>,
    sparks: Vec<Spark>,
    burst: bool,
    headline: String,
    results: Vec<(String, Color32)>,
    pub finished: bool,
}

impl Practice {
    pub fn new(shared: Shared, ctx: &egui::Context) -> Self {
        lock(&shared).practice_on(true);
        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(true));
        ctx.send_viewport_cmd(ViewportCommand::CursorVisible(false));
        ctx.send_viewport_cmd(ViewportCommand::CursorGrab(if cfg!(windows) { egui::CursorGrab::Confined } else { egui::CursorGrab::Locked }));
        Self::fresh(shared)
    }

    /// The same test every time, to see whether aim has changed.
    pub fn check(shared: Shared, ctx: &egui::Context) -> Self {
        Self { check: Some(Run::default()), ..Self::new(shared, ctx) }
    }

    pub fn is_check(&self) -> bool {
        self.check.is_some()
    }

    fn fresh(shared: Shared) -> Self {
        let now = Instant::now();
        let (drill, warm_up, fov) = {
            let e = lock(&shared);
            (e.profile.drill(), e.profile.rewards.warm_up(today()), e.fov())
        };
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64);
        Self {
            shared,
            phase: Phase::Ready,
            view: [0.0; 2],
            fov,
            check: None,
            target: None,
            born: now,
            began: now,
            last: now,
            rng: seed | 1,
            done: 0,
            hits: 0,
            shots: 0,
            time: 0.0,
            on: 0.0,
            track: 0.0,
            slice: (0.0, 0.0),
            flash: 0.0,
            streak: 0,
            best_streak: 0,
            points: 0,
            drill,
            warm_up,
            targets: 24,
            track_for: 10.0,
            side: 0,
            testing: false,
            par: 0.0,
            clicked: false,
            misses: [0; 3],
            hold: (0.0, 0.0),
            callout: None,
            away: None,
            sparks: vec![],
            burst: false,
            headline: String::new(),
            results: vec![],
            finished: false,
        }
    }

    fn unit(&mut self) -> f64 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        (self.rng >> 11) as f64 / (1u64 << 53) as f64
    }

    fn leave(&mut self, ctx: &egui::Context) {
        lock(&self.shared).practice_on(false);
        ctx.send_viewport_cmd(ViewportCommand::CursorGrab(egui::CursorGrab::None));
        ctx.send_viewport_cmd(ViewportCommand::CursorVisible(true));
        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
        self.finished = true;
    }

    /// Runs even when nothing is drawn. Practice must not hold on to the mouse
    /// after the person has gone to another window.
    pub fn look_out(&mut self, ctx: &egui::Context) {
        let here = ctx.input(|i| i.focused && i.viewport().minimized != Some(true));
        if here {
            self.away = None;
        } else if self.away.get_or_insert_with(Instant::now).elapsed().as_secs_f32() > 1.0 {
            self.leave(ctx);
        }
    }

    fn start_round(&mut self) {
        (self.done, self.hits, self.shots, self.time) = (0, 0, 0, 0.0);
        (self.streak, self.best_streak, self.points) = (0, 0, 0);
        (self.on, self.track, self.slice, self.hold) = (0.0, 0.0, (0.0, 0.0), (0.0, 0.0));
        self.misses = [0; 3];
        if self.check.is_some() {
            let mut plan: Vec<_> = (0..3).flat_map(|k| (0..CHECK_EACH).map(move |i| (k, check_distance(k, i)))).collect();
            for i in (1..plan.len()).rev() {
                plan.swap(i, (self.unit() * (i + 1) as f64) as usize);
            }
            (self.targets, self.track_for) = (plan.len() as u32, CHECK_TRACK);
            (self.drill, self.warm_up, self.testing) = (Drill::Mixed, false, false);
            self.check = Some(Run { plan, ..Run::default() });
        } else {
            let mut e = lock(&self.shared);
            let p = &mut e.profile;
            self.warm_up = p.rewards.warm_up(today());
            self.drill = if self.warm_up { Drill::Mixed } else { p.drill() };
            let follow = p.prefs.focus == Focus::Tracking || p.skills.weakest() == Some(3);
            (self.targets, self.track_for) = if follow { (16, 20.0) } else { (24, 10.0) };
            // A cold hand would make any test unfair.
            if !self.warm_up {
                p.plan_test();
            }
            self.testing = p.test.is_some() && !self.warm_up;
        }
        self.phase = Phase::Flicks;
        self.spawn();
    }

    /// Mostly the kind of shot this person asked to work on, and their weakest.
    fn spawn(&mut self) {
        let (focus, weakest, size, dpc) = {
            let e = lock(&self.shared);
            let s = &e.profile.skills;
            (e.profile.prefs.focus, s.weakest(), s.size.unwrap_or(1.0) as f64, e.profile.prefs.degrees_per_count())
        };
        let planned = self.check.as_ref().and_then(|c| c.plan.get(self.done as usize).copied());
        let mut odds = match focus {
            Focus::Small => [2.2, 1.0, 0.6],
            Focus::Turns => [0.6, 1.0, 2.2],
            _ => [1.0; 3],
        };
        if let Some(w) = weakest.filter(|w| *w < 3) {
            odds[w] += 1.5;
        }
        let mut pick = self.unit() * odds.iter().sum::<f64>();
        let mut kind = 0;
        while kind < 2 && pick > odds[kind] {
            pick -= odds[kind];
            kind += 1;
        }
        let (near, far, radius) = [(0.8, 3.0, 0.45), (4.0, 14.0, 0.85), (18.0, 42.0, 1.4)][kind];
        let radius = radius * size;
        let near = f64::max(near, radius * 1.6);
        let mut dist = near + (f64::max(far, near) - near) * self.unit();
        let mut radius = radius;
        if let Some((k, d)) = planned {
            (kind, dist, radius) = (k, d, CHECK_SIZE[k]);
        }
        let side = if self.unit() < 0.5 { -1.0 } else { 1.0 };
        let mut up = dist * 0.35 * (self.unit() * 2.0 - 1.0);
        if !(-14.0..=14.0).contains(&(self.view[1] + up)) {
            up = -up;
        }
        let at = [self.view[0] + side * (dist * dist - up * up).max(0.0).sqrt(), (self.view[1] + up).clamp(-16.0, 16.0)];
        let offset = [(at[0] - self.view[0]) / dpc, (at[1] - self.view[1]) / dpc];
        let far = len(offset);
        self.target = Some(Target { kind, at, radius, speed: 0.0, turn_in: 0.0, far });
        self.born = Instant::now();
        self.clicked = false;
        self.side = if self.testing { Test::side(self.done) } else { 0 };
        let mut e = lock(&self.shared);
        self.par = usual_ms(far) / 1000.0 * e.profile.habits.pace * 0.85;
        e.practice_target(Some(offset), self.side);
    }

    fn off_by(&self) -> f64 {
        self.off_from(self.view)
    }

    fn off_from(&self, view: [f64; 2]) -> f64 {
        self.target.as_ref().map_or(f64::MAX, |t| (t.at[0] - view[0]).hypot(t.at[1] - view[1]))
    }

    /// A click at `t` on the engine's clock, looking at `view` in that moment.
    fn click(&mut self, t: f64, view: [f64; 2]) {
        let seconds = lock(&self.shared).since_shown(t);
        if seconds < TOO_SOON {
            return;
        }
        self.shots += 1;
        let (far, radius, kind) = self.target.as_ref().map_or((0.0, 0.0, 0), |t| (t.far, t.radius, t.kind));
        let hit = self.off_from(view) <= radius;
        let first = !std::mem::replace(&mut self.clicked, true);
        if self.check.is_some() {
            self.check_click(t, seconds, far, kind, hit, first);
            return;
        }
        let mut in_style = false;
        let (grade, replay) = {
            let mut e = lock(&self.shared);
            e.profile.habits.practice_shots += 1;
            e.profile.skills.resize(hit);
            let part = match self.drill {
                Drill::Start => Some(0),
                Drill::Trust => Some(3),
                _ => None,
            };
            let usual = part.and_then(|i| e.profile.potential.usual(kind as u8, i));
            if let Some(done) = e.practice_click(t, first, hit, kind, far)
                && let (Some(i), Some(usual)) = (part, usual)
            {
                in_style = done.hit && done.parts[i] < usual * 0.9;
            }
            if hit {
                if self.testing {
                    e.profile.test_shot(self.side, seconds, far);
                }
                (e.practice_hit(seconds, far), None)
            } else {
                let counts = radius / e.profile.prefs.degrees_per_count();
                (Grade::default(), first.then(|| e.practice_miss(counts)).flatten())
            }
        };
        if hit {
            self.hits += 1;
            self.time += seconds;
            self.flash = 1.0;
            let mut won = grade.points(self.streak);
            // Each drill pays extra for the thing it trains.
            if (self.drill == Drill::Speed && grade.quick) || (self.drill == Drill::Control && grade.clean) || in_style {
                won += won / 2;
            }
            self.points += won;
            self.streak += 1;
            self.best_streak = self.best_streak.max(self.streak);
            self.burst = true;
            let color = if grade.clean && grade.quick { YELLOW } else if grade.clean { GREEN } else { SLOW };
            let text = grade.word().map_or(format!("+{won}"), |w| format!("{w} +{won}"));
            self.callout = Some(Callout { text, color, left: 1.0 });
            self.next();
            return;
        }
        self.streak = 0;
        if let Some(r) = replay {
            let (kind, text) = match r.fix {
                Some(by) if by < 1.0 => (0, format!("{:.0}% slower would have hit", (1.0 - by) * 100.0)),
                Some(by) => (1, format!("{:.0}% faster would have hit", (by - 1.0) * 100.0)),
                None => (2, "Not the curve's fault".into()),
            };
            self.misses[kind] += 1;
            self.callout = Some(Callout { text, color: FAST, left: 1.6 });
        }
    }

    fn check_click(&mut self, t: f64, seconds: f64, far: f64, kind: usize, hit: bool, first: bool) {
        {
            let mut e = lock(&self.shared);
            e.practice_click(t, first, hit, kind, far);
            if hit {
                e.practice_hit(seconds, far);
            }
        }
        if !hit {
            return;
        }
        if let Some(c) = &mut self.check {
            c.times[kind].push(seconds);
            c.first_hits += u32::from(first);
        }
        self.hits += 1;
        self.time += seconds;
        self.flash = 1.0;
        self.next();
    }

    fn next(&mut self) {
        self.done += 1;
        if self.done < self.targets {
            self.spawn();
            return;
        }
        self.phase = Phase::Track;
        self.began = Instant::now();
        lock(&self.shared).practice_target(None, 0);
        self.side = 0;
        if self.check.is_some() {
            // From here every check turns the same way at the same moments.
            self.rng = 0x5EED_CA75;
        }
        let speed = 12.0 + 10.0 * self.unit();
        self.target = Some(Target { kind: 0, at: [self.view[0] + 6.0, 0.0], radius: 1.5, speed, turn_in: 1.0, far: 0.0 });
    }

    fn track(&mut self, dt: f64) {
        let t = self.began.elapsed().as_secs_f64();
        let (roll, new_speed) = (self.unit(), 9.0 + 20.0 * self.unit());
        if let Some(g) = &mut self.target {
            g.turn_in -= dt;
            if g.turn_in <= 0.0 {
                g.speed = -g.speed.signum() * new_speed;
                g.turn_in = 0.5 + 1.1 * roll;
            }
            g.at[0] += g.speed * dt;
            g.at[1] = 2.5 * (t * 1.3).sin();
        }
        // The first second is for catching up.
        if t > 1.0 {
            let on = self.target.as_ref().is_some_and(|g| self.off_by() <= g.radius);
            let hit = if on { dt } else { 0.0 };
            self.on += hit;
            self.track += dt;
            if on {
                let before = self.hold.0;
                self.hold.0 += dt;
                self.hold.1 = self.hold.1.max(self.hold.0);
                // Ten for each half second, more the longer it lasts.
                if (before * 2.0) as u32 != (self.hold.0 * 2.0) as u32 {
                    self.points += 10 + 2 * ((self.hold.0 * 2.0) as u64).min(10);
                    self.flash = 0.5;
                }
            } else {
                self.hold.0 = 0.0;
            }
            self.slice.0 += hit;
            self.slice.1 += dt;
            if self.slice.1 >= 0.45 {
                let share = self.slice.0 / self.slice.1;
                self.slice = (0.0, 0.0);
                lock(&self.shared).profile.skill(3, share as f32, 20);
            }
        }
        if t > self.track_for + 1.0 {
            self.end_round();
        }
    }

    fn end_check(&mut self, run: &Run, share: f64) {
        let first = run.first_hits as f32 / self.targets.max(1) as f32;
        let c = Check::new(crate::tuner::unix_now(), &run.times, first, share as f32);
        let (progress, n) = {
            let mut e = lock(&self.shared);
            e.practice_target(None, 0);
            let p = &mut e.profile;
            p.rewards.spent(self.time + self.track + 1.0, today());
            (p.potential.checked(c), p.potential.checks.len())
        };
        self.headline = "Aim check done".into();
        let [a, b, w] = c.seconds;
        self.results = vec![
            (format!("Small targets {a:.2} s, medium {b:.2} s, wide {w:.2} s."), TEXT),
            (format!("{:.0}% hit on the first click. On the moving target {:.0}% of the time.", first * 100.0, share * 100.0), TEXT),
            match progress {
                Some(p) => (p.words(), if !p.real() { DIM } else if p.quicker > 0.0 { GREEN } else { SLOW }),
                None if n == 1 => ("The first check mostly teaches you the check, so it doesn't count. Do the next one on another day.".into(), DIM),
                None => ("This is the one to beat. Practice for a few days, then check again.".into(), DIM),
            },
        ];
    }

    fn end_round(&mut self) {
        self.target = None;
        self.phase = Phase::Results;
        let share = if self.track > 0.0 { self.on / self.track } else { 0.0 };
        if let Some(run) = self.check.take() {
            self.end_check(&run, share);
            self.check = Some(run);
            return;
        }
        let round = Round {
            points: self.points,
            streak: self.best_streak,
            hold: self.hold.1 as f32,
            pace: (self.hits * 4 >= self.targets * 3).then(|| (self.time / f64::from(self.hits.max(1))) as f32),
            seconds: self.time + self.track + 1.0,
        };
        let (change, ups, news, minutes, test, to_go) = {
            let mut e = lock(&self.shared);
            let old = e.profile.last_test.clone();
            e.profile.habits.tracked(share);
            let news = e.profile.rewards.finish(&round, today());
            let c = e.practice_break();
            let p = &mut e.profile;
            let test = match &p.test {
                Some(t) if self.testing => Some(format!("Testing {} against your curve. About {} more targets to go.", t.trial.about(), t.to_go() * 2 + 2)),
                _ if p.last_test != old && c.is_none() => Some(p.last_test.clone()),
                _ => None,
            };
            (c, std::mem::take(&mut p.unlocked), news, p.rewards.minutes_today(today()), test, p.strokes_to_go())
        };
        self.headline = ups.iter().map(|(skill, level)| format!("{}: level {level}!", SKILLS[*skill])).collect::<Vec<_>>().join("  ");
        if self.headline.is_empty() && !news.is_empty() {
            self.headline = news[0].clone();
        }
        self.burst = !self.headline.is_empty();
        let mut r = vec![(format!("{} points", self.points), YELLOW)];
        r.extend(news.into_iter().filter(|n| *n != self.headline).map(|n| (n, GREEN)));
        r.push((format!("Hit {} of {} shots, {:.2} s each. Best streak {}.", self.hits, self.shots, self.time / f64::from(self.hits.max(1)), self.best_streak), TEXT));
        r.push((format!("On the moving target {:.0}% of the time, up to {:.1} s without leaving it.", share * 100.0, self.hold.1), TEXT));
        if let Some(s) = self.about_misses() {
            r.push((s, TEXT));
        }
        if let Some(s) = lock(&self.shared).profile.potential.coach() {
            r.push((s, SLOW));
        }
        match change {
            Some(c) => {
                r.push((c.why.clone(), YELLOW));
                engine::accept(&self.shared, c);
            }
            None => r.push((
                test.unwrap_or_else(|| match to_go {
                    0 => "Your curve fits what I've measured, so it stays.".into(),
                    n => format!("Your curve stays for now. I'll look again after {n} more shots."),
                }),
                DIM,
            )),
        }
        if minutes > ENOUGH_MINUTES {
            r.push((format!("That's {minutes:.0} minutes today. More won't add much now, so come back tomorrow."), SLOW));
        }
        self.results = r;
    }

    /// What replaying the misses at other speeds showed.
    fn about_misses(&self) -> Option<String> {
        let [slower, faster, neither] = self.misses;
        let all = slower + faster + neither;
        if all < 3 {
            return None;
        }
        let what = match (slower, faster) {
            (0, 0) => "none would have hit on another curve, so keep the curve and take your time".into(),
            (s, 0) => format!("{s} would have hit on a slower curve"),
            (0, f) => format!("{f} would have hit on a faster curve"),
            (s, f) => format!("{s} would have hit on a slower curve and {f} on a faster one"),
        };
        Some(format!("I replayed {all} misses: {what}."))
    }

    pub fn show(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        ctx.request_repaint();
        let dt = self.last.elapsed().as_secs_f64().min(0.1);
        self.last = Instant::now();
        let rect = ui.max_rect();
        let touch = ui.allocate_rect(rect, Sense::click());
        if cfg!(windows) {
            if self.away.is_none() {
                ctx.send_viewport_cmd(ViewportCommand::CursorPosition(rect.center()));
            }
        } else {
            let moves: Vec<_> = ui.input(|i| i.events.iter().filter_map(|e| if let egui::Event::MouseMoved(d) = e { Some(*d) } else { None }).collect());
            let mut e = lock(&self.shared);
            for d in moves {
                let t_ms = e.now_ms();
                let raw = [d.x as f64, d.y as f64];
                e.on_mouse(MouseEvent { t_ms, raw, out: raw, curved: false, left: None });
            }
        }
        let (turn, presses, now, dpc) = {
            let mut e = lock(&self.shared);
            (e.take_turn(), e.take_presses(), e.now_ms(), e.profile.prefs.degrees_per_count())
        };
        let was = self.view;
        let after = |turn: [f64; 2]| [was[0] + turn[0] * dpc, (was[1] + turn[1] * dpc).clamp(-60.0, 60.0)];
        self.view = after(turn);

        let (esc, space, press) = ui.input(|i| (i.key_pressed(Key::Escape), i.key_pressed(Key::Space), i.pointer.primary_pressed()));
        if esc {
            self.leave(&ctx);
            return;
        }
        match self.phase {
            Phase::Ready | Phase::Results if space || (press && self.phase == Phase::Ready) => {
                if self.phase == Phase::Results {
                    // One check at a time. A second one would measure a tired hand.
                    self.check = None;
                }
                self.start_round();
            }
            Phase::Flicks => {
                // On Windows the mouse itself says when it was clicked.
                let first = if cfg!(windows) { presses.first().copied() } else { press.then_some(Press { t: now, turned: turn }) };
                if let Some(c) = first {
                    self.click(c.t, after(c.turned));
                } else if self.born.elapsed().as_secs_f64() > GIVE_UP_SECONDS {
                    let far = self.target.as_ref().map_or(0.0, |t| t.far);
                    {
                        let mut e = lock(&self.shared);
                        e.end_try(now);
                        if let Some(c) = &mut self.check {
                            c.times[self.target.as_ref().map_or(0, |t| t.kind)].push(GIVE_UP_SECONDS);
                        } else {
                            e.profile.skills.resize(false);
                        }
                        if self.testing {
                            e.profile.test_shot(self.side, GIVE_UP_SECONDS, far);
                        }
                    }
                    self.streak = 0;
                    self.next();
                }
            }
            Phase::Track => self.track(dt),
            _ => {}
        }
        self.flash = (self.flash - dt as f32 * 5.0).max(0.0);
        if let Some(c) = &mut self.callout {
            c.left -= dt as f32;
        }
        self.callout = self.callout.take().filter(|c| c.left > 0.0);
        // Sparks fly from the crosshair, where the target just was.
        if std::mem::take(&mut self.burst) && lively() {
            let over = self.phase == Phase::Results;
            let many = if over { 120 } else { 16 + self.streak.min(20) * 2 };
            let from = if over { touch.rect.center_top() + vec2(0.0, touch.rect.height() * 0.16 + 18.0) } else { touch.rect.center() };
            for _ in 0..many {
                let (a, v) = (self.unit() * std::f64::consts::TAU, 120.0 + 420.0 * self.unit());
                let color = [SLOW, YELLOW, FAST][(self.unit() * 3.0) as usize % 3];
                self.sparks.push(Spark { at: from, go: vec2((a.cos() * v) as f32, (a.sin() * v) as f32), life: 1.0, color });
            }
        }
        self.paint(ui, touch.rect, dt as f32);
    }

    /// Where a direction lands on the screen, if it is in front of the view.
    fn project(&self, rect: Rect, yaw: f64, pitch: f64) -> Option<(Pos2, f64)> {
        // Taller or wider screens show more, not bigger, as games do it.
        let f = rect.height() as f64 * (16.0 / 9.0) / 2.0 / (self.fov / 2.0).to_radians().tan();
        let (dy, p, v) = ((yaw - self.view[0]).to_radians(), pitch.to_radians(), self.view[1].to_radians());
        let (x, y, z) = (dy.sin() * p.cos(), p.sin(), dy.cos() * p.cos());
        let (y, z) = (y * v.cos() - z * v.sin(), y * v.sin() + z * v.cos());
        (z > 0.05).then(|| (pos2(rect.center().x + (x / z * f) as f32, rect.center().y + (y / z * f) as f32), f / z))
    }

    fn paint(&mut self, ui: &Ui, rect: Rect, dt: f32) {
        let p = ui.painter_at(rect);
        p.rect_filled(rect, 0.0, BG);
        let faint = Stroke::new(1.0, GRID);
        let first = ((self.view[0] - 80.0) / 10.0).floor() as i64;
        for k in first..first + 18 {
            let line: Vec<Pos2> = (-5..=5).filter_map(|j| self.project(rect, k as f64 * 10.0, j as f64 * 9.0)).map(|v| v.0).collect();
            p.add(egui::Shape::line(line, faint));
        }
        for j in -4..=4 {
            let line: Vec<Pos2> = (-16..=16).filter_map(|k| self.project(rect, self.view[0] + k as f64 * 4.5, j as f64 * 10.0)).map(|v| v.0).collect();
            p.add(egui::Shape::line(line, if j == 0 { Stroke::new(2.0, AXIS) } else { faint }));
        }
        // Under the target, so they never hide the next shot.
        sparks(&p, &mut self.sparks, dt);
        if let Some(t) = &self.target
            && let Some((at, scale)) = self.project(rect, t.at[0], t.at[1])
        {
            let r = (t.radius.to_radians().tan() * scale) as f32;
            let on = self.phase == Phase::Track && self.off_by() <= t.radius;
            let ink = if on { GREEN } else if self.phase == Phase::Track { SLOW } else { YELLOW };
            let age = self.born.elapsed().as_secs_f32();
            // A ring closes in on each new target so it is easy to find.
            if self.phase == Phase::Flicks && age < 0.25 && lively() {
                p.circle_stroke(at, r * (1.0 + 5.0 * (1.0 - age / 0.25)), Stroke::new(2.0, fade(ink, age / 0.25)));
            }
            orb(&p, at, r.max(2.5), ink);
            // Speed drill: hit it before the ring reaches the target.
            if self.phase == Phase::Flicks && self.drill == Drill::Speed && self.par > 0.0 {
                let left = 1.0 - age / self.par as f32;
                if left > 0.0 {
                    p.circle_stroke(at, r * (1.15 + 2.2 * left), Stroke::new(2.0, fade(SLOW, 0.9)));
                }
            }
        }
        let c = rect.center();
        if let Some(call) = &self.callout {
            let a = call.left.min(0.5) * 2.0;
            p.text(c + vec2(0.0, 46.0 - 10.0 * (1.0 - a)), Align2::CENTER_CENTER, &call.text, bold(17.0), fade(call.color, a));
        }
        let ink = if self.flash > 0.0 { GREEN } else { Color32::WHITE };
        let arms = [vec2(1.0, 0.0), vec2(-1.0, 0.0), vec2(0.0, 1.0), vec2(0.0, -1.0)];
        for d in arms.into_iter().filter(|_| self.phase != Phase::Results) {
            p.line_segment([c + d * 4.0, c + d * 11.0], Stroke::new(2.0, ink));
        }
        let say = |y: f32, s: &str, f: FontId, col| p.text(pos2(c.x, rect.top() + y), Align2::CENTER_TOP, s, f, col);
        match self.phase {
            Phase::Ready => {
                let (head, about) = if self.check.is_some() {
                    ("Aim check", "The same targets every time, to see if your aim has changed. Warm up with a round of Practice first.")
                } else if self.warm_up {
                    ("Warm-up round", "Click the yellow targets, then follow the moving one. Aim the way you normally do.")
                } else {
                    self.drill.about()
                };
                say(rect.height() * 0.22, head, bold(22.0), TEXT);
                say(rect.height() * 0.22 + 38.0, about, FontId::proportional(15.0), DIM);
                say(rect.height() * 0.22 + 60.0, if self.check.is_some() { "About a minute. Aim the way you normally do." } else { "About 45 seconds a round." }, FontId::proportional(15.0), DIM);
                say(rect.height() * 0.78, "Click or press Space to start. Esc to leave.", FontId::proportional(15.0), DIM);
            }
            Phase::Flicks => {
                let points = if self.check.is_some() { String::new() } else { format!("    {} points", self.points) };
                say(18.0, &format!("{} of {}{points}", self.done + 1, self.targets), bold(17.0), DIM);
                if self.streak >= 3 {
                    let hot = (self.streak as f32 / 15.0).min(1.0);
                    say(44.0, &format!("{} in a row", self.streak), bold(24.0 + 14.0 * hot + 6.0 * self.flash), mix(YELLOW, FAST, hot));
                }
            }
            Phase::Track => {
                let points = if self.check.is_some() { String::new() } else { format!("    {} points", self.points) };
                say(18.0, &format!("Stay on it{points}"), bold(17.0), DIM);
                if self.hold.0 >= 1.0 {
                    let hot = (self.hold.0 as f32 / 6.0).min(1.0);
                    say(44.0, &format!("{:.1} s", self.hold.0), bold(24.0 + 14.0 * hot), mix(SLOW, GREEN, hot));
                }
            }
            Phase::Results => {
                let mut y = rect.height() * 0.16;
                if self.headline.is_empty() {
                    say(y, "Round done", bold(26.0), TEXT);
                } else {
                    let g = p.layout(self.headline.clone(), bold(34.0), YELLOW, rect.width() * 0.9);
                    y += g.size().y - 34.0;
                    p.galley(pos2(c.x - g.size().x / 2.0, rect.top() + rect.height() * 0.16), g, YELLOW);
                }
                y += 54.0;
                for (s, col) in &self.results {
                    let g = p.layout(s.clone(), FontId::proportional(16.0), *col, rect.width() * 0.8);
                    let h = g.size().y;
                    p.galley(pos2(c.x - g.size().x / 2.0, rect.top() + y), g, *col);
                    y += h + 10.0;
                }
                say(rect.height() * 0.78, if self.check.is_some() { "Esc when you're done. Space for a round of Practice." } else { "Space for the next round. Esc when you're done." }, FontId::proportional(15.0), DIM);
            }
        }
    }
}

/// A still of each screen, for test pictures.
#[cfg(debug_assertions)]
pub fn demo(shared: Shared, ui: &Ui, page: &str) {
    let mut p = Practice::fresh(shared);
    let rect = ui.max_rect();
    let back = std::time::Duration::from_millis(170);
    (p.born, p.view) = (p.born.checked_sub(back).unwrap_or(p.born), [3.0, 2.0]);
    (p.done, p.streak, p.best_streak, p.hits, p.shots, p.time, p.points) = (17, 12, 12, 26, 30, 13.0, 412);
    (p.drill, p.warm_up, p.par) = (Drill::Speed, false, 0.5);
    p.rng = 77;
    let at = |yaw: f64, speed: f64| Some(Target { kind: 2, at: [yaw, -5.0], radius: 1.4, speed, turn_in: 1.0, far: 400.0 });
    match page {
        "practice1" => {
            (p.phase, p.target) = (Phase::Flicks, at(16.0, 0.0));
            p.callout = Some(Callout { text: "Perfect +40".into(), color: YELLOW, left: 1.0 });
        }
        "practice2" => (p.phase, p.target, p.view, p.hold) = (Phase::Track, at(16.0, 12.0), [15.4, -4.6], (3.4, 3.4)),
        "practice4" => {
            (p.phase, p.target, p.streak) = (Phase::Flicks, at(5.5, 0.0), 0);
            p.callout = Some(Callout { text: "8% slower would have hit".into(), color: FAST, left: 1.0 });
        }
        "practice3" => {
            p.phase = Phase::Results;
            p.headline = "Fast flicks: level 5!".into();
            p.results = vec![
                ("612 points".into(), YELLOW),
                ("New best streak: 12 in a row".into(), GREEN),
                ("Hit 24 of 30 shots, 0.50 s each. Best streak 12.".into(), TEXT),
                ("On the moving target 61% of the time, up to 3.4 s without leaving it.".into(), TEXT),
                ("I replayed 6 misses: 4 would have hit on a faster curve.".into(), TEXT),
                ("Your quick hits take 142 ms less than your others. They click on arrival. Trust it and click when you land.".into(), SLOW),
                ("Fast flicks: 2.8% faster. 46% of them stopped short.".into(), YELLOW),
            ];
        }
        _ => {}
    }
    if page == "practice1" || page == "practice3" {
        for _ in 0..if page == "practice3" { 120 } else { 40 } {
            let (a, v, d) = (p.unit() * std::f64::consts::TAU, 120.0 + 420.0 * p.unit(), p.unit() * 0.4);
            let go = vec2((a.cos() * v) as f32, (a.sin() * v) as f32);
            let color = [SLOW, YELLOW, FAST][(p.unit() * 3.0) as usize % 3];
            p.sparks.push(Spark { at: rect.center() + go * d as f32, go, life: 1.0 - d as f32, color });
        }
    }
    p.paint(ui, rect, 0.0);
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::curve::Curve;
    use crate::engine::{DriverState, Engine};
    use crate::tuner::Profile;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    /// Plays whole rounds the way a person does, without a window: waits, moves
    /// with an eased hand, clicks, and is still moving when the screen looks.
    struct Hand {
        shared: Shared,
        ctx: egui::Context,
        game: Practice,
    }

    impl Hand {
        fn new(name: &str, check: bool) -> Self {
            let mut p = Profile::default();
            p.setup_done = true;
            p.set_wanted(Curve::flat(1.0), "test");
            let dir = std::env::temp_dir().join(format!("curvepaw-hand-{name}-{}", std::process::id()));
            let mut e = Engine::new(p, dir);
            e.driver = DriverState::Off(crate::driver::Problem::Missing);
            let shared = Arc::new(Mutex::new(e));
            let ctx = egui::Context::default();
            crate::ui::install(&ctx);
            let game = if check { Practice::check(shared.clone(), &ctx) } else { Practice::new(shared.clone(), &ctx) };
            Self { shared, ctx, game }
        }

        fn look(&mut self, key: Option<Key>) {
            let events = key.map(|key| egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() });
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(2560.0, 1440.0))),
                events: events.into_iter().collect(),
                ..Default::default()
            };
            let game = &mut self.game;
            let _ = self.ctx.run_ui(input, |ui| game.show(ui));
        }

        fn send(&self, t_ms: f64, raw: [f64; 2], left: Option<bool>) {
            lock(&self.shared).on_mouse(MouseEvent { t_ms, raw, out: raw, curved: false, left });
        }

        /// One shot that covers this share of the way. Returns the seconds it
        /// took by the hand's own watch.
        fn shoot(&mut self, share: f64) -> f64 {
            let far = self.game.target.as_ref().map(|t| [t.at[0] - self.game.view[0], t.at[1] - self.game.view[1]]).unwrap();
            let dpc = lock(&self.shared).profile.prefs.degrees_per_count();
            std::thread::sleep(Duration::from_millis(105));
            let from = lock(&self.shared).now_ms();
            let mut sent = [0.0; 2];
            for i in 1..=60 {
                let u = f64::from(i) / 60.0;
                let ease = u * u * u * (10.0 - 15.0 * u + 6.0 * u * u);
                let want = far.map(|f| (f * share / dpc * ease).round());
                self.send(from + f64::from(i), [want[0] - sent[0], want[1] - sent[1]], None);
                sent = want;
            }
            self.send(from + 85.0, [0.0; 2], Some(true));
            let took = lock(&self.shared).since_shown(from + 85.0);
            // The hand moves on before the next frame. That must not count.
            self.send(from + 86.0, [(6.0 / dpc).round(), 0.0], None);
            std::thread::sleep(Duration::from_millis(88));
            self.look(None);
            self.send(from + 90.0, [0.0; 2], Some(false));
            took
        }
    }

    #[test]
    fn a_round_from_start_to_results() {
        let mut h = Hand::new("round", false);
        h.look(None);
        h.look(Some(Key::Space));
        (h.game.targets, h.game.track_for) = (8, 0.6);
        for i in 0..8 {
            assert!(h.game.phase == Phase::Flicks && h.game.done == i);
            if i == 3 {
                // Way short: a miss, and the target stays.
                h.shoot(0.4);
                assert!(h.game.done == 3 && h.game.shots == 4 && h.game.hits == 3);
            }
            h.shoot(1.0);
        }
        assert!(h.game.phase == Phase::Track && (h.game.hits, h.game.shots) == (8, 9));
        while h.game.phase == Phase::Track {
            h.look(None);
            std::thread::sleep(Duration::from_millis(8));
        }
        assert!(h.game.phase == Phase::Results && !h.game.results.is_empty());
        let e = lock(&h.shared);
        // Every first click was timed, and the miss is not one of the hits.
        assert_eq!(e.profile.potential.hits(), 7);
        assert_eq!((e.profile.rewards.rounds, e.profile.potential.checks.len()), (1, 0));
        assert!(e.profile.memory.len() >= 7);
    }

    #[test]
    fn an_aim_check_is_the_same_test_and_changes_nothing() {
        let mut h = Hand::new("check", true);
        h.look(Some(Key::Space));
        let mut plan = h.game.check.as_ref().unwrap().plan.clone();
        assert_eq!((plan.len(), h.game.targets), (36, 36));
        // A short one, with two of each kind.
        plan.sort_by_key(|p| p.0);
        let few: Vec<_> = plan.chunks(CHECK_EACH).flat_map(|c| [c[0], c[11]]).collect();
        h.game.check.as_mut().unwrap().plan = few;
        (h.game.targets, h.game.track_for) = (6, 0.4);
        h.game.spawn();
        let (size, curve) = {
            let e = lock(&h.shared);
            (e.profile.skills.size, e.profile.active.clone())
        };
        let mut took = [0.0; 3];
        for _ in 0..6 {
            let t = h.game.target.as_ref().unwrap();
            assert_eq!(t.radius, CHECK_SIZE[t.kind]);
            let kind = t.kind;
            took[kind] += h.shoot(1.0) / 2.0;
        }
        while h.game.phase == Phase::Track {
            h.look(None);
            std::thread::sleep(Duration::from_millis(8));
        }
        {
            let e = lock(&h.shared);
            let p = &e.profile;
            assert_eq!(p.potential.checks.len(), 1);
            let c = p.potential.checks[0];
            assert!(c.first == 1.0 && c.seconds.iter().zip(took).all(|(s, t)| t > 0.18 && (f64::from(*s) - t).abs() < 1e-3), "{c:?} {took:?}");
            assert!(p.skills.size == size && p.active == curve && p.rewards.points == 0);
        }
        // The next one is ordinary practice.
        h.look(Some(Key::Space));
        assert!(!h.game.is_check() && h.game.phase == Phase::Flicks);
    }
}

//! Finds the aim a person already has and doesn't use every time: which part of
//! a shot their quick ones save time on, and whether they should slow down or
//! speed up. Also the aim check, a test that stays the same so change shows.

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// The four parts a shot is made of, in order.
pub const PARTS: [&str; 4] = ["Before you move", "The first move", "Fixing it", "Before you click"];
const KEEP: usize = 400;
/// Hits needed before saying where the time goes.
pub const ENOUGH: usize = 40;
/// Milliseconds a part has to save before it is worth training by itself.
pub const WORTH_IT: f32 = 25.0;

/// One target in practice, up to the first click and what came after.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Try {
    /// Small, medium or wide.
    pub kind: u8,
    /// Milliseconds in each of the `PARTS`.
    pub parts: [f32; 4],
    /// What a shot of this length usually takes.
    pub usual: f32,
    /// The first click hit.
    pub hit: bool,
    /// Milliseconds from a missed first click to the hit.
    pub extra: f32,
}

impl Try {
    pub fn ms(&self) -> f32 {
        self.parts.iter().sum()
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Potential {
    tries: VecDeque<Try>,
    pub checks: Vec<Check>,
}

/// How a person's quick hits differ from their other hits.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hidden {
    pub quick: f32,
    pub others: f32,
    /// Milliseconds the quick ones save in each part. They add up to the whole
    /// difference.
    pub saved: [f32; 4],
    pub hits: usize,
}

impl Hidden {
    pub fn most(&self) -> usize {
        (0..4).max_by(|a, b| self.saved[*a].total_cmp(&self.saved[*b])).unwrap_or(0)
    }
}

/// Whether first clicks should come sooner or later.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pace {
    Faster,
    Slower,
    /// Neither end is clearly better.
    Fine,
}

/// What clicking early and clicking late each lead to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Balance {
    pub pace: Pace,
    /// Share of first clicks that hit, for the quickest third and the slowest.
    pub hit: [f32; 2],
    /// Milliseconds a missed first click costs.
    pub cost: f32,
}

fn mean(v: impl Iterator<Item = f32>) -> f32 {
    let (s, n) = v.fold((0.0, 0u32), |(s, n), x| (s + x, n + 1));
    s / n.max(1) as f32
}

/// The mean and how far off it may be.
fn mean_and_error(v: &[f32]) -> (f32, f32) {
    let m = mean(v.iter().copied());
    let var = v.iter().map(|x| (x - m).powi(2)).sum::<f32>() / (v.len().max(2) - 1) as f32;
    (m, (var / v.len().max(1) as f32).sqrt())
}

impl Potential {
    pub fn add(&mut self, t: Try) {
        self.tries.push_back(t);
        if self.tries.len() > KEEP {
            self.tries.pop_front();
        }
    }

    pub fn hits(&self) -> usize {
        self.tries.iter().filter(|t| t.hit).count()
    }

    /// This person's usual time in one part, for targets like this one.
    pub fn usual(&self, kind: u8, part: usize) -> Option<f32> {
        let mut v: Vec<f32> = self.tries.iter().filter(|t| t.hit && t.kind == kind).map(|t| t.parts[part]).collect();
        if v.len() < 8 {
            return None;
        }
        v.sort_by(f32::total_cmp);
        Some(v[v.len() / 2])
    }

    /// Compares the quickest quarter of hits with the rest, near shots with
    /// near and wide with wide.
    pub fn hidden(&self) -> Option<Hidden> {
        if self.hits() < ENOUGH {
            return None;
        }
        let (mut quick, mut others, mut saved, mut all) = (0.0, 0.0, [0.0; 4], 0.0);
        for kind in 0..3 {
            let mut v: Vec<&Try> = self.tries.iter().filter(|t| t.hit && t.kind == kind).collect();
            if v.len() < 8 {
                continue;
            }
            v.sort_by(|a, b| (a.ms() / a.usual.max(1.0)).total_cmp(&(b.ms() / b.usual.max(1.0))));
            // The slowest few are sneezes and phone calls.
            v.truncate(v.len() - v.len() / 10);
            let (a, b) = v.split_at(v.len() / 4);
            let n = v.len() as f32;
            let (fast, slow) = (mean(a.iter().map(|t| t.ms())), mean(b.iter().map(|t| t.ms())));
            (quick, others, all) = (quick + n * fast, others + n * slow, all + n);
            for (i, s) in saved.iter_mut().enumerate() {
                *s += n * (mean(b.iter().map(|t| t.parts[i])) - mean(a.iter().map(|t| t.parts[i])));
            }
        }
        (all > 0.0).then(|| Hidden { quick: quick / all, others: others / all, saved: saved.map(|s| s / all), hits: self.hits() })
    }

    /// Going faster misses more, and a miss costs time. Works out which end of
    /// this person's own range gets targets down sooner, counting both.
    pub fn balance(&self) -> Option<Balance> {
        if self.tries.len() < 90 {
            return None;
        }
        let misses: Vec<f32> = self.tries.iter().filter(|t| !t.hit).map(|t| t.extra).collect();
        if misses.len() < 10 {
            return None;
        }
        let cost = mean(misses.iter().copied());
        let (mut early, mut late): (Vec<&Try>, Vec<&Try>) = Default::default();
        for kind in 0..3 {
            let mut v: Vec<&Try> = self.tries.iter().filter(|t| t.kind == kind).collect();
            v.sort_by(|a, b| (a.ms() / a.usual.max(1.0)).total_cmp(&(b.ms() / b.usual.max(1.0))));
            let third = v.len() / 3;
            early.extend(&v[..third]);
            late.extend(&v[v.len() - third..]);
        }
        if early.len() < 20 {
            return None;
        }
        // The same cost for every miss, so one long search can't decide it.
        let whole = |t: &&Try| (t.ms() + if t.hit { 0.0 } else { cost }) / t.usual.max(1.0);
        let ((a, ea), (b, eb)) = (
            mean_and_error(&early.iter().map(whole).collect::<Vec<_>>()),
            mean_and_error(&late.iter().map(whole).collect::<Vec<_>>()),
        );
        let sure = 2.0 * ea.hypot(eb);
        let hit = |v: &[&Try]| mean(v.iter().map(|t| f32::from(u8::from(t.hit))));
        let hit = [hit(&early), hit(&late)];
        // Late clicks take longer by definition, so early ones win unless they
        // miss a lot. That only means "hurry up" if they hardly miss at all.
        let pace = if a - b > sure {
            Pace::Slower
        } else if b - a > sure && hit[0] >= 0.8 {
            Pace::Faster
        } else {
            Pace::Fine
        };
        Some(Balance { pace, hit, cost })
    }

    /// The one thing most worth changing, in words.
    pub fn coach(&self) -> Option<String> {
        let (balance, hidden) = (self.balance(), self.hidden());
        if let Some(b) = balance.filter(|b| b.pace == Pace::Slower) {
            return Some(format!(
                "Your quickest clicks hit {:.0}% of the time and your slowest {:.0}%, and each miss costs you {:.2} s. Click a touch later and you'll hit targets sooner.",
                b.hit[0] * 100.0, b.hit[1] * 100.0, b.cost / 1000.0
            ));
        }
        if let Some(h) = hidden.filter(|h| h.saved[h.most()] >= WORTH_IT) {
            let what = [
                "They start sooner. Move the moment you see the target.",
                "The first move is quicker. You have that speed already, so use it.",
                "They need less fixing. Send the first move all the way there.",
                "They click on arrival. Trust it and click when you land.",
            ][h.most()];
            return Some(format!("Your quick hits take {:.0} ms less than your others. {what}", h.others - h.quick));
        }
        balance.filter(|b| b.pace == Pace::Faster).map(|b| format!("Even your quickest clicks hit {:.0}% of the time. You can afford to go faster.", b.hit[0] * 100.0))
    }

    /// Adds a check and says how it went against the one to beat.
    pub fn checked(&mut self, c: Check) -> Option<Progress> {
        self.checks.push(c);
        if self.checks.len() > 200 {
            // Not the first two. They are what later ones are compared with.
            self.checks.remove(2);
        }
        self.progress()
    }

    /// The newest check against the second one ever. The first mostly teaches
    /// the test itself, so comparing with it would flatter everyone.
    pub fn progress(&self) -> Option<Progress> {
        (self.checks.len() >= 3).then(|| self.checks[self.checks.len() - 1].against(&self.checks[1]))
    }
}

/// Targets of each kind in an aim check.
pub const CHECK_EACH: usize = 12;
pub const CHECK_TRACK: f64 = 15.0;
/// Aim goes up and down from one day to the next by about this much, whatever
/// a single check says.
const DAY: f64 = 0.04;

/// One run of the aim check: the same distances, sizes and moving target
/// every time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Check {
    pub unix: u64,
    /// For small, medium and wide: the mean log of the time to hit, and the
    /// variance of that mean.
    pub ln: [(f64, f64); 3],
    /// Average seconds to hit.
    pub seconds: [f32; 3],
    /// Share of first clicks that hit.
    pub first: f32,
    /// Share of the time on the moving target.
    pub track: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Progress {
    /// Percent quicker. Below zero is slower.
    pub quicker: f64,
    /// How far off that may be.
    pub give: f64,
}

impl Progress {
    pub fn real(&self) -> bool {
        self.quicker.abs() > self.give
    }

    pub fn words(&self) -> String {
        let (q, g) = (self.quicker, self.give);
        if !self.real() {
            format!("No clear change yet: {:.0}% {}, and anything under {g:.0}% could be luck.", q.abs(), if q >= 0.0 { "quicker" } else { "slower" })
        } else if q > 0.0 {
            format!("You hit targets {q:.0}% quicker than when you started, give or take {g:.0}%.")
        } else {
            format!("You hit targets {:.0}% slower than when you started, give or take {g:.0}%. A tired hand or a new setup can do that.", -q)
        }
    }
}

impl Check {
    /// From the seconds each target took, for small, medium and wide.
    pub fn new(unix: u64, times: &[Vec<f64>; 3], first: f32, track: f32) -> Self {
        let ln = std::array::from_fn(|k| {
            let v: Vec<f64> = times[k].iter().map(|s| s.max(0.05).ln()).collect();
            let n = v.len().max(1) as f64;
            let m = v.iter().sum::<f64>() / n;
            (m, v.iter().map(|x| (x - m).powi(2)).sum::<f64>() / (n - 1.0).max(1.0) / n)
        });
        let seconds = std::array::from_fn(|k| (times[k].iter().sum::<f64>() / times[k].len().max(1) as f64) as f32);
        Self { unix, ln, seconds, first, track }
    }

    pub fn against(&self, old: &Check) -> Progress {
        let (mut diff, mut var) = (0.0, 2.0 * DAY * DAY);
        for (a, b) in self.ln.iter().zip(&old.ln) {
            diff += (b.0 - a.0) / 3.0;
            var += (a.1 + b.1) / 9.0;
        }
        Progress { quicker: (1.0 - (-diff).exp()) * 100.0, give: 2.0 * var.sqrt() * 100.0 }
    }
}

/// The distances of a check, near to far, in degrees.
pub fn check_distance(kind: usize, i: usize) -> f64 {
    let (near, far) = [(1.0, 3.0), (4.0, 14.0), (18.0, 42.0)][kind];
    near + (far - near) * (i as f64 + 0.5) / CHECK_EACH as f64
}

pub const CHECK_SIZE: [f64; 3] = [0.40, 0.75, 1.25];

#[cfg(test)]
mod tests {
    use super::*;

    struct Dice(u64);
    impl Dice {
        fn unit(&mut self) -> f32 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (self.0 >> 40) as f32 / (1u64 << 24) as f32
        }
        /// Around 1, by about this much.
        fn about(&mut self, spread: f32) -> f32 {
            let bell = (0..6).map(|_| self.unit()).sum::<f32>() - 3.0;
            (1.0 + bell * 1.4 * spread).max(0.1)
        }
    }

    /// Plays shots where each part varies by its own amount.
    fn player(seed: u64, spread: [f32; 4], hits: impl Fn(f32) -> f32) -> Potential {
        let (mut p, mut d) = (Potential::default(), Dice(seed));
        for i in 0..240 {
            let kind = (i % 3) as u8;
            let size = [0.6, 1.0, 1.5][kind as usize];
            let usual = [180.0, 150.0 * size, 120.0, 70.0];
            let parts = std::array::from_fn(|k| usual[k] * d.about(spread[k]));
            let t = Try { kind, parts, usual: usual.iter().sum(), hit: false, extra: 0.0 };
            let hit = d.unit() < hits(t.ms() / t.usual);
            p.add(Try { hit, extra: if hit { 0.0 } else { 350.0 * d.about(0.3) }, ..t });
        }
        p
    }

    #[test]
    fn it_finds_the_part_where_the_time_goes() {
        for seed in 1..=8 {
            for part in 0..4 {
                let mut spread = [0.06; 4];
                // The click takes little time, so it has to vary more to matter.
                spread[part] = [0.35, 0.4, 0.5, 0.9][part];
                let h = player(seed, spread, |_| 0.9).hidden().unwrap();
                assert_eq!(h.most(), part, "seed {seed}: {h:?}");
                assert!((h.saved.iter().sum::<f32>() - (h.others - h.quick)).abs() < 0.5);
            }
        }
        assert!(player(1, [0.1; 4], |_| 0.1).hidden().is_none());
    }

    #[test]
    fn it_says_slow_down_only_when_rushing_costs_time() {
        let (mut slower, mut faster) = (0, 0);
        for seed in 1..=10 {
            let wild = player(seed, [0.2; 4], |x| if x < 0.95 { 0.15 } else { 0.95 }).balance().unwrap();
            slower += u32::from(wild.pace == Pace::Slower);
            assert!(wild.hit[0] < wild.hit[1] && wild.pace != Pace::Faster);
            // Hardly ever misses, whatever the speed.
            let careful = player(seed, [0.25; 4], |_| 0.91).balance();
            faster += u32::from(careful.is_some_and(|b| b.pace == Pace::Faster));
            assert!(careful.is_none_or(|b| b.pace != Pace::Slower));
        }
        assert!(slower >= 9 && faster >= 5, "{slower} {faster}");
    }

    #[test]
    fn a_check_tells_luck_from_change() {
        let mut d = Dice(5);
        let mut run = |speed: f64| {
            let times = std::array::from_fn(|k| (0..CHECK_EACH).map(|_| [0.55, 0.7, 0.9][k] * f64::from(d.about(0.25)) * speed).collect());
            Check::new(1, &times, 0.8, 0.5)
        };
        let (mut same, mut better) = (0, 0);
        for _ in 0..200 {
            let old = run(1.0);
            same += u32::from(run(1.0).against(&old).real());
            better += u32::from({
                let p = run(0.75).against(&old);
                p.real() && p.quicker > 0.0
            });
        }
        // Nobody is told they changed when they didn't, and a real gain shows.
        assert!(same <= 10 && better >= 180, "{same} {better}");
    }

    #[test]
    fn the_first_check_is_not_the_one_to_beat() {
        let mut p = Potential::default();
        let c = |s: f64| Check::new(1, &std::array::from_fn(|_| vec![s; CHECK_EACH]), 0.8, 0.5);
        assert!(p.checked(c(2.0)).is_none());
        assert!(p.checked(c(1.0)).is_none());
        let now = p.checked(c(1.0)).unwrap();
        assert!(!now.real() && now.quicker.abs() < 1e-9);
        assert!(p.checked(c(0.7)).unwrap().real());
    }
}

//! Skill levels, and what your best shots have in common.

use crate::learn::{self, Source, Stroke};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

pub const SKILLS: [&str; 4] = ["Small moves", "Medium moves", "Fast flicks", "Tracking"];
/// Score needed for each level.
pub const LEVELS: [f32; 8] = [0.0, 0.2, 0.3, 0.4, 0.5, 0.6, 0.68, 0.76];
const WINDOW: usize = 50;

/// One skill, scored on the last 50 tries. For aiming, a try counts when it
/// lands within 10% of the distance. For tracking it is time on target.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Skill {
    recent: VecDeque<f32>,
    pub tries: u64,
    pub start: Option<f32>,
    pub best: f32,
    pub level: usize,
}

impl Skill {
    /// Adds a try. Returns the new level if this one unlocked it.
    pub fn add(&mut self, score: f32, needed: usize) -> Option<usize> {
        self.tries += 1;
        self.recent.push_back(score);
        if self.recent.len() > WINDOW {
            self.recent.pop_front();
        }
        if self.recent.len() < needed {
            return None;
        }
        let now = self.mean();
        self.start.get_or_insert(now);
        self.best = self.best.max(now);
        let level = LEVELS.iter().rposition(|l| now >= *l).unwrap_or(0);
        (level > self.level).then(|| {
            self.level = level;
            level
        })
    }
    fn mean(&self) -> f32 {
        self.recent.iter().sum::<f32>() / self.recent.len().max(1) as f32
    }
    pub fn now(&self) -> Option<f32> {
        self.start.map(|_| self.mean())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Shot {
    pub source: Source,
    /// Time against the usual for that distance. Below 1 is quicker.
    pub pace: f32,
    pub ms: f32,
    pub strokes: u8,
    /// Share of the distance the first stroke covered.
    pub first: f32,
    /// Top speed against distance, so near and far shots compare.
    pub drive: f32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Skills {
    pub list: [Skill; 4],
    shots: VecDeque<Shot>,
    /// Target size in practice, moved up and down to stay at the edge of what
    /// this person can hit.
    pub size: Option<f32>,
}

/// How long a shot of this length usually takes, in milliseconds.
pub fn usual_ms(far: f64) -> f64 {
    100.0 + 90.0 * (1.0 + far / 12.0).log2()
}

/// What the next round should bring out. Picked from what this person's best
/// shots do that their others don't.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drill {
    /// Their best shots start faster: they have speed they don't use.
    Speed,
    /// Their best shots need fewer fixes: one clean move.
    Control,
    /// Their best shots begin sooner.
    Start,
    /// They land and then wait to click.
    Trust,
    Mixed,
}

impl Drill {
    pub fn about(self) -> (&'static str, &'static str) {
        match self {
            Drill::Speed => ("Beat the ring", "Your best shots start faster than the rest. Hit before the ring closes."),
            Drill::Control => ("One clean move", "Your best shots need fewer fixes. Land it in one move and don't rush."),
            Drill::Start => ("Go on sight", "Your quick shots start sooner. Move the moment a target shows up. Extra points when you do."),
            Drill::Trust => ("Click when you land", "You get there and then wait. Click as soon as you're on it. Extra points when you do."),
            Drill::Mixed => ("Click the yellow targets", "Aim the way you normally do, then follow the moving one."),
        }
    }
}

pub struct BestShots {
    pub count: usize,
    pub of: usize,
    pub notes: Vec<String>,
}

impl Skills {
    pub fn shot(&mut self, chain: &[Stroke], source: Source) {
        let (Some(a), Some(z)) = (chain.first(), chain.last()) else { return };
        let far = learn::len(chain.iter().fold([0.0; 2], |t, s| [t[0] + s.out[0], t[1] + s.out[1]]));
        let ms = z.at + z.ms - a.at;
        if far < 20.0 || !(40.0..3000.0).contains(&ms) {
            return;
        }
        self.shots.push_back(Shot {
            source,
            pace: (ms / usual_ms(far)) as f32,
            ms: ms as f32,
            strokes: chain.len().min(255) as u8,
            first: (learn::len(a.out) / far) as f32,
            drive: (a.peak / learn::len(a.raw).max(1.0).powf(0.7)) as f32,
        });
        if self.shots.len() > 500 {
            self.shots.pop_front();
        }
    }

    /// Compares the quickest tenth of shots with the rest.
    pub fn best_shots(&self) -> Option<BestShots> {
        if self.shots.len() < 60 {
            return None;
        }
        let mut v: Vec<&Shot> = self.shots.iter().collect();
        v.sort_by(|a, b| a.pace.total_cmp(&b.pace));
        let n = v.len() / 10;
        let (best, rest) = v.split_at(n);
        let avg = |s: &[&Shot], f: fn(&Shot) -> f32| s.iter().map(|x| f(x)).sum::<f32>() / s.len() as f32;
        let mut notes = vec![format!(
            "They take {:.0} ms. Your others take {:.0} ms.",
            avg(best, |s| s.ms),
            avg(rest, |s| s.ms)
        )];
        let (b, r) = (avg(best, |s| s.strokes as f32), avg(rest, |s| s.strokes as f32));
        if r - b > 0.3 {
            notes.push(format!("You settle in {b:.1} strokes, not {r:.1}. Trust the first move and fix less."));
        }
        let (b, r) = (avg(best, |s| s.first.min(2.0)), avg(rest, |s| s.first.min(2.0)));
        if b - r > 0.06 {
            notes.push(format!("Your first move covers {:.0}% of the way, up from {:.0}%. Commit to the full distance.", b * 100.0, r * 100.0));
        } else if r - b > 0.06 {
            notes.push(format!("Your first move covers {:.0}%, down from {:.0}%. Ease off a little at the end.", b * 100.0, r * 100.0));
        }
        let up = avg(best, |s| s.drive) / avg(rest, |s| s.drive).max(1e-6) - 1.0;
        if up > 0.08 {
            notes.push(format!("Your hand peaks {:.0}% faster for the same distance. You have that speed already.", up * 100.0));
        } else if up < -0.08 {
            notes.push(format!("Your hand peaks {:.0}% slower for the same distance. Calm beats rushed for you.", -up * 100.0));
        }
        if notes.len() == 1 {
            notes.push("They look much like your other shots, so your form is steady.".into());
        }
        Some(BestShots { count: n, of: self.shots.len(), notes })
    }

    /// Practice shots only: there every target was known and every one was hit.
    pub fn drill(&self) -> Drill {
        let mut v: Vec<&Shot> = self.shots.iter().filter(|s| s.source == Source::Practice).collect();
        if v.len() < 60 {
            return Drill::Mixed;
        }
        v.sort_by(|a, b| a.pace.total_cmp(&b.pace));
        let (best, rest) = v.split_at(v.len() / 5);
        let avg = |s: &[&Shot], f: fn(&Shot) -> f32| s.iter().map(|x| f(x)).sum::<f32>() / s.len() as f32;
        // Compared with how much each usually differs, so the bigger gap wins.
        let fixes = (avg(rest, |s| f32::from(s.strokes)) - avg(best, |s| f32::from(s.strokes))) / 0.5;
        let speed = (avg(best, |s| s.drive) / avg(rest, |s| s.drive).max(1e-6) - 1.0) / 0.12;
        if fixes.max(speed) < 1.0 {
            Drill::Mixed
        } else if speed > fixes {
            Drill::Speed
        } else {
            Drill::Control
        }
    }

    /// The skill with the most room to grow, once all have been measured.
    pub fn weakest(&self) -> Option<usize> {
        let scores: Vec<f32> = self.list.iter().filter_map(Skill::now).collect();
        (scores.len() == 4).then(|| {
            (0..4).min_by(|a, b| scores[*a].total_cmp(&scores[*b])).unwrap_or(0)
        })
    }

    /// Nudges target size so about three in four shots hit.
    pub fn resize(&mut self, hit: bool) {
        let s = self.size.unwrap_or(1.0) * if hit { 0.97 } else { 1.095 };
        self.size = Some(s.clamp(0.35, 1.8));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_unlock_once_and_stay() {
        let mut s = Skill::default();
        let ups: Vec<usize> = (0..200).filter_map(|i| s.add(if i % 2 == 0 { 1.0 } else { 0.0 }, 20)).collect();
        assert_eq!(ups, [4]); // half the tries land: 0.5, short of 0.6
        for _ in 0..50 {
            assert_eq!(s.add(0.0, 20), None);
        }
        assert_eq!((s.level, s.now()), (4, Some(0.0)));
    }

    #[test]
    fn target_size_settles_where_three_in_four_hit() {
        let mut k = Skills::default();
        // This player hits three in four at size 0.8.
        let mut seed = 1u64;
        let mut sum = 0.0;
        for i in 0..4000 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let roll = (seed >> 40) as f32 / (1 << 24) as f32;
            let size = k.size.unwrap_or(1.0);
            k.resize(roll < (0.75 + (size - 0.8)).clamp(0.0, 1.0));
            if i >= 1000 {
                sum += size / 3000.0;
            }
        }
        assert!((sum - 0.8).abs() < 0.06, "{sum}");
    }
}

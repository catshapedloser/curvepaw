//! Points, personal bests and daily practice. Points come only from things that
//! were measured, so more of them means better aim and not more clicking.

use serde::{Deserialize, Serialize};

/// Most of a day's gains come in the first 50 minutes or so (Listman et al.,
/// 2021, 7,174 Aim Lab players).
pub const ENOUGH_MINUTES: f64 = 50.0;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Rewards {
    pub points: u64,
    pub rounds: u32,
    pub best_round: u64,
    pub best_streak: u32,
    /// Seconds without leaving a moving target.
    pub best_hold: f32,
    /// Quickest average time to hit over a full round, in seconds.
    pub best_pace: f32,
    pub clean: u32,
    /// Shots seen on screen in games.
    pub game_hits: u32,
    pub game_misses: u32,
    /// Days practiced in a row, and the last one, counted from 1970.
    pub days: u32,
    last_day: u64,
    seconds_today: f64,
    rounds_today: u32,
}

/// What made a hit good.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Grade {
    /// Landed in one move, with nothing to fix.
    pub clean: bool,
    /// Quicker than this person's usual for the distance.
    pub quick: bool,
}

impl Grade {
    pub fn word(self) -> Option<&'static str> {
        match (self.clean, self.quick) {
            (true, true) => Some("Perfect"),
            (true, false) => Some("One move"),
            (false, true) => Some("Quick"),
            _ => None,
        }
    }
    /// Ten for the hit, more for how it was done, up to double for a streak.
    pub fn points(self, streak: u32) -> u64 {
        let base = 10 + 5 * u64::from(self.clean) + 5 * u64::from(self.quick);
        base * u64::from(10 + streak.min(10)) / 10
    }
}

pub struct Round {
    pub points: u64,
    pub streak: u32,
    pub hold: f32,
    /// Average seconds to hit, if enough targets were hit to count.
    pub pace: Option<f32>,
    pub seconds: f64,
}

impl Rewards {
    /// Adds a finished round and says which personal bests it broke.
    pub fn finish(&mut self, r: &Round, today: u64) -> Vec<String> {
        self.new_day(today);
        self.seconds_today += r.seconds;
        self.rounds_today += 1;
        self.rounds += 1;
        self.points += r.points;
        let first = self.rounds == 1;
        let mut news = vec![];
        if r.points > self.best_round {
            if !first {
                news.push(format!("New best round: {} points", r.points));
            }
            self.best_round = r.points;
        }
        if r.streak > self.best_streak {
            if !first && r.streak >= 5 {
                news.push(format!("New best streak: {} in a row", r.streak));
            }
            self.best_streak = r.streak;
        }
        if r.hold > self.best_hold {
            if !first && r.hold >= 1.0 {
                news.push(format!("Longest hold on a moving target: {:.1} s", r.hold));
            }
            self.best_hold = r.hold;
        }
        if let Some(p) = r.pace
            && (self.best_pace == 0.0 || p < self.best_pace)
        {
            if self.best_pace > 0.0 {
                news.push(format!("Your quickest round yet: {p:.2} s a target"));
            }
            self.best_pace = p;
        }
        news
    }

    /// Time in an aim check. It earns nothing, but the hand worked.
    pub fn spent(&mut self, seconds: f64, today: u64) {
        self.new_day(today);
        self.seconds_today += seconds;
        self.rounds_today += 1;
    }

    fn new_day(&mut self, today: u64) {
        if today != self.last_day {
            self.days = if today == self.last_day + 1 { self.days + 1 } else { 1 };
            (self.last_day, self.seconds_today, self.rounds_today) = (today, 0.0, 0);
        }
    }

    /// The first round of a day is a warm-up.
    pub fn warm_up(&self, today: u64) -> bool {
        self.last_day != today || self.rounds_today == 0
    }

    pub fn minutes_today(&self, today: u64) -> f64 {
        if self.last_day == today { self.seconds_today / 60.0 } else { 0.0 }
    }

    pub fn game_shot(&mut self, hit: bool) {
        if hit { self.game_hits += 1 } else { self.game_misses += 1 }
    }
}

pub fn today() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() / 86400)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bests_days_and_warm_ups() {
        let mut r = Rewards::default();
        let round = |points, streak, pace| Round { points, streak, hold: 1.5, pace: Some(pace), seconds: 60.0 };
        assert!(r.warm_up(100));
        assert!(r.finish(&round(200, 6, 0.8), 100).is_empty()); // nothing to beat yet
        assert!(!r.warm_up(100));
        assert_eq!(r.finish(&round(260, 9, 0.7), 100).len(), 3);
        assert!(r.finish(&round(100, 2, 0.9), 101).is_empty());
        assert_eq!((r.days, r.points, r.minutes_today(101)), (2, 560, 1.0));
        r.finish(&round(1, 0, 2.0), 105);
        assert_eq!(r.days, 1);
    }

    #[test]
    fn better_shots_earn_more() {
        let plain = Grade::default().points(0);
        let best = Grade { clean: true, quick: true }.points(10);
        assert_eq!((plain, best), (10, 40));
        assert_eq!(Grade { clean: true, quick: true }.points(500), best);
    }
}

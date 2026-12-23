//! The sensitivity curve: the points you drag, how they turn into a line, and
//! the table the mouse driver reads.

use serde::{Deserialize, Serialize};

pub const MIN_SENS: f64 = 0.05;
pub const MAX_SENS: f64 = 8.0;
pub const MAX_SPEED: f64 = 400.0;
/// Most points the driver accepts in one table.
pub const MAX_TABLE: usize = 257;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    /// The line passes through this point.
    Anchor,
    /// The line bends toward this point without touching it.
    Bend,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Point {
    /// Hand speed, in mouse dots per millisecond.
    pub x: f64,
    /// Sensitivity multiplier at that speed.
    pub y: f64,
    pub kind: Kind,
}

impl Point {
    pub const fn anchor(x: f64, y: f64) -> Self {
        Self { x, y, kind: Kind::Anchor }
    }
    pub const fn bend(x: f64, y: f64) -> Self {
        Self { x, y, kind: Kind::Bend }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Curve {
    points: Vec<Point>,
}

impl Default for Curve {
    fn default() -> Self {
        Preset::SlowThenFast.curve()
    }
}

impl Curve {
    pub fn new(points: Vec<Point>) -> Self {
        let mut c = Self { points };
        c.tidy();
        c
    }

    pub fn flat(y: f64) -> Self {
        Self::new(vec![Point::anchor(0.0, y), Point::anchor(60.0, y)])
    }

    pub fn points(&self) -> &[Point] {
        &self.points
    }

    /// Puts the points back into a shape that always gives one sensitivity per
    /// speed: sorted, finite, in range, starting at zero speed, ending on an
    /// anchor, and never more than two bends in a row.
    fn tidy(&mut self) {
        self.points.retain(|p| p.x.is_finite() && p.y.is_finite());
        for p in &mut self.points {
            p.x = p.x.clamp(0.0, MAX_SPEED);
            p.y = p.y.clamp(MIN_SENS, MAX_SENS);
        }
        self.points.sort_by(|a, b| a.x.total_cmp(&b.x));
        // No hand-made file needs more, and the driver's table has limited room.
        if self.points.len() > 24 {
            let last = self.points[self.points.len() - 1];
            self.points.truncate(23);
            self.points.push(last);
        }
        match self.points.len() {
            0 => self.points = vec![Point::anchor(0.0, 1.0), Point::anchor(60.0, 1.0)],
            1 => {
                let y = self.points[0].y;
                self.points = vec![Point::anchor(0.0, y), Point::anchor(60.0, y)];
            }
            _ => {}
        }
        self.points[0].x = 0.0;
        self.points[0].kind = Kind::Anchor;
        let last = self.points.len() - 1;
        self.points[last].kind = Kind::Anchor;
        let mut run = 0;
        for p in &mut self.points {
            if p.kind == Kind::Bend {
                run += 1;
                if run > 2 {
                    p.kind = Kind::Anchor;
                    run = 0;
                }
            } else {
                run = 0;
            }
        }
    }

    /// Moves one point, keeping it between its neighbours.
    pub fn move_point(&mut self, i: usize, x: f64, y: f64) {
        if i >= self.points.len() || !x.is_finite() || !y.is_finite() {
            return;
        }
        let lo = if i == 0 { 0.0 } else { self.points[i - 1].x + 0.05 };
        let hi = if i == 0 {
            0.0
        } else if i + 1 < self.points.len() {
            (self.points[i + 1].x - 0.05).max(lo)
        } else {
            MAX_SPEED.max(lo)
        };
        self.points[i].x = x.clamp(lo, hi);
        self.points[i].y = y.clamp(MIN_SENS, MAX_SENS);
    }

    pub fn add_point(&mut self, x: f64, y: f64) {
        if self.points.len() < 24 {
            self.points.push(Point::anchor(x.max(0.05), y));
            self.tidy();
        }
    }

    /// The first and last points always stay.
    pub fn can_remove(&self, i: usize) -> bool {
        i > 0 && i + 1 < self.points.len()
    }

    pub fn remove_point(&mut self, i: usize) {
        if self.can_remove(i) {
            self.points.remove(i);
            self.tidy();
        }
    }

    pub fn toggle_kind(&mut self, i: usize) {
        if self.can_remove(i) {
            let p = &mut self.points[i];
            p.kind = if p.kind == Kind::Anchor { Kind::Bend } else { Kind::Anchor };
            self.tidy();
        }
    }

    /// Sensitivity at a hand speed.
    pub fn eval(&self, x: f64) -> f64 {
        let x = if x.is_finite() { x.max(0.0) } else { 0.0 };
        let p = &self.points;
        let last = p[p.len() - 1];
        if x >= last.x {
            return last.y;
        }
        let mut a = 0;
        while a + 1 < p.len() {
            let mut b = a + 1;
            while p[b].kind == Kind::Bend {
                b += 1;
            }
            if x <= p[b].x {
                return eval_segment(&p[a..=b], x);
            }
            a = b;
        }
        last.y
    }

    /// Multiplies the curve by `gain(speed)` at each point.
    pub fn scaled(&self, gain: impl Fn(f64) -> f64) -> Self {
        let mut out = self.clone();
        for p in &mut out.points {
            p.y = (p.y * gain(p.x)).clamp(MIN_SENS, MAX_SENS);
        }
        out
    }

    /// Moves the points (heights only) so the line comes as close as it can to
    /// `target`, given as (speed, sensitivity, how much it matters). Working
    /// from the line and not the points matters because a bend point moves the
    /// line by less than it moves itself.
    pub fn fitted(&self, target: &[(f64, f64, f64)]) -> Self {
        let n = self.points.len();
        // Height on the line is a weighted sum of point heights, and the
        // weights depend only on speed, so this is plain least squares.
        let mut unit = self.clone();
        let mut a = vec![vec![0.0; n + 1]; n];
        for &(x, y, weight) in target {
            let basis: Vec<f64> = (0..n)
                .map(|i| {
                    for (j, p) in unit.points.iter_mut().enumerate() {
                        p.y = f64::from(i == j);
                    }
                    unit.eval(x)
                })
                .collect();
            let w = weight / (y * y);
            for i in 0..n {
                for j in 0..n {
                    a[i][j] += w * basis[i] * basis[j];
                }
                a[i][n] += w * basis[i] * y;
            }
        }
        // A light pull toward where each point is now keeps points that barely
        // affect the line from wandering.
        for (i, p) in self.points.iter().enumerate() {
            let w = 0.02 / (p.y * p.y);
            a[i][i] += w;
            a[i][n] += w * p.y;
        }
        for c in 0..n {
            let best = (c..n).max_by(|&i, &j| a[i][c].abs().total_cmp(&a[j][c].abs())).unwrap_or(c);
            a.swap(c, best);
            let pivot = a[c].clone();
            for (r, row) in a.iter_mut().enumerate() {
                if r != c {
                    let f = row[c] / pivot[c];
                    row.iter_mut().zip(&pivot).for_each(|(v, p)| *v -= f * p);
                }
            }
        }
        let mut out = self.clone();
        for (i, p) in out.points.iter_mut().enumerate() {
            p.y = (a[i][n] / a[i][i]).clamp(MIN_SENS, MAX_SENS);
        }
        out
    }

    /// Slides the ramp to higher (`by` > 1) or lower hand speeds. The first and
    /// last points stay.
    pub fn ramp_moved(&self, by: f64) -> Self {
        let mut out = self.clone();
        let n = out.points.len();
        for i in 1..n - 1 {
            out.points[i].x = (out.points[i].x * by).min(self.points[n - 1].x - 0.05 * (n - i) as f64);
        }
        out.tidy();
        out
    }

    /// Keeps every point within `reach` (a log ratio) of the same point on
    /// `home`. Curves with different points are left alone.
    pub fn kept_near(&self, home: &Curve, reach: f64) -> Self {
        let mut out = self.clone();
        if out.points.len() == home.points.len() {
            for (p, h) in out.points.iter_mut().zip(&home.points) {
                p.y = p.y.clamp(h.y * (-reach).exp(), h.y * reach.exp());
            }
        }
        out
    }

    /// The table the driver interpolates. It holds (speed, speed * sensitivity)
    /// pairs, so a straight line between two entries is exact for a flat curve
    /// and the hand-off at each entry is smooth.
    pub fn driver_table(&self) -> Vec<(f32, f32)> {
        let end = self.points[self.points.len() - 1].x.max(1.0);
        let mut xs: Vec<f64> = self.points.iter().map(|p| p.x).filter(|x| *x > 0.02).collect();
        // Half the entries spaced by ratio (fine detail at slow speeds), the
        // rest spaced evenly (detail across the fast part).
        let room = MAX_TABLE.saturating_sub(xs.len() + 1).max(8);
        let by_ratio = room / 2;
        let even = room - by_ratio;
        let ratio = (end / 0.02_f64).ln();
        for i in 0..by_ratio {
            xs.push(0.02 * (ratio * i as f64 / (by_ratio - 1) as f64).exp());
        }
        for i in 0..even {
            xs.push(end * (i + 1) as f64 / (even + 1) as f64);
        }
        xs.sort_by(f64::total_cmp);
        xs.dedup_by(|b, a| *b - *a < 1e-3);
        // Past the last point the driver extends the final line, which would
        // drift off a flat top unless the last two entries agree.
        xs.push(MAX_SPEED.max(end) * 4.0);
        let mut out: Vec<(f32, f32)> =
            xs.iter().map(|&x| (x as f32, (x * self.eval(x)) as f32)).collect();
        out.dedup_by(|b, a| b.0 <= a.0);
        out
    }
}

/// `pts` is an anchor, zero to two bends, and an anchor, sorted by speed, so
/// speed only ever rises along the line and there is one match. Newton's method
/// finds it in a few steps, and halving takes over wherever that would jump out.
fn eval_segment(pts: &[Point], x: f64) -> f64 {
    let (a, d) = (pts[0], pts[pts.len() - 1]);
    if d.x - a.x < 1e-9 {
        return d.y;
    }
    if pts.len() == 2 {
        return a.y + (d.y - a.y) * (x - a.x) / (d.x - a.x);
    }
    let at = |t: f64, f: fn(&Point) -> f64| -> f64 {
        let u = 1.0 - t;
        if pts.len() == 3 {
            u * u * f(&a) + 2.0 * u * t * f(&pts[1]) + t * t * f(&d)
        } else {
            u * u * u * f(&a)
                + 3.0 * u * u * t * f(&pts[1])
                + 3.0 * u * t * t * f(&pts[2])
                + t * t * t * f(&d)
        }
    };
    let rise = |t: f64| -> f64 {
        let u = 1.0 - t;
        if pts.len() == 3 {
            2.0 * (u * (pts[1].x - a.x) + t * (d.x - pts[1].x))
        } else {
            3.0 * (u * u * (pts[1].x - a.x) + 2.0 * u * t * (pts[2].x - pts[1].x) + t * t * (d.x - pts[2].x))
        }
    };
    let (mut lo, mut hi) = (0.0, 1.0);
    let mut t = (x - a.x) / (d.x - a.x);
    for _ in 0..50 {
        let off = at(t, |p| p.x) - x;
        if off.abs() < 1e-10 {
            break;
        }
        if off < 0.0 { lo = t } else { hi = t }
        let next = t - off / rise(t);
        t = if next > lo && next < hi { next } else { 0.5 * (lo + hi) };
    }
    at(t, |p| p.y)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Preset {
    SlowThenFast,
    GentleRamp,
    EarlyBoost,
    Flat,
    SlowWhenFast,
}

impl Preset {
    pub const ALL: [Preset; 5] = [
        Preset::SlowThenFast,
        Preset::GentleRamp,
        Preset::EarlyBoost,
        Preset::Flat,
        Preset::SlowWhenFast,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Preset::SlowThenFast => "Slow, then fast",
            Preset::GentleRamp => "Gentle ramp",
            Preset::EarlyBoost => "Early boost",
            Preset::Flat => "Flat",
            Preset::SlowWhenFast => "Calm flicks",
        }
    }

    pub fn about(self) -> &'static str {
        match self {
            Preset::SlowThenFast => "Steady for small moves, quick for turns. Your Custom Curve shape.",
            Preset::GentleRamp => "Speeds up little by little the faster you move.",
            Preset::EarlyBoost => "Picks up right away, then levels off.",
            Preset::Flat => "The same at every speed. No acceleration.",
            Preset::SlowWhenFast => "Quick for small moves, held back on big swings.",
        }
    }

    pub fn curve(self) -> Curve {
        use Point as P;
        Curve::new(match self {
            Preset::SlowThenFast => vec![
                P::anchor(0.0, 0.505),
                P::bend(9.0, 0.585),
                P::bend(11.5, 0.80),
                P::anchor(14.2, 1.025),
                P::anchor(17.4, 1.505),
                P::anchor(40.2, 1.51),
                P::anchor(58.8, 1.51),
                P::anchor(62.7, 1.51),
            ],
            Preset::GentleRamp => vec![
                P::anchor(0.0, 0.75),
                P::bend(12.0, 0.80),
                P::bend(24.0, 1.25),
                P::anchor(42.0, 1.35),
                P::anchor(62.7, 1.35),
            ],
            Preset::EarlyBoost => vec![
                P::anchor(0.0, 0.60),
                P::bend(3.0, 1.10),
                P::anchor(12.0, 1.20),
                P::anchor(62.7, 1.25),
            ],
            Preset::Flat => vec![P::anchor(0.0, 1.0), P::anchor(30.0, 1.0), P::anchor(62.7, 1.0)],
            Preset::SlowWhenFast => vec![
                P::anchor(0.0, 1.10),
                P::bend(10.0, 1.08),
                P::bend(18.0, 0.82),
                P::anchor(32.0, 0.80),
                P::anchor(62.7, 0.80),
            ],
        })
    }

    /// The same shape, stretched so slow aim and fast turns land on the numbers
    /// the person picked.
    pub fn shaped(self, slow: f64, fast: f64) -> Curve {
        let base = self.curve();
        let (s0, s1) = (base.eval(0.0), base.eval(1e3));
        if (s1 - s0).abs() < 1e-6 {
            let mut c = base;
            let n = c.points.len();
            for (i, p) in c.points.iter_mut().enumerate() {
                p.y = slow + (fast - slow) * i as f64 / (n - 1) as f64;
            }
            return Curve::new(c.points);
        }
        let mut c = base;
        for p in &mut c.points {
            p.y = slow + (p.y - s0) / (s1 - s0) * (fast - slow);
        }
        Curve::new(c.points)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_screenshot() {
        let c = Curve::default();
        assert!((c.eval(0.0) - 0.505).abs() < 1e-6);
        assert!((c.eval(14.2) - 1.025).abs() < 1e-6);
        assert!((c.eval(17.4) - 1.505).abs() < 1e-6);
        assert!((c.eval(500.0) - 1.51).abs() < 1e-6);
        // The line runs close to the second bend, as it does in the picture.
        assert!((c.eval(11.5) - 0.80).abs() < 0.05);
    }

    #[test]
    fn rough_input_still_gives_a_usable_curve() {
        for pts in [
            vec![],
            vec![Point::bend(5.0, 1.0)],
            vec![Point::bend(9.0, f64::NAN), Point::bend(3.0, 99.0), Point::bend(3.0, -4.0)],
            vec![Point::bend(1.0, 1.0); 9],
        ] {
            let c = Curve::new(pts);
            for i in 0..2000 {
                let y = c.eval(i as f64 * 0.1);
                assert!(y.is_finite() && (MIN_SENS..=MAX_SENS).contains(&y));
            }
            check_table(&c);
        }
    }

    fn check_table(c: &Curve) {
        let t = c.driver_table();
        assert!(t.len() >= 2 && t.len() <= MAX_TABLE, "{} entries", t.len());
        assert!(t.windows(2).all(|w| w[0].0 < w[1].0), "speeds must rise");
        assert!(t.iter().all(|p| p.0 > 0.0 && p.1 > 0.0 && p.1.is_finite()));
    }

    #[test]
    fn driver_tables_are_valid_for_every_preset() {
        for p in Preset::ALL {
            check_table(&p.curve());
            check_table(&p.shaped(0.4, 2.0));
            assert!((p.shaped(0.4, 2.0).eval(0.0) - 0.4).abs() < 1e-9);
            assert!((p.shaped(0.4, 2.0).eval(1e3) - 2.0).abs() < 1e-9);
        }
    }

    #[test]
    fn the_quick_way_finds_the_same_line() {
        // The slow, certain way: 60 halvings.
        let slow = |c: &Curve, x: f64| {
            let p = c.points();
            let (mut a, mut b);
            let mut i = 0;
            loop {
                a = i;
                b = a + 1;
                while p[b].kind == Kind::Bend {
                    b += 1;
                }
                if x <= p[b].x {
                    break;
                }
                i = b;
            }
            let (mut lo, mut hi) = (0.0, 1.0);
            let at = |t: f64, y: bool| {
                let mut v: Vec<f64> = p[a..=b].iter().map(|q| if y { q.y } else { q.x }).collect();
                while v.len() > 1 {
                    v = v.windows(2).map(|w| w[0] + (w[1] - w[0]) * t).collect();
                }
                v[0]
            };
            for _ in 0..60 {
                let mid = 0.5 * (lo + hi);
                if at(mid, false) < x { lo = mid } else { hi = mid }
            }
            at(0.5 * (lo + hi), true)
        };
        let mut odd = vec![Curve::new(vec![Point::anchor(0.0, 0.5), Point::bend(0.0, 2.0), Point::bend(0.0, 0.3), Point::anchor(30.0, 1.0)])];
        odd.push(Curve::new(vec![Point::anchor(0.0, 0.5), Point::bend(30.0, 2.0), Point::bend(30.0, 0.3), Point::anchor(30.0, 1.0)]));
        odd.extend(Preset::ALL.map(Preset::curve));
        for c in odd {
            let end = c.points()[c.points().len() - 1].x;
            for i in 1..4000 {
                let x = end * f64::from(i) / 4000.0;
                assert!((c.eval(x) - slow(&c, x)).abs() < 1e-4, "{x}: {} {}", c.eval(x), slow(&c, x));
            }
        }
    }

    #[test]
    fn dragging_never_crosses_a_neighbour() {
        let mut c = Curve::default();
        c.move_point(3, 500.0, 2.0);
        assert!(c.points().windows(2).all(|w| w[0].x <= w[1].x));
        c.move_point(0, 40.0, 0.7);
        assert_eq!(c.points()[0].x, 0.0);
    }
}

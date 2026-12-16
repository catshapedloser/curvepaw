//! Measures pictures: how far the view turned between two of them, what was
//! being shot at, and whether a hit marker showed. Used live and on clips.

/// Part of the picture that is mostly world: between the score bar on top and
/// the hands and weapon below. Left, top, right, bottom.
pub const CROP: [f64; 4] = [0.08, 0.14, 0.92, 0.60];

/// Fourier transform along columns. Working on whole rows at a time lets the
/// processor do many columns at once.
struct Plan {
    n: usize,
    order: Vec<usize>,
    turn: Vec<(f32, f32)>,
}

impl Plan {
    fn new(n: usize) -> Self {
        assert!(n.is_power_of_two() && n > 1);
        let bits = n.trailing_zeros();
        Self {
            n,
            order: (0..n).map(|i| i.reverse_bits() >> (usize::BITS - bits)).collect(),
            turn: (0..n / 2)
                .map(|k| {
                    let a = -std::f32::consts::TAU * k as f32 / n as f32;
                    (a.cos(), a.sin())
                })
                .collect(),
        }
    }

    fn run(&self, re: &mut [f32], im: &mut [f32], width: usize, back: bool) {
        for i in 0..self.n {
            let j = self.order[i];
            if i < j {
                for part in [&mut *re, &mut *im] {
                    let (a, b) = part.split_at_mut(j * width);
                    a[i * width..(i + 1) * width].swap_with_slice(&mut b[..width]);
                }
            }
        }
        let mut size = 2;
        while size <= self.n {
            let half = size / 2;
            for block in (0..self.n).step_by(size) {
                for k in 0..half {
                    let (c, s) = self.turn[k * (self.n / size)];
                    let s = if back { -s } else { s };
                    let (x, y) = ((block + k) * width, (block + k + half) * width);
                    let (ra, rb) = re.split_at_mut(y);
                    let (ia, ib) = im.split_at_mut(y);
                    let (ra, ia) = (&mut ra[x..x + width], &mut ia[x..x + width]);
                    let (rb, ib) = (&mut rb[..width], &mut ib[..width]);
                    for i in 0..width {
                        let (vr, vi) = (rb[i] * c - ib[i] * s, rb[i] * s + ib[i] * c);
                        (rb[i], ib[i]) = (ra[i] - vr, ia[i] - vi);
                        (ra[i], ia[i]) = (ra[i] + vr, ia[i] + vi);
                    }
                }
            }
            size *= 2;
        }
    }
}

fn flip(from: &[f32], w: usize, to: &mut [f32]) {
    let h = from.len() / w;
    // In small tiles, so both sides stay in the processor's cache.
    for y0 in (0..h).step_by(16) {
        for x0 in (0..w).step_by(16) {
            for y in y0..(y0 + 16).min(h) {
                for x in x0..(x0 + 16).min(w) {
                    to[x * h + y] = from[y * w + x];
                }
            }
        }
    }
}

/// Shift as a share of picture width and height, and how clear the match was.
#[derive(Clone, Copy, Debug)]
pub struct Shift {
    pub x: f64,
    pub y: f64,
    pub clear: f64,
}

#[derive(Clone, Copy, Debug)]
pub enum Seen {
    First,
    /// The same picture again, as happens when a 30 fps clip is saved at 60.
    Repeat,
    /// Nothing to go by: black, a plain menu, a loading screen.
    Blank,
    Moved(Shift),
}

/// Finds how far the picture shifted between frames.
pub struct Matcher {
    w: usize,
    h: usize,
    across: Plan,
    down: Plan,
    window: Vec<f32>,
    keep: Vec<f32>,
    total: f32,
    small: Vec<f32>,
    last_small: Vec<f32>,
    last: [Vec<f32>; 2],
    now: [Vec<f32>; 2],
    spare: [Vec<f32>; 2],
    have: bool,
}

impl Matcher {
    /// `w` and `h` are the working size, both powers of two.
    pub fn new(w: usize, h: usize) -> Self {
        let hann = |i: usize, n: usize| 0.5 - 0.5 * (std::f32::consts::TAU * (i as f32 + 0.5) / n as f32).cos();
        let mut window = vec![0.0; w * h];
        let mut keep = vec![0.0; w * h];
        for y in 0..h {
            for x in 0..w {
                window[y * w + x] = hann(x, w) * hann(y, h);
                // Keep middle detail. Flat light and pixel noise both mislead.
                let fx = x.min(w - x) as f32 / w as f32;
                let fy = y.min(h - y) as f32 / h as f32;
                let f = (fx * fx + fy * fy).sqrt();
                keep[x * h + y] = if f < 2.05 / w as f32 { 0.0 } else { (-(f / 0.22).powi(2)).exp() };
            }
        }
        let blank = || vec![0.0; w * h];
        let two = || [blank(), blank()];
        Self {
            w,
            h,
            across: Plan::new(w),
            down: Plan::new(h),
            total: keep.iter().sum(),
            window,
            keep,
            small: blank(),
            last_small: blank(),
            last: two(),
            now: two(),
            spare: two(),
            have: false,
        }
    }

    pub fn forget(&mut self) {
        self.have = false;
    }

    /// `step` is the bytes from one pixel to the next, `stride` from one row to
    /// the next. Reads the first byte of each pixel, or green for colour.
    pub fn push(&mut self, px: &[u8], w: usize, h: usize, stride: usize, step: usize) -> Seen {
        shrink(px, (w, h, stride, step), self.w, self.h, &mut self.small);
        let n = (self.w * self.h) as f32;
        if self.have {
            let diff: f32 = self.small.iter().zip(&self.last_small).map(|(a, b)| (a - b).abs()).sum();
            if diff / n < 0.02 {
                return Seen::Repeat;
            }
        }
        let mean = self.small.iter().sum::<f32>() / n;
        let spread = self.small.iter().map(|v| (v - mean).abs()).sum::<f32>() / n;
        if spread < 1.5 {
            self.have = false;
            return Seen::Blank;
        }
        for ((o, v), k) in self.spare[0].iter_mut().zip(&self.small).zip(&self.window) {
            *o = (v - mean) * k;
        }
        self.spare[1].fill(0.0);
        {
            let [re, im] = &mut self.spare;
            self.down.run(re, im, self.w, false);
        }
        for (a, b) in self.spare.iter().zip(&mut self.now) {
            flip(a, self.w, b);
        }
        {
            let [re, im] = &mut self.now;
            self.across.run(re, im, self.h, false);
        }
        std::mem::swap(&mut self.now, &mut self.last);
        std::mem::swap(&mut self.small, &mut self.last_small);
        if !std::mem::replace(&mut self.have, true) {
            return Seen::First;
        }
        // `last` is now the new picture and `now` the one before it.
        {
            let ([ar, ai], [br, bi]) = (&self.last, &mut self.now);
            for i in 0..ar.len() {
                let (r, m) = (ar[i] * br[i] + ai[i] * bi[i], ai[i] * br[i] - ar[i] * bi[i]);
                let k = self.keep[i] / (r * r + m * m).sqrt().max(1e-6);
                (br[i], bi[i]) = (r * k, m * k);
            }
            self.across.run(br, bi, self.h, true);
        }
        for (a, b) in self.now.iter().zip(&mut self.spare) {
            flip(a, self.h, b);
        }
        {
            let [re, im] = &mut self.spare;
            self.down.run(re, im, self.w, true);
        }
        Seen::Moved(self.peak())
    }

    fn peak(&self) -> Shift {
        let (w, h) = (self.w as i32, self.h as i32);
        let map = &self.spare[0];
        let v = |x: i32, y: i32| map[(y.rem_euclid(h) * w + x.rem_euclid(w)) as usize] / self.total;
        let wrap = |i: usize, n: i32| if i as i32 >= n / 2 { i as i32 - n } else { i as i32 };
        let (mut top, mut at) = (f32::MIN, 0);
        for (i, s) in map.iter().enumerate() {
            if *s > top {
                (top, at) = (*s, i);
            }
        }
        let (mut s, mut x, mut y) = (top / self.total, wrap(at % self.w, w), wrap(at / self.w, h));
        if x == 0 && y == 0 {
            // Crosshair, score and weapon stay put on screen and can look like
            // "no movement". Prefer a real second match if there is one. Only a
            // peak of its own counts, not the slope of the one at zero.
            let need = (0.35 * s).max(0.06) * self.total;
            let mut other = (need, 0, 0);
            for (i, c) in map.iter().enumerate() {
                if *c > other.0 {
                    let (a, b) = (wrap(i % self.w, w), wrap(i / self.w, h));
                    let alone = [(-1, 0), (1, 0), (0, -1), (0, 1)].iter().all(|(p, q)| *c / self.total >= v(a + p, b + q));
                    if (a.abs() > 2 || b.abs() > 2) && alone {
                        other = (*c, a, b);
                    }
                }
            }
            if (other.1, other.2) != (0, 0) {
                (s, x, y) = (other.0 / self.total, other.1, other.2);
            }
        }
        let fine = |a: f32, c: f32| {
            let d = a - 2.0 * s + c;
            if d.abs() < 1e-9 { 0.0 } else { (0.5 * (a - c) / d).clamp(-0.5, 0.5) as f64 }
        };
        let dx = x as f64 + fine(v(x - 1, y), v(x + 1, y));
        let dy = y as f64 + fine(v(x, y - 1), v(x, y + 1));
        Shift { x: dx / self.w as f64 * (CROP[2] - CROP[0]), y: dy / self.h as f64 * (CROP[3] - CROP[1]), clear: s as f64 }
    }
}

/// How one output step lines up with the input: first pixel, and how much of
/// the first and last one belong to it.
struct Piece {
    from: usize,
    to: usize,
    first: f32,
    last: f32,
}

fn pieces(n: usize, a: f64, b: f64, full: usize) -> Vec<Piece> {
    let edge = |i: usize| (a + (b - a) * i as f64 / n as f64) * full as f64;
    (0..n)
        .map(|i| {
            let (lo, hi) = (edge(i), edge(i + 1).min(full as f64));
            let (from, to) = (lo as usize, (hi.ceil() as usize).min(full) - 1);
            if from >= to {
                return Piece { from, to: from, first: (hi - lo) as f32, last: 0.0 };
            }
            Piece { from, to, first: (from as f64 + 1.0 - lo) as f32, last: (hi - to as f64) as f32 }
        })
        .collect()
}

/// Averages the cropped picture down to the working size. Edge pixels count by
/// how much of them falls inside, so a slide of half a pixel still shows.
fn shrink(px: &[u8], (w, h, stride, step): (usize, usize, usize, usize), to_w: usize, to_h: usize, out: &mut [f32]) {
    let shade = usize::from(step >= 3);
    let (across, down) = (pieces(to_w, CROP[0], CROP[2], w), pieces(to_h, CROP[1], CROP[3], h));
    let size = ((CROP[2] - CROP[0]) * w as f64 / to_w as f64 * (CROP[3] - CROP[1]) * h as f64 / to_h as f64) as f32;
    for (row, d) in out.chunks_exact_mut(to_w).zip(&down) {
        row.fill(0.0);
        for y in d.from..=d.to {
            let share = if y == d.from { d.first } else if y == d.to { d.last } else { 1.0 } / size;
            let line = &px[y * stride..];
            let at = |x: usize| f32::from(line[x * step + shade]);
            for (o, c) in row.iter_mut().zip(&across) {
                let mut sum = at(c.from) * c.first;
                if c.to > c.from {
                    let inner: u32 = line[(c.from + 1) * step..c.to * step].iter().skip(shade).step_by(step).map(|v| u32::from(*v)).sum();
                    sum += inner as f32 + at(c.to) * c.last;
                }
                *o += sum * share;
            }
        }
    }
}

/// The middle of a picture, kept for a moment in case there is a shot to judge.
#[derive(Clone, Default)]
pub struct Middle {
    pub w: usize,
    pub h: usize,
    shade: Vec<f32>,
    /// How strongly each spot looks like an enemy outline (red, pink, yellow).
    outline: Vec<f32>,
}

/// Width and height of the kept part, as a share of the picture.
const MIDDLE: [f64; 2] = [0.5, 0.56];

impl Middle {
    /// From a small colour picture, four bytes a pixel, blue first.
    pub fn read(&mut self, px: &[u8], w: usize, h: usize) {
        let (mw, mh) = ((w as f64 * MIDDLE[0]) as usize & !1, (h as f64 * MIDDLE[1]) as usize & !1);
        let (x0, y0) = ((w - mw) / 2, (h - mh) / 2);
        (self.w, self.h) = (mw, mh);
        self.shade.clear();
        self.outline.clear();
        for y in y0..y0 + mh {
            for p in px[(y * w + x0) * 4..(y * w + x0 + mw) * 4].chunks_exact(4) {
                let (b, g, r) = (f32::from(p[0]), f32::from(p[1]), f32::from(p[2]));
                self.shade.push(0.114 * b + 0.587 * g + 0.299 * r);
                let red = r - 1.35 * g.max(b);
                let pink = r.min(b) - 1.5 * g;
                let yellow = r.min(g) - 2.0 * b;
                self.outline.push(if r > 130.0 { red.max(pink).max(yellow).max(0.0) } else { 0.0 });
            }
        }
    }
}

/// Something that was near the crosshair, in small-picture pixels from it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Target {
    /// From the crosshair to the part that needed to be hit. Right and down are
    /// positive, and zero means the crosshair was on it.
    pub off: [f64; 2],
    pub size: [f64; 2],
    /// 0 to 1.
    pub sure: f64,
}

/// Looks for what was being shot at: the thing near the crosshair that moved
/// differently from the world, or that has an enemy outline. `shift` is how far
/// the world slid from `before` to `now`, in small-picture pixels.
pub fn target_near(before: &Middle, now: &Middle, shift: [f64; 2]) -> Option<Target> {
    let (w, h) = (now.w, now.h);
    if w < 40 || h < 30 || (before.w, before.h) != (w, h) {
        return None;
    }
    let (cx, cy) = (w as f64 / 2.0, h as f64 / 2.0);
    let at = |m: &[f32], x: f64, y: f64| -> Option<f32> {
        let (ix, iy) = (x.floor(), y.floor());
        if ix < 0.0 || iy < 0.0 || ix as usize + 1 >= w || iy as usize + 1 >= h {
            return None;
        }
        let (fx, fy) = ((x - ix) as f32, (y - iy) as f32);
        let i = iy as usize * w + ix as usize;
        Some((m[i] * (1.0 - fx) + m[i + 1] * fx) * (1.0 - fy) + (m[i + w] * (1.0 - fx) + m[i + w + 1] * fx) * fy)
    };
    let turning = shift[0].hypot(shift[1]) > 1.0;
    let mut odd = vec![0.0f32; w * h];
    let mut hud = vec![false; w * h];
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let i = y * w + x;
            let Some(was) = at(&before.shade, x as f64 - shift[0], y as f64 - shift[1]) else { continue };
            // Sharp edges never line up perfectly, so they get some slack.
            let slope = (now.shade[i + 1] - now.shade[i - 1]).abs() + (now.shade[i + w] - now.shade[i - w]).abs();
            odd[i] = ((now.shade[i] - was).abs() - 0.45 * slope - 3.0).max(0.0);
            // The crosshair stays put while the world turns.
            let near = (x as f64 - cx).hypot(y as f64 - cy) < 5.0;
            hud[i] = near && turning && (now.shade[i] - before.shade[i]).abs() < 6.0;
        }
    }
    // Smooth, then find the usual level of noise.
    let blur = |m: &[f32]| {
        let mut out = vec![0.0f32; w * h];
        for y in 2..h - 2 {
            for x in 2..w - 2 {
                let mut s = 0.0;
                for j in y - 2..=y + 2 {
                    s += m[j * w + x - 2..=j * w + x + 2].iter().sum::<f32>();
                }
                out[y * w + x] = s / 25.0;
            }
        }
        out
    };
    let moving = blur(&odd);
    let edged = blur(&now.outline);
    let usual = |m: &[f32]| m.iter().sum::<f32>() / m.len() as f32;
    let (need_move, need_edge) = ((usual(&moving) * 4.0).max(5.0), (usual(&edged) * 4.0).max(9.0));
    let hot = |i: usize| !hud[i] && (moving[i] > need_move || edged[i] > need_edge);

    let mut seen = vec![false; w * h];
    let mut best: Option<(f64, Target)> = None;
    let mut todo = vec![];
    for start in 0..w * h {
        if seen[start] || !hot(start) {
            continue;
        }
        seen[start] = true;
        todo.push(start);
        let (mut x0, mut x1, mut y0, mut y1) = (w, 0, h, 0);
        let (mut area, mut by_move, mut by_edge) = (0usize, 0usize, 0usize);
        while let Some(i) = todo.pop() {
            let (x, y) = (i % w, i / w);
            (x0, x1, y0, y1) = (x0.min(x), x1.max(x), y0.min(y), y1.max(y));
            area += 1;
            by_move += usize::from(moving[i] > need_move);
            by_edge += usize::from(edged[i] > need_edge);
            for n in [i.wrapping_sub(1), i + 1, i.wrapping_sub(w), i + w] {
                if n < w * h && (n % w).abs_diff(x) <= 1 && !seen[n] && hot(n) {
                    seen[n] = true;
                    todo.push(n);
                }
            }
        }
        // The blur adds two pixels on every side.
        let (bx0, bx1) = (x0 as f64 + 2.0, (x1 as f64 - 1.0).max(x0 as f64 + 3.0));
        let (by0, by1) = (y0 as f64 + 2.0, (y1 as f64 - 1.0).max(y0 as f64 + 3.0));
        let (bw, bh) = (bx1 - bx0, by1 - by0);
        // Too small is a spark, too big is the world, very wide is the weapon or
        // a health bar.
        if area < 30 || bw > w as f64 * 0.45 || bh > h as f64 * 0.8 || bw > bh * 2.5 {
            continue;
        }
        let out = |lo: f64, hi: f64, c: f64| if c < lo { lo - c } else if c > hi { hi - c } else { 0.0 };
        let off = [out(bx0, bx1, cx), out(by0, by1, cy)];
        let far = off[0].hypot(off[1]);
        if far > w as f64 * 0.2 {
            continue;
        }
        let (moved, edge) = (by_move * 3 > area, by_edge * 8 > area);
        let shape: f64 = if bh > bw * 1.1 { 0.1 } else { 0.0 };
        let sure = shape + if moved && edge { 0.85 } else if moved { 0.55 } else { 0.35 };
        let cost = far + (1.0 - sure) * 12.0;
        if best.as_ref().is_none_or(|b| cost < b.0) {
            best = Some((cost, Target { off, size: [bw, bh], sure }));
        }
    }
    best.map(|b| b.1)
}

/// True when an X-shaped hit marker appeared in the middle of the screen.
/// `before` and `now` are full-size squares, four bytes a pixel. A crosshair
/// opening up is a plus shape and a muzzle flash lights everything, so neither
/// counts.
pub fn hit_marker(before: &[u8], now: &[u8], side: usize) -> bool {
    debug_assert!(before.len() == side * side * 4 && now.len() == before.len());
    let mid = side as i32 / 2;
    let up = |x: i32, y: i32| -> i32 {
        let i = ((mid + y) * side as i32 + mid + x) as usize * 4;
        (0..3).map(|c| i32::from(now[i + c]) - i32::from(before[i + c])).max().unwrap_or(0)
    };
    let reach = mid - 4;
    [(1, 1), (1, -1), (-1, 1), (-1, -1)].iter().all(|(sx, sy)| {
        let (mut run, mut best) = (0, 0);
        for r in 4..reach {
            let on = (-1..=1).map(|k| up(sx * (r + k), sy * r)).max().unwrap_or(0);
            // The same distance out, but off the diagonal.
            let a = (f64::from(r) * 1.31).min(f64::from(reach)) as i32;
            let b = (f64::from(r) * 0.54) as i32;
            let beside = (up(sx * a, sy * b) + up(sx * b, sy * a)) / 2;
            run = if on > 60 && beside * 5 < on * 2 { run + 1 } else { 0 };
            best = best.max(run);
        }
        best >= 4
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A wall with detail at every size, the same wherever it is sampled.
    fn wall(x: f64, y: f64) -> f64 {
        let spot = |x: i64, y: i64, k: i64| {
            let mut v = (x.wrapping_mul(0x9E37_79B9) ^ y.wrapping_mul(0x85EB_CA6B) ^ k.wrapping_mul(0xC2B2_AE35)) as u64;
            v = (v ^ (v >> 15)).wrapping_mul(0x2545_F491_4F6C_DD1D);
            ((v >> 40) & 0xFFFF) as f64 / 65535.0 - 0.5
        };
        let mut v = 120.0;
        for (k, size) in [3.0, 7.0, 17.0, 41.0].into_iter().enumerate() {
            let (u, w) = (x / size, y / size);
            let (i, j) = (u.floor(), w.floor());
            let ease = |t: f64| t * t * (3.0 - 2.0 * t);
            let (f, g) = (ease(u - i), ease(w - j));
            let c = |a: i64, b: i64| spot(i as i64 + a, j as i64 + b, k as i64);
            v += 55.0 * ((c(0, 0) * (1.0 - f) + c(1, 0) * f) * (1.0 - g) + (c(0, 1) * (1.0 - f) + c(1, 1) * f) * g);
        }
        v.clamp(0.0, 255.0)
    }

    fn scene(w: usize, h: usize, slide: f64, figure: Option<(f64, f64, bool)>) -> Vec<u8> {
        let mut px = vec![255u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let mut c = [wall(x as f64 - slide, y as f64) as u8; 3];
                if let Some((fx, fy, outlined)) = figure {
                    let (dx, dy) = ((x as f64 - fx).abs(), (y as f64 - fy).abs());
                    if dx < 7.0 && dy < 17.0 {
                        c = if outlined && (dx > 5.0 || dy > 15.0) { [40, 30, 240] } else { [45, 60, 50] };
                    }
                }
                // A crosshair, always in the middle.
                let (dx, dy) = (x.abs_diff(w / 2), y.abs_diff(h / 2));
                if (dx == 0 && dy < 3) || (dy == 0 && dx < 3) {
                    c = [0, 255, 0];
                }
                px[(y * w + x) * 4..(y * w + x) * 4 + 3].copy_from_slice(&c);
            }
        }
        px
    }

    #[test]
    fn both_sizes_measure_the_same_turn() {
        for (w, h) in [(256, 128), (128, 64)] {
            let mut m = Matcher::new(w, h);
            for slide in [0.0, 5.0, 23.0, 63.0, 60.0] {
                let px = scene(480, 270, slide, None);
                let seen = m.push(&px, 480, 270, 480 * 4, 4);
                if slide == 0.0 {
                    assert!(matches!(seen, Seen::First));
                }
                if let Seen::Moved(s) = seen {
                    let want = match slide as i32 { 5 => 5.0, 23 => 18.0, 63 => 40.0, _ => -3.0 };
                    assert!((s.x * 480.0 - want).abs() < 0.6 && s.y.abs() * 270.0 < 0.6, "{w}: {slide} {s:?}");
                }
            }
            assert!(matches!(m.push(&vec![0; 480 * 270 * 4], 480, 270, 480 * 4, 4), Seen::Blank));
        }
    }

    /// Not a test of right or wrong: prints what one live picture costs.
    #[test]
    #[ignore]
    fn cost() {
        let pics: Vec<_> = (0..8).map(|i| scene(480, 270, f64::from(i) * 7.0, Some((250.0, 130.0, true)))).collect();
        for (w, h) in [(128, 64), (256, 128)] {
            let mut m = Matcher::new(w, h);
            let t = std::time::Instant::now();
            for i in 0..2000 {
                std::hint::black_box(m.push(&pics[i % 8], 480, 270, 1920, 4));
            }
            println!("{w}x{h}: {:.3} ms a picture", t.elapsed().as_secs_f64() / 2.0);
        }
        let mut mid = [Middle::default(), Middle::default()];
        let t = std::time::Instant::now();
        for _ in 0..200 {
            mid[0].read(&pics[0], 480, 270);
        }
        println!("keeping the middle: {:.3} ms", t.elapsed().as_secs_f64() * 5.0);
        mid[1].read(&pics[1], 480, 270);
        let t = std::time::Instant::now();
        for _ in 0..200 {
            std::hint::black_box(target_near(&mid[0], &mid[1], [7.0, 0.0]));
        }
        println!("judging a shot: {:.3} ms", t.elapsed().as_secs_f64() * 5.0);
    }

    #[test]
    fn a_missed_figure_is_found_and_measured() {
        let (w, h) = (480, 270);
        let read = |px: &[u8]| {
            let mut m = Middle::default();
            m.read(px, w, h);
            m
        };
        for outlined in [false, true] {
            for (miss, slide) in [(22.0, 0.0), (-30.0, 6.0), (0.0, 4.0)] {
                let (cx, cy) = (240.0 + miss, 135.0);
                // It walks 5 pixels sideways while the view turns by `slide`.
                let a = read(&scene(w, h, 0.0, Some((cx - 5.0 - slide, cy, outlined))));
                let b = read(&scene(w, h, slide, Some((cx, cy, outlined))));
                let t = target_near(&a, &b, [slide, 0.0]).unwrap_or_else(|| panic!("missed it: {outlined} {miss}"));
                let edge = if miss == 0.0 { 0.0 } else { miss - 7.0 * f64::signum(miss) };
                assert!((t.off[0] - edge).abs() < 6.0 && t.off[1].abs() < 1.0, "{outlined} {miss}: {t:?}");
                assert!(t.sure > if outlined { 0.8 } else { 0.5 }, "{t:?}");
            }
        }
    }

    #[test]
    fn an_empty_wall_has_no_target() {
        let (w, h) = (480, 270);
        for slide in [0.0, 3.0, 11.0, 25.0] {
            let (mut a, mut b) = (Middle::default(), Middle::default());
            a.read(&scene(w, h, 0.0, None), w, h);
            b.read(&scene(w, h, slide, None), w, h);
            assert_eq!(target_near(&a, &b, [slide, 0.0]), None, "{slide}");
        }
    }

    #[test]
    fn only_an_x_counts_as_a_hit_marker() {
        const S: usize = 96;
        let paint = |f: &dyn Fn(i32, i32) -> bool, level: u8| {
            let mut px = vec![90u8; S * S * 4];
            for y in 0..S as i32 {
                for x in 0..S as i32 {
                    if f(x - 48, y - 48) {
                        let i = (y * S as i32 + x) as usize * 4;
                        px[i..i + 3].fill(level);
                    }
                }
            }
            px
        };
        let clear = paint(&|_, _| false, 0);
        let x = paint(&|x, y| (x.abs() - y.abs()).abs() <= 1 && (8..20).contains(&x.abs()), 250);
        let plus = paint(&|x, y| (x.abs() <= 1 && y.abs() < 24) || (y.abs() <= 1 && x.abs() < 24), 250);
        let flash = paint(&|x, y| x * x + y * y < 900, 250);
        assert!(hit_marker(&clear, &x, S));
        assert!(!hit_marker(&clear, &plus, S) && !hit_marker(&clear, &flash, S));
        assert!(!hit_marker(&x, &x, S) && !hit_marker(&x, &clear, S));
    }
}

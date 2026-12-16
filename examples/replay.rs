//! Plays a Valorant clip through the live reader and draws what it made of
//! each shot: replay clip.mp4 out.bmp start seconds [first] [count]
//!
//! A recording has no mouse in it, so the mouse is made up from how the view
//! turned, and shots are taken from the ammo counter going down.
use curvepaw::sight::{Matcher, Seen, badge};
use curvepaw::watch::{CENTRE, Watcher};
use openh264::formats::YUVSource;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32};

const W: usize = 480;
const H: usize = 270;
const PX_PER_COUNT: f64 = 0.2;

/// Shrinks or grows part of a picture, averaging, to blue-green-red-unused.
fn fit(rgb: &[u8], w: usize, cut: [f64; 4], to: (usize, usize)) -> Vec<u8> {
    let mut out = vec![255; to.0 * to.1 * 4];
    let (sx, sy) = ((cut[2] - cut[0]) / to.0 as f64, (cut[3] - cut[1]) / to.1 as f64);
    for y in 0..to.1 {
        for x in 0..to.0 {
            let mut sum = [0u32; 3];
            for j in 0..3 {
                for i in 0..3 {
                    let px = (cut[0] + (x as f64 + (i as f64 + 0.5) / 3.0) * sx) as usize;
                    let py = (cut[1] + (y as f64 + (j as f64 + 0.5) / 3.0) * sy) as usize;
                    for c in 0..3 {
                        sum[c] += u32::from(rgb[(py * w + px) * 3 + c]);
                    }
                }
            }
            let o = (y * to.0 + x) * 4;
            for c in 0..3 {
                out[o + c] = (sum[2 - c] / 9) as u8;
            }
        }
    }
    out
}

struct Kept {
    t: f64,
    near: Vec<u8>,
    spot: Vec<u8>,
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let n = |i: usize, d: f64| a.get(i).and_then(|v| v.parse().ok()).unwrap_or(d);
    let (start, long, first, count) = (n(3, 0.0), n(4, 60.0), n(5, 0.0) as usize, n(6, 48.0) as usize);
    // Draw kills instead of shots.
    let only_kills = std::env::var_os("KILLS").is_some();
    let (mut eyes, mut watcher) = (Matcher::new(128, 64), Watcher::default());
    let mut last_t = 0.0;
    // Ammo digits as light and dark, for the last few pictures.
    let mut ammo: VecDeque<Vec<bool>> = VecDeque::new();
    let mut kept: VecDeque<Kept> = VecDeque::new();
    let (mut seen, mut hits, mut misses, mut kills) = (0, 0, 0, 0);
    let mut newest = -1.0;
    let mut tiles: Vec<Vec<u8>> = vec![];
    let (tw, th) = (300usize, 225usize);
    let (mut spent, mut pics) = (0.0, 0);
    curvepaw::video::pictures(a[1].as_ref(), (start, start + long), &AtomicU32::new(0), &AtomicBool::new(false), |p, t| {
        let (w, h) = p.dimensions();
        let mut rgb = vec![0; w * h * 3];
        p.write_rgb8(&mut rgb);
        let (fw, fh) = (w as f64, h as f64);
        let small = fit(&rgb, w, [0.0, 0.0, fw, fh], (W, H));
        let half = CENTRE as f64 / 2.0 * fh / 1080.0;
        let centre = fit(&rgb, w, [fw / 2.0 - half, fh / 2.0 - half, fw / 2.0 + half, fh / 2.0 + half], (CENTRE, CENTRE));
        if let Seen::Moved(s) = eyes.push(&small, W, H, W * 4, 4)
            && s.clear > 0.05
        {
            for i in 1..=8 {
                let at = last_t + (t - last_t) * f64::from(i) / 8.0;
                watcher.mouse(at, [-s.x * W as f64 / PX_PER_COUNT / 8.0, -s.y * H as f64 / PX_PER_COUNT / 8.0]);
            }
        }
        last_t = t;
        let digits = fit(&rgb, w, [fw * 0.664, fh * 0.932, fw * 0.698, fh * 0.968], (44, 26));
        ammo.push_back(digits.chunks_exact(4).map(|c| c[0].min(c[1]).min(c[2]) > 170).collect());
        if ammo.len() > 6 {
            ammo.pop_front();
        }
        if ammo.len() == 6 {
            let off = |i: usize, j: usize| ammo[i].iter().zip(&ammo[j]).filter(|(a, b)| a != b).count();
            let lit = |i: usize| ammo[i].iter().filter(|v| **v).count();
            // Steady, then different, then steady again: one number to the next.
            if off(1, 2) < 14 && off(2, 3) > 34 && off(3, 4) < 14 && off(4, 5) < 14 && lit(2) > 90 && lit(5) > 90 {
                // Two pictures late, which the reader allows for.
                watcher.shot(t - 2.0 * 1000.0 / 60.0);
            }
        }
        if std::env::var_os("BADGE").is_some() {
            let (score, full) = badge(&small, W, H);
            println!("badge {t:.0} {score:.2} {}", u8::from(full));
        }
        let (cx, cy) = (fw / 2.0, fh / 2.0);
        kept.push_back(Kept {
            t,
            near: fit(&rgb, w, [cx - 100.0, cy - 75.0, cx + 100.0, cy + 75.0], (tw, th)),
            spot: fit(&rgb, w, [cx - 60.0, fh * 0.72, cx + 60.0, fh * 0.72 + 90.0], (100, 75)),
        });
        if kept.len() > 90 {
            kept.pop_front();
        }
        let now = std::time::Instant::now();
        let got = watcher.picture(t, &small, W, H, &centre);
        spent += now.elapsed().as_secs_f64();
        pics += 1;
        let mut draw: Vec<(f64, [u8; 3])> = vec![];
        for v in got {
            println!("shot {seen:3} {:8.3} {:?} {:.2}", v.t / 1000.0, v.hit, v.sure);
            seen += 1;
            hits += usize::from(v.hit == Some(true));
            misses += usize::from(v.hit == Some(false));
            let c = match v.hit {
                Some(true) => [0, 255, 0],
                Some(false) => [0, 0, 255],
                None => [160, 160, 160],
            };
            if !only_kills {
                draw.push((v.t, c));
            }
        }
        let new: Vec<f64> = watcher.kills().iter().copied().filter(|k| *k > newest).collect();
        for k in new {
            println!("kill {:8.3}", k / 1000.0);
            kills += 1;
            newest = k;
            if only_kills {
                draw.push((k - 100.0, [0, 255, 0]));
            }
        }
        for (at, c) in draw {
            if if only_kills { kills } else { seen } <= first || tiles.len() >= count {
                continue;
            }
            // The middle up close at the shot, and the badge spot 250 ms later.
            let pick = |t: f64| &kept[kept.iter().position(|k| k.t >= t - 4.0).unwrap_or(kept.len() - 1)];
            let mut t = vec![0u8; tw * th * 3];
            for (o, p) in t.chunks_exact_mut(3).zip(pick(at).near.chunks_exact(4)) {
                o.copy_from_slice(&p[..3]);
            }
            let spot = &pick(at + 250.0).spot;
            for y in 0..75 {
                for x in 0..100 {
                    t[((y + 150) * tw + x) * 3..][..3].copy_from_slice(&spot[(y * 100 + x) * 4..][..3]);
                }
            }
            t[..tw * 5 * 3].chunks_exact_mut(3).for_each(|p| p.copy_from_slice(&c));
            tiles.push(t);
        }
    })
    .unwrap();
    println!("{pics} pictures, {:.3} ms each, {seen} shots, {hits} hits, {misses} misses, {kills} kills", spent / pics as f64 * 1000.0);
    let across = 6;
    let (w, h) = (across * (tw + 4), tiles.len().div_ceil(across).max(1) * (th + 4));
    let line = (w * 3).div_ceil(4) * 4;
    let mut px = vec![0u8; line * h];
    for (k, t) in tiles.iter().enumerate() {
        let (ox, oy) = (k % across * (tw + 4), k / across * (th + 4));
        for y in 0..th {
            let at = (h - 1 - oy - y) * line + ox * 3;
            px[at..at + tw * 3].copy_from_slice(&t[y * tw * 3..(y + 1) * tw * 3]);
        }
    }
    let mut out = b"BM".to_vec();
    for v in [54 + px.len() as u32, 0, 54, 40, w as u32, h as u32, 1 | 24 << 16, 0, 0, 0, 0, 0, 0] {
        out.extend(v.to_le_bytes());
    }
    out.extend(px);
    std::fs::write(&a[2], out).unwrap();
}

//! What a clip shows about aim, and how well two sizes of the view reader agree
//! on it: aim clip.mp4 start seconds
use curvepaw::curve::Curve;
use curvepaw::sight::{Matcher, Seen};
use curvepaw::video::{Setup, pictures, read_aim, turns};
use openh264::formats::YUVSource;
use std::sync::atomic::{AtomicBool, AtomicU32};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let n = |i: usize, d: f64| a.get(i).and_then(|v| v.parse().ok()).unwrap_or(d);
    let (go, stop) = (AtomicU32::new(0), AtomicBool::new(false));
    let (mut big, mut small) = (Matcher::new(256, 128), Matcher::new(128, 64));
    let mut pairs: Vec<[f64; 2]> = vec![];
    let (mut unclear, mut still, mut lost) = (0, 0, 0);
    pictures(a[1].as_ref(), (n(2, 0.0), n(2, 0.0) + n(3, 120.0)), &go, &stop, |p, _| {
        let (w, h) = p.dimensions();
        let s = p.strides().0;
        match (big.push(p.y(), w, h, s, 1), small.push(p.y(), w, h, s, 1)) {
            (Seen::Moved(a), Seen::Moved(b)) if a.clear > 0.05 && b.clear > 0.05 => {
                let size = (a.x * 480.0).hypot(a.y * 270.0);
                pairs.push([size, ((a.x - b.x) * 480.0).hypot((a.y - b.y) * 270.0)]);
            }
            (Seen::Moved(_), Seen::Moved(_)) => unclear += 1,
            (Seen::Repeat, _) | (_, Seen::Repeat) => still += 1,
            _ => lost += 1,
        }
    })
    .unwrap();
    println!("{} read, {unclear} unclear, {still} still, {lost} blank or first", pairs.len());
    for (lo, hi) in [(0.0, 1.0), (1.0, 4.0), (4.0, 12.0), (12.0, 40.0), (40.0, 500.0)] {
        let mut d: Vec<f64> = pairs.iter().filter(|p| p[0] >= lo && p[0] < hi).map(|p| p[1]).collect();
        d.sort_by(f64::total_cmp);
        if !d.is_empty() {
            let agree = d.iter().filter(|v| **v < 1.5 + 0.1 * lo).count();
            println!("moved {lo:>3}-{hi:<3} px: {:5} pictures, agree {:3}%, middle difference {:.2} px", d.len(), agree * 100 / d.len(), d[d.len() / 2]);
        }
    }
    let t = turns(a[1].as_ref(), 103.0, &go, &stop).unwrap();
    let setup = Setup { curve: Curve::flat(1.0), degrees_per_count: 0.028, fov: 103.0, dpi: 800.0, mine: true };
    let f = read_aim(&t, &setup, "clip".into());
    let mut l: Vec<f32> = f.evidence.iter().map(|e| e.landed).collect();
    l.sort_by(f32::total_cmp);
    println!("{:?}", f.clip);
    println!("{} landings, {:?}", l.len(), [0.1, 0.25, 0.5, 0.75, 0.9].map(|q| l.get((l.len() as f64 * q) as usize)));
}

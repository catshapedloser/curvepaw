//! What each part costs, on a real profile:
//! `cargo run --release --example speed path\to\profile.json`

use curvepaw::driver;
use curvepaw::engine::{DriverState, Engine, MouseEvent, load_profile, save_profile};
use std::hint::black_box;
use std::time::Instant;

fn time(name: &str, n: u32, mut f: impl FnMut()) {
    // The best of five, so whatever else the PC is doing counts least.
    let best = (0..5)
        .map(|_| {
            let t = Instant::now();
            (0..n).for_each(|_| f());
            t.elapsed().as_secs_f64() / f64::from(n)
        })
        .fold(f64::MAX, f64::min);
    println!("{name:<34} {:>10.3} us", best * 1e6);
}

/// A hand that flicks, corrects, rests and shoots, at 8000 Hz.
fn play(e: &mut Engine, seconds: u32) {
    let mut t = e.now_ms();
    for i in 0..seconds * 8000 {
        t += 0.125;
        let phase = f64::from(i % 6400) / 6400.0;
        let v = if phase < 0.25 { 6.0 * (phase * 4.0 * std::f64::consts::PI).sin() } else if phase < 0.4 { 1.0 } else { 0.0 };
        let left = match i % 6400 {
            2700 => Some(true),
            3200 => Some(false),
            _ => None,
        };
        if v != 0.0 || left.is_some() {
            e.on_mouse(MouseEvent { t_ms: t, raw: [v.round(), 0.0], out: [v.round(), 0.0], curved: true, left });
        }
    }
}

fn main() {
    let path = std::env::args().nth(1).expect("path to a profile.json");
    let p = load_profile(path.as_ref()).expect("a CurvePaw profile");
    println!("{} pieces of evidence\n", p.memory.len());
    let mut x = 0.0;
    time("curve at one speed", 100_000, || {
        x = (x + 0.37) % 70.0;
        black_box(p.active.eval(x));
    });
    time("driver table", 200, || drop(black_box(driver::encode(&p.active))));
    time("look for a change", 20, || drop(black_box(p.next_change())));
    time("look for advice", 20, || drop(black_box(p.tip())));
    let mut q = p.clone();
    let e = p.memory.items()[p.memory.len() / 2].clone();
    time("learn from one shot", 200, || q.observe(e.clone()));
    time("copy the profile", 50, || drop(black_box(p.clone())));
    let file = std::env::temp_dir().join("curvepaw-speed.json");
    time("save the profile", 5, || save_profile(&p, &file).unwrap());
    println!("{:<34} {:>10.1} KB", "profile on disk", std::fs::metadata(&file).unwrap().len() as f64 / 1024.0);
    std::fs::remove_file(&file).ok();
    std::fs::remove_file(file.with_extension("previous.json")).ok();
    for (name, practice) in [("8000 Hz mouse in a game", false), ("8000 Hz mouse in Practice", true)] {
        let mut e = Engine::new(p.clone(), std::env::temp_dir());
        e.driver = DriverState::Live;
        (e.in_game, e.practice) = (!practice, practice);
        let best = (0..5)
            .map(|_| {
                let t = Instant::now();
                play(&mut e, 10);
                t.elapsed().as_secs_f64() / 10.0
            })
            .fold(f64::MAX, f64::min);
        println!("{name:<34} {:>10.3} % of one core", best * 100.0);
    }
}

//! Feeds our settings to Raw Accel's own C++ and checks the sensitivity it
//! applies. Needs its source: set RAWACCEL_SRC to a checkout to run this.

use curvepaw::{curve::{Curve, Preset}, driver};
use std::process::Command;

#[test]
fn raw_accel_applies_our_curve() {
    let Ok(src) = std::env::var("RAWACCEL_SRC") else {
        eprintln!("skipped: RAWACCEL_SRC is not set");
        return;
    };
    let dir = std::env::temp_dir().join(format!("curvepaw-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("check");
    let ok = Command::new("clang++")
        .args(["-std=c++20", "-fshort-wchar", "-w", "-I"])
        .arg(format!("{src}/common"))
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/driver_cpp/check.cpp"))
        .arg("-o").arg(&exe).status().unwrap();
    assert!(ok.success());
    let mut curves: Vec<Curve> = Preset::ALL.iter().map(|p| p.curve()).collect();
    curves.push(Curve::default().scaled(|x| 0.5 + x / 60.0));
    for c in curves {
        let file = dir.join("settings.bin");
        std::fs::write(&file, driver::encode(&c)).unwrap();
        let out = Command::new(&exe).arg(&file).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{text}");
        let mut worst = 0.0f64;
        for line in text.lines() {
            let (s, g) = line.split_once(' ').unwrap();
            let (s, g): (f64, f64) = (s.parse().unwrap(), g.parse().unwrap());
            worst = worst.max((g / c.eval(s) - 1.0).abs());
        }
        println!("largest difference from the drawn curve: {:.3}%", worst * 100.0);
        assert!(worst < 0.005);
    }
    std::fs::remove_dir_all(dir).ok();
}

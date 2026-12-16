//! Renders a small 3D scene with a known view path, saves it as a real H.264
//! MP4, and checks the aim read back from it.

use curvepaw::curve::Curve;
use curvepaw::video::{self, Clip, Setup, turns};
use mp4::{AvcConfig, Mp4Config, Mp4Sample, Mp4Writer, TrackConfig};
use openh264::encoder::{BitRate, Encoder, EncoderConfig, FrameRate, RateControlMode};
use openh264::formats::YUVBuffer;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32};

const W: usize = 960;
const H: usize = 540;
const FOV: f64 = 103.0;

fn noise(x: i64, y: i64) -> f64 {
    let mut h = (x.wrapping_mul(374761393) ^ y.wrapping_mul(668265263)) as u64;
    h = (h ^ (h >> 13)).wrapping_mul(1274126177);
    ((h ^ (h >> 16)) & 0xffff) as f64 / 65535.0
}
fn smooth(x: f64, y: f64) -> f64 {
    let (i, j) = (x.floor(), y.floor());
    let (u, v) = (x - i, y - j);
    let (i, j) = (i as i64, j as i64);
    let (a, b) = (noise(i, j) * (1.0 - u) + noise(i + 1, j) * u, noise(i, j + 1) * (1.0 - u) + noise(i + 1, j + 1) * u);
    a * (1.0 - v) + b * v
}

/// Walls all around with blocks and fine marks, plus a fixed crosshair, score
/// bar, and weapon like a real game has.
fn frame(yaw: f64, pitch: f64) -> YUVBuffer {
    let f = W as f64 / 2.0 / (FOV / 2.0).to_radians().tan();
    let (sp, cp) = pitch.to_radians().sin_cos();
    let mut buf = vec![128u8; W * H * 3 / 2];
    for y in 0..H {
        for x in 0..W {
            let (px, py) = ((x as f64 - W as f64 / 2.0) / f, (y as f64 - H as f64 / 2.0) / f);
            let (vy, vz) = (py * cp + sp, cp - py * sp);
            let a = yaw + px.atan2(vz).to_degrees();
            let e = (vy / px.hypot(vz)).atan().to_degrees();
            let v = 40.0 + 110.0 * smooth(a / 6.0, e / 5.0) + 60.0 * smooth(a / 1.3, e / 1.3);
            buf[y * W + x] = v as u8;
        }
    }
    let mut block = |x0: usize, y0: usize, w: usize, h: usize, v: u8| {
        for y in y0..y0 + h {
            buf[y * W + x0..y * W + x0 + w].fill(v);
        }
    };
    block(W / 2 - 8, H / 2 - 1, 16, 2, 255);
    block(W / 2 - 1, H / 2 - 8, 2, 16, 255);
    block(W / 2 - 120, 8, 240, 34, 25);
    block(W * 6 / 10, H * 62 / 100, W * 3 / 10, H * 38 / 100 - 1, 60);
    YUVBuffer::from_vec(buf, W, H)
}

fn record(name: &str, path: &[[f64; 2]], repeat: bool) -> PathBuf {
    let file = std::env::temp_dir().join(format!("curvepaw-{}-{name}.mp4", std::process::id()));
    let cfg = EncoderConfig::new().bitrate(BitRate::from_bps(12_000_000)).max_frame_rate(FrameRate::from_hz(60.0)).rate_control_mode(RateControlMode::Bitrate).skip_frames(false);
    let mut enc = Encoder::with_api_config(openh264::OpenH264API::from_source(), cfg).unwrap();
    let mut mp4: Option<Mp4Writer<std::fs::File>> = None;
    let mut t = 0u64;
    for at in path {
        let pic = frame(at[0], at[1]);
        for _ in 0..if repeat { 2 } else { 1 } {
            let bits = enc.encode(&pic).unwrap().to_vec();
            let mut nals: Vec<&[u8]> = vec![];
            let starts: Vec<usize> = bits.windows(4).enumerate().filter(|(_, w)| w == &[0, 0, 0, 1]).map(|(i, _)| i).collect();
            for (k, s) in starts.iter().enumerate() {
                nals.push(&bits[s + 4..starts.get(k + 1).copied().unwrap_or(bits.len())]);
            }
            let find = |kind: u8| nals.iter().find(|n| n[0] & 31 == kind).map(|n| n.to_vec());
            let w = mp4.get_or_insert_with(|| {
                let c = Mp4Config { major_brand: "isom".parse().unwrap(), minor_version: 512, compatible_brands: vec!["isom".parse().unwrap(), "avc1".parse().unwrap()], timescale: 60 };
                let mut w = Mp4Writer::write_start(std::fs::File::create(&file).unwrap(), &c).unwrap();
                let mut track: TrackConfig = mp4::MediaConfig::AvcConfig(AvcConfig { width: W as u16, height: H as u16, seq_param_set: find(7).unwrap(), pic_param_set: find(8).unwrap() }).into();
                track.timescale = 60;
                w.add_track(&track).unwrap();
                w
            });
            let mut data = vec![];
            for n in nals.iter().filter(|n| !matches!(n[0] & 31, 7 | 8)) {
                data.extend((n.len() as u32).to_be_bytes());
                data.extend(*n);
            }
            let sync = nals.iter().any(|n| n[0] & 31 == 5);
            w.write_sample(1, &Mp4Sample { start_time: t, duration: 1, rendering_offset: 0, is_sync: sync, bytes: data.into() }).unwrap();
            t += 1;
        }
    }
    mp4.unwrap().write_end().unwrap();
    file
}

/// A view path made of eased moves: (degrees right, degrees down, frames, rest frames).
fn moves(list: &[(f64, f64, usize, usize)]) -> Vec<[f64; 2]> {
    let mut at = [0.0f64; 2];
    let mut out = vec![at; 12];
    for &(x, y, n, rest) in list {
        let from = at;
        for i in 1..=n {
            let u = i as f64 / n as f64;
            let s = u * u * u * (10.0 - 15.0 * u + 6.0 * u * u);
            at = [from[0] + x * s, from[1] + y * s];
            out.push(at);
        }
        out.extend(std::iter::repeat_n(at, rest));
    }
    out
}

fn read(file: &PathBuf) -> Vec<video::Turn> {
    turns(file, FOV, &AtomicU32::new(0), &AtomicBool::new(false)).unwrap()
}

#[test]
fn view_turns_are_measured_from_a_real_mp4() {
    for repeat in [false, true] {
        let path = moves(&[(30.0, 2.0, 12, 10), (-18.0, -4.0, 9, 8), (4.0, 0.0, 6, 8), (-0.6, 0.3, 5, 8), (75.0, 0.0, 14, 10)]);
        let file = record(if repeat { "repeat" } else { "plain" }, &path, repeat);
        let got = read(&file);
        let mut at = [0.0; 2];
        let mut worst = 0.0f64;
        let lost = got.iter().skip(1).filter(|t| t.by.is_none()).count();
        for t in &got {
            let k = (t.t_ms / 1000.0 * 60.0 / if repeat { 2.0 } else { 1.0 } + 0.01) as usize;
            let by = t.by.unwrap_or([0.0; 2]);
            at = [at[0] + by[0], at[1] + by[1]];
            if path.get(k + 1) == Some(&path[k]) && path[k.max(1) - 1] != path[k] {
                println!("  true {:?} read [{:.2}, {:.2}]", path[k], at[0], at[1]);
            }
            worst = worst.max((at[0] - path[k][0]).hypot(at[1] - path[k][1]));
        }
        println!("repeat {repeat}: worst error {worst:.2} degrees over a 130 degree path, {lost} frames lost");
        assert_eq!(lost, 0);
        assert!(worst < 2.0);
        std::fs::remove_file(file).ok();
    }
}

#[test]
fn flicks_that_go_long_ask_for_a_slower_curve() {
    let long: Vec<_> = (0..12).flat_map(|i| {
        let d = (12.0 + i as f64) * if i % 2 == 0 { 1.0 } else { -1.0 };
        [(d * 1.2, 0.0, 9, 3), (-d * 0.2, 0.0, 6, 24)]
    }).collect();
    let file = record("long", &moves(&long), false);
    let setup = Setup { curve: Curve::flat(1.0), degrees_per_count: 0.028, fov: FOV, dpi: 800.0, mine: true };
    let f = video::read_aim(&read(&file), &setup, "long".into());
    println!("{:?}", f.clip);
    assert!((10..=13).contains(&f.clip.flicks), "{}", f.clip.flicks);
    assert!((f.clip.first - 1.2).abs() < 0.05, "{}", f.clip.first);
    assert!(f.evidence.len() >= 10);
    let mean = f.evidence.iter().map(|e| e.landed as f64).sum::<f64>() / f.evidence.len() as f64;
    assert!((mean - 1.2).abs() < 0.05, "{mean}");
    let mut p = curvepaw::tuner::Profile::default();
    p.set_wanted(Curve::flat(1.0), "test");
    for _ in 0..5 {
        let f = video::read_aim(&read(&file), &setup, "long".into());
        p.learn_from_clip(f);
    }
    // The same clip five times counts once.
    assert_eq!(p.memory.len(), f.evidence.len());
    let fit = curvepaw::learn::fit(&p.wanted, &p.memory, 0.2);
    let low = fit.shift.iter().copied().fold(0.0, f64::min);
    assert!(low < -0.02, "{:?}", fit.shift);
    p.remove_clip("long");
    assert_eq!(p.memory.len(), 0);
    std::fs::remove_file(file).ok();
}

#[test]
fn unreadable_files_say_so() {
    let file = std::env::temp_dir().join(format!("curvepaw-{}-junk.mp4", std::process::id()));
    for junk in [&b""[..], b"not a video at all", &[0u8; 4096]] {
        std::fs::write(&file, junk).unwrap();
        let e = turns(&file, FOV, &AtomicU32::new(0), &AtomicBool::new(false)).unwrap_err();
        assert!(!e.is_empty());
    }
    std::fs::remove_file(file).ok();
}

#[test]
fn comparing_needs_both_sides() {
    let clip = |mine, first, ms| Clip { name: format!("{mine}"), mine, flicks: 20, ms, strokes: 2.0, first, peak: 400.0, degrees: 20.0, seconds: 60.0 };
    assert!(video::compare(&[clip(true, 0.8, 400.0)]).is_none());
    let tips = video::compare(&[clip(true, 0.8, 400.0), clip(false, 0.95, 280.0)]).unwrap();
    assert!(tips.len() == 2 && tips[1].contains("full distance"), "{tips:?}");
}

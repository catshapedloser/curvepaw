//! Reads aim out of a gameplay recording.
//!
//! A recording has no mouse data, but it shows how far the view turned between
//! one frame and the next. That gives the same strokes the mouse does: the
//! flick, then each correction. Clips are read from disk only and nothing in
//! them is kept except the measurements.

use crate::curve::Curve;
use crate::learn::{Evidence, Source, Splitter, Stroke, V2, judge_chain, len};
use crate::sight::{Matcher, Seen};
use openh264::decoder::{DecodeOptions, DecodedYUV, Decoder, Flush};
use openh264::formats::YUVSource;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

const LONGEST_SECONDS: f64 = 600.0;

/// What a clip showed.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Clip {
    pub name: String,
    pub mine: bool,
    pub seconds: f64,
    pub flicks: usize,
    /// Averages over the flicks.
    pub ms: f64,
    pub strokes: f64,
    pub first: f64,
    pub peak: f64,
    pub degrees: f64,
}

pub struct Found {
    pub clip: Clip,
    pub evidence: Vec<Evidence>,
}

pub struct Setup {
    /// The curve in use when the clip was recorded.
    pub curve: Curve,
    pub degrees_per_count: f64,
    /// Horizontal field of view in degrees.
    pub fov: f64,
    pub dpi: f64,
    pub mine: bool,
}

/// Turning in one frame, in degrees, or `None` where the picture jumped.
#[derive(Clone, Copy, Debug)]
pub struct Turn {
    pub t_ms: f64,
    pub by: Option<V2>,
}

/// Follows the view through a clip. `progress` runs from 0 to 1000.
pub fn turns(path: &Path, fov: f64, progress: &AtomicU32, stop: &AtomicBool) -> Result<Vec<Turn>, String> {
    let mut eyes = Matcher::new(256, 128);
    let mut out: Vec<Turn> = vec![];
    let mut same: Vec<f64> = vec![];
    let focal = 0.5 / (fov.clamp(40.0, 150.0) / 2.0).to_radians().tan();
    pictures(path, (0.0, LONGEST_SECONDS), progress, stop, |pic, t_ms| {
        let (w, h) = pic.dimensions();
        if w < 320 || h < 180 {
            return;
        }
        match eyes.push(pic.y(), w, h, pic.strides().0, 1) {
            // One repeat is a low frame rate. Several in a row is standing still.
            Seen::Repeat => {
                same.push(t_ms);
                if same.len() >= 2 {
                    out.extend(same.drain(..).map(|t_ms| Turn { t_ms, by: Some([0.0; 2]) }));
                }
            }
            Seen::First | Seen::Blank => {
                same.clear();
                out.push(Turn { t_ms, by: None });
            }
            Seen::Moved(s) => {
                same.clear();
                // The world slides opposite to the turn.
                let yaw = -(s.x / focal).atan().to_degrees();
                let pitch = -(s.y * h as f64 / w as f64 / focal).atan().to_degrees();
                out.push(Turn { t_ms, by: (s.clear > 0.05).then_some([yaw, pitch]) });
            }
        }
    })?;
    Ok(out)
}

/// Hands over every picture in part of a clip, with its time in milliseconds.
/// `part` is the start and end in seconds.
pub fn pictures(
    path: &Path,
    part: (f64, f64),
    progress: &AtomicU32,
    stop: &AtomicBool,
    mut each: impl FnMut(&DecodedYUV<'_>, f64),
) -> Result<(), String> {
    let mut file = std::fs::File::open(path).map_err(|e| format!("Couldn't open that clip: {e}"))?;
    let size = file.metadata().map_err(|e| e.to_string())?.len();
    let mp4 = re_mp4::Mp4::read(&mut file, size)
        .map_err(|_| "That isn't an MP4 I can read. In OBS, use File, Remux Recordings to turn an MKV into an MP4.".to_string())?;
    let track = mp4
        .tracks()
        .values()
        .find(|t| t.kind == Some(re_mp4::TrackKind::Video))
        .ok_or("That file has no video in it.")?;
    let re_mp4::StsdBoxContent::Avc1(avc) = &track.trak(&mp4).mdia.minf.stbl.stsd.contents else {
        let codec = track.codec_string(&mp4).unwrap_or_else(|| "a different format".into());
        return Err(format!("That clip is saved as {codec}. Set your recorder to H.264 and try a new clip."));
    };
    let setup = &avc.avcc.contents;
    let prefix = usize::from(setup.length_size_minus_one & 3) + 1;
    let mut head = vec![];
    for n in setup.sequence_parameter_sets.iter().chain(&setup.picture_parameter_sets) {
        head.extend([0, 0, 0, 1]);
        head.extend(&n.bytes);
    }

    let mut decoder = Decoder::new().map_err(|e| e.to_string())?;
    // Pictures come out in viewing order, so hand out times in that order.
    let mut times = BTreeMap::new();
    let mut see = |pic: &DecodedYUV<'_>, times: &mut BTreeMap<i64, f64>| {
        if let Some((_, t_ms)) = times.pop_first()
            && t_ms >= part.0 * 1000.0
        {
            each(pic, t_ms);
        }
    };
    // Decoding can only begin at a whole picture.
    let start = track.samples.iter().rposition(|s| s.is_sync && s.decode_timestamp as f64 / s.timescale.max(1) as f64 <= part.0).unwrap_or(0);
    let total = track.samples.len().max(1);
    let (mut packet, mut raw, mut bad) = (vec![], vec![], 0);
    for (i, s) in track.samples.iter().enumerate().skip(start) {
        if stop.load(Relaxed) {
            return Err("Stopped.".into());
        }
        let secs = |v: i64| v as f64 / s.timescale.max(1) as f64;
        if secs(s.decode_timestamp) > part.1 {
            break;
        }
        if s.size > 64 << 20 || s.offset.saturating_add(s.size) > size {
            return Err("That clip is cut off or damaged.".into());
        }
        raw.resize(s.size as usize, 0);
        file.seek(SeekFrom::Start(s.offset)).and_then(|_| file.read_exact(&mut raw)).map_err(|e| format!("Couldn't read that clip: {e}"))?;
        packet.clear();
        if s.is_sync {
            packet.extend(&head);
        }
        let mut rest = &raw[..];
        while rest.len() > prefix {
            let n = rest[..prefix].iter().fold(0usize, |a, b| a << 8 | usize::from(*b));
            rest = &rest[prefix..];
            let n = n.min(rest.len());
            packet.extend([0, 0, 0, 1]);
            packet.extend(&rest[..n]);
            rest = &rest[n..];
        }
        times.insert(s.composition_timestamp, secs(s.composition_timestamp) * 1000.0);
        match decoder.decode_with_options(&packet, DecodeOptions::new().flush_after_decode(Flush::NoFlush)) {
            Ok(Some(pic)) => {
                bad = 0;
                see(&pic, &mut times);
            }
            Ok(None) => {}
            Err(_) => {
                times.remove(&s.composition_timestamp);
                bad += 1;
                if bad > 120 {
                    return Err("I couldn't decode that clip. A plain H.264 MP4 works best.".into());
                }
            }
        }
        progress.store((i * 1000 / total) as u32, Relaxed);
    }
    for pic in decoder.flush_remaining().unwrap_or_default() {
        see(&pic, &mut times);
    }
    Ok(())
}

/// Hand speed that gives `out` dots per millisecond on a curve.
fn hand_speed(curve: &Curve, out: f64) -> f64 {
    if out <= 0.0 {
        return 0.0;
    }
    // Step up until the curve gives enough, then narrow down. Starting low
    // finds the slowest match if a falling curve has more than one.
    let mut hi = 0.01;
    while hi * curve.eval(hi) < out && hi < 2000.0 {
        hi *= 1.1;
    }
    let mut lo = hi / 1.1;
    for _ in 0..30 {
        let mid = 0.5 * (lo + hi);
        if mid * curve.eval(mid) < out { lo = mid } else { hi = mid }
    }
    0.5 * (lo + hi)
}

/// Turns view movement into strokes, flicks, and evidence for the tuner.
pub fn read_aim(turns: &[Turn], s: &Setup, name: String) -> Found {
    const PIECE: f64 = 4.0;
    const SETTLED_MS: f64 = 150.0;
    let mut cut = Splitter::default();
    cut.set_dpi(s.dpi);
    let mut chains: Vec<Vec<Stroke>> = vec![vec![]];
    let mut strokes = vec![];
    let sort = |strokes: &mut Vec<Stroke>, chains: &mut Vec<Vec<Stroke>>| {
        for k in strokes.drain(..) {
            let chain = chains.last_mut().unwrap();
            if chain.last().is_some_and(|p| k.at - (p.at + p.ms) > SETTLED_MS) {
                chains.push(vec![k]);
            } else {
                chain.push(k);
            }
        }
    };
    for w in turns.windows(2) {
        let (a, b) = (w[0], w[1]);
        let gap = b.t_ms - a.t_ms;
        let Some(by) = b.by.filter(|_| gap > 0.0 && gap < 120.0) else {
            // A cut, a death screen, a menu: start over on the far side.
            cut.finish(&s.curve, &mut strokes);
            sort(&mut strokes, &mut chains);
            cut.clear();
            chains.push(vec![]);
            continue;
        };
        let out = [by[0] / s.degrees_per_count, by[1] / s.degrees_per_count];
        let speed = len(out) / gap;
        let scale = if speed > 0.0 { hand_speed(&s.curve, speed) / speed } else { 0.0 };
        let n = (gap / PIECE).ceil().max(1.0);
        for i in 0..n as usize {
            let part = [out[0] / n, out[1] / n];
            cut.push(a.t_ms + gap * i as f64 / n, [part[0] * scale, part[1] * scale], part, &s.curve, &mut strokes);
        }
        sort(&mut strokes, &mut chains);
    }
    cut.finish(&s.curve, &mut strokes);
    sort(&mut strokes, &mut chains);

    let mut clip = Clip {
        name,
        mine: s.mine,
        seconds: turns.last().map_or(0.0, |t| t.t_ms) / 1000.0,
        ..Clip::default()
    };
    let mut evidence = vec![];
    for c in &chains {
        let (Some(a), Some(z)) = (c.first(), c.last()) else { continue };
        let first = len(a.out) * s.degrees_per_count;
        let ms = z.at + z.ms - a.at;
        let far = c.iter().fold([0.0; 2], |t, k| [t[0] + k.out[0], t[1] + k.out[1]]);
        let far = len(far) * s.degrees_per_count;
        let peak = a.peak * s.curve.eval(a.peak) * s.degrees_per_count * 1000.0;
        // A quick start that settles is aiming. Slow, long movement is walking
        // or looking around.
        if first < 2.5 || peak < 40.0 || far < 2.0 || ms > 1500.0 || c.len() > 6 {
            continue;
        }
        clip.flicks += 1;
        let n = clip.flicks as f64;
        for (avg, v) in [
            (&mut clip.ms, ms),
            (&mut clip.strokes, c.len() as f64),
            (&mut clip.first, (first / far).min(2.0)),
            (&mut clip.peak, peak),
            (&mut clip.degrees, far),
        ] {
            *avg += (v - *avg) / n;
        }
        if s.mine && c.len() >= 2 {
            judge_chain(c, s.dpi, &mut evidence);
        }
    }
    for e in &mut evidence {
        // Frames are coarse and walking moves the view too, so a stroke from a
        // clip counts for less than one from the mouse.
        e.source = Source::Video;
    }
    Found { clip, evidence }
}

/// Tips from comparing your clips with someone else's.
pub fn compare(clips: &[Clip]) -> Option<Vec<String>> {
    let avg = |mine: bool, f: fn(&Clip) -> f64| {
        let n: f64 = clips.iter().filter(|c| c.mine == mine).map(|c| c.flicks as f64).sum();
        (n >= 8.0).then(|| clips.iter().filter(|c| c.mine == mine).map(|c| f(c) * c.flicks as f64).sum::<f64>() / n)
    };
    let (ms, their_ms) = (avg(true, |c| c.ms)?, avg(false, |c| c.ms)?);
    let mut tips = vec![format!("A flick takes you {ms:.0} ms to settle. It takes them {their_ms:.0} ms.")];
    let (a, b) = (avg(true, |c| c.strokes)?, avg(false, |c| c.strokes)?);
    if a > b + 0.25 {
        tips.push(format!("You use {a:.1} strokes a flick and they use {b:.1}. Aim to land it in fewer moves."));
    }
    let (a, b) = (avg(true, |c| c.first)?, avg(false, |c| c.first)?);
    if (a - b).abs() > 0.05 {
        tips.push(format!(
            "Your first move covers {:.0}% of the way. Theirs covers {:.0}%. {}",
            a * 100.0,
            b * 100.0,
            if a < b { "Go for the full distance." } else { "Ease off sooner." }
        ));
    }
    let rate = |mine| Some(avg(mine, |c| c.peak)? / avg(mine, |c| c.degrees)?);
    let (a, b): (f64, f64) = (rate(true)?, rate(false)?);
    if (a / b - 1.0).abs() > 0.12 {
        tips.push(format!("For the same distance, you turn {:.0}% {}.", (a / b - 1.0).abs() * 100.0, if a < b { "slower" } else { "faster" }));
    }
    Some(tips)
}

//! Talks to the signed Raw Accel driver (v1.7), which applies the curve to the
//! mouse. Layouts below match its C++ structs on 64-bit Windows; the test in
//! `tests/driver_layout.rs` runs our bytes through the driver's own code.

use crate::curve::Curve;

pub const PROFILE_NAME: &str = "CurvePaw";
pub const DOWNLOAD_PAGE: &str = "https://github.com/RawAccelOfficial/rawaccel/releases";

const BASE: usize = 40;
const MODIFIER: usize = 5184;
const DEVICE: usize = 1456;
const PROFILE: usize = 5016;
const TABLE_FLOATS: usize = 514;
const MODE_LOOKUP: i32 = 5;
const MODE_NONE: i32 = 6;

struct Writer(Vec<u8>);

impl Writer {
    fn f64(&mut self, at: usize, v: f64) {
        self.0[at..at + 8].copy_from_slice(&v.to_le_bytes());
    }
    fn i32(&mut self, at: usize, v: i32) {
        self.0[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }
    fn f32(&mut self, at: usize, v: f32) {
        self.0[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }
}

/// Everything the driver needs for one curve on every mouse.
pub fn encode(curve: &Curve) -> Vec<u8> {
    let mut w = Writer(vec![0u8; BASE + MODIFIER]);

    // Device defaults. `set_extra_info` (byte 1) stays off. It would write the raw
    // counts into every packet, clicks too, and a program may take a marked click
    // for a made-up one and ignore it, which leaves a button held down.
    w.f64(16, 1000.0 / 8000.0 / 2.0);
    w.f64(24, 100.0);
    w.i32(32, 1);
    w.i32(36, 0);

    let p = BASE;
    for (i, u) in PROFILE_NAME.encode_utf16().enumerate() {
        w.0[p + i * 2..p + i * 2 + 2].copy_from_slice(&u.to_le_bytes());
    }
    for at in [512, 520, 528, 536] {
        w.f64(p + at, 1.0);
    }
    let table = curve.driver_table();
    accel_args(&mut w, p + 544, MODE_LOOKUP, Some(&table));
    accel_args(&mut w, p + 2728, MODE_NONE, None);
    w.0[p + 4912] = 1; // one speed for both directions
    w.f64(p + 4920, 2.0);
    w.f64(p + 4952, 1000.0);
    for at in [4960, 4968, 4976] {
        w.f64(p + at, 1.0);
    }

    // Values the driver expects to be worked out ahead of time.
    let d = p + PROFILE;
    w.f64(d + 8, 1.0); // no rotation
    w.i32(d + 24, table.len() as i32);
    w.0[d + 28] = 1;
    w.0
}

fn accel_args(w: &mut Writer, at: usize, mode: i32, table: Option<&[(f32, f32)]>) {
    w.i32(at, mode);
    w.0[at + 4] = 1;
    let defaults = [0.0, 0.0, 0.005, 0.1, 1.0, 1.5, 2.0, 1.0, 0.05, 1.5, 5.0, 0.5, 15.0, 1.5];
    for (i, v) in defaults.into_iter().enumerate() {
        w.f64(at + 8 + i * 8, v);
    }
    w.i32(at + 120, 2);
    if let Some(t) = table {
        debug_assert!(t.len() * 2 <= TABLE_FLOATS);
        w.i32(at + 124, (t.len() * 2) as i32);
        for (i, (x, y)) in t.iter().enumerate() {
            w.f32(at + 128 + i * 8, *x);
            w.f32(at + 132 + i * 8, *y);
        }
    }
}

/// Size the driver should report for `modifiers` profiles and `devices` mice.
fn expected_size(modifiers: usize, devices: usize) -> Option<usize> {
    modifiers
        .checked_mul(MODIFIER)?
        .checked_add(devices.checked_mul(DEVICE)?)?
        .checked_add(BASE)
}

fn counts(base: &[u8]) -> (usize, usize) {
    let g = |at: usize| u32::from_le_bytes(base[at..at + 4].try_into().unwrap()) as usize;
    (g(32), g(36))
}

/// True when a saved copy of driver settings is whole and safe to send back.
pub fn is_whole(bytes: &[u8]) -> bool {
    if bytes.len() < BASE {
        return false;
    }
    let (m, d) = counts(bytes);
    m > 0 && expected_size(m, d) == Some(bytes.len())
}

/// True when the settings in the driver are ones this app wrote.
pub fn is_ours(bytes: &[u8]) -> bool {
    let name: Vec<u8> = PROFILE_NAME.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
    bytes.len() >= BASE + name.len() && bytes[BASE..BASE + name.len()] == name[..]
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// No driver on this PC.
    Missing,
    /// A driver version whose settings layout this app does not know.
    Version(i32, i32, i32),
    TurnedOff,
    /// Something else keeps replacing our settings.
    Taken,
    Failed(String),
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Problem::Missing => write!(f, "The Raw Accel driver isn't installed, so the curve only works in Practice."),
            Problem::Version(a, b, c) => {
                write!(f, "Raw Accel {a}.{b}.{c} is installed. CurvePaw needs version 1.7.")
            }
            Problem::TurnedOff => write!(f, "Turned off. Your old Raw Accel settings are back. Press Apply to use this curve again."),
            Problem::Taken => write!(f, "Another program keeps changing your mouse curve, most likely Raw Accel's own window. Close it, then press Apply."),
            Problem::Failed(why) => write!(f, "The mouse driver refused the curve: {why}"),
        }
    }
}

#[cfg(windows)]
mod sys {
    use super::*;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, OPEN_EXISTING};
    use windows_sys::Win32::System::IO::DeviceIoControl;

    const fn ctl(function: u32) -> u32 {
        (0x8888 << 16) | (function << 2)
    }
    const READ: u32 = ctl(0x888);
    const WRITE: u32 = ctl(0x889);
    const VERSION: u32 = ctl(0x88a);

    fn control(code: u32, input: &[u8], output: &mut [u8]) -> Result<usize, Problem> {
        let path: Vec<u16> = r"\\.\rawaccel".encode_utf16().chain([0]).collect();
        // SAFETY: the path is null terminated and the buffers outlive the call.
        unsafe {
            let h = CreateFileW(path.as_ptr(), 0, 0, null(), OPEN_EXISTING, 0, null_mut());
            if h == INVALID_HANDLE_VALUE {
                return Err(Problem::Missing);
            }
            let mut got = 0u32;
            let ok = DeviceIoControl(
                h,
                code,
                if input.is_empty() { null() } else { input.as_ptr().cast() },
                input.len() as u32,
                if output.is_empty() { null_mut() } else { output.as_mut_ptr().cast() },
                output.len() as u32,
                &mut got,
                null_mut(),
            );
            let err = std::io::Error::last_os_error();
            CloseHandle(h);
            if ok == 0 { Err(Problem::Failed(err.to_string())) } else { Ok(got as usize) }
        }
    }

    pub fn check() -> Result<(), Problem> {
        // For trying things out without touching the mouse.
        if std::env::var_os("CURVEPAW_NO_DRIVER").is_some() {
            return Err(Problem::Missing);
        }
        let mut v = [0u8; 12];
        control(VERSION, &[], &mut v)?;
        let g = |i: usize| i32::from_le_bytes(v[i * 4..i * 4 + 4].try_into().unwrap());
        if (g(0), g(1)) == (1, 7) { Ok(()) } else { Err(Problem::Version(g(0), g(1), g(2))) }
    }

    pub fn read() -> Result<Vec<u8>, Problem> {
        check()?;
        let mut base = [0u8; BASE];
        control(READ, &[], &mut base)?;
        let (m, d) = counts(&base);
        let size = expected_size(m, d)
            .filter(|s| *s < 64 << 20)
            .ok_or_else(|| Problem::Failed("its settings are an unexpected size".into()))?;
        let mut all = vec![0u8; size];
        let got = control(READ, &[], &mut all)?;
        if got != size {
            return Err(Problem::Failed("its settings are an unexpected size".into()));
        }
        Ok(all)
    }

    /// The driver waits one second before switching, on purpose.
    pub fn write(bytes: &[u8]) -> Result<(), Problem> {
        check()?;
        control(WRITE, bytes, &mut []).map(|_| ())
    }
}

#[cfg(not(windows))]
mod sys {
    use super::Problem;
    pub fn check() -> Result<(), Problem> {
        Err(Problem::Missing)
    }
    pub fn read() -> Result<Vec<u8>, Problem> {
        Err(Problem::Missing)
    }
    pub fn write(_: &[u8]) -> Result<(), Problem> {
        Err(Problem::Missing)
    }
}

pub use sys::{check, read, write};

/// Sends the curve and reads it back to be sure the driver took it.
pub fn apply(curve: &Curve) -> Result<(), Problem> {
    let bytes = encode(curve);
    write(&bytes)?;
    if read()? == bytes {
        Ok(())
    } else {
        Err(Problem::Failed("what it stored doesn't match what was sent".into()))
    }
}

/// Puts saved settings back, or turns acceleration off if there were none.
pub fn restore(saved: Option<&[u8]>) -> Result<(), Problem> {
    match saved {
        Some(b) if is_whole(b) => write(b),
        _ => write(&[0u8; BASE]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoded_settings_are_recognised() {
        let b = encode(&Curve::default());
        assert!(is_whole(&b) && is_ours(&b));
        assert!(!is_whole(&b[..b.len() - 1]) && !is_whole(&[]) && !is_ours(&[0; 60]));
        let mut other = b.clone();
        other[BASE] = b'X';
        assert!(!is_ours(&other));
    }
}

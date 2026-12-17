//! Asks the mouse itself what DPI it is set to. Whatever set it, Logitech G HUB,
//! Razer Synapse, a button under the wheel or the mouse's own memory, the mouse
//! knows the answer. Only questions are sent, never a setting.

use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    pub dpi: f64,
    pub brand: &'static str,
}

/// A line to one part of a mouse.
pub trait Line {
    /// False if it couldn't be sent.
    fn send(&mut self, frame: &[u8]) -> bool;
    /// The next thing it said, or `None` after waiting that long.
    fn hear(&mut self, wait: Duration) -> Option<Vec<u8>>;
}

fn sane(dpi: u16) -> Option<f64> {
    (50..=60000).contains(&dpi).then_some(f64::from(dpi))
}

// Logitech: HID++ 2.0, as documented by the libratbag and Solaar projects.

/// Marks our questions, so answers to G HUB's aren't mistaken for ours.
const OURS: u8 = 0x05;
const LONG: u8 = 0x11;

/// One question and its answer, without the four bytes in front.
fn ask(line: &mut dyn Line, device: u8, feature: u8, call: u8, args: [u8; 2], wait: Duration) -> Option<Vec<u8>> {
    let mut f = [0u8; 20];
    f[..6].copy_from_slice(&[LONG, device, feature, call << 4 | OURS, args[0], args[1]]);
    if !line.send(&f) {
        return None;
    }
    let until = Instant::now() + wait;
    loop {
        let left = until.checked_duration_since(Instant::now())?;
        let a = line.hear(left)?;
        if a.len() < 7 || a[1] != device {
            continue; // movement, or another device on this receiver
        }
        // "Not there" and "can't do that", in the old and the new form.
        if matches!(a[2], 0x8F | 0xFF) && a[3] == feature && a[4] == f[3] {
            return None;
        }
        if a[0] == LONG && a.len() >= 20 && a[2] == feature && a[3] == f[3] {
            return Some(a[4..].to_vec());
        }
    }
}

/// `0x2202` is on newer mice, `0x2201` on the rest. Each with the number of the
/// call that reads it. The calls that write are never used.
const DPI_FEATURES: [(u16, u8); 2] = [(0x2202, 5), (0x2201, 2)];

pub fn logitech(line: &mut dyn Line) -> Option<f64> {
    let quick = Duration::from_millis(400);
    // On a cable or Bluetooth the mouse answers as 255. A receiver has up to six.
    // A wireless one that lies still needs a second to wake up, so the first
    // slot, where a mouse with its own receiver sits, gets longer.
    for (device, quick) in [(0xFF, quick), (1, Duration::from_millis(1800)), (2, quick), (3, quick), (4, quick), (5, quick), (6, quick)] {
        for (feature, call) in DPI_FEATURES {
            let [hi, lo] = feature.to_be_bytes();
            let Some(at) = ask(line, device, 0, 0, [hi, lo], quick) else { break };
            if at[0] == 0 {
                continue;
            }
            let Some(a) = ask(line, device, at[0], call, [0, 0], quick) else { continue };
            let (now, usual) = (u16::from_be_bytes([a[1], a[2]]), u16::from_be_bytes([a[3], a[4]]));
            if let Some(d) = sane(if now == 0 { usual } else { now }) {
                return Some(d);
            }
        }
    }
    None
}

// Razer: the 90-byte reports the OpenRazer project documents.

const REPORT: usize = 90;

fn razer_question(id: u8) -> [u8; REPORT + 1] {
    // The first byte is the report number, always 0.
    let mut r = [0u8; REPORT + 1];
    let q = &mut r[1..];
    (q[1], q[5], q[6], q[7]) = (id, 7, 0x04, 0x85);
    q[88] = q[2..88].iter().fold(0, |c, b| c ^ b);
    r
}

/// Newer mice use the first number, older ones the others.
const RAZER_IDS: [u8; 3] = [0x1F, 0x3F, 0xFF];

pub fn razer(line: &mut dyn Line) -> Option<f64> {
    for id in RAZER_IDS {
        if !line.send(&razer_question(id)) {
            return None;
        }
        for _ in 0..6 {
            let Some(a) = line.hear(Duration::from_millis(60)) else { break };
            if a.len() < REPORT + 1 {
                break;
            }
            let a = &a[1..];
            // Synapse uses the same line, so this may be an answer to it.
            if (a[6], a[7]) != (0x04, 0x85) || a[1] != id || a[0] < 2 {
                continue;
            }
            let sum = a[2..88].iter().fold(0, |c, b| c ^ b);
            if a[0] == 2 && sum == a[88] {
                return sane(u16::from_be_bytes([a[9], a[10]]));
            }
            break;
        }
    }
    None
}

/// Maker and model numbers from the name Windows gives a device. Bluetooth ones
/// put two more digits in front of the maker.
pub fn ids(name: &str) -> Option<(u16, u16)> {
    let n = name.to_lowercase();
    let hex = |key: &str| {
        let rest = &n[n.find(key)? + key.len()..];
        let (rest, skip) = match rest.strip_prefix('&') {
            Some(r) => (r, if key == "vid" { 2 } else { 0 }),
            None => (rest.strip_prefix('_')?, 0),
        };
        u16::from_str_radix(rest.get(skip..skip + 4)?, 16).ok()
    };
    Some((hex("vid")?, hex("pid")?))
}

/// DPI from sliding the mouse along a bank card, which is 85.6 mm wide
/// everywhere. Hands aren't exact, so it goes to the nearest usual step.
pub fn from_card(counts: f64) -> Option<f64> {
    let d = counts.abs() / (85.6 / 25.4);
    let step = if d < 2000.0 { 50.0 } else { 100.0 };
    (d >= 150.0 && d <= 50000.0).then(|| (d / step).round() * step)
}

#[cfg(windows)]
pub use live::{can_ask, read, read_any};
/// Other systems have no such list of devices.
#[cfg(not(windows))]
pub fn read() -> Option<Reading> {
    None
}
#[cfg(not(windows))]
pub fn read_any() -> Option<Reading> {
    None
}
#[cfg(not(windows))]
pub fn can_ask() -> bool {
    true
}

#[cfg(windows)]
mod live {
    use super::*;
    use crate::windows::{hand, wide};
    use std::mem::{size_of, zeroed};
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Devices::HumanInterfaceDevice::*;
    use windows_sys::Win32::Foundation::*;
    use windows_sys::Win32::Storage::FileSystem::*;
    use windows_sys::Win32::System::IO::*;
    use windows_sys::Win32::System::Threading::*;
    use windows_sys::Win32::UI::Input::*;

    const LOGITECH: u16 = 0x046D;
    const RAZER: u16 = 0x1532;

    struct Part {
        path: String,
        mouse: bool,
        /// Usage page and usage, for parts that aren't a mouse or keyboard.
        kind: (u16, u16),
    }

    fn name_of(h: HANDLE) -> Option<String> {
        let mut text = [0u16; 512];
        let mut n = text.len() as u32;
        // SAFETY: `n` is the room in `text`, in letters.
        let got = unsafe { GetRawInputDeviceInfoW(h, RIDI_DEVICENAME, text.as_mut_ptr().cast(), &mut n) };
        (got != u32::MAX && got > 0).then(|| String::from_utf16_lossy(&text[..(got as usize).min(512)]).trim_end_matches('\0').to_owned())
    }

    /// Every part of every device, from the list Windows keeps.
    fn parts() -> Vec<Part> {
        const ONE: u32 = size_of::<RAWINPUTDEVICELIST>() as u32;
        let mut out = vec![];
        // SAFETY: asks for the count first, then gives a list with that room.
        unsafe {
            let mut n = 0;
            GetRawInputDeviceList(null_mut(), &mut n, ONE);
            n += 8;
            let mut list: Vec<RAWINPUTDEVICELIST> = vec![zeroed(); n as usize];
            let got = GetRawInputDeviceList(list.as_mut_ptr(), &mut n, ONE);
            if got == u32::MAX {
                return out;
            }
            for d in &list[..(got as usize).min(list.len())] {
                let Some(path) = name_of(d.hDevice) else { continue };
                let mut info: RID_DEVICE_INFO = zeroed();
                let mut size = size_of::<RID_DEVICE_INFO>() as u32;
                info.cbSize = size;
                let known = GetRawInputDeviceInfoW(d.hDevice, RIDI_DEVICEINFO, (&raw mut info).cast(), &mut size) != u32::MAX;
                let kind = if known && d.dwType == RIM_TYPEHID { (info.Anonymous.hid.usUsagePage, info.Anonymous.hid.usUsage) } else { (0, 0) };
                out.push(Part { path, mouse: d.dwType == RIM_TYPEMOUSE, kind });
            }
        }
        out
    }

    struct Open(HANDLE);
    impl Drop for Open {
        fn drop(&mut self) {
            // SAFETY: opened once, closed once.
            unsafe { CloseHandle(self.0) };
        }
    }

    /// Always shared, so G HUB and Synapse keep working.
    fn open(path: &str, access: u32, flags: u32) -> Option<Open> {
        // SAFETY: the path is null terminated and outlives the call.
        let h = unsafe { CreateFileW(wide(path).as_ptr(), access, FILE_SHARE_READ | FILE_SHARE_WRITE, null(), OPEN_EXISTING, flags, null_mut()) };
        (h != INVALID_HANDLE_VALUE).then_some(Open(h))
    }

    fn sizes(h: &Open) -> Option<HIDP_CAPS> {
        // SAFETY: the description is freed after its last use.
        unsafe {
            let mut d = zeroed();
            if HidD_GetPreparsedData(h.0, &mut d) == 0 {
                return None;
            }
            let mut c: HIDP_CAPS = zeroed();
            let ok = HidP_GetCaps(d, &mut c) == HIDP_STATUS_SUCCESS;
            HidD_FreePreparsedData(d);
            ok.then_some(c)
        }
    }

    /// Frames out and in, with a time limit on both.
    struct Frames {
        h: Open,
        done: Open,
        room: usize,
    }

    impl Frames {
        fn open(path: &str) -> Option<Self> {
            let h = open(path, GENERIC_READ | GENERIC_WRITE, FILE_FLAG_OVERLAPPED)?;
            let c = sizes(&h)?;
            if c.OutputReportByteLength != 20 || c.InputReportByteLength < 20 {
                return None;
            }
            // SAFETY: an unnamed event, closed on drop.
            let e = unsafe { CreateEventW(null(), 1, 0, null()) };
            (!e.is_null()).then(|| Self { h, done: Open(e), room: c.InputReportByteLength as usize })
        }

        /// Waits for a started transfer. On a timeout it is cancelled and seen to
        /// its end, so Windows never writes to memory that is gone.
        fn finish(&self, started: bool, o: &mut OVERLAPPED, wait: Duration) -> Option<usize> {
            let mut n = 0;
            // SAFETY: `o` belongs to a transfer on this handle and outlives it.
            unsafe {
                if !started && GetLastError() != ERROR_IO_PENDING {
                    return None;
                }
                if WaitForSingleObject(self.done.0, wait.as_millis() as u32) != WAIT_OBJECT_0 {
                    CancelIoEx(self.h.0, o);
                }
                (GetOverlappedResult(self.h.0, o, &mut n, 1) != 0).then_some(n as usize)
            }
        }
    }

    impl Line for Frames {
        fn send(&mut self, frame: &[u8]) -> bool {
            // SAFETY: the frame and `o` outlive the transfer, see `finish`.
            unsafe {
                let mut o: OVERLAPPED = zeroed();
                o.hEvent = self.done.0;
                let s = WriteFile(self.h.0, frame.as_ptr(), frame.len() as u32, null_mut(), &mut o) != 0;
                self.finish(s, &mut o, Duration::from_millis(400)) == Some(frame.len())
            }
        }
        fn hear(&mut self, wait: Duration) -> Option<Vec<u8>> {
            let mut buf = vec![0u8; self.room];
            // SAFETY: as above, and the size given is the buffer's own.
            let n = unsafe {
                let mut o: OVERLAPPED = zeroed();
                o.hEvent = self.done.0;
                let s = ReadFile(self.h.0, buf.as_mut_ptr(), buf.len() as u32, null_mut(), &mut o) != 0;
                self.finish(s, &mut o, wait)?
            };
            buf.truncate(n);
            Some(buf)
        }
    }

    /// Reports that are left with the device and picked up again.
    struct Feature(Open);

    impl Line for Feature {
        fn send(&mut self, frame: &[u8]) -> bool {
            // SAFETY: the size given is the frame's own.
            unsafe { HidD_SetFeature(self.0.0, frame.as_ptr().cast(), frame.len() as u32) != 0 }
        }
        fn hear(&mut self, wait: Duration) -> Option<Vec<u8>> {
            std::thread::sleep(wait);
            let mut buf = vec![0u8; REPORT + 1];
            // SAFETY: as above.
            (unsafe { HidD_GetFeature(self.0.0, buf.as_mut_ptr().cast(), buf.len() as u32) } != 0).then_some(buf)
        }
    }

    fn in_hand() -> Option<(u16, u16)> {
        ids(&name_of(hand()?)?)
    }

    /// Whether the mouse that moved last is of a make that tells. True too while
    /// none has moved yet.
    pub fn can_ask() -> bool {
        in_hand().is_none_or(|m| matches!(m.0, LOGITECH | RAZER))
    }

    /// The DPI of the mouse that moved last. `None` for makers I can't ask, and
    /// while a wireless mouse sleeps. Takes up to a few seconds.
    pub fn read() -> Option<Reading> {
        match in_hand() {
            Some(m) => ask_model(m),
            None => read_any(),
        }
    }

    /// The first mouse that tells, for when none has moved yet.
    pub fn read_any() -> Option<Reading> {
        let mut models: Vec<_> = parts().iter().filter(|p| p.mouse).filter_map(|p| ids(&p.path)).collect();
        models.dedup();
        models.into_iter().find_map(ask_model)
    }

    fn ask_model(me: (u16, u16)) -> Option<Reading> {
        let mut parts = parts();
        parts.retain(|p| ids(&p.path) == Some(me));
        match me.0 {
            LOGITECH => parts
                .iter()
                .filter(|p| matches!(p.kind, (0xFF00, 2) | (0xFF43, 0x0202)))
                .find_map(|p| logitech(&mut Frames::open(&p.path)?))
                .map(|dpi| Reading { dpi, brand: "Logitech" }),
            RAZER => {
                // Windows keeps mice and keyboards to itself, but lets reports
                // through on a handle that asks for nothing.
                let any = |p: &Part| open(&p.path, GENERIC_READ | GENERIC_WRITE, 0).or_else(|| open(&p.path, 0, 0));
                let says = |p: &Part| any(p).and_then(|h| sizes(&h)).is_some_and(|c| c.FeatureReportByteLength as usize == REPORT + 1);
                // Some don't say they take these reports, and still do.
                let (sure, rest): (Vec<_>, Vec<_>) = parts.iter().partition(|p| says(p));
                sure.into_iter()
                    .chain(rest.into_iter().filter(|p| p.mouse))
                    .find_map(|p| razer(&mut Feature(any(p)?)))
                    .map(|dpi| Reading { dpi, brand: "Razer" })
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    /// A made-up Logitech mouse on slot 2 of a receiver.
    struct Logi {
        feature: u16,
        dpi: [u16; 2],
        out: VecDeque<Vec<u8>>,
    }
    impl Line for Logi {
        fn send(&mut self, f: &[u8]) -> bool {
            assert_eq!((f.len(), f[0], f[3] & 0xF), (20, LONG, OURS));
            let mut a = vec![0u8; 20];
            // Noise first: movement, and an answer meant for G HUB.
            self.out.push_back(vec![0x11, 2, 9, 0x0D, 1, 2, 3, 4, 5, 6, 7, 8, 9, 1, 2, 3, 4, 5, 6, 7]);
            self.out.push_back(vec![0x10, 2, 4, 0, 1, 0, 0]);
            if f[1] != 2 {
                self.out.push_back(vec![0x10, f[1], 0x8F, f[2], f[3], 0x08, 0]);
                return true;
            }
            a[..4].copy_from_slice(&f[..4]);
            match f[2] {
                0 => a[4] = if u16::from_be_bytes([f[4], f[5]]) == self.feature { 0x0B } else { 0 },
                0x0B => {
                    // Only ever the reading call.
                    assert_eq!(f[3] >> 4, if self.feature == 0x2202 { 5 } else { 2 });
                    a[5..7].copy_from_slice(&self.dpi[0].to_be_bytes());
                    a[7..9].copy_from_slice(&self.dpi[1].to_be_bytes());
                }
                _ => panic!("asked something else"),
            }
            self.out.push_back(a);
            true
        }
        fn hear(&mut self, _: Duration) -> Option<Vec<u8>> {
            self.out.pop_front()
        }
    }

    #[test]
    fn a_logitech_mouse_tells_its_dpi() {
        for (feature, dpi, want) in [(0x2201, [1600, 800], Some(1600.0)), (0x2202, [3200, 800], Some(3200.0)), (0x2201, [0, 800], Some(800.0)), (0x1234, [1, 1], None)] {
            assert_eq!(logitech(&mut Logi { feature, dpi, out: VecDeque::new() }), want, "{feature:x}");
        }
    }

    struct Rz {
        id: u8,
        busy: u32,
        last: Vec<u8>,
    }
    impl Line for Rz {
        fn send(&mut self, f: &[u8]) -> bool {
            assert_eq!((f.len(), f[7], f[8], f[89]), (91, 0x04, 0x85, 0x86));
            self.last = f.to_vec();
            self.last[1] = if f[2] == self.id { 1 } else { 4 };
            self.last[10..14].copy_from_slice(&[0x06, 0x40, 0x06, 0x40]);
            let sum = self.last[3..89].iter().fold(0, |c, b| c ^ b);
            self.last[89] = sum;
            true
        }
        fn hear(&mut self, _: Duration) -> Option<Vec<u8>> {
            if self.last[1] == 1 {
                if self.busy == 0 {
                    self.last[1] = 2;
                }
                self.busy = self.busy.saturating_sub(1);
            }
            Some(self.last.clone())
        }
    }

    #[test]
    fn a_razer_mouse_tells_its_dpi() {
        for id in RAZER_IDS {
            assert_eq!(razer(&mut Rz { id, busy: 2, last: vec![] }), Some(1600.0), "{id:x}");
        }
        assert_eq!(razer(&mut Rz { id: 0x08, busy: 0, last: vec![] }), None);
    }

    #[test]
    fn makers_are_read_from_device_names() {
        assert_eq!(ids(r"\\?\HID#VID_046D&PID_C547&MI_00#8&2a&0&0000#{378de44c}"), Some((0x046D, 0xC547)));
        assert_eq!(ids(r"\\?\HID#{00001812-0000-1000-8000-00805f9b34fb}_Dev_VID&02046d_PID&b034_REV&0007#9"), Some((0x046D, 0xB034)));
        assert_eq!(ids(r"\\?\ACPI#PNP0F03#4"), None);
    }

    #[test]
    fn a_bank_card_measures_dpi() {
        assert_eq!(from_card(-2650.0), Some(800.0));
        assert_eq!(from_card(5480.0), Some(1650.0));
        assert_eq!(from_card(10900.0), Some(3200.0));
        assert_eq!(from_card(40.0), None);
    }
}

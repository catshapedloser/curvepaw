//! Everything that asks Windows for something: the mouse listener, whether a
//! game has the pointer, starting at sign-in, and running only once.
//!
//! The listener uses Raw Input, the same public feed games read. It never opens,
//! reads, or touches another program.

/// The window that has the screen.
#[derive(Clone, Debug, PartialEq)]
pub struct Front {
    pub title: String,
    /// File name of the program, such as `cod.exe`. Empty when Windows doesn't say.
    pub exe: String,
    /// Windows' handle for the monitor it is on.
    pub monitor: isize,
    /// It covers that whole monitor.
    pub fills: bool,
    /// It is CurvePaw itself.
    pub ours: bool,
}

#[cfg(windows)]
pub use imp::*;

#[cfg(windows)]
mod imp {
    use super::Front;
    use crate::clicks::Buttons;
    use crate::engine::{DriverState, Engine, MouseEvent, Shared, lock};
    use std::cell::RefCell;
    use std::mem::{size_of, size_of_val, zeroed};
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::ptr::{null, null_mut};
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Registry::*;
    use windows_sys::Win32::System::Threading::*;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    use windows_sys::Win32::UI::Input::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    pub(crate) fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    thread_local! {
        static TARGET: RefCell<Option<Shared>> = const { RefCell::new(None) };
        static PRESSED: RefCell<Buttons> = RefCell::new(Buttons::default());
        /// The last two times packets were picked up.
        static LOOKED: std::cell::Cell<(f64, f64)> = const { std::cell::Cell::new((0.0, 0.0)) };
    }

    const MOUSE: RAWINPUTDEVICE = RAWINPUTDEVICE { usUsagePage: 1, usUsage: 2, dwFlags: RIDEV_INPUTSINK, hwndTarget: null_mut() };
    const DEVICE: u32 = size_of::<RAWINPUTDEVICE>() as u32;
    const HEADER: u32 = size_of::<RAWINPUTHEADER>() as u32;

    /// Listens to the mouse on its own thread. Packets are taken in batches every
    /// 2 ms, so an 8000 Hz mouse costs no more than a 1000 Hz one.
    pub fn listen(shared: Shared) {
        std::thread::spawn(move || {
            keep_full_speed();
            let clock = lock(&shared).clock();
            TARGET.with(|t| *t.borrow_mut() = Some(shared.clone()));
            let class = wide("CurvePawMouse");
            // SAFETY: plain window setup. `class` outlives every use, and the
            // window procedure only runs on this thread.
            let hwnd = unsafe {
                let module = GetModuleHandleW(null());
                let mut wc: WNDCLASSW = zeroed();
                wc.lpfnWndProc = Some(on_message);
                wc.hInstance = module;
                wc.lpszClassName = class.as_ptr();
                RegisterClassW(&wc);
                CreateWindowExW(0, class.as_ptr(), null(), 0, 0, 0, 0, 0, HWND_MESSAGE, null_mut(), module, null())
            };
            // Room for a few hundred packets, aligned the way Windows wants.
            let mut buf = vec![0u64; 4096];
            let mut batch: Vec<RAWMOUSE> = Vec::with_capacity(512);
            let mut checked: Option<Instant> = None;
            let mut last = 0.0f64;
            loop {
                if checked.is_none_or(|c| c.elapsed() > Duration::from_secs(3)) {
                    checked = Some(Instant::now());
                    ask_for_mouse(hwnd);
                }
                // SAFETY: waits for a message, with no handles to wait on.
                unsafe { MsgWaitForMultipleObjectsEx(0, null(), if PRESSED.with(|b| b.borrow().waiting()) { 60 } else { 3000 }, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
                std::thread::sleep(Duration::from_millis(2));
                take_packets(&mut buf, &mut batch);
                let now = clock.elapsed().as_secs_f64() * 1000.0;
                LOOKED.set((LOOKED.get().1, now));
                if !batch.is_empty() {
                    // They came in one after another since the last look.
                    let each = (now - last).clamp(0.0, 2.5) / batch.len() as f64;
                    let first = now - each * (batch.len() - 1) as f64;
                    let result = catch_unwind(AssertUnwindSafe(|| {
                        let mut e = lock(&shared);
                        for (i, m) in batch.iter().enumerate() {
                            on_mouse(&mut e, m, first + each * i as f64);
                        }
                    }));
                    if result.is_err() {
                        // The details are in crash.log. One bad packet is no
                        // reason to stop listening.
                        std::thread::sleep(Duration::from_millis(100));
                    }
                    batch.clear();
                    last = now;
                }
                // SAFETY: only asks whether a button is down.
                let held = |b: usize| unsafe { GetAsyncKeyState([1, 2, 4, 5, 6][b]) } < 0;
                let wrong = PRESSED.with(|b| b.borrow_mut().compare(now, held));
                if let Some((b, fault)) = wrong {
                    lock(&shared).click_fault(b, fault);
                }
                // SAFETY: the usual message loop, without waiting.
                unsafe {
                    let mut msg: MSG = zeroed();
                    while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                        DispatchMessageW(&msg);
                    }
                }
            }
        });
    }

    /// Each program gets one window for raw mouse input, and the window library
    /// asks for it too. Takes it back whenever it isn't ours.
    fn ask_for_mouse(hwnd: HWND) {
        // SAFETY: the list has room for `n` entries, and only those are read.
        unsafe {
            let mut list = [MOUSE; 16];
            let mut n = list.len() as u32;
            let got = GetRegisteredRawInputDevices(list.as_mut_ptr(), &mut n, DEVICE);
            if got != u32::MAX && list[..(got as usize).min(16)].iter().any(|d| d.usUsagePage == 1 && d.usUsage == 2 && d.hwndTarget == hwnd) {
                return;
            }
            let dev = RAWINPUTDEVICE { hwndTarget: hwnd, ..MOUSE };
            RegisterRawInputDevices(&dev, 1, DEVICE);
        }
    }

    /// A packet with no device behind it was made by a program, not a hand.
    fn from_hand(r: &RAWINPUT) -> bool {
        r.header.dwType == RIM_TYPEMOUSE && !r.header.hDevice.is_null()
    }

    /// The mouse that sent the latest packet.
    static HAND: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

    pub(crate) fn hand() -> Option<windows_sys::Win32::Foundation::HANDLE> {
        let h = HAND.load(std::sync::atomic::Ordering::Relaxed);
        (h != 0).then_some(h as _)
    }

    fn take_packets(buf: &mut [u64], out: &mut Vec<RAWMOUSE>) {
        loop {
            let mut size = size_of_val(buf) as u32;
            // SAFETY: Windows fills at most `size` bytes of an 8-byte aligned
            // buffer and returns how many packets are in it.
            let n = unsafe { GetRawInputBuffer(buf.as_mut_ptr().cast(), &mut size, HEADER) };
            if n == 0 || n == u32::MAX {
                return;
            }
            let start = buf.as_ptr().cast::<u8>();
            let mut at = 0usize;
            for _ in 0..n {
                if at + size_of::<RAWINPUT>() > size_of_val(buf) {
                    break;
                }
                // SAFETY: in bounds by the check above. Packets start on 8-byte
                // steps, and any bit pattern is a valid RAWINPUT.
                let r = unsafe { &*start.add(at).cast::<RAWINPUT>() };
                if from_hand(r) {
                    HAND.store(r.header.hDevice as isize, std::sync::atomic::Ordering::Relaxed);
                    // SAFETY: checked to be a mouse packet.
                    out.push(unsafe { r.data.mouse });
                }
                let len = r.header.dwSize as usize;
                if len == 0 {
                    break;
                }
                at += len.next_multiple_of(8);
            }
        }
    }

    unsafe extern "system" fn on_message(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        // Packets that arrived after the batch was taken.
        if msg == WM_INPUT {
            // SAFETY: Windows fills at most `size` bytes of a RAWINPUT, which is
            // only read after checking it is a mouse packet.
            unsafe {
                let mut input: RAWINPUT = zeroed();
                let mut size = size_of::<RAWINPUT>() as u32;
                let got = GetRawInputData(l as _, RID_INPUT, (&raw mut input).cast(), &mut size, HEADER);
                if got != u32::MAX && got > 0 && from_hand(&input) {
                    let m = input.data.mouse;
                    // A panic must not cross into Windows.
                    catch_unwind(AssertUnwindSafe(|| {
                        TARGET.with(|t| {
                            if let Some(s) = &*t.borrow() {
                                let mut e = lock(s);
                                let now = e.now_ms();
                                on_mouse(&mut e, &m, now);
                            }
                        });
                    }))
                    .ok();
                }
            }
        }
        unsafe { DefWindowProcW(hwnd, msg, w, l) }
    }

    /// Down and up flags for left, right, middle and the two side buttons.
    const BUTTONS: [(u32, u32); 5] = [(0x1, 0x2), (0x4, 0x8), (0x10, 0x20), (0x40, 0x80), (0x100, 0x200)];

    fn on_mouse(e: &mut Engine, m: &RAWMOUSE, t_ms: f64) {
        const ABSOLUTE: u16 = 1; // tablets and remote desktop
        // Here, where every packet passes, so no release is missed.
        // SAFETY: both views of this union are plain integers.
        let f = u32::from(unsafe { m.Anonymous.Anonymous.usButtonFlags });
        let when = (LOOKED.get().0, t_ms.max(LOOKED.get().1));
        for (b, (down, up)) in BUTTONS.iter().enumerate() {
            if f & (down | up) != 0
                && let Some(fault) = PRESSED.with(|p| p.borrow_mut().packet(when, b, f & down != 0, f & up != 0))
            {
                e.click_fault(b, fault);
            }
        }
        if m.usFlags & ABSOLUTE != 0 {
            return;
        }
        // SAFETY: both views of this union are plain integers.
        let buttons = u32::from(unsafe { m.Anonymous.Anonymous.usButtonFlags });
        let (down, up) = BUTTONS[usize::from(e.profile.prefs.fire).min(4)];
        let (down, up) = (buttons & down != 0, buttons & up != 0);
        let out = [f64::from(m.lLastX), f64::from(m.lLastY)];
        // The engine works out what the hand did from the curve in the driver.
        let curved = matches!(e.driver, DriverState::Live | DriverState::Sending);
        let left = if down { Some(true) } else if up { Some(false) } else { None };
        e.on_mouse(MouseEvent { t_ms, raw: out, out, curved, left });
        // A very quick click can arrive as one packet.
        if down && up {
            e.on_mouse(MouseEvent { t_ms, left: Some(false), ..Default::default() });
        }
    }

    /// First-person games hide the pointer while you aim and show it in menus.
    pub fn pointer_hidden() -> bool {
        // SAFETY: fills a local struct whose size is set as required.
        unsafe {
            let mut c: CURSORINFO = zeroed();
            c.cbSize = size_of::<CURSORINFO>() as u32;
            // Some games hide it, and some swap it for no picture at all.
            GetCursorInfo(&mut c) != 0 && (c.flags == 0 || c.hCursor.is_null())
        }
    }

    /// The window in front: its title, and whether it fills its monitor. This is
    /// what the taskbar knows. Nothing inside the other program is read.
    pub fn front() -> Option<Front> {
        // SAFETY: every call fills a local of the size it is told.
        unsafe {
            let w = GetForegroundWindow();
            if w.is_null() {
                return None;
            }
            let mut text = [0u16; 256];
            let n = GetWindowTextW(w, text.as_mut_ptr(), 256).max(0) as usize;
            let mut pid = 0;
            GetWindowThreadProcessId(w, &mut pid);
            let monitor = MonitorFromWindow(w, MONITOR_DEFAULTTONEAREST);
            let mut info: MONITORINFO = zeroed();
            info.cbSize = size_of::<MONITORINFO>() as u32;
            let mut r: RECT = zeroed();
            let fills = GetMonitorInfoW(monitor, &mut info) != 0
                && GetWindowRect(w, &mut r) != 0
                && r.left <= info.rcMonitor.left
                && r.top <= info.rcMonitor.top
                && r.right >= info.rcMonitor.right
                && r.bottom >= info.rcMonitor.bottom;
            Some(Front { title: String::from_utf16_lossy(&text[..n]), exe: exe_of(pid), monitor: monitor as isize, fills, ours: pid == GetCurrentProcessId() })
        }
    }

    /// The program's file name from Windows' own list of what is running, the one
    /// Task Manager shows. The program itself is never opened, so an anti-cheat
    /// has nothing to object to. Remembered until another window comes forward.
    fn exe_of(pid: u32) -> String {
        use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
        thread_local! {
            static LAST: RefCell<(u32, String)> = const { RefCell::new((0, String::new())) };
        }
        if let Some(known) = LAST.with(|l| (l.borrow().0 == pid).then(|| l.borrow().1.clone())) {
            return known;
        }
        let mut name = String::new();
        // SAFETY: the entry's size is set as required, and the list is closed once.
        unsafe {
            let list = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if list == INVALID_HANDLE_VALUE {
                return name;
            }
            let mut p: PROCESSENTRY32W = zeroed();
            p.dwSize = size_of::<PROCESSENTRY32W>() as u32;
            let mut more = Process32FirstW(list, &mut p) != 0;
            while more {
                if p.th32ProcessID == pid {
                    let n = p.szExeFile.iter().position(|c| *c == 0).unwrap_or(p.szExeFile.len());
                    name = String::from_utf16_lossy(&p.szExeFile[..n]);
                    break;
                }
                more = Process32NextW(list, &mut p) != 0;
            }
            CloseHandle(list);
        }
        LAST.with(|l| *l.borrow_mut() = (pid, name.clone()));
        name
    }

    /// A game with a strict anti-cheat is open, even in the background, or this
    /// app's own window is in front.
    pub fn in_use() -> bool {
        // SAFETY: only fills a local.
        let front = unsafe {
            let mut front = 0;
            GetWindowThreadProcessId(GetForegroundWindow(), &mut front);
            front
        };
        front == std::process::id() || strict_game_open()
    }

    /// A game with a strict anti-cheat is open, even in the background. Goes by
    /// Windows' own list, and says yes when that can't be read.
    pub fn strict_game_open() -> bool {
        use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
        // SAFETY: the entry's size is set as required, and the list is closed once.
        unsafe {
            let list = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if list == INVALID_HANDLE_VALUE {
                return true;
            }
            let mut p: PROCESSENTRY32W = zeroed();
            p.dwSize = size_of::<PROCESSENTRY32W>() as u32;
            let (mut more, mut found) = (Process32FirstW(list, &mut p) != 0, false);
            while more && !found {
                let n = p.szExeFile.iter().position(|c| *c == 0).unwrap_or(p.szExeFile.len());
                found = crate::tuner::is_cod(&String::from_utf16_lossy(&p.szExeFile[..n]));
                more = Process32NextW(list, &mut p) != 0;
            }
            CloseHandle(list);
            found
        }
    }

    /// Lets the game go first whenever this thread and it want the processor.
    pub fn run_quietly() {
        // SAFETY: only changes this thread's own priority.
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
    }

    /// Windows slows down minimized apps and their timers. The listener has to
    /// keep up with the mouse.
    fn keep_full_speed() {
        let mut s = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
            StateMask: 0,
        };
        // SAFETY: the size matches the struct. Older versions of Windows just say no.
        unsafe { SetProcessInformation(GetCurrentProcess(), ProcessPowerThrottling, (&raw mut s).cast(), size_of_val(&s) as u32) };
    }

    /// For when there is no window to show a message in.
    pub fn alert(text: &str) {
        // SAFETY: both strings are null terminated and outlive the call.
        unsafe { MessageBoxW(null_mut(), wide(text).as_ptr(), wide("CurvePaw").as_ptr(), MB_ICONERROR) };
    }

    /// A plain message that works even when the app's own window can't open.
    pub fn inform(text: &str) {
        // SAFETY: both strings are null terminated and outlive the call.
        unsafe { MessageBoxW(null_mut(), wide(text).as_ptr(), wide("CurvePaw").as_ptr(), MB_ICONINFORMATION | MB_SETFOREGROUND) };
    }

    /// True for Yes.
    pub fn ask(text: &str) -> bool {
        // SAFETY: as above.
        unsafe { MessageBoxW(null_mut(), wide(text).as_ptr(), wide("CurvePaw").as_ptr(), MB_YESNO | MB_ICONQUESTION | MB_SETFOREGROUND) == IDYES }
    }

    /// A copy with a data folder of its own is a separate app. It must not find,
    /// close or be closed by the one that is installed.
    pub fn own_name(base: &str) -> String {
        match std::env::var_os("CURVEPAW_DATA") {
            Some(d) => base.to_owned() + "-" + &d.to_string_lossy().replace(['\\', '/', ':'], "_"),
            None => base.to_owned(),
        }
    }

    /// Runs `then` when an update or the uninstaller needs this copy to close.
    pub fn when_asked_to_quit(then: impl FnOnce() + Send + 'static) {
        std::thread::spawn(move || {
            // SAFETY: waits on an event this thread made and keeps.
            unsafe {
                let h = CreateEventW(null(), 0, 0, wide(&own_name("CurvePawQuit")).as_ptr());
                if !h.is_null() && WaitForSingleObject(h, INFINITE) == 0 {
                    then();
                }
            }
        });
    }

    /// Major version and build, as Windows really is.
    pub fn version() -> (u32, u32) {
        use windows_sys::Wdk::System::SystemServices::RtlGetVersion;
        use windows_sys::Win32::System::SystemInformation::OSVERSIONINFOW;
        // SAFETY: fills a local whose size is set as required.
        unsafe {
            let mut v: OSVERSIONINFOW = zeroed();
            v.dwOSVersionInfoSize = size_of::<OSVERSIONINFOW>() as u32;
            RtlGetVersion(&mut v);
            (v.dwMajorVersion, v.dwBuildNumber)
        }
    }

    /// The graphics driver's OpenGL version and name, which the window needs.
    pub fn graphics() -> Option<(String, String)> {
        use windows_sys::Win32::Graphics::Gdi::{GetDC, ReleaseDC};
        use windows_sys::Win32::Graphics::OpenGL::*;
        // SAFETY: a hidden window of a built-in kind, and everything made here is
        // removed again in order. The texts are copied before that.
        unsafe {
            let w = CreateWindowExW(0, wide("STATIC").as_ptr(), null(), WS_POPUP, 0, 0, 8, 8, null_mut(), null_mut(), null_mut(), null());
            if w.is_null() {
                return None;
            }
            let dc = GetDC(w);
            let mut f: PIXELFORMATDESCRIPTOR = zeroed();
            f.nSize = size_of::<PIXELFORMATDESCRIPTOR>() as u16;
            f.nVersion = 1;
            f.dwFlags = PFD_DRAW_TO_WINDOW | PFD_SUPPORT_OPENGL | PFD_DOUBLEBUFFER;
            f.cColorBits = 32;
            let mut found = None;
            if SetPixelFormat(dc, ChoosePixelFormat(dc, &f), &f) != 0 {
                let gl = wglCreateContext(dc);
                if !gl.is_null() && wglMakeCurrent(dc, gl) != 0 {
                    let text = |what| {
                        let p = glGetString(what);
                        if p.is_null() { String::new() } else { std::ffi::CStr::from_ptr(p.cast()).to_string_lossy().into_owned() }
                    };
                    found = Some((text(GL_VERSION), text(GL_RENDERER)));
                    wglMakeCurrent(dc, null_mut());
                }
                if !gl.is_null() {
                    wglDeleteContext(gl);
                }
            }
            ReleaseDC(w, dc);
            DestroyWindow(w);
            found
        }
    }

    /// Custom Curve has its own driver, so both at once would stack.
    pub fn custom_curve_open() -> bool {
        ["Custom Curve LE", "Custom Curve", "Custom Curve Pro"].iter().any(|n| {
            // SAFETY: the title is null terminated and outlives the call.
            unsafe { !FindWindowW(null(), wide(n).as_ptr()).is_null() }
        })
    }

    /// "Enhance pointer precision" in Windows mouse settings.
    pub fn windows_acceleration_on() -> bool {
        let mut v = [0i32; 3];
        // SAFETY: SPI_GETMOUSE writes exactly three integers.
        unsafe { SystemParametersInfoW(SPI_GETMOUSE, 0, v.as_mut_ptr().cast(), 0) != 0 && v[2] != 0 }
    }

    /// Turns it off, the same way the switch in mouse settings does.
    pub fn turn_off_windows_acceleration() -> bool {
        let mut v = [0i32; 3];
        // SAFETY: this setting reads exactly three integers. Zeros mean none.
        unsafe { SystemParametersInfoW(SPI_SETMOUSE, 0, v.as_mut_ptr().cast(), SPIF_UPDATEINIFILE | SPIF_SENDCHANGE) != 0 }
    }

    /// "Animation effects" in Windows accessibility settings.
    pub fn animations_on() -> bool {
        let mut on = 1i32;
        // SAFETY: this setting writes exactly one BOOL.
        unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut on).cast(), 0) == 0 || on != 0 }
    }

    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    /// Where Task Manager keeps its own on and off switch for startup apps.
    const ALLOWED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

    fn startup_command() -> std::io::Result<String> {
        Ok(format!("\"{}\" --minimized", std::env::current_exe()?.display()))
    }

    fn run_value() -> Option<String> {
        let mut text = [0u16; 1024];
        let mut size = size_of_val(&text) as u32;
        // SAFETY: the size given is the buffer's own, in bytes.
        let code = unsafe {
            RegGetValueW(HKEY_CURRENT_USER, wide(RUN).as_ptr(), wide("CurvePaw").as_ptr(), RRF_RT_REG_SZ, null_mut(), text.as_mut_ptr().cast(), &mut size)
        };
        (code == 0).then(|| String::from_utf16_lossy(&text[..(size as usize / 2).min(1024)]).trim_end_matches('\0').to_owned())
    }

    pub fn starts_with_windows() -> bool {
        let mut v = [0u8; 12];
        let mut size = 12u32;
        // SAFETY: as above. A missing value means nobody turned it off.
        let found = unsafe {
            RegGetValueW(HKEY_CURRENT_USER, wide(ALLOWED).as_ptr(), wide("CurvePaw").as_ptr(), RRF_RT_REG_BINARY, null_mut(), v.as_mut_ptr().cast(), &mut size)
        } == 0;
        run_value().is_some() && !(found && v[0] & 1 == 1)
    }

    pub fn set_start_with_windows(on: bool) -> std::io::Result<()> {
        let delete = |key: &str| {
            // SAFETY: removes only this app's own value.
            unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, wide(key).as_ptr(), wide("CurvePaw").as_ptr()) }
        };
        let code = if on {
            let cmd = wide(&startup_command()?);
            // The person asked for it here, so an older "off" no longer counts.
            delete(ALLOWED);
            // SAFETY: the byte count matches the null-terminated UTF-16 buffer.
            unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, wide(RUN).as_ptr(), wide("CurvePaw").as_ptr(), REG_SZ, cmd.as_ptr().cast(), (cmd.len() * 2) as u32) }
        } else if run_value().is_some() {
            delete(RUN)
        } else {
            0
        };
        if code == 0 { Ok(()) } else { Err(std::io::Error::from_raw_os_error(code as i32)) }
    }

    /// Points the startup entry at this file if the app was moved.
    pub fn repair_startup() {
        if std::env::var_os("CURVEPAW_DATA").is_none() && starts_with_windows() && startup_command().is_ok_and(|c| run_value() != Some(c)) {
            set_start_with_windows(true).ok();
        }
    }

    /// False if CurvePaw is already running, in which case that one is shown.
    pub fn only_copy() -> bool {
        // SAFETY: the handle is kept open on purpose until the app exits.
        unsafe {
            CreateMutexW(null(), 0, wide(&own_name("CurvePawRunning")).as_ptr());
            if GetLastError() != ERROR_ALREADY_EXISTS {
                return true;
            }
            // The class keeps a folder called CurvePaw from matching.
            let w = FindWindowW(wide("Window Class").as_ptr(), wide("CurvePaw").as_ptr());
            if !w.is_null() {
                ShowWindow(w, SW_RESTORE);
                SetForegroundWindow(w);
            }
            false
        }
    }

    pub fn open_page(url: &str) {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        // SAFETY: opens a fixed web address in the default browser.
        unsafe { ShellExecuteW(null_mut(), wide("open").as_ptr(), wide(url).as_ptr(), null(), null(), SW_SHOWNORMAL) };
    }
}

/// Other systems: enough to build, test, and look at the window.
#[cfg(not(windows))]
mod other {
    pub fn listen(_: crate::engine::Shared) {}
    pub fn pointer_hidden() -> bool {
        false
    }
    pub fn front() -> Option<super::Front> {
        None
    }
    pub fn in_use() -> bool {
        false
    }
    pub fn strict_game_open() -> bool {
        false
    }
    pub fn run_quietly() {}
    pub fn repair_startup() {}
    pub fn alert(text: &str) {
        eprintln!("{text}");
    }
    pub fn inform(text: &str) {
        eprintln!("{text}");
    }
    pub fn ask(_: &str) -> bool {
        false
    }
    pub fn when_asked_to_quit(_: impl FnOnce() + Send + 'static) {}
    pub fn version() -> (u32, u32) {
        (10, 26100)
    }
    pub fn graphics() -> Option<(String, String)> {
        Some(("4.6".into(), "test".into()))
    }
    pub fn turn_off_windows_acceleration() -> bool {
        true
    }
    pub fn custom_curve_open() -> bool {
        false
    }
    pub fn windows_acceleration_on() -> bool {
        false
    }
    pub fn animations_on() -> bool {
        true
    }
    pub fn starts_with_windows() -> bool {
        false
    }
    pub fn set_start_with_windows(_: bool) -> std::io::Result<()> {
        Ok(())
    }
    pub fn only_copy() -> bool {
        true
    }
    pub fn open_page(_: &str) {}
}
#[cfg(not(windows))]
pub use other::*;

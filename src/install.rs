//! One-click setup: puts CurvePaw in its own folder, makes the shortcuts, asks
//! for a taskbar pin, updates and removes it, and installs Raw Accel's driver.
//!
//! CurvePaw itself goes in the person's own folders, so Windows has nothing to
//! ask. Only the mouse driver needs its permission.

/// How the taskbar pin went.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Pin {
    /// Windows is showing its own yes or no box.
    Asking,
    Done,
    Declined,
    /// This version of Windows only lets the person do it.
    ByHand,
}

/// The release this app is tested with, from Raw Accel's own page. Any other
/// file is refused.
#[cfg(windows)]
const RAW_ACCEL: &str = "https://github.com/RawAccelOfficial/rawaccel/releases/download/v1.7.1/RawAccel_v1.7.1.zip";
#[cfg(any(windows, test))]
const RAW_ACCEL_SHA256: &str = "770fe3ae0919ca3c4d412f58c985eb27f5434decad809f7e8206de4e8852eec4";

/// True if version `a` is newer than `b`. Only plain numbers with dots.
pub fn newer(a: &str, b: &str) -> bool {
    let parts = |s: &str| s.split('.').map(|p| p.parse::<u32>().unwrap_or(0)).collect::<Vec<_>>();
    parts(a) > parts(b)
}

#[cfg(windows)]
pub use imp::*;

#[cfg(windows)]
mod imp {
    use super::*;
    use crate::driver::{self, Problem};
    use crate::windows::{ask, inform, wide};
    use std::io;
    use std::mem::{size_of, zeroed};
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::ptr::{null, null_mut};
    use std::sync::OnceLock;
    use std::time::Duration;
    use windows::Foundation::AsyncStatus;
    use windows::UI::Shell::{ITaskbarManagerDesktopAppSupportStatics, TaskbarManager};
    use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
    use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, IPersistFile};
    use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
    use windows::Win32::UI::Shell::{
        FOLDERID_Desktop, FOLDERID_ProgramFiles, FOLDERID_Programs, FOLDERID_System, FOLDERID_UserProgramFiles, IShellLinkW, KF_FLAG_CREATE,
        SHGetKnownFolderPath, SetCurrentProcessExplicitAppUserModelID, ShellLink,
    };
    use windows::core::{GUID, HSTRING, Interface};
    use windows_future::IAsyncOperation;
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, FILETIME, GENERIC_READ, GENERIC_WRITE, GetLastError, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
    use windows_sys::Win32::System::Com::Urlmon::URLDownloadToFileW;
    use windows_sys::Win32::System::Console::{AttachConsole, FreeConsole, INPUT_RECORD, KEY_EVENT, WriteConsoleInputW};
    use windows_sys::Win32::System::Registry::*;
    use windows_sys::Win32::System::SystemInformation::{GetSystemTimeAsFileTime, GetTickCount64};
    use windows_sys::Win32::System::Threading::*;
    use windows_sys::Win32::UI::Shell::{SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
    use windows_sys::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow, SW_HIDE};

    const VERSION: &str = env!("CARGO_PKG_VERSION");
    /// What the taskbar knows this app by.
    const APP_ID: &str = "CurvePaw.CurvePaw";
    const ENTRY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\CurvePaw";
    const DRIVER_FOLDER: &str = "Raw Accel driver";
    const NO_WINDOW: u32 = CREATE_NO_WINDOW;

    /// Why this copy is running without being installed, if it couldn't be.
    static NOT_INSTALLED: OnceLock<String> = OnceLock::new();
    pub fn not_installed() -> Option<&'static str> {
        NOT_INSTALLED.get().map(String::as_str)
    }

    fn other(e: impl std::fmt::Display) -> io::Error {
        io::Error::other(e.to_string())
    }

    fn folder(id: &GUID) -> io::Result<PathBuf> {
        // SAFETY: Windows gives a null-terminated path, freed once after copying.
        unsafe {
            let p = SHGetKnownFolderPath(id, KF_FLAG_CREATE, None).map_err(other)?;
            let path = p.to_string().map_err(other);
            CoTaskMemFree(Some(p.0.cast()));
            Ok(path?.into())
        }
    }

    fn system(tool: &str) -> io::Result<PathBuf> {
        Ok(folder(&FOLDERID_System)?.join(tool))
    }

    /// Where the installed copy lives.
    pub fn home() -> io::Result<PathBuf> {
        Ok(folder(&FOLDERID_UserProgramFiles)?.join("CurvePaw").join("CurvePaw.exe"))
    }

    fn same_file(a: &Path, b: &Path) -> bool {
        a.canonicalize().is_ok_and(|a| b.canonicalize().is_ok_and(|b| a == b))
    }

    /// True when this is the installed copy.
    pub fn installed() -> bool {
        std::env::current_exe().is_ok_and(|e| home().is_ok_and(|h| same_file(&e, &h)))
    }

    fn start_link() -> io::Result<PathBuf> {
        Ok(folder(&FOLDERID_Programs)?.join("CurvePaw.lnk"))
    }
    fn doctor_link() -> io::Result<PathBuf> {
        Ok(folder(&FOLDERID_Programs)?.join("CurvePaw Doctor.lnk"))
    }
    fn desktop_link() -> io::Result<PathBuf> {
        Ok(folder(&FOLDERID_Desktop)?.join("CurvePaw.lnk"))
    }

    pub fn has_shortcut() -> bool {
        start_link().is_ok_and(|p| p.exists())
    }

    fn shortcut(at: &Path, exe: &Path, args: &str, about: &str, id: Option<&str>) -> io::Result<()> {
        // SAFETY: ordinary COM calls on objects owned by this function. Asking
        // for COM twice on one thread is allowed.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let make = || -> windows::core::Result<()> {
                let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
                link.SetPath(&HSTRING::from(exe))?;
                link.SetArguments(&HSTRING::from(args))?;
                link.SetDescription(&HSTRING::from(about))?;
                link.SetIconLocation(&HSTRING::from(exe), 0)?;
                if let Some(d) = exe.parent() {
                    link.SetWorkingDirectory(&HSTRING::from(d))?;
                }
                if let Some(id) = id {
                    let store: IPropertyStore = link.cast()?;
                    store.SetValue(&PKEY_AppUserModel_ID, &PROPVARIANT::from(id))?;
                    store.Commit()?;
                }
                link.cast::<IPersistFile>()?.Save(&HSTRING::from(at), true)
            };
            make().map_err(other)
        }
    }

    /// The Start menu entries. Windows needs the first one before it will pin.
    pub fn start_menu() -> io::Result<()> {
        let exe = home()?;
        shortcut(&start_link()?, &exe, "", "Mouse curve that learns how you aim", Some(APP_ID))?;
        shortcut(&doctor_link()?, &exe, "--doctor", "Finds and fixes problems with CurvePaw", None)
    }

    fn set_text(name: &str, value: &str) -> io::Result<()> {
        let v = wide(value);
        // SAFETY: the byte count matches the null-terminated buffer.
        let code = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, wide(ENTRY).as_ptr(), wide(name).as_ptr(), REG_SZ, v.as_ptr().cast(), (v.len() * 2) as u32) };
        if code == 0 { Ok(()) } else { Err(io::Error::from_raw_os_error(code as i32)) }
    }

    fn set_number(name: &str, value: u32) {
        // SAFETY: writes one 4-byte number.
        unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, wide(ENTRY).as_ptr(), wide(name).as_ptr(), REG_DWORD, (&raw const value).cast(), 4) };
    }

    /// Reads text out of the registry. Lists come back with their zeros.
    fn read_text(root: HKEY, key: &str, name: &str) -> Option<String> {
        let mut text = [0u16; 2048];
        let mut size = size_of::<[u16; 2048]>() as u32;
        // SAFETY: the size given is the buffer's own, in bytes.
        let code = unsafe {
            RegGetValueW(root, wide(key).as_ptr(), wide(name).as_ptr(), RRF_RT_REG_SZ | RRF_RT_REG_MULTI_SZ, null_mut(), text.as_mut_ptr().cast(), &mut size)
        };
        (code == 0).then(|| String::from_utf16_lossy(&text[..size as usize / 2]).trim_end_matches('\0').to_owned())
    }

    /// Where Steam keeps each account's game settings.
    pub fn steam_folder() -> Option<PathBuf> {
        read_text(HKEY_CURRENT_USER, r"Software\Valve\Steam", "SteamPath").map(PathBuf::from).filter(|p| p.is_absolute())
    }

    /// Puts it in Settings, Apps, so it can be removed like anything else.
    fn register(exe: &Path) -> io::Result<()> {
        let path = exe.display();
        set_text("DisplayName", "CurvePaw")?;
        set_text("DisplayVersion", VERSION)?;
        set_text("DisplayIcon", &path.to_string())?;
        set_text("Publisher", "CurvePaw")?;
        set_text("URLInfoAbout", "https://github.com/catshapedloser/curvepaw")?;
        set_text("InstallLocation", &exe.parent().unwrap_or(exe).display().to_string())?;
        set_text("UninstallString", &format!("\"{path}\" --uninstall"))?;
        set_text("QuietUninstallString", &format!("\"{path}\" --uninstall --quiet"))?;
        set_number("NoModify", 1);
        set_number("NoRepair", 1);
        set_number("EstimatedSize", std::fs::metadata(exe).map_or(0, |m| (m.len() / 1024) as u32));
        Ok(())
    }

    fn running() -> bool {
        // SAFETY: opens and closes a handle by name.
        unsafe {
            let h = OpenMutexW(PROCESS_SYNCHRONIZE, 0, wide(&crate::windows::own_name("CurvePawRunning")).as_ptr());
            if h.is_null() {
                return false;
            }
            CloseHandle(h);
            true
        }
    }

    /// Asks the running copy to save and close, and waits for it.
    fn close_running() -> bool {
        if !running() {
            return true;
        }
        // SAFETY: opens, signals and closes one event.
        unsafe {
            let h = OpenEventW(EVENT_MODIFY_STATE, 0, wide(&crate::windows::own_name("CurvePawQuit")).as_ptr());
            if !h.is_null() {
                SetEvent(h);
                CloseHandle(h);
            }
        }
        (0..100).any(|_| {
            std::thread::sleep(Duration::from_millis(100));
            !running()
        })
    }

    enum Stop {
        /// Something else has to be closed first.
        Busy,
        Failed(io::Error),
    }
    impl From<io::Error> for Stop {
        fn from(e: io::Error) -> Self {
            Stop::Failed(e)
        }
    }

    /// Copies this file into place. An older file never replaces a newer one.
    fn put_in_place(here: &Path, home: &Path) -> Result<(), Stop> {
        let first = !home.exists();
        if let Some(d) = home.parent() {
            std::fs::create_dir_all(d)?;
        }
        let bytes = std::fs::read(here)?;
        if std::fs::read(home).ok().as_ref() != Some(&bytes) {
            if !first && read_text(HKEY_CURRENT_USER, ENTRY, "DisplayVersion").is_some_and(|v| newer(&v, VERSION)) {
                return Ok(());
            }
            if !close_running() {
                return Err(Stop::Busy);
            }
            let (new, old) = (home.with_extension("new"), home.with_extension("old"));
            std::fs::write(&new, &bytes)?;
            // Virus scanners can hold a new file for a moment. A file in use
            // can't be replaced, but it can be moved out of the way.
            let mut last = Ok(());
            for _ in 0..20 {
                std::fs::remove_file(&old).ok();
                std::fs::rename(home, &old).ok();
                last = std::fs::rename(&new, home);
                if last.is_ok() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(250));
            }
            if last.is_err() && !home.exists() {
                std::fs::rename(&old, home).ok();
            }
            last?;
            std::fs::remove_file(&old).ok();
        }
        start_menu()?;
        // Only the first time, so one that was deleted stays deleted.
        if first {
            shortcut(&desktop_link()?, home, "", "Mouse curve that learns how you aim", Some(APP_ID))?;
        }
        register(home)?;
        Ok(())
    }

    fn open(exe: &Path, args: &[String]) -> io::Result<()> {
        // SAFETY: lets the copy being opened come to the front.
        unsafe { AllowSetForegroundWindow(ASFW_ANY) };
        Command::new(exe).args(args).current_dir(exe.parent().unwrap_or(exe)).spawn().map(|_| ())
    }

    /// Runs first. Gives an exit code when this run was only for setup.
    pub fn begin(data: &Path) -> Option<i32> {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let has = |a: &str| args.iter().any(|x| x == a);
        match args.first().map(String::as_str) {
            Some("--install-driver") => return Some(place_driver(Path::new(args.get(1).map_or("", String::as_str)))),
            Some("--get-driver") => {
                return Some(match get_driver(|_| {}) {
                    Ok(()) => 0,
                    Err(why) => {
                        if !has("--quiet") {
                            crate::windows::alert(&why);
                        }
                        1
                    }
                });
            }
            Some("--update") => return Some(match crate::update::now() {
                Ok(false) => 0,
                Ok(true) => 2,
                Err(_) => 1,
            }),
            Some("--uninstall") => return Some(uninstall(data, has("--quiet"))),
            Some("--quit") => return Some(i32::from(!close_running())),
            _ => {}
        }
        // SAFETY: the name is a constant.
        unsafe { SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(APP_ID)).ok() };
        if cfg!(debug_assertions) || has("--portable") || has("--doctor") || std::env::var_os("CURVEPAW_DATA").is_some() {
            return None;
        }
        let (here, home) = match (std::env::current_exe(), home()) {
            (Ok(a), Ok(b)) => (a, b),
            (Err(e), _) | (_, Err(e)) => {
                NOT_INSTALLED.set(e.to_string()).ok();
                return None;
            }
        };
        if same_file(&here, &home) {
            std::fs::remove_file(home.with_extension("old")).ok();
            return None;
        }
        match put_in_place(&here, &home).and_then(|()| Ok(open(&home, &args)?)) {
            Ok(()) => Some(0),
            // An update nobody asked for just now stays quiet and tries later.
            Err(Stop::Busy) if has("--updated") => Some(1),
            Err(Stop::Failed(_)) if has("--updated") && home.exists() => Some(i32::from(open(&home, &args).is_err())),
            Err(Stop::Busy) => {
                crate::windows::alert("CurvePaw is open and couldn't be closed. Use File, Exit in its window, then open this file again.");
                Some(1)
            }
            // Better to run from here than not at all.
            Err(Stop::Failed(e)) => {
                NOT_INSTALLED.set(e.to_string()).ok();
                None
            }
        }
    }

    fn uninstall(data: &Path, quiet: bool) -> i32 {
        if !quiet && !ask("Remove CurvePaw from this PC?\n\nYour mouse goes back to how it was before.") {
            return 0;
        }
        if !close_running() {
            if !quiet {
                crate::windows::alert("CurvePaw is still open. Use File, Exit in its window, then try again.");
            }
            return 1;
        }
        if driver::read().is_ok_and(|b| driver::is_ours(&b)) {
            let old = std::fs::read(data.join("raw-accel-before.bin")).ok();
            driver::restore(old.as_deref()).ok();
        }
        crate::windows::set_start_with_windows(false).ok();
        for link in [start_link(), doctor_link(), desktop_link()].into_iter().flatten() {
            std::fs::remove_file(link).ok();
        }
        // SAFETY: removes only this app's own entry.
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, wide(ENTRY).as_ptr()) };
        if !quiet && ask("Delete what it learned about your aim too?\n\nChoose No to keep it in case you come back.") {
            std::fs::remove_dir_all(data).ok();
        }
        if !quiet {
            let mut text = String::from("CurvePaw is removed.");
            if let Some(d) = driver_folder() {
                text += &format!("\n\nThe Raw Accel driver is still installed, and does nothing on its own. To remove it too, run uninstaller.exe in this folder:\n{}", d.display());
            }
            inform(&text);
        }
        // A program can't delete itself while it runs, so this waits a moment.
        // Only its own files are named, never a whole folder tree.
        if let (Ok(home), Ok(cmd)) = (home(), system("cmd.exe"))
            && let Some(dir) = home.parent()
        {
            Command::new(cmd)
                .raw_arg(r#"/d /s /c "ping -n 3 127.0.0.1 >nul & del /f /q "%CURVEPAW_DIR%\CurvePaw.exe" "%CURVEPAW_DIR%\CurvePaw.old" "%CURVEPAW_DIR%\CurvePaw.new" & rd "%CURVEPAW_DIR%"""#)
                .env("CURVEPAW_DIR", dir)
                .current_dir(std::env::temp_dir())
                .creation_flags(NO_WINDOW)
                .spawn()
                .ok();
        }
        0
    }

    // The taskbar.

    /// A pin request Windows is still showing.
    pub struct PinJob(IAsyncOperation<bool>);

    impl PinJob {
        pub fn state(&self) -> Pin {
            match self.0.Status() {
                Ok(AsyncStatus::Started) => Pin::Asking,
                Ok(AsyncStatus::Completed) if self.0.GetResults().unwrap_or(false) => Pin::Done,
                Ok(AsyncStatus::Completed) => Pin::Declined,
                _ => Pin::ByHand,
            }
        }
    }

    /// The taskbar, if this version of Windows lets an app like this one ask for
    /// a pin. Otherwise the step that said no.
    fn taskbar() -> Result<TaskbarManager, String> {
        use windows::ApplicationModel::{LimitedAccessFeatureStatus, LimitedAccessFeatures};
        let why = |step: &str, e: windows::core::Error| format!("{step}: {e}");
        // Older versions of Windows keep this for approved apps.
        let status = LimitedAccessFeatures::TryUnlockFeature(&HSTRING::from("com.microsoft.windows.taskbar.pin"), &HSTRING::new(), &HSTRING::new())
            .and_then(|g| g.Status())
            .map_err(|e| why("access", e))?;
        if status != LimitedAccessFeatureStatus::Available && status != LimitedAccessFeatureStatus::AvailableWithoutToken {
            return Err(format!("only approved apps ({})", status.0));
        }
        windows::core::factory::<TaskbarManager, ITaskbarManagerDesktopAppSupportStatics>().map_err(|e| why("desktop apps", e))?;
        TaskbarManager::GetDefault().map_err(|e| why("taskbar", e))
    }

    /// For the doctor's report.
    pub fn pin_note() -> String {
        match taskbar() {
            Ok(bar) => format!("can ask, allowed now: {}", bar.IsPinningAllowed().unwrap_or(false)),
            Err(why) => format!("by hand, {why}"),
        }
    }

    /// Asks Windows to pin this app. Windows shows its own question, and needs
    /// the window in front and the Start menu entry in place. Call it from the
    /// window's own thread.
    pub fn ask_for_pin() -> Option<PinJob> {
        let bar = taskbar().ok()?;
        if !bar.IsPinningAllowed().unwrap_or(false) {
            return None;
        }
        bar.RequestPinCurrentAppAsync().ok().map(PinJob)
    }

    // The mouse driver.

    const SERVICE: &str = r"SYSTEM\CurrentControlSet\Services\rawaccel";
    const MICE: &str = r"SYSTEM\CurrentControlSet\Control\Class\{4d36e96f-e325-11ce-bfc1-08002be10318}";

    /// Windows knows about the driver, whether or not it is running yet.
    fn driver_listed() -> bool {
        read_text(HKEY_LOCAL_MACHINE, SERVICE, "ImagePath").is_some() || read_text(HKEY_LOCAL_MACHINE, SERVICE, "DisplayName").is_some()
    }
    fn driver_on_mice() -> bool {
        read_text(HKEY_LOCAL_MACHINE, MICE, "UpperFilters").is_some_and(|f| f.split('\0').any(|x| x.eq_ignore_ascii_case("rawaccel")))
    }

    /// Custom Curve's driver sits on the mice too, even with its window closed.
    pub fn custom_curve_driver() -> bool {
        read_text(HKEY_LOCAL_MACHINE, MICE, "UpperFilters").is_some_and(|f| f.split('\0').any(|x| x.eq_ignore_ascii_case("ccmouse")))
    }

    /// 100 ns steps since the PC last started, and since the driver was put in.
    fn ages() -> Option<(u64, u64)> {
        // SAFETY: every call fills a local.
        unsafe {
            let mut key: HKEY = null_mut();
            if RegOpenKeyExW(HKEY_LOCAL_MACHINE, wide(SERVICE).as_ptr(), 0, KEY_READ, &mut key) != 0 {
                return None;
            }
            let mut at: FILETIME = zeroed();
            let code = RegQueryInfoKeyW(
                key, null_mut(), null_mut(), null(), null_mut(), null_mut(), null_mut(), null_mut(), null_mut(), null_mut(), null_mut(), &mut at,
            );
            RegCloseKey(key);
            let mut now: FILETIME = zeroed();
            GetSystemTimeAsFileTime(&mut now);
            let whole = |f: FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
            (code == 0).then(|| (GetTickCount64() * 10_000, whole(now).saturating_sub(whole(at))))
        }
    }

    /// What has to happen before the driver can be used.
    #[derive(Clone, Copy, PartialEq, Debug)]
    pub enum Driver {
        Ready,
        Missing,
        /// It's in place, and starts working after a restart.
        Restart,
        /// It's in place and the PC was restarted, but Windows isn't loading it.
        Stuck,
        /// Another version that this app can't use.
        Other,
    }

    pub fn driver_state() -> Driver {
        match driver::check() {
            Ok(()) => Driver::Ready,
            Err(Problem::Version(..)) if !driver_listed() => Driver::Missing,
            Err(Problem::Version(..)) => Driver::Other,
            Err(_) if !driver_listed() || !driver_on_mice() => Driver::Missing,
            Err(_) if ages().is_some_and(|(up, placed)| placed > up) => Driver::Stuck,
            Err(_) => Driver::Restart,
        }
    }

    fn driver_folder() -> Option<PathBuf> {
        let d = folder(&FOLDERID_ProgramFiles).ok()?.join(DRIVER_FOLDER);
        find(&d, "uninstaller.exe", 3)?.parent().map(Path::to_owned)
    }

    /// The processor this PC really has, even when it is imitating another.
    pub fn is_x64() -> bool {
        let (mut p, mut native) = (0u16, 0u16);
        // SAFETY: fills two locals. 0x8664 is AMD64.
        unsafe { IsWow64Process2(GetCurrentProcess(), &mut p, &mut native) == 0 || native == 0x8664 }
    }

    pub fn sha256(bytes: &[u8]) -> Option<String> {
        let mut hash = [0u8; 32];
        // SAFETY: both lengths match their buffers.
        let code = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, null(), 0, bytes.as_ptr(), bytes.len() as u32, hash.as_mut_ptr(), 32) };
        (code == 0).then(|| hash.iter().map(|b| format!("{b:02x}")).collect())
    }

    /// Downloads one file.
    pub fn fetch(from: &str, to: &Path) -> Result<(), String> {
        // SAFETY: both strings are null terminated and outlive the call.
        let code = unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            URLDownloadToFileW(null_mut(), wide(from).as_ptr(), wide(&to.to_string_lossy()).as_ptr(), 0, null_mut())
        };
        if code == 0 { Ok(()) } else { Err(format!("The download failed ({code:#x}).")) }
    }

    /// Gets Raw Accel from its own page, checks it is the exact file this app was
    /// tested with, and installs its signed driver. Windows asks for permission.
    pub fn get_driver(step: impl Fn(&str)) -> Result<(), String> {
        if !is_x64() {
            return Err("This PC has an ARM processor, and Raw Accel's driver download only supports Intel and AMD. Practice still works.".into());
        }
        step("Getting Raw Accel from its own page...");
        let file = std::env::temp_dir().join(format!("curvepaw-raw-accel-{}.zip", std::process::id()));
        let result = if fetch(RAW_ACCEL, &file).is_err() {
            Err("I couldn't download Raw Accel. Check your internet connection, then try again.".to_owned())
        } else if !std::fs::read(&file).is_ok_and(|b| sha256(&b).as_deref() == Some(RAW_ACCEL_SHA256)) {
            Err("The Raw Accel download wasn't the file I expected, so I didn't open it. Try again later.".to_owned())
        } else {
            step("Windows will ask for permission. Choose Yes.");
            as_admin(&file)
        };
        std::fs::remove_file(&file).ok();
        result
    }

    /// Starts this app again with permission, only to put the driver in place.
    fn as_admin(zip: &Path) -> Result<(), String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let (verb, exe, args) = (wide("runas"), wide(&exe.to_string_lossy()), wide(&format!("--install-driver \"{}\"", zip.display())));
        // SAFETY: the strings outlive the call, and the handle is closed once.
        let code = unsafe {
            let mut s: SHELLEXECUTEINFOW = zeroed();
            s.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
            s.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
            s.lpVerb = verb.as_ptr();
            s.lpFile = exe.as_ptr();
            s.lpParameters = args.as_ptr();
            s.nShow = SW_HIDE;
            if ShellExecuteExW(&mut s) == 0 {
                return Err(if GetLastError() == ERROR_CANCELLED {
                    "Windows needs a Yes from you to install the driver. Nothing was changed.".into()
                } else {
                    format!("Windows wouldn't start the driver setup: {}", io::Error::last_os_error())
                });
            }
            WaitForSingleObject(s.hProcess, 120_000);
            let mut code = 0;
            GetExitCodeProcess(s.hProcess, &mut code);
            CloseHandle(s.hProcess);
            code
        };
        match code {
            0 => Ok(()),
            2 => Err("The Raw Accel download changed while it was being checked, so I didn't open it.".into()),
            3 => Err("Windows couldn't unpack Raw Accel. Check that your disk isn't full.".into()),
            _ => Err("Raw Accel's installer didn't finish. Use Help, Get the Raw Accel driver to install it by hand.".into()),
        }
    }

    fn find(dir: &Path, name: &str, deep: u32) -> Option<PathBuf> {
        let mut inside = vec![];
        for e in std::fs::read_dir(dir).ok()?.flatten() {
            if e.file_name().eq_ignore_ascii_case(name) {
                return Some(e.path());
            }
            if deep > 0 && e.file_type().is_ok_and(|t| t.is_dir()) {
                inside.push(e.path());
            }
        }
        inside.iter().find_map(|d| find(d, name, deep - 1))
    }

    /// The part that runs with permission. It checks the file again, and unpacks
    /// it where only an administrator can change it before running anything.
    fn place_driver(zip: &Path) -> i32 {
        let Some(bytes) = std::fs::read(zip).ok().filter(|b| sha256(b).as_deref() == Some(RAW_ACCEL_SHA256)) else { return 2 };
        let unpack = || -> io::Result<PathBuf> {
            let dir = folder(&FOLDERID_ProgramFiles)?.join(DRIVER_FOLDER);
            std::fs::create_dir_all(&dir)?;
            let copy = dir.join("package.zip");
            std::fs::write(&copy, &bytes)?;
            let done = Command::new(system("tar.exe")?).arg("-xf").arg(&copy).arg("-C").arg(&dir).creation_flags(NO_WINDOW).status();
            std::fs::remove_file(&copy).ok();
            if !done?.success() {
                return Err(io::ErrorKind::InvalidData.into());
            }
            find(&dir, "installer.exe", 3).ok_or_else(|| io::ErrorKind::NotFound.into())
        };
        let Ok(installer) = unpack() else { return 3 };
        let Some(dir) = installer.parent() else { return 3 };
        let Ok(mut child) = Command::new(&installer).current_dir(dir).creation_flags(NO_WINDOW).spawn() else { return 4 };
        for _ in 0..300 {
            std::thread::sleep(Duration::from_millis(200));
            match child.try_wait() {
                Ok(None) => press_a_key(child.id()),
                _ => break,
            }
        }
        if matches!(child.try_wait(), Ok(None)) {
            child.kill().ok();
        }
        if driver_listed() && driver_on_mice() { 0 } else { 4 }
    }

    /// Raw Accel's installer ends with "Press any key to close this window".
    /// It has no window here, so the key goes straight to its console.
    fn press_a_key(pid: u32) {
        // SAFETY: the records are fully set up, and every handle is closed.
        unsafe {
            if AttachConsole(pid) == 0 {
                return;
            }
            let h = CreateFileW(wide("CONIN$").as_ptr(), GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE, null(), OPEN_EXISTING, 0, null_mut());
            if h != INVALID_HANDLE_VALUE {
                let mut keys: [INPUT_RECORD; 2] = zeroed();
                for (i, k) in keys.iter_mut().enumerate() {
                    k.EventType = KEY_EVENT as u16;
                    k.Event.KeyEvent.bKeyDown = i32::from(i == 0);
                    k.Event.KeyEvent.wRepeatCount = 1;
                    k.Event.KeyEvent.wVirtualKeyCode = 0x20;
                    k.Event.KeyEvent.uChar.UnicodeChar = 0x20;
                }
                let mut n = 0;
                WriteConsoleInputW(h, keys.as_ptr(), 2, &mut n);
                CloseHandle(h);
            }
            FreeConsole();
        }
    }

    /// A real restart. Shutting down and starting again keeps parts of Windows
    /// asleep, so the driver wouldn't load.
    pub fn restart() -> io::Result<()> {
        Command::new(system("shutdown.exe")?).args(["/r", "/t", "3"]).creation_flags(NO_WINDOW).spawn().map(|_| ())
    }
}

/// Other systems: enough to build, test, and look at the window.
#[cfg(not(windows))]
mod other {
    use super::Pin;
    pub struct PinJob;
    impl PinJob {
        pub fn state(&self) -> Pin {
            Pin::ByHand
        }
    }
    #[derive(Clone, Copy, PartialEq, Debug)]
    pub enum Driver {
        Ready,
        Missing,
        Restart,
        Stuck,
        Other,
    }
    pub fn steam_folder() -> Option<std::path::PathBuf> {
        None
    }
    pub fn begin(_: &std::path::Path) -> Option<i32> {
        None
    }
    pub fn not_installed() -> Option<&'static str> {
        None
    }
    pub fn installed() -> bool {
        true
    }
    pub fn has_shortcut() -> bool {
        true
    }
    pub fn start_menu() -> std::io::Result<()> {
        Ok(())
    }
    pub fn pin_note() -> String {
        "by hand".into()
    }
    pub fn ask_for_pin() -> Option<PinJob> {
        None
    }
    pub fn driver_state() -> Driver {
        Driver::Missing
    }
    pub fn custom_curve_driver() -> bool {
        false
    }
    pub fn is_x64() -> bool {
        true
    }
    pub fn get_driver(_: impl Fn(&str)) -> Result<(), String> {
        Err("This only works on Windows.".into())
    }
    pub fn restart() -> std::io::Result<()> {
        Ok(())
    }
}
#[cfg(not(windows))]
pub use other::*;

#[cfg(test)]
mod tests {
    use super::*;

    /// Windows shows these in the file's properties. Made from app.rc by hand,
    /// so they are easy to forget.
    #[test]
    fn the_file_details_have_this_version() {
        let v = env!("CARGO_PKG_VERSION");
        let wide: Vec<u8> = v.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
        let res = include_bytes!("../assets/app.res");
        assert_eq!(res.windows(wide.len()).filter(|w| *w == wide).count(), 2, "run release.sh or rc.exe on assets/app.rc");
        assert!(include_str!("../assets/app.rc").contains(&format!("FILEVERSION {},0", v.replace('.', ","))));
    }

    #[test]
    fn versions_compare_by_number() {
        assert!(newer("0.10.0", "0.9.9") && newer("1.0", "0.9.9") && newer("0.3.1", "0.3.0"));
        assert!(!newer("0.3.0", "0.3.0") && !newer("0.2.9", "0.3.0") && !newer("", "0.3.0"));
    }

    #[test]
    fn the_driver_file_is_pinned() {
        assert!(RAW_ACCEL_SHA256.len() == 64 && RAW_ACCEL_SHA256.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
    }
}

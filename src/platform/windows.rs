//! Win32 backend: monitors, top-level windows, moving them, starting programs.

use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::path::Path;
use std::process::Command;

use anyhow::{Result, bail};
use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows_sys::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MONITORINFOEXW, MonitorFromWindow,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GWL_EXSTYLE, GetClassNameW, GetWindow, GetWindowLongPtrW, GetWindowPlacement, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, IsWindow, IsWindowVisible, MONITORINFOF_PRIMARY, SW_MAXIMIZE, SW_RESTORE, SW_SHOWMAXIMIZED, SW_SHOWMINIMIZED, SW_SHOWMINNOACTIVE,
    SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos, ShowWindow, WINDOWPLACEMENT, WS_EX_TOOLWINDOW,
};
use windows_sys::core::BOOL;

use super::{Desktop, sort_monitors};
use crate::model::{Launch, Monitor, Rect, Window, WindowState, exe_file_name};

/// Shell windows that are always there and are not apps.
const SHELL_CLASSES: &[&str] = &["Progman", "WorkerW", "Shell_TrayWnd", "Shell_SecondaryTrayWnd"];
/// Hosts whose windows can't be matched or started by their exe.
const HOSTS: &[&str] = &["ApplicationFrameHost.exe", "TextInputHost.exe", "SystemSettings.exe"];

pub struct WindowsDesktop;

impl WindowsDesktop {
    pub fn new() -> Self {
        // Real pixels on every monitor. Fails harmlessly if already set (eframe sets it too).
        // SAFETY: no pointers involved.
        unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        Self
    }
}

fn rect(r: RECT) -> Rect {
    Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top)
}

fn wide_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

unsafe extern "system" fn on_monitor(hmon: HMONITOR, _: HDC, _: *mut RECT, out: LPARAM) -> BOOL {
    // SAFETY: `out` is the Vec passed by `monitors`, alive for the call.
    unsafe {
        let mut info: MONITORINFOEXW = zeroed();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(hmon, &mut info as *mut MONITORINFOEXW as *mut MONITORINFO) != 0 {
            (*(out as *mut Vec<Monitor>)).push(Monitor {
                device: wide_to_string(&info.szDevice),
                primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
                bounds: rect(info.monitorInfo.rcMonitor),
                work_area: rect(info.monitorInfo.rcWork),
            });
        }
    }
    1
}

unsafe extern "system" fn on_window(hwnd: HWND, out: LPARAM) -> BOOL {
    // SAFETY: `out` is the Vec passed by `windows`, alive for the call.
    unsafe { (*(out as *mut Vec<HWND>)).push(hwnd) };
    1
}

fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    // SAFETY: buffer and its length match.
    let n = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

fn title(hwnd: HWND) -> String {
    // SAFETY: buffer and its length match.
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; len as usize + 1];
        let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }
}

fn exe_path(pid: u32) -> Option<String> {
    // SAFETY: the handle is closed before returning; buffer and length match.
    let direct = unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            None
        } else {
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len);
            CloseHandle(h);
            (ok != 0).then(|| String::from_utf16_lossy(&buf[..len as usize]))
        }
    };
    // Some programs (games that run as administrator, for one) refuse to be opened at all.
    // The system still tells anyone their image path by process id.
    direct.or_else(|| image_path_by_pid(pid).map(|p| dos_path(&p)))
}

/// The process's image path as `\Device\HarddiskVolumeN\...`, without opening it.
fn image_path_by_pid(pid: u32) -> Option<String> {
    use windows_sys::Wdk::System::SystemInformation::NtQuerySystemInformation;
    use windows_sys::Win32::Foundation::{HANDLE, UNICODE_STRING};
    const SYSTEM_PROCESS_ID_INFORMATION: i32 = 88;
    #[repr(C)]
    struct ProcessIdInformation {
        process_id: HANDLE,
        image_name: UNICODE_STRING,
    }
    let mut buf = vec![0u16; 32768];
    let mut info = ProcessIdInformation {
        process_id: pid as usize as HANDLE,
        image_name: UNICODE_STRING { Length: 0, MaximumLength: (buf.len() * 2) as u16 - 2, Buffer: buf.as_mut_ptr() },
    };
    // SAFETY: `info` points at a buffer of MaximumLength bytes that outlives the call.
    let status = unsafe {
        NtQuerySystemInformation(SYSTEM_PROCESS_ID_INFORMATION, (&raw mut info).cast(), size_of::<ProcessIdInformation>() as u32, std::ptr::null_mut())
    };
    if status < 0 || info.image_name.Length == 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&buf[..info.image_name.Length as usize / 2]))
}

/// Turn `\Device\HarddiskVolume7\Games\x.exe` into `D:\Games\x.exe`.
fn dos_path(nt: &str) -> String {
    use windows_sys::Win32::Storage::FileSystem::QueryDosDeviceW;
    for letter in b'A'..=b'Z' {
        let drive = format!("{}:", letter as char);
        let mut target = [0u16; 512];
        // SAFETY: the name is NUL-terminated and the buffer length is passed.
        let n = unsafe { QueryDosDeviceW(wide(&drive).as_ptr(), target.as_mut_ptr(), target.len() as u32) };
        if n == 0 {
            continue;
        }
        let device = wide_to_string(&target);
        if let Some(rest) = nt.strip_prefix(device.as_str()).filter(|r| r.starts_with('\\')) {
            return format!("{drive}{rest}");
        }
    }
    nt.to_string()
}

fn cloaked(hwnd: HWND) -> bool {
    let mut v: u32 = 0;
    // SAFETY: `v` is a u32 as DWMWA_CLOAKED expects.
    let hr = unsafe { DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED as u32, &mut v as *mut u32 as *mut c_void, 4) };
    hr == 0 && v != 0
}

/// The visible frame, without the invisible resize borders Windows 10 and 11 add.
fn frame_bounds(hwnd: HWND) -> Option<RECT> {
    // SAFETY: `r` is a RECT as DWMWA_EXTENDED_FRAME_BOUNDS expects.
    unsafe {
        let mut r: RECT = zeroed();
        let hr = DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS as u32, &mut r as *mut RECT as *mut c_void, size_of::<RECT>() as u32);
        (hr == 0).then_some(r)
    }
}

fn window_rect(hwnd: HWND) -> Option<RECT> {
    // SAFETY: `r` is a valid out pointer.
    unsafe {
        let mut r: RECT = zeroed();
        (GetWindowRect(hwnd, &mut r) != 0).then_some(r)
    }
}

fn placement(hwnd: HWND) -> Option<WINDOWPLACEMENT> {
    // SAFETY: `p` is a valid out pointer with its length set.
    unsafe {
        let mut p: WINDOWPLACEMENT = zeroed();
        p.length = size_of::<WINDOWPLACEMENT>() as u32;
        (GetWindowPlacement(hwnd, &mut p) != 0).then_some(p)
    }
}

fn monitor_info(hwnd: HWND) -> Option<MONITORINFO> {
    // SAFETY: `info` is a valid out pointer with its size set.
    unsafe {
        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut info: MONITORINFO = zeroed();
        info.cbSize = size_of::<MONITORINFO>() as u32;
        (GetMonitorInfoW(mon, &mut info) != 0).then_some(info)
    }
}

fn describe(hwnd: HWND, own_pid: u32) -> Option<Window> {
    // SAFETY: plain queries on a handle from EnumWindows; stale handles just fail.
    unsafe {
        if IsWindowVisible(hwnd) == 0 || !GetWindow(hwnd, GW_OWNER).is_null() {
            return None;
        }
        if GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW != 0 || cloaked(hwnd) {
            return None;
        }
        let title = title(hwnd);
        if title.is_empty() || SHELL_CLASSES.contains(&class_name(hwnd).as_str()) {
            return None;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == own_pid {
            return None;
        }
        let exe_path = exe_path(pid)?;
        if HOSTS.iter().any(|h| h.eq_ignore_ascii_case(exe_file_name(&exe_path))) {
            return None;
        }
        let p = placement(hwnd)?;
        let state = match p.showCmd as i32 {
            SW_SHOWMAXIMIZED => WindowState::Maximized,
            SW_SHOWMINIMIZED => WindowState::Minimized,
            _ => WindowState::Normal,
        };
        let r = if state == WindowState::Normal {
            rect(frame_bounds(hwnd).or_else(|| window_rect(hwnd))?)
        } else {
            // The restored rectangle is in workspace coordinates: relative to the
            // work area of the window's monitor rather than to the screen.
            let mut r = rect(p.rcNormalPosition);
            if let Some(m) = monitor_info(hwnd) {
                r.x += m.rcWork.left - m.rcMonitor.left;
                r.y += m.rcWork.top - m.rcMonitor.top;
            }
            r
        };
        Some(Window { id: hwnd as usize as u64, title, exe_path, rect: r, state })
    }
}

impl Desktop for WindowsDesktop {
    fn monitors(&self) -> Result<Vec<Monitor>> {
        let mut out: Vec<Monitor> = Vec::new();
        // SAFETY: the callback only runs during this call.
        let ok = unsafe { EnumDisplayMonitors(std::ptr::null_mut(), std::ptr::null(), Some(on_monitor), &mut out as *mut _ as LPARAM) };
        if ok == 0 {
            bail!("could not list the monitors");
        }
        sort_monitors(&mut out);
        Ok(out)
    }

    fn windows(&self) -> Result<Vec<Window>> {
        let mut handles: Vec<HWND> = Vec::new();
        // SAFETY: the callback only runs during this call.
        unsafe { EnumWindows(Some(on_window), &mut handles as *mut _ as LPARAM) };
        // SAFETY: no pointers involved.
        let own = unsafe { GetCurrentProcessId() };
        Ok(handles.into_iter().filter_map(|h| describe(h, own)).collect())
    }

    fn place(&self, window_id: u64, target: Rect, state: WindowState) -> Result<()> {
        let hwnd = window_id as usize as HWND;
        // SAFETY: Win32 refuses stale or foreign handles with an error, which we report.
        unsafe {
            if IsWindow(hwnd) == 0 {
                bail!("the window has closed");
            }
            ShowWindow(hwnd, SW_RESTORE);
            // Twice: moving to a monitor with another scale makes Windows resize the
            // window once it arrives, and the invisible borders change size with it.
            for _ in 0..2 {
                let (outer, frame) = (window_rect(hwnd), frame_bounds(hwnd));
                let (l, t, r, b) = match (outer, frame) {
                    (Some(o), Some(f)) => (f.left - o.left, f.top - o.top, o.right - f.right, o.bottom - f.bottom),
                    _ => (0, 0, 0, 0),
                };
                let ok = SetWindowPos(
                    hwnd,
                    std::ptr::null_mut(),
                    target.x - l,
                    target.y - t,
                    target.width + l + r,
                    target.height + t + b,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                if ok == 0 {
                    bail!("Windows refused to move it (it may run as administrator)");
                }
            }
            match state {
                WindowState::Normal => {}
                WindowState::Maximized => {
                    ShowWindow(hwnd, SW_MAXIMIZE);
                }
                WindowState::Minimized => {
                    ShowWindow(hwnd, SW_SHOWMINNOACTIVE);
                }
            }
        }
        Ok(())
    }

    fn launch(&self, launch: &Launch) -> Result<()> {
        let path = Path::new(&launch.path);
        let dir = path.parent().filter(|d| !d.as_os_str().is_empty());
        let mut cmd = Command::new(path);
        cmd.args(&launch.args);
        if let Some(dir) = dir {
            cmd.current_dir(dir);
        }
        match cmd.spawn() {
            Ok(_) => Ok(()),
            // Set to run as administrator, or asks for uiAccess: let the shell start it.
            Err(e) if e.raw_os_error() == Some(ERROR_ELEVATION_REQUIRED) => shell_start(&launch.path, &launch.args, dir),
            Err(e) => bail!("could not start {}: {e}", launch.path),
        }
    }
}

const ERROR_ELEVATION_REQUIRED: i32 = 740;

fn shell_start(path: &str, args: &[String], dir: Option<&Path>) -> Result<()> {
    use windows_sys::Win32::UI::Shell::{SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW};
    let quote = |a: &String| if a.is_empty() || a.contains([' ', '\t', '"']) { format!("\"{}\"", a.replace('"', "\\\"")) } else { a.clone() };
    let params = wide(&args.iter().map(quote).collect::<Vec<_>>().join(" "));
    let file = wide(path);
    let verb = wide("open");
    let dir = dir.map(|d| wide(&d.to_string_lossy()));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: verb.as_ptr(),
        lpFile: file.as_ptr(),
        lpParameters: params.as_ptr(),
        lpDirectory: dir.as_ref().map_or(std::ptr::null(), |d| d.as_ptr()),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    // SAFETY: every string is NUL-terminated and outlives the call.
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        bail!("could not start {path} as administrator: {}", std::io::Error::last_os_error());
    }
    Ok(())
}

/// Open a file or folder with its default program.
pub fn open(path: &Path) -> Result<()> {
    Command::new("explorer").arg(path).spawn()?;
    Ok(())
}

/// A release build has no console of its own. When started from a terminal, print there.
pub fn attach_console() {
    use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
    // SAFETY: no pointers involved; fails harmlessly without a parent console.
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

const BACKGROUND_MUTEX: &str = "Local\\paneful-background";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "Paneful";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// Being the one background app. Released when dropped.
pub struct Claim(windows_sys::Win32::Foundation::HANDLE);

impl Drop for Claim {
    fn drop(&mut self) {
        // SAFETY: our own handle, closed once.
        unsafe { CloseHandle(self.0) };
    }
}

/// `None` when another background app already runs.
pub fn claim_background() -> Option<Claim> {
    use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    let name = wide(BACKGROUND_MUTEX);
    // SAFETY: valid NUL-terminated name; the handle is owned by the Claim.
    unsafe {
        let h = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        if h.is_null() {
            return None;
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            CloseHandle(h);
            return None;
        }
        Some(Claim(h))
    }
}

pub fn background_running() -> bool {
    use windows_sys::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
    let name = wide(BACKGROUND_MUTEX);
    // SAFETY: valid NUL-terminated name; the handle is closed at once.
    unsafe {
        let h = OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, name.as_ptr());
        if h.is_null() {
            return false;
        }
        CloseHandle(h);
        true
    }
}

/// Start `paneful --background` now.
pub fn start_background() -> Result<()> {
    start_self(&["--background"])
}

/// Start another copy of this exe with `args`.
pub fn start_self(args: &[&str]) -> Result<()> {
    let exe = std::env::current_exe()?;
    match Command::new(&exe).args(args).spawn() {
        Ok(_) => Ok(()),
        // The installed exe asks for uiAccess, and only the shell can start that.
        Err(e) if e.raw_os_error() == Some(ERROR_ELEVATION_REQUIRED) => {
            shell_start(&exe.to_string_lossy(), &args.iter().map(|a| a.to_string()).collect::<Vec<_>>(), exe.parent())
        }
        Err(e) => Err(e.into()),
    }
}

/// Start the background app when this user signs in, or stop doing so.
pub fn set_start_with_windows(on: bool) -> Result<()> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW};
    let (key, value) = (wide(RUN_KEY), wide(RUN_VALUE));
    // SAFETY: NUL-terminated strings; the data length counts its bytes with the NUL.
    let status = unsafe {
        if on {
            let command = format!("\"{}\" --background --startup", std::env::current_exe()?.display());
            let data = wide(&command);
            RegSetKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr(), REG_SZ, data.as_ptr().cast(), (data.len() * 2) as u32)
        } else {
            match RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr()) {
                2 => 0, // ERROR_FILE_NOT_FOUND: already off
                s => s,
            }
        }
    };
    if status != 0 {
        bail!("Windows refused to change what starts with it (error {status})");
    }
    Ok(())
}

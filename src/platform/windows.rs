//! Win32 backend: monitors, top-level windows, moving them, starting programs.

use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::path::Path;
use std::process::Command;

use anyhow::{Result, bail};
use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows_sys::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MONITORINFOEXW, MonitorFromRect, MonitorFromWindow,
};
use windows_sys::Win32::System::Threading::{
    AttachThreadInput, GetCurrentProcessId, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_LWIN, VK_MENU, VK_RIGHT, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetClassNameW, GetForegroundWindow, GetWindow, GetWindowLongPtrW, GetWindowPlacement, GetWindowRect,
    GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, IsZoomed, MONITORINFOF_PRIMARY, SW_MAXIMIZE,
    SW_RESTORE, SW_SHOWMAXIMIZED, SW_SHOWMINIMIZED, SW_SHOWMINNOACTIVE, SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_NOZORDER, SetForegroundWindow, SetWindowPos,
    ShowWindow, WINDOWPLACEMENT, WS_EX_TOOLWINDOW, WS_THICKFRAME,
};
use windows_sys::core::BOOL;

use super::{Desktop, sort_monitors};
use crate::model::{Launch, Monitor, Rect, Window, WindowState, exe_file_name};

/// Shell windows that are always there and are not apps.
const SHELL_CLASSES: &[&str] = &["Progman", "WorkerW", "Shell_TrayWnd", "Shell_SecondaryTrayWnd"];
/// Hosts whose windows can't be matched or started by their exe.
const HOSTS: &[&str] = &["ApplicationFrameHost.exe", "TextInputHost.exe", "SystemSettings.exe"];

pub struct WindowsDesktop {
    /// Win+keys were sent since the last `focus`, so Snap Assist may still show up.
    snapped: std::cell::Cell<bool>,
}

impl WindowsDesktop {
    pub fn new() -> Self {
        // Real pixels on every monitor. Fails harmlessly if already set (eframe sets it too).
        // SAFETY: no pointers involved.
        unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        Self { snapped: std::cell::Cell::new(false) }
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
    // The longest a UNICODE_STRING can hold: 32767 UTF-16 units.
    let mut buf = vec![0u16; 32767];
    let mut info = ProcessIdInformation {
        process_id: pid as usize as HANDLE,
        image_name: UNICODE_STRING { Length: 0, MaximumLength: (buf.len() * 2) as u16, Buffer: buf.as_mut_ptr() },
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

    fn foreground(&self) -> Option<u64> {
        // SAFETY: no arguments.
        let h = unsafe { GetForegroundWindow() };
        (!h.is_null()).then_some(h as usize as u64)
    }

    fn focus(&self, window_id: u64) {
        let hwnd = window_id as usize as HWND;
        // SAFETY: a stale handle just fails.
        unsafe {
            if IsWindow(hwnd) == 0 {
                return;
            }
            bring_to_front(hwnd);
            if !self.snapped.replace(false) {
                return;
            }
            // Snap Assist can open a moment after the last snap. Watch for it a little
            // longer, close it and give the focus back.
            let end = std::time::Instant::now() + std::time::Duration::from_millis(1500);
            while std::time::Instant::now() < end {
                std::thread::sleep(std::time::Duration::from_millis(50));
                if GetForegroundWindow() != hwnd && close_snap_assist(hwnd) {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                    bring_to_front(hwnd);
                }
            }
        }
    }

    fn place(&self, window_id: u64, target: Rect, state: WindowState, snap: bool) -> Result<()> {
        let hwnd = window_id as usize as HWND;
        // SAFETY: Win32 refuses stale or foreign handles with an error, which we report.
        unsafe {
            if IsWindow(hwnd) == 0 {
                bail!("the window has closed");
            }
            let keys = if snap && state == WindowState::Normal { snap_keys(target) } else { None };
            // Already snapped at its spot: leave it. Restoring it would unsnap it.
            if keys.is_some() && is_arranged(hwnd) == Some(true) && frame_bounds(hwnd).is_some_and(|f| close(rect(f), target)) {
                return Ok(());
            }
            ShowWindow(hwnd, SW_RESTORE);
            if !move_to(hwnd, target) {
                bail!("Windows refused to move it (it may run as administrator)");
            }
            match state {
                WindowState::Normal => {
                    // Only from a window that isn't snapped already: Win+Right on a window
                    // snapped right moves it on to the next screen.
                    if let Some(keys) = keys
                        && is_arranged(hwnd) == Some(false)
                        && GetWindowLongPtrW(hwnd, GWL_STYLE) as u32 & WS_THICKFRAME != 0
                        && {
                            self.snapped.set(true);
                            !snap_window(hwnd, &keys, target)
                        }
                    {
                        // Not snapped, or somewhere else than meant: put it back as it was.
                        if IsZoomed(hwnd) != 0 || IsIconic(hwnd) != 0 {
                            ShowWindow(hwnd, SW_RESTORE);
                        }
                        move_to(hwnd, target);
                    }
                }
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

/// Move the window so its visible frame is at `target`.
unsafe fn move_to(hwnd: HWND, target: Rect) -> bool {
    // Twice: moving to a monitor with another scale makes Windows resize the window
    // once it arrives, and the invisible borders change size with it.
    for _ in 0..2 {
        let (outer, frame) = (window_rect(hwnd), frame_bounds(hwnd));
        let (l, t, r, b) = match (outer, frame) {
            (Some(o), Some(f)) => (f.left - o.left, f.top - o.top, o.right - f.right, o.bottom - f.bottom),
            _ => (0, 0, 0, 0),
        };
        // SAFETY: a stale handle just fails.
        let ok = unsafe {
            SetWindowPos(hwnd, std::ptr::null_mut(), target.x - l, target.y - t, target.width + l + r, target.height + t + b, SWP_NOZORDER | SWP_NOACTIVATE)
        };
        if ok == 0 {
            return false;
        }
    }
    true
}

fn close(a: Rect, b: Rect) -> bool {
    let near = |x: i32, y: i32| (x - y).abs() <= 16;
    near(a.x, b.x) && near(a.y, b.y) && near(a.width, b.width) && near(a.height, b.height)
}

/// Whether Windows has the window snapped. None before Windows 10 2004, which lacks
/// the call; snapping is then left alone.
fn is_arranged(hwnd: HWND) -> Option<bool> {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    type IsWindowArranged = unsafe extern "system" fn(HWND) -> BOOL;
    // SAFETY: user32 is loaded in every GUI process; the signature matches the export.
    unsafe {
        let user32 = GetModuleHandleW(wide("user32.dll").as_ptr());
        let f = GetProcAddress(user32, c"IsWindowArranged".as_ptr().cast())?;
        let f: IsWindowArranged = std::mem::transmute(f);
        Some(f(hwnd) != 0)
    }
}

// ---- Snapping ----
//
// Windows has no call that snaps a window. Its own snapping also comes from the
// keyboard: Win+Left/Right snaps to a half of the window's screen, and then Win+Up/Down
// to a quarter. Windows then treats the window as snapped: snapped neighbours resize
// together, and dragging it out gives it back its earlier size.

/// Win+Arrow keys that snap a window to `target`, if `target` is a half (left or right)
/// or a quarter of its screen's work area.
fn snap_keys(target: Rect) -> Option<Vec<VIRTUAL_KEY>> {
    let work = {
        let r = RECT { left: target.x, top: target.y, right: target.x + target.width, bottom: target.y + target.height };
        // SAFETY: valid pointers; the struct size is set.
        unsafe {
            let mon = MonitorFromRect(&r, MONITOR_DEFAULTTONEAREST);
            let mut info: MONITORINFO = zeroed();
            info.cbSize = size_of::<MONITORINFO>() as u32;
            if GetMonitorInfoW(mon, &mut info) == 0 {
                return None;
            }
            rect(info.rcWork)
        }
    };
    snap_keys_for(target, work)
}

fn snap_keys_for(target: Rect, work: Rect) -> Option<Vec<VIRTUAL_KEY>> {
    // Halves of an odd size and frame rounding are a few pixels off.
    let near = |a: i32, b: i32| (a - b).abs() <= 8;
    let (half_w, half_h) = (work.width / 2, work.height / 2);
    if !near(target.width, half_w) {
        return None;
    }
    let side = if near(target.x, work.x) {
        VK_LEFT
    } else if near(target.x + target.width, work.x + work.width) {
        VK_RIGHT
    } else {
        return None;
    };
    if near(target.y, work.y) && near(target.height, work.height) {
        Some(vec![side])
    } else if near(target.height, half_h) && near(target.y, work.y) {
        Some(vec![side, VK_UP])
    } else if near(target.height, half_h) && near(target.y + target.height, work.y + work.height) {
        Some(vec![side, VK_DOWN])
    } else {
        None
    }
}

fn key(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: 0, dwFlags: if up { KEYEVENTF_KEYUP } else { 0 }, time: 0, dwExtraInfo: 0 } },
    }
}

fn send(inputs: &[INPUT]) {
    // SAFETY: the slice and its length match.
    unsafe {
        SendInput(inputs.len() as u32, inputs.as_ptr(), size_of::<INPUT>() as i32);
    }
}

/// Make `hwnd` the foreground window. Windows lets a program do that only right after
/// input, so a lone Alt press comes first, as other window tools do, and the input
/// queues are joined for a moment.
unsafe fn bring_to_front(hwnd: HWND) -> bool {
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
    use windows_sys::Win32::UI::WindowsAndMessaging::BringWindowToTop;
    unsafe {
        for _ in 0..3 {
            if GetForegroundWindow() == hwnd {
                return true;
            }
            let front_thread = GetWindowThreadProcessId(GetForegroundWindow(), std::ptr::null_mut());
            let me = GetCurrentThreadId();
            let joined = front_thread != 0 && front_thread != me && AttachThreadInput(me, front_thread, 1) != 0;
            send(&[key(VK_MENU, false), key(VK_MENU, true)]);
            BringWindowToTop(hwnd);
            SetForegroundWindow(hwnd);
            SetFocus(hwnd);
            if joined {
                AttachThreadInput(me, front_thread, 0);
            }
            if wait_for(500, || GetForegroundWindow() == hwnd) {
                return true;
            }
        }
        false
    }
}

/// Check `done` every 20 ms for up to `ms`.
fn wait_for(ms: u64, mut done: impl FnMut() -> bool) -> bool {
    let end = std::time::Instant::now() + std::time::Duration::from_millis(ms);
    loop {
        if done() {
            return true;
        }
        if std::time::Instant::now() >= end {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

fn win_key(k: VIRTUAL_KEY) {
    send(&[key(VK_LWIN, false), key(k, false), key(k, true), key(VK_LWIN, true)]);
}

/// Close Snap Assist (Windows' offer to fill the rest of the screen) if it is in front.
/// Only then: Escape must not go to an app.
unsafe fn close_snap_assist(hwnd: HWND) -> bool {
    unsafe {
        let front = GetForegroundWindow();
        if front != hwnd && !front.is_null() {
            let mut pid = 0;
            GetWindowThreadProcessId(front, &mut pid);
            if exe_path(pid).is_some_and(|p| exe_file_name(&p).eq_ignore_ascii_case("explorer.exe")) && SNAP_ASSIST.contains(&class_name(front).as_str()) {
                send(&[key(VK_ESCAPE, false), key(VK_ESCAPE, true)]);
                return true;
            }
        }
        false
    }
}

/// Window classes Snap Assist shows up as (Windows 11, and Windows 10's).
const SNAP_ASSIST: &[&str] = &["XamlExplorerHostIslandWindow", "MultitaskingViewFrame", "SnapAssistHostWindow"];

/// Snap with Win+keys, one step at a time, checking each: if Win+Left didn't take,
/// Win+Up would maximize the window and Win+Down minimize it. True when the window
/// ends up snapped at `target`.
unsafe fn snap_window(hwnd: HWND, keys: &[VIRTUAL_KEY], target: Rect) -> bool {
    unsafe {
        // A resizable window only: Windows does not snap the others.
        if GetWindowLongPtrW(hwnd, GWL_STYLE) as u32 & WS_THICKFRAME == 0 {
            return false;
        }
        let snapped = || is_arranged(hwnd) == Some(true) && IsZoomed(hwnd) == 0 && IsIconic(hwnd) == 0;
        for (i, &k) in keys.iter().enumerate() {
            // Another program can take the focus back, or the last Snap Assist may still
            // be closing: then the key never reaches this window. Try again.
            let mut done = false;
            for _ in 0..3 {
                // A slow earlier try may have landed after all: pressing Up again on a
                // quarter would maximize it.
                if i > 0 && snapped() && frame_bounds(hwnd).is_some_and(|f| close(rect(f), target)) {
                    done = true;
                    break;
                }
                if i == 0 && snapped() {
                    done = true;
                    break;
                }
                close_snap_assist(hwnd);
                if !bring_to_front(hwnd) {
                    continue;
                }
                std::thread::sleep(std::time::Duration::from_millis(60));
                if GetForegroundWindow() != hwnd {
                    continue;
                }
                // After the first key the window is snapped already; wait for the move.
                let before = frame_bounds(hwnd).map(rect);
                win_key(k);
                done = wait_for(700, || snapped() && (i == 0 || frame_bounds(hwnd).map(rect) != before));
                close_snap_assist(hwnd);
                if done || IsZoomed(hwnd) != 0 || IsIconic(hwnd) != 0 {
                    break;
                }
            }
            if !done {
                return false;
            }
            // Let Windows finish the move before the next key.
            if i + 1 < keys.len() {
                std::thread::sleep(std::time::Duration::from_millis(150));
            }
        }
        wait_for(500, || frame_bounds(hwnd).is_some_and(|f| close(rect(f), target)))
    }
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
const WINDOW_MUTEX: &str = "Local\\paneful-window";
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
    claim(BACKGROUND_MUTEX)
}

/// `None` when another Paneful window is already open (or opening).
pub fn claim_window() -> Option<Claim> {
    claim(WINDOW_MUTEX)
}

fn claim(name: &str) -> Option<Claim> {
    use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    let name = wide(name);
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

fn mutex_exists(name: &str) -> bool {
    use windows_sys::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
    let name = wide(name);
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

pub fn background_running() -> bool {
    mutex_exists(BACKGROUND_MUTEX)
}

pub fn window_open() -> bool {
    mutex_exists(WINDOW_MUTEX)
}

/// Bring the open Paneful window to the front, waiting up to `ms` for it to appear
/// when another copy is still starting. False when there is none.
pub fn show_window(title: &str, ms: u64) -> bool {
    let me = unsafe { GetCurrentProcessId() };
    let exe = std::env::current_exe().ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
    let find = || -> Option<HWND> {
        let mut handles: Vec<HWND> = Vec::new();
        // SAFETY: the callback only pushes into `handles`, alive for the call.
        unsafe { EnumWindows(Some(on_window), &mut handles as *mut _ as LPARAM) };
        handles.into_iter().find(|&hwnd| {
            let mut pid = 0;
            // SAFETY: plain query; a stale handle just fails.
            unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
            pid != 0
                && pid != me
                && unsafe { GetWindow(hwnd, GW_OWNER) }.is_null()
                && self::title(hwnd) == title
                && exe_path(pid).map(|p| exe_file_name(&p).to_lowercase()) == exe
        })
    };
    let mut found = None;
    if !wait_for(ms, || {
        found = find().filter(|&h| unsafe { IsWindowVisible(h) } != 0);
        found.is_some()
    }) {
        return false;
    }
    let Some(hwnd) = found else { return false };
    // SAFETY: a window handle we just found; stale handles just fail.
    unsafe {
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        }
        bring_to_front(hwnd);
    }
    true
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves_and_quarters_snap() {
        let work = Rect::new(0, 0, 3840, 2100);
        assert_eq!(snap_keys_for(Rect::new(0, 0, 1920, 2100), work), Some(vec![VK_LEFT]));
        assert_eq!(snap_keys_for(Rect::new(1920, 0, 1920, 2100), work), Some(vec![VK_RIGHT]));
        assert_eq!(snap_keys_for(Rect::new(1920, 1050, 1920, 1050), work), Some(vec![VK_RIGHT, VK_DOWN]));
        assert_eq!(snap_keys_for(Rect::new(-2, 0, 1924, 1052), work), Some(vec![VK_LEFT, VK_UP]));
        assert_eq!(snap_keys_for(Rect::new(0, 0, 1280, 2100), work), None, "a third");
        assert_eq!(snap_keys_for(Rect::new(0, 0, 3840, 1050), work), None, "top half");
    }
}

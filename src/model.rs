//! Data types shared by the engine, the config file and the platform backends.

use serde::{Deserialize, Serialize};

use crate::browsers::Tab;

/// A rectangle in virtual-screen pixels (all monitors share one coordinate space).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    pub fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self { x, y, width, height }
    }

    pub fn center(&self) -> (i32, i32) {
        (self.x + self.width / 2, self.y + self.height / 2)
    }

    pub fn contains(&self, (px, py): (i32, i32)) -> bool {
        px >= self.x && px < self.x + self.width && py >= self.y && py < self.y + self.height
    }
}

/// A physical display as reported by the OS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Monitor {
    /// Stable-ish OS name, e.g. `\\.\DISPLAY2` on Windows.
    pub device: String,
    pub primary: bool,
    /// Full monitor bounds.
    pub bounds: Rect,
    /// Bounds minus the taskbar and docked toolbars. Presets are relative to this.
    pub work_area: Rect,
}

/// How a window is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum WindowState {
    #[default]
    Normal,
    Maximized,
    Minimized,
}

/// A live top-level window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Window {
    /// Opaque backend handle.
    pub id: u64,
    pub title: String,
    /// Full path to the executable that owns the window.
    pub exe_path: String,
    /// The window's normal (restored) rectangle.
    pub rect: Rect,
    pub state: WindowState,
}

impl Window {
    /// File name of the executable, e.g. `Code.exe`.
    pub fn exe_name(&self) -> &str {
        exe_file_name(&self.exe_path)
    }
}

pub fn exe_file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

/// Which monitor a rule targets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct MonitorRef {
    /// Device name to prefer, e.g. `\\.\DISPLAY2`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    /// Position in the left-to-right, top-to-bottom monitor order, used when the
    /// device name is not found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<usize>,
    /// Target the primary monitor regardless of name or index.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub primary: bool,
}

/// Window position as fractions (0.0 to 1.0) of the monitor's work area, so a preset
/// survives resolution and scaling changes.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Placement {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Placement {
    pub const FULL: Placement = Placement { x: 0.0, y: 0.0, width: 1.0, height: 1.0 };

    /// Express `rect` relative to `area`.
    pub fn from_rect(rect: Rect, area: Rect) -> Self {
        let w = area.width.max(1) as f64;
        let h = area.height.max(1) as f64;
        Self {
            x: round4((rect.x - area.x) as f64 / w),
            y: round4((rect.y - area.y) as f64 / h),
            width: round4(rect.width as f64 / w),
            height: round4(rect.height as f64 / h),
        }
    }

    /// Turn this placement into absolute pixels inside `area`.
    pub fn to_rect(self, area: Rect) -> Rect {
        let w = area.width as f64;
        let h = area.height as f64;
        Rect {
            x: area.x + (self.x * w).round() as i32,
            y: area.y + (self.y * h).round() as i32,
            width: ((self.width * w).round() as i32).max(1),
            height: ((self.height * h).round() as i32).max(1),
        }
    }
}

fn round4(v: f64) -> f64 {
    (v * 10_000.0).round() / 10_000.0
}

/// How to find the window a rule applies to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppMatch {
    /// Executable file name, matched case-insensitively (e.g. `chrome.exe`).
    pub exe: String,
    /// Only match windows whose title contains this text (case-insensitive).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_contains: Option<String>,
}

impl AppMatch {
    pub fn matches(&self, w: &Window) -> bool {
        if !w.exe_name().eq_ignore_ascii_case(&self.exe) {
            return false;
        }
        match &self.title_contains {
            Some(t) => w.title.to_lowercase().contains(&t.to_lowercase()),
            None => true,
        }
    }
}

/// How to start an app that is not running.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Launch {
    pub path: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
}

/// One app window in a preset.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindowRule {
    #[serde(rename = "match")]
    pub app: AppMatch,
    #[serde(default)]
    pub monitor: MonitorRef,
    pub placement: Placement,
    #[serde(default)]
    pub state: WindowState,
    /// Start the app when no matching window exists. `None` means skip it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch: Option<Launch>,
    /// For a browser: the tabs to open when the window has to be opened.
    #[serde(default, rename = "tab", skip_serializing_if = "Vec::is_empty")]
    pub tabs: Vec<Tab>,
    /// The window's title when it was saved. Only a hint to tell windows of one app
    /// apart: unlike `title_contains`, a window with another title still fits.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
}

/// A named arrangement of app windows across monitors.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Keys that apply it from any program, like `Ctrl+Alt+1`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hotkey: Option<String>,
    #[serde(default, rename = "window")]
    pub windows: Vec<WindowRule>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placement_round_trips_through_rect() {
        let area = Rect::new(1920, 0, 2560, 1400);
        let rect = Rect::new(1920 + 640, 350, 1280, 700);
        let p = Placement::from_rect(rect, area);
        assert_eq!(p, Placement { x: 0.25, y: 0.25, width: 0.5, height: 0.5 });
        assert_eq!(p.to_rect(area), rect);
    }

    #[test]
    fn placement_scales_to_other_resolution() {
        let p = Placement { x: 0.5, y: 0.0, width: 0.5, height: 1.0 };
        assert_eq!(p.to_rect(Rect::new(0, 0, 1920, 1040)), Rect::new(960, 0, 960, 1040));
    }

    #[test]
    fn app_match_is_case_insensitive() {
        let w = Window {
            id: 1,
            title: "Inbox - Outlook".into(),
            exe_path: r"C:\Program Files\Microsoft Office\OUTLOOK.EXE".into(),
            rect: Rect::new(0, 0, 10, 10),
            state: WindowState::Normal,
        };
        let m = AppMatch { exe: "outlook.exe".into(), title_contains: Some("inbox".into()) };
        assert!(m.matches(&w));
        let m = AppMatch { exe: "outlook.exe".into(), title_contains: Some("calendar".into()) };
        assert!(!m.matches(&w));
    }
}

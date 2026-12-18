//! In-memory desktop for tests.

use std::cell::RefCell;

use anyhow::{Result, anyhow};

use super::Desktop;
use crate::browsers::{BrowserWindow, Tab};
use crate::model::{Launch, Monitor, Rect, Window, WindowState, exe_file_name};

#[derive(Default)]
pub struct FakeDesktop {
    pub monitors: Vec<Monitor>,
    pub windows: RefCell<Vec<Window>>,
    pub launched: RefCell<Vec<Launch>>,
    /// When true, a launch immediately creates a window for that exe.
    pub launch_creates_window: bool,
    /// What `browser_windows` answers, by program name.
    pub browser_sessions: Vec<(String, BrowserWindow)>,
}

impl FakeDesktop {
    pub fn monitor(device: &str, primary: bool, bounds: Rect) -> Monitor {
        Monitor { device: device.into(), primary, bounds, work_area: bounds }
    }

    pub fn window(id: u64, exe: &str, title: &str, rect: Rect) -> Window {
        Window { id, title: title.into(), exe_path: format!(r"C:\Apps\{exe}"), rect, state: WindowState::Normal }
    }
}

impl Desktop for FakeDesktop {
    fn monitors(&self) -> Result<Vec<Monitor>> {
        Ok(self.monitors.clone())
    }

    fn windows(&self) -> Result<Vec<Window>> {
        Ok(self.windows.borrow().clone())
    }

    fn place(&self, window_id: u64, rect: Rect, state: WindowState, _snap: bool) -> Result<()> {
        let mut windows = self.windows.borrow_mut();
        let w = windows.iter_mut().find(|w| w.id == window_id).ok_or_else(|| anyhow!("no window {window_id}"))?;
        w.rect = rect;
        w.state = state;
        Ok(())
    }

    fn browser_windows(&self, exe: &str) -> Vec<BrowserWindow> {
        self.browser_sessions.iter().filter(|(e, _)| e.eq_ignore_ascii_case(exe)).map(|(_, w)| w.clone()).collect()
    }

    fn launch(&self, launch: &Launch) -> Result<()> {
        self.launched.borrow_mut().push(launch.clone());
        if self.launch_creates_window {
            let mut windows = self.windows.borrow_mut();
            let id = 1000 + windows.len() as u64;
            let exe = exe_file_name(&launch.path).to_string();
            // A new window comes to the front, which is first in the list.
            windows.insert(0, Self::window(id, &exe, "new", Rect::new(0, 0, 100, 100)));
        }
        Ok(())
    }
}

impl FakeDesktop {
    /// Three screens with a few apps, to try the window without touching real ones.
    pub fn demo() -> Self {
        let d = FakeDesktop {
            monitors: vec![
                Monitor { device: r"\\.\DISPLAY2".into(), primary: false, bounds: Rect::new(-1920, 0, 1920, 1080), work_area: Rect::new(-1920, 0, 1920, 1080) },
                Monitor { device: r"\\.\DISPLAY1".into(), primary: true, bounds: Rect::new(0, 0, 2560, 1440), work_area: Rect::new(0, 0, 2560, 1392) },
                Monitor {
                    device: r"\\.\DISPLAY3".into(),
                    primary: false,
                    bounds: Rect::new(2560, -400, 1440, 2560),
                    work_area: Rect::new(2560, -400, 1440, 2560),
                },
            ],
            launch_creates_window: true,
            browser_sessions: vec![(
                "firefox.exe".into(),
                BrowserWindow {
                    bounds: None,
                    tabs: vec![
                        Tab { url: "https://doc.rust-lang.org/std/".into(), title: "Rust docs".into() },
                        Tab { url: "https://github.com/exori90/paneful".into(), title: "paneful".into() },
                        Tab { url: "https://docs.rs/egui".into(), title: "egui - Rust".into() },
                    ],
                    active: 0,
                },
            )],
            ..Default::default()
        };
        d.windows.borrow_mut().extend([
            Self::window(1, "Code.exe", "main.rs - paneful - Visual Studio Code", Rect::new(0, 0, 1280, 1392)),
            Self::window(2, "firefox.exe", "Rust docs - Mozilla Firefox", Rect::new(1280, 0, 1280, 1392)),
            Self::window(3, "Slack.exe", "Slack", Rect::new(-1920, 0, 1920, 540)),
            Self::window(4, "Spotify.exe", "Spotify", Rect::new(-1920, 540, 1920, 540)),
            Self::window(5, "WindowsTerminal.exe", "Terminal", Rect::new(2560, -400, 1440, 1280)),
        ]);
        d
    }
}

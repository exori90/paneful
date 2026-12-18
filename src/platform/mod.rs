//! OS backends. Each one exposes the same small [`Desktop`] trait so the engine can
//! be tested without a real screen.

use anyhow::Result;

use crate::browsers::BrowserWindow;
use crate::model::{Launch, Monitor, Rect, Window, WindowState};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{attach_console, open};

/// In-memory desktop, for tests and for `--demo`.
pub mod fake;

pub trait Desktop {
    /// Connected monitors, sorted left-to-right then top-to-bottom.
    fn monitors(&self) -> Result<Vec<Monitor>>;
    /// Visible, user-facing top-level windows.
    fn windows(&self) -> Result<Vec<Window>>;
    /// Move a window to `rect` (its normal rectangle) and then show it in `state`.
    fn place(&self, window_id: u64, rect: Rect, state: WindowState) -> Result<()>;
    /// Start an app.
    fn launch(&self, launch: &Launch) -> Result<()>;
    /// The windows a browser says it has open, with their tabs. Empty when it isn't a
    /// browser paneful knows or its session can't be read.
    fn browser_windows(&self, exe: &str) -> Vec<BrowserWindow> {
        crate::browsers::browser(exe).map(crate::browsers::read).unwrap_or_default()
    }
}

/// The backend for the OS this binary was built for.
pub fn native() -> Result<Box<dyn Desktop>> {
    #[cfg(windows)]
    {
        Ok(Box::new(windows::WindowsDesktop::new()))
    }
    #[cfg(not(windows))]
    {
        anyhow::bail!("paneful can only move windows on Windows so far")
    }
}

#[cfg(not(windows))]
pub fn attach_console() {}

/// Show a file or folder in the file manager.
#[cfg(not(windows))]
pub fn open(path: &std::path::Path) -> Result<()> {
    std::process::Command::new("xdg-open").arg(path).spawn()?;
    Ok(())
}

/// Sort monitors into a stable reading order so `index` in a preset means the same
/// screen every time.
pub fn sort_monitors(monitors: &mut [Monitor]) {
    monitors.sort_by_key(|m| (m.bounds.x, m.bounds.y));
}

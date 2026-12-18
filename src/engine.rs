//! Capturing the current layout into a preset, and applying a preset to the desktop.

use std::collections::HashSet;
use std::fmt;
use std::time::{Duration, Instant};

use anyhow::Result;

use crate::model::{AppMatch, Launch, Monitor, MonitorRef, Placement, Preset, Window, WindowRule, WindowState};
use crate::platform::Desktop;

/// Options for [`capture`].
#[derive(Debug, Default, Clone)]
pub struct CaptureOptions {
    /// Only capture these executables (file names, case-insensitive). Empty means all.
    pub only: Vec<String>,
    /// Skip these executables.
    pub exclude: Vec<String>,
    /// Keep minimized windows in the preset.
    pub include_minimized: bool,
}

/// Turn the windows that are open right now into a preset.
pub fn capture(desktop: &dyn Desktop, name: &str, opts: &CaptureOptions) -> Result<Preset> {
    let monitors = desktop.monitors()?;
    let mut rules = Vec::new();
    for w in desktop.windows()? {
        let exe = w.exe_name();
        if !opts.only.is_empty() && !opts.only.iter().any(|o| o.eq_ignore_ascii_case(exe)) {
            continue;
        }
        if opts.exclude.iter().any(|o| o.eq_ignore_ascii_case(exe)) {
            continue;
        }
        if w.state == WindowState::Minimized && !opts.include_minimized {
            continue;
        }
        let Some((index, monitor)) = monitor_for_window(&monitors, &w) else {
            continue;
        };
        rules.push(WindowRule {
            app: AppMatch { exe: exe.to_string(), title_contains: None },
            monitor: MonitorRef { device: Some(monitor.device.clone()), index: Some(index), primary: false },
            placement: Placement::from_rect(w.rect, monitor.work_area),
            state: w.state,
            launch: Some(Launch { path: w.exe_path.clone(), args: Vec::new() }),
        });
    }
    Ok(Preset { name: name.to_string(), description: None, windows: rules })
}

/// The monitor whose bounds contain the window's center, else the one it overlaps most.
fn monitor_for_window<'a>(monitors: &'a [Monitor], w: &Window) -> Option<(usize, &'a Monitor)> {
    let center = w.rect.center();
    monitors
        .iter()
        .enumerate()
        .find(|(_, m)| m.bounds.contains(center))
        .or_else(|| monitors.iter().enumerate().max_by_key(|(_, m)| overlap(&m.bounds, &w.rect)))
}

fn overlap(a: &crate::model::Rect, b: &crate::model::Rect) -> i64 {
    let w = (a.x + a.width).min(b.x + b.width) - a.x.max(b.x);
    let h = (a.y + a.height).min(b.y + b.height) - a.y.max(b.y);
    if w <= 0 || h <= 0 { 0 } else { w as i64 * h as i64 }
}

/// Pick the monitor a rule targets: primary flag, then device name, then index, then
/// the primary monitor as a fallback.
pub fn resolve_monitor<'a>(monitors: &'a [Monitor], r: &MonitorRef) -> Option<&'a Monitor> {
    let primary = || monitors.iter().find(|m| m.primary).or(monitors.first());
    if r.primary {
        return primary();
    }
    r.device
        .as_ref()
        .and_then(|d| monitors.iter().find(|m| m.device.eq_ignore_ascii_case(d)))
        .or_else(|| r.index.and_then(|i| monitors.get(i)))
        .or_else(primary)
}

/// Options for [`apply`].
#[derive(Debug, Clone)]
pub struct ApplyOptions {
    /// Start apps that have no open window.
    pub launch: bool,
    /// How long to wait for launched apps to open a window.
    pub launch_timeout: Duration,
    pub poll_interval: Duration,
    /// Only report what would happen.
    pub dry_run: bool,
}

impl Default for ApplyOptions {
    fn default() -> Self {
        Self { launch: true, launch_timeout: Duration::from_secs(20), poll_interval: Duration::from_millis(250), dry_run: false }
    }
}

/// What happened to one rule of a preset.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Placed { exe: String, monitor: String, launched: bool },
    WouldPlace { exe: String, monitor: String, launch: bool },
    NotRunning { exe: String },
    TimedOut { exe: String },
    NoMonitor { exe: String },
    Failed { exe: String, error: String },
}

impl fmt::Display for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Outcome::Placed { exe, monitor, launched: false } => write!(f, "moved    {exe} -> {monitor}"),
            Outcome::Placed { exe, monitor, launched: true } => write!(f, "launched {exe} -> {monitor}"),
            Outcome::WouldPlace { exe, monitor, launch: false } => write!(f, "would move   {exe} -> {monitor}"),
            Outcome::WouldPlace { exe, monitor, launch: true } => write!(f, "would launch {exe} -> {monitor}"),
            Outcome::NotRunning { exe } => write!(f, "skipped  {exe} (not running, no launch command)"),
            Outcome::TimedOut { exe } => write!(f, "timeout  {exe} (launched but no window appeared)"),
            Outcome::NoMonitor { exe } => write!(f, "skipped  {exe} (no monitor connected)"),
            Outcome::Failed { exe, error } => write!(f, "failed   {exe}: {error}"),
        }
    }
}

/// Arrange the desktop to match `preset`. Rules are matched in order and each open
/// window is used at most once, so two rules for `chrome.exe` claim two windows.
pub fn apply(desktop: &dyn Desktop, preset: &Preset, opts: &ApplyOptions) -> Result<Vec<Outcome>> {
    let monitors = desktop.monitors()?;
    let mut used: HashSet<u64> = HashSet::new();
    let mut outcomes: Vec<Option<Outcome>> = vec![None; preset.windows.len()];
    let mut pending: Vec<usize> = Vec::new();

    let windows = desktop.windows()?;
    for (i, rule) in preset.windows.iter().enumerate() {
        let exe = rule.app.exe.clone();
        let Some(monitor) = resolve_monitor(&monitors, &rule.monitor) else {
            outcomes[i] = Some(Outcome::NoMonitor { exe });
            continue;
        };
        if let Some(w) = take_match(&windows, &rule.app, &mut used) {
            outcomes[i] = Some(if opts.dry_run {
                Outcome::WouldPlace { exe, monitor: monitor.device.clone(), launch: false }
            } else {
                place(desktop, w.id, rule, monitor, false)
            });
            continue;
        }
        match (&rule.launch, opts.launch) {
            (Some(l), true) if opts.dry_run => {
                let _ = l;
                outcomes[i] = Some(Outcome::WouldPlace { exe, monitor: monitor.device.clone(), launch: true });
            }
            (Some(l), true) => match desktop.launch(l) {
                Ok(()) => pending.push(i),
                Err(e) => outcomes[i] = Some(Outcome::Failed { exe, error: e.to_string() }),
            },
            _ => outcomes[i] = Some(Outcome::NotRunning { exe }),
        }
    }

    // Wait for launched apps to show a window, placing each one as it appears.
    let deadline = Instant::now() + opts.launch_timeout;
    while !pending.is_empty() {
        let windows = desktop.windows()?;
        pending.retain(|&i| {
            let rule = &preset.windows[i];
            match take_match(&windows, &rule.app, &mut used) {
                Some(w) => {
                    let monitor = resolve_monitor(&monitors, &rule.monitor).expect("resolved above");
                    outcomes[i] = Some(place(desktop, w.id, rule, monitor, true));
                    false
                }
                None => true,
            }
        });
        if pending.is_empty() || Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(opts.poll_interval);
    }
    for i in pending {
        outcomes[i] = Some(Outcome::TimedOut { exe: preset.windows[i].app.exe.clone() });
    }

    Ok(outcomes.into_iter().map(|o| o.expect("every rule has an outcome")).collect())
}

fn take_match<'a>(windows: &'a [Window], app: &AppMatch, used: &mut HashSet<u64>) -> Option<&'a Window> {
    let w = windows.iter().find(|w| !used.contains(&w.id) && app.matches(w))?;
    used.insert(w.id);
    Some(w)
}

fn place(desktop: &dyn Desktop, id: u64, rule: &WindowRule, monitor: &Monitor, launched: bool) -> Outcome {
    let exe = rule.app.exe.clone();
    let rect = rule.placement.to_rect(monitor.work_area);
    match desktop.place(id, rect, rule.state) {
        Ok(()) => Outcome::Placed { exe, monitor: monitor.device.clone(), launched },
        Err(e) => Outcome::Failed { exe, error: e.to_string() },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Rect;
    use crate::platform::fake::FakeDesktop;

    fn two_screens() -> FakeDesktop {
        FakeDesktop {
            monitors: vec![
                FakeDesktop::monitor("DISPLAY1", true, Rect::new(0, 0, 1920, 1080)),
                FakeDesktop::monitor("DISPLAY2", false, Rect::new(1920, 0, 2560, 1440)),
            ],
            ..Default::default()
        }
    }

    fn opts() -> ApplyOptions {
        ApplyOptions { launch_timeout: Duration::ZERO, poll_interval: Duration::ZERO, ..Default::default() }
    }

    #[test]
    fn capture_records_monitor_and_relative_position() {
        let d = two_screens();
        d.windows.borrow_mut().extend([
            FakeDesktop::window(1, "code.exe", "main.rs", Rect::new(0, 0, 960, 1080)),
            FakeDesktop::window(2, "chrome.exe", "Docs", Rect::new(1920, 0, 1280, 1440)),
        ]);
        let p = capture(&d, "work", &CaptureOptions::default()).unwrap();
        assert_eq!(p.windows.len(), 2);
        assert_eq!(p.windows[0].monitor.device.as_deref(), Some("DISPLAY1"));
        assert_eq!(p.windows[0].placement, Placement { x: 0.0, y: 0.0, width: 0.5, height: 1.0 });
        assert_eq!(p.windows[1].monitor.device.as_deref(), Some("DISPLAY2"));
        assert_eq!(p.windows[1].monitor.index, Some(1));
        assert_eq!(p.windows[1].placement.width, 0.5);
    }

    #[test]
    fn capture_filters_by_exe() {
        let d = two_screens();
        d.windows
            .borrow_mut()
            .extend([FakeDesktop::window(1, "code.exe", "a", Rect::new(0, 0, 100, 100)), FakeDesktop::window(2, "chrome.exe", "b", Rect::new(0, 0, 100, 100))]);
        let only = CaptureOptions { only: vec!["CHROME.EXE".into()], ..Default::default() };
        assert_eq!(capture(&d, "x", &only).unwrap().windows.len(), 1);
        let excl = CaptureOptions { exclude: vec!["chrome.exe".into()], ..Default::default() };
        assert_eq!(capture(&d, "x", &excl).unwrap().windows[0].app.exe, "code.exe");
    }

    #[test]
    fn capture_then_apply_restores_layout() {
        let d = two_screens();
        d.windows.borrow_mut().extend([
            FakeDesktop::window(1, "code.exe", "a", Rect::new(0, 0, 960, 1080)),
            FakeDesktop::window(2, "chrome.exe", "b", Rect::new(1920, 0, 1280, 1440)),
        ]);
        let preset = capture(&d, "work", &CaptureOptions::default()).unwrap();
        // Shuffle the windows around.
        for w in d.windows.borrow_mut().iter_mut() {
            w.rect = Rect::new(10, 10, 300, 300);
        }
        let out = apply(&d, &preset, &opts()).unwrap();
        assert!(out.iter().all(|o| matches!(o, Outcome::Placed { launched: false, .. })));
        let ws = d.windows.borrow();
        assert_eq!(ws[0].rect, Rect::new(0, 0, 960, 1080));
        assert_eq!(ws[1].rect, Rect::new(1920, 0, 1280, 1440));
    }

    #[test]
    fn apply_launches_missing_apps() {
        let mut d = two_screens();
        d.launch_creates_window = true;
        let preset = Preset {
            name: "p".into(),
            description: None,
            windows: vec![WindowRule {
                app: AppMatch { exe: "slack.exe".into(), title_contains: None },
                monitor: MonitorRef { index: Some(1), ..Default::default() },
                placement: Placement::FULL,
                state: WindowState::Maximized,
                launch: Some(Launch { path: r"C:\Apps\slack.exe".into(), args: vec![] }),
            }],
        };
        let out = apply(&d, &preset, &opts()).unwrap();
        assert_eq!(out, vec![Outcome::Placed { exe: "slack.exe".into(), monitor: "DISPLAY2".into(), launched: true }]);
        assert_eq!(d.launched.borrow().len(), 1);
        let ws = d.windows.borrow();
        assert_eq!(ws[0].rect, Rect::new(1920, 0, 2560, 1440));
        assert_eq!(ws[0].state, WindowState::Maximized);
    }

    #[test]
    fn apply_reports_timeouts_and_skips() {
        let d = two_screens();
        let rule = |exe: &str, launch: bool| WindowRule {
            app: AppMatch { exe: exe.into(), title_contains: None },
            monitor: MonitorRef::default(),
            placement: Placement::FULL,
            state: WindowState::Normal,
            launch: launch.then(|| Launch { path: exe.into(), args: vec![] }),
        };
        let preset = Preset { name: "p".into(), description: None, windows: vec![rule("a.exe", true), rule("b.exe", false)] };
        let out = apply(&d, &preset, &opts()).unwrap();
        assert_eq!(out[0], Outcome::TimedOut { exe: "a.exe".into() });
        assert_eq!(out[1], Outcome::NotRunning { exe: "b.exe".into() });
    }

    #[test]
    fn dry_run_changes_nothing() {
        let d = two_screens();
        d.windows.borrow_mut().push(FakeDesktop::window(1, "code.exe", "a", Rect::new(5, 5, 50, 50)));
        let preset = capture(&d, "p", &CaptureOptions::default()).unwrap();
        d.windows.borrow_mut()[0].rect = Rect::new(7, 7, 70, 70);
        let out = apply(&d, &preset, &ApplyOptions { dry_run: true, ..opts() }).unwrap();
        assert!(matches!(out[0], Outcome::WouldPlace { .. }));
        assert_eq!(d.windows.borrow()[0].rect, Rect::new(7, 7, 70, 70));
    }

    #[test]
    fn same_exe_rules_claim_different_windows() {
        let d = two_screens();
        d.windows.borrow_mut().extend([
            FakeDesktop::window(1, "chrome.exe", "a", Rect::new(0, 0, 100, 100)),
            FakeDesktop::window(2, "chrome.exe", "b", Rect::new(1920, 0, 100, 100)),
        ]);
        let preset = capture(&d, "p", &CaptureOptions::default()).unwrap();
        apply(&d, &preset, &opts()).unwrap();
        let ws = d.windows.borrow();
        assert_eq!(ws[0].rect.x, 0);
        assert_eq!(ws[1].rect.x, 1920);
    }

    #[test]
    fn monitor_falls_back_from_device_to_index_to_primary() {
        let d = two_screens();
        let m = &d.monitors;
        let by_dev = MonitorRef { device: Some("display2".into()), index: Some(0), primary: false };
        assert_eq!(resolve_monitor(m, &by_dev).unwrap().device, "DISPLAY2");
        let by_idx = MonitorRef { device: Some("GONE".into()), index: Some(1), primary: false };
        assert_eq!(resolve_monitor(m, &by_idx).unwrap().device, "DISPLAY2");
        let fallback = MonitorRef { device: Some("GONE".into()), index: Some(9), primary: false };
        assert_eq!(resolve_monitor(m, &fallback).unwrap().device, "DISPLAY1");
    }
}

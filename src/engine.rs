//! Capturing the current layout into a preset, and applying a preset to the desktop.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::Result;

use crate::browsers::{self, Tab};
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

/// Turn the windows that are open right now into a preset, with the tabs of browser windows.
pub fn capture(desktop: &dyn Desktop, name: &str, opts: &CaptureOptions) -> Result<Preset> {
    let monitors = desktop.monitors()?;
    let windows = desktop.windows()?;
    let tabs = tabs_by_window(desktop, &windows);
    let mut rules = Vec::new();
    for w in &windows {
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
        if let Some(mut rule) = rule_for(w, &monitors) {
            rule.tabs = tabs.get(&w.id).cloned().unwrap_or_default();
            rules.push(rule);
        }
    }
    Ok(Preset { name: name.to_string(), description: None, hotkey: None, windows: rules })
}

/// A rule that puts `w` back where it is now.
pub fn rule_for(w: &Window, monitors: &[Monitor]) -> Option<WindowRule> {
    let (index, monitor) = monitor_for_window(monitors, w)?;
    Some(WindowRule {
        app: AppMatch { exe: w.exe_name().to_string(), title_contains: None },
        monitor: MonitorRef { device: Some(monitor.device.clone()), index: Some(index), primary: false },
        placement: Placement::from_rect(w.rect, monitor.work_area),
        state: w.state,
        launch: Some(Launch { path: w.exe_path.clone(), args: Vec::new() }),
        tabs: Vec::new(),
        title: w.title.clone(),
    })
}

/// A sentence about browser windows saved without their tabs, if there are any. Chrome
/// and other Chromium browsers lock their session file while they run.
pub fn missing_tabs_note(p: &Preset) -> Option<String> {
    let mut exes: Vec<&str> = p.windows.iter().filter(|r| r.tabs.is_empty() && browsers::browser(&r.app.exe).is_some()).map(|r| r.app.exe.as_str()).collect();
    exes.sort();
    exes.dedup();
    (!exes.is_empty()).then(|| {
        format!(
            "The tabs of {} couldn't be read while it's open, so those windows were saved without tabs. Add the Paneful extension to read them (see Settings, Browser tabs).",
            exes.join(", ")
        )
    })
}

/// The tabs of each open browser window, by window id, from the browsers' session files.
pub fn tabs_by_window(desktop: &dyn Desktop, windows: &[Window]) -> HashMap<u64, Vec<Tab>> {
    let mut out = HashMap::new();
    let mut exes: Vec<String> = windows.iter().map(|w| w.exe_name().to_ascii_lowercase()).filter(|e| browsers::browser(e).is_some()).collect();
    exes.sort();
    exes.dedup();
    for exe in exes {
        let saved = desktop.browser_windows(&exe);
        if saved.is_empty() {
            continue;
        }
        let open: Vec<&Window> = windows.iter().filter(|w| w.exe_name().eq_ignore_ascii_case(&exe)).collect();
        for (w, j) in open.iter().zip(browsers::pair(&open, &saved)) {
            if let Some(j) = j {
                out.insert(w.id, saved[j].tabs.clone());
            }
        }
    }
    out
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
    /// A file that remembers which window each rule got last time, so the same window
    /// goes back to the same rule while it stays open.
    pub remember: Option<PathBuf>,
    /// Snap halves and quarters the way Windows does.
    pub snap: bool,
}

impl Default for ApplyOptions {
    fn default() -> Self {
        Self { launch: true, launch_timeout: Duration::from_secs(20), poll_interval: Duration::from_millis(250), dry_run: false, remember: None, snap: false }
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

    // Snapping brings each window to the front; give the focus back afterwards.
    let front = if opts.snap && !opts.dry_run { desktop.foreground() } else { None };
    let windows = desktop.windows()?;
    let mut remembered = opts.remember.as_deref().map(load_remembered).unwrap_or_default();
    let known: Vec<Option<u64>> = {
        let saved = remembered.get(&preset.name);
        preset.windows.iter().map(|r| saved.and_then(|m| m.get(&rule_key(r)).copied())).collect()
    };
    let matched = match_windows(desktop, &monitors, preset, &windows, &known, &mut used);
    let mut ids: Vec<Option<u64>> = matched.iter().map(|w| w.map(|w| w.id)).collect();

    for (i, rule) in preset.windows.iter().enumerate() {
        let exe = rule.app.exe.clone();
        let Some(monitor) = resolve_monitor(&monitors, &rule.monitor) else {
            outcomes[i] = Some(Outcome::NoMonitor { exe });
            continue;
        };
        if let Some(w) = matched[i] {
            outcomes[i] = Some(if opts.dry_run {
                Outcome::WouldPlace { exe, monitor: monitor.device.clone(), launch: false }
            } else {
                place(desktop, w.id, rule, monitor, false, opts.snap)
            });
            continue;
        }
        match (&rule.launch, opts.launch) {
            (Some(_), true) if opts.dry_run => {
                outcomes[i] = Some(Outcome::WouldPlace { exe, monitor: monitor.device.clone(), launch: true });
            }
            (Some(l), true) => {
                let mut l = l.clone();
                l.args.extend(browsers::launch_args(&rule.app.exe, &rule.tabs));
                match desktop.launch(&l) {
                    Ok(()) => pending.push(i),
                    Err(e) => outcomes[i] = Some(Outcome::Failed { exe, error: e.to_string() }),
                }
            }
            _ => outcomes[i] = Some(Outcome::NotRunning { exe }),
        }
    }

    // Wait for launched apps to show a window, placing each one as it appears.
    let deadline = Instant::now() + opts.launch_timeout;
    while !pending.is_empty() {
        let windows = desktop.windows()?;
        pending.retain(|&i| {
            let rule = &preset.windows[i];
            match take(&windows, &mut used, |w| rule.app.matches(w)) {
                Some(w) => {
                    ids[i] = Some(w.id);
                    let monitor = resolve_monitor(&monitors, &rule.monitor).expect("resolved above");
                    outcomes[i] = Some(place(desktop, w.id, rule, monitor, true, opts.snap));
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

    if let Some(id) = front {
        desktop.focus(id);
    }
    if let Some(path) = opts.remember.as_deref().filter(|_| !opts.dry_run) {
        let map = preset.windows.iter().zip(&ids).filter_map(|(r, id)| id.map(|id| (rule_key(r), id))).collect();
        remembered.insert(preset.name.clone(), map);
        // Only a hint for next time: losing it is harmless.
        let _ = save_remembered(path, &remembered);
    }
    Ok(outcomes.into_iter().map(|o| o.expect("every rule has an outcome")).collect())
}

/// Pair each rule with an open window. Rules that name a title go first. Within that, a
/// pair scores by being the window the rule got last time, then by how many of the rule's saved tabs the window has open now (browsers),
/// then by its saved title, then by how close the window already is to the rule's spot.
/// The window list comes in z-order, which changes every time a window is moved, so
/// going by that order alone makes windows of one app swap places on each apply.
fn match_windows<'a>(
    desktop: &dyn Desktop,
    monitors: &[Monitor],
    preset: &Preset,
    windows: &'a [Window],
    known: &[Option<u64>],
    used: &mut HashSet<u64>,
) -> Vec<Option<&'a Window>> {
    // Chrome locks its current session file while it runs, so this often finds nothing.
    let wants_tabs = preset.windows.iter().any(|r| !r.tabs.is_empty());
    let open_tabs = if wants_tabs { tabs_by_window(desktop, windows) } else { HashMap::new() };
    let mut matched: Vec<Option<&Window>> = vec![None; preset.windows.len()];
    for specific in [true, false] {
        let mut pairs: Vec<(i64, i64, usize, usize)> = Vec::new();
        for (i, rule) in preset.windows.iter().enumerate() {
            if rule.app.title_contains.is_some() != specific {
                continue;
            }
            let target = resolve_monitor(monitors, &rule.monitor).map(|m| rule.placement.to_rect(m.work_area));
            for (k, w) in windows.iter().enumerate() {
                if used.contains(&w.id) || !rule.app.matches(w) {
                    continue;
                }
                let mut score = 0i64;
                if known.get(i).copied().flatten() == Some(w.id) {
                    score += 1000;
                }
                match open_tabs.get(&w.id) {
                    // Share of the tabs both have: a window with many tabs also open in
                    // another one still goes to the rule it matches best.
                    Some(now) if !rule.tabs.is_empty() => score += (100.0 * tab_overlap(&rule.tabs, now)).round() as i64,
                    _ => {
                        if rule.tabs.iter().any(|t| !t.title.is_empty() && w.title.starts_with(&t.title)) {
                            score += 5;
                        }
                    }
                }
                if !rule.title.is_empty() {
                    score += if w.title == rule.title { 60 } else { (40.0 * title_likeness(&w.title, &rule.title)).round() as i64 };
                }
                // Same size as its spot: for windows that can't be resized, the best clue.
                if let Some(t) = target
                    && rule.state == WindowState::Normal
                    && near(w.rect.width, t.width)
                    && near(w.rect.height, t.height)
                {
                    score += 30;
                }
                let distance = target.map(|t| t.center()).map_or(0, |(tx, ty)| {
                    let (cx, cy) = w.rect.center();
                    i64::from(tx - cx).pow(2) + i64::from(ty - cy).pow(2)
                });
                pairs.push((-score, distance, i, k));
            }
        }
        pairs.sort();
        for (_, _, i, k) in pairs {
            if matched[i].is_none() && !used.contains(&windows[k].id) {
                used.insert(windows[k].id);
                matched[i] = Some(&windows[k]);
            }
        }
    }
    matched
}

/// Per preset: the window each rule got, by what the rule is (not its position, which
/// changes when the preset is saved again).
type Remembered = HashMap<String, HashMap<String, u64>>;

fn rule_key(rule: &WindowRule) -> String {
    format!("{}|{:?}|{:?}|{:?}", rule.app.exe.to_ascii_lowercase(), rule.app.title_contains, rule.monitor, rule.placement)
}

/// Forget which windows a preset's rules got. Called when the preset is saved from
/// the open windows again: they are at their spots now, so matching finds them, and an
/// old memory would undo a swap made by hand before saving.
pub fn forget_windows(path: &Path, preset: &str) {
    let mut remembered = load_remembered(path);
    if remembered.remove(preset).is_some() {
        let _ = save_remembered(path, &remembered);
    }
}

fn load_remembered(path: &Path) -> Remembered {
    std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save_remembered(path: &Path, r: &Remembered) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, serde_json::to_string(r)?)?;
    Ok(())
}

/// Within 3% (and a few pixels for frame rounding).
fn near(a: i32, b: i32) -> bool {
    (a - b).abs() <= 8.max(b.abs() * 3 / 100)
}

/// Shared tabs over all tabs of both, by address.
fn tab_overlap(saved: &[Tab], now: &[Tab]) -> f64 {
    let shared = saved.iter().filter(|t| !t.url.is_empty() && now.iter().any(|n| same_url(&n.url, &t.url))).count();
    let all = saved.len() + now.len() - shared;
    if all == 0 { 0.0 } else { shared as f64 / all as f64 }
}

/// How alike two titles are, 0 to 1: the shared start and end over the longer one.
/// "notes.txt - Notepad" and "notes.txt* - Notepad" are close; two different
/// documents of one app share only the app name.
fn title_likeness(a: &str, b: &str) -> f64 {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let longest = a.len().max(b.len());
    if longest == 0 {
        return 0.0;
    }
    let start = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let end = a.iter().rev().zip(b.iter().rev()).take(a.len().min(b.len()) - start).take_while(|(x, y)| x == y).count();
    (start + end) as f64 / longest as f64
}

fn same_url(a: &str, b: &str) -> bool {
    let trim = |u: &str| u.trim_end_matches('/').to_ascii_lowercase();
    trim(a) == trim(b)
}

fn take<'a>(windows: &'a [Window], used: &mut HashSet<u64>, fits: impl Fn(&Window) -> bool) -> Option<&'a Window> {
    let w = windows.iter().find(|w| !used.contains(&w.id) && fits(w))?;
    used.insert(w.id);
    Some(w)
}

fn place(desktop: &dyn Desktop, id: u64, rule: &WindowRule, monitor: &Monitor, launched: bool, snap: bool) -> Outcome {
    let exe = rule.app.exe.clone();
    let rect = rule.placement.to_rect(monitor.work_area);
    match desktop.place(id, rect, rule.state, snap) {
        Ok(()) => Outcome::Placed { exe, monitor: monitor.device.clone(), launched },
        Err(e) => Outcome::Failed { exe, error: e.to_string() },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browsers::BrowserWindow;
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
            hotkey: None,
            windows: vec![WindowRule {
                app: AppMatch { exe: "slack.exe".into(), title_contains: None },
                monitor: MonitorRef { index: Some(1), ..Default::default() },
                placement: Placement::FULL,
                state: WindowState::Maximized,
                launch: Some(Launch { path: r"C:\Apps\slack.exe".into(), args: vec![] }),
                tabs: vec![],
                title: String::new(),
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
            tabs: vec![],
            title: String::new(),
        };
        let preset = Preset { name: "p".into(), description: None, hotkey: None, windows: vec![rule("a.exe", true), rule("b.exe", false)] };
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

    fn tab(url: &str, title: &str) -> Tab {
        Tab { url: url.into(), title: title.into() }
    }

    #[test]
    fn capture_saves_browser_tabs() {
        let mut d = two_screens();
        d.windows.borrow_mut().extend([
            FakeDesktop::window(1, "chrome.exe", "Inbox - Google Chrome", Rect::new(0, 0, 100, 100)),
            FakeDesktop::window(2, "chrome.exe", "Docs - Google Chrome", Rect::new(1920, 0, 100, 100)),
            FakeDesktop::window(3, "code.exe", "a", Rect::new(0, 0, 100, 100)),
        ]);
        let session = |tabs: Vec<Tab>| BrowserWindow { bounds: None, tabs, active: 0 };
        d.browser_sessions = vec![
            ("chrome.exe".into(), session(vec![tab("https://docs", "Docs"), tab("https://x", "X")])),
            ("chrome.exe".into(), session(vec![tab("https://mail", "Inbox")])),
        ];
        let p = capture(&d, "p", &CaptureOptions::default()).unwrap();
        assert_eq!(p.windows[0].tabs, vec![tab("https://mail", "Inbox")]);
        assert_eq!(p.windows[1].tabs.len(), 2);
        assert!(p.windows[2].tabs.is_empty());
    }

    #[test]
    fn browser_windows_go_back_to_their_own_rule() {
        let d = two_screens();
        // Open in the other order from the preset.
        d.windows.borrow_mut().extend([
            FakeDesktop::window(1, "chrome.exe", "Docs - Google Chrome", Rect::new(5, 5, 10, 10)),
            FakeDesktop::window(2, "chrome.exe", "Inbox - Google Chrome", Rect::new(5, 5, 10, 10)),
        ]);
        let rule = |device: &str, tabs: Vec<Tab>| WindowRule {
            app: AppMatch { exe: "chrome.exe".into(), title_contains: None },
            monitor: MonitorRef { device: Some(device.into()), index: None, primary: false },
            placement: Placement::FULL,
            state: WindowState::Normal,
            launch: None,
            tabs,
            title: String::new(),
        };
        let preset = Preset {
            name: "p".into(),
            description: None,
            hotkey: None,
            windows: vec![rule("DISPLAY1", vec![tab("https://mail", "Inbox")]), rule("DISPLAY2", vec![tab("https://docs", "Docs")])],
        };
        apply(&d, &preset, &opts()).unwrap();
        let ws = d.windows.borrow();
        assert_eq!(ws[1].rect.x, 0, "Inbox on screen 1");
        assert_eq!(ws[0].rect.x, 1920, "Docs on screen 2");
    }

    #[test]
    fn a_missing_browser_window_opens_with_its_tabs() {
        let mut d = two_screens();
        d.launch_creates_window = true;
        let preset = Preset {
            name: "p".into(),
            description: None,
            hotkey: None,
            windows: vec![WindowRule {
                app: AppMatch { exe: "msedge.exe".into(), title_contains: None },
                monitor: MonitorRef::default(),
                placement: Placement::FULL,
                state: WindowState::Normal,
                launch: Some(Launch { path: r"C:\Edge\msedge.exe".into(), args: vec!["--profile-directory=Default".into()] }),
                tabs: vec![tab("https://a", "A"), tab("https://b", "B")],
                title: String::new(),
            }],
        };
        apply(&d, &preset, &opts()).unwrap();
        assert_eq!(d.launched.borrow()[0].args, ["--profile-directory=Default", "--new-window", "https://a", "https://b"]);
    }

    fn chrome_rule(device: &str, tabs: Vec<Tab>) -> WindowRule {
        WindowRule {
            app: AppMatch { exe: "chrome.exe".into(), title_contains: None },
            monitor: MonitorRef { device: Some(device.into()), index: None, primary: false },
            placement: Placement::FULL,
            state: WindowState::Normal,
            launch: None,
            tabs,
            title: String::new(),
        }
    }

    #[test]
    fn browser_windows_match_by_open_tabs_when_titles_changed() {
        let mut d = two_screens();
        // The active tabs are different from when the preset was saved.
        d.windows.borrow_mut().extend([
            FakeDesktop::window(1, "chrome.exe", "Docs - Google Chrome", Rect::new(5, 5, 10, 10)),
            FakeDesktop::window(2, "chrome.exe", "News - Google Chrome", Rect::new(5, 5, 10, 10)),
        ]);
        let session = |tabs: Vec<Tab>| BrowserWindow { bounds: None, tabs, active: 0 };
        d.browser_sessions = vec![
            ("chrome.exe".into(), session(vec![tab("https://docs", "Docs"), tab("https://mail/", "Inbox (3)")])),
            ("chrome.exe".into(), session(vec![tab("https://news", "News"), tab("https://video", "Video")])),
        ];
        let preset = Preset {
            name: "p".into(),
            description: None,
            hotkey: None,
            windows: vec![chrome_rule("DISPLAY1", vec![tab("https://video", "Video")]), chrome_rule("DISPLAY2", vec![tab("https://mail", "Inbox")])],
        };
        apply(&d, &preset, &opts()).unwrap();
        let ws = d.windows.borrow();
        assert_eq!(ws[0].rect.x, 1920, "the mail window on screen 2");
        assert_eq!(ws[1].rect.x, 0, "the video window on screen 1");
    }

    #[test]
    fn windows_of_one_app_stay_put_when_applied_again() {
        let d = two_screens();
        // Listed in the opposite order from the rules, as z-order may be after an apply.
        d.windows.borrow_mut().extend([
            FakeDesktop::window(1, "chrome.exe", "A - Google Chrome", Rect::new(1920, 0, 1920, 1040)),
            FakeDesktop::window(2, "chrome.exe", "B - Google Chrome", Rect::new(0, 0, 1920, 1040)),
        ]);
        let preset =
            Preset { name: "p".into(), description: None, hotkey: None, windows: vec![chrome_rule("DISPLAY1", vec![]), chrome_rule("DISPLAY2", vec![])] };
        for _ in 0..2 {
            apply(&d, &preset, &opts()).unwrap();
            let ws = d.windows.borrow();
            assert_eq!(ws[0].rect.x, 1920, "A stays on screen 2");
            assert_eq!(ws[1].rect.x, 0, "B stays on screen 1");
        }
    }

    #[test]
    fn a_window_goes_back_to_the_rule_it_had_last_time() {
        let d = two_screens();
        d.windows.borrow_mut().extend([
            FakeDesktop::window(1, "chrome.exe", "A - Google Chrome", Rect::new(0, 0, 100, 100)),
            FakeDesktop::window(2, "chrome.exe", "B - Google Chrome", Rect::new(1920, 0, 100, 100)),
        ]);
        let preset =
            Preset { name: "p".into(), description: None, hotkey: None, windows: vec![chrome_rule("DISPLAY1", vec![]), chrome_rule("DISPLAY2", vec![])] };
        let file = std::env::temp_dir().join(format!("paneful-remember-{}.json", std::process::id()));
        let opts = ApplyOptions { remember: Some(file.clone()), ..opts() };
        apply(&d, &preset, &opts).unwrap();
        // Swap them by hand; the next apply puts each back where it was.
        d.windows.borrow_mut()[0].rect = Rect::new(1920, 0, 100, 100);
        d.windows.borrow_mut()[1].rect = Rect::new(0, 0, 100, 100);
        apply(&d, &preset, &opts).unwrap();
        let _ = std::fs::remove_file(&file);
        let ws = d.windows.borrow();
        assert_eq!(ws[0].rect.x, 0, "A back on screen 1");
        assert_eq!(ws[1].rect.x, 1920, "B back on screen 2");
    }

    fn rule_at(exe: &str, device: &str, placement: Placement, title: &str) -> WindowRule {
        WindowRule {
            app: AppMatch { exe: exe.into(), title_contains: None },
            monitor: MonitorRef { device: Some(device.into()), index: None, primary: false },
            placement,
            state: WindowState::Normal,
            launch: None,
            tabs: vec![],
            title: title.into(),
        }
    }

    fn preset_of(windows: Vec<WindowRule>) -> Preset {
        Preset { name: "p".into(), description: None, hotkey: None, windows }
    }

    #[test]
    fn same_titled_windows_go_by_size() {
        let d = two_screens();
        // Same app, same title, and each nearer the other's spot: only the size tells.
        d.windows.borrow_mut().extend([
            FakeDesktop::window(1, "share.exe", "Share Screen", Rect::new(1920, 0, 400, 300)),
            FakeDesktop::window(2, "share.exe", "Share Screen", Rect::new(0, 0, 1280, 1440)),
        ]);
        let half = Placement { x: 0.0, y: 0.0, width: 0.5, height: 1.0 };
        let small = Placement::from_rect(Rect::new(0, 0, 400, 300), Rect::new(0, 0, 1920, 1080));
        let p = preset_of(vec![rule_at("share.exe", "DISPLAY1", small, "Share Screen"), rule_at("share.exe", "DISPLAY2", half, "Share Screen")]);
        apply(&d, &p, &opts()).unwrap();
        let ws = d.windows.borrow();
        assert_eq!((ws[0].rect.x, ws[0].rect.width), (0, 400), "the small one on screen 1");
        assert_eq!((ws[1].rect.x, ws[1].rect.width), (1920, 1280), "the big one on screen 2");
    }

    #[test]
    fn saved_titles_tell_windows_apart() {
        let d = two_screens();
        d.windows.borrow_mut().extend([
            FakeDesktop::window(1, "notepad.exe", "b.txt - Notepad", Rect::new(0, 0, 960, 1040)),
            FakeDesktop::window(2, "notepad.exe", "a.txt - Notepad", Rect::new(1920, 0, 960, 1040)),
        ]);
        let half = Placement { x: 0.0, y: 0.0, width: 0.5, height: 1.0 };
        let p = preset_of(vec![rule_at("notepad.exe", "DISPLAY1", half, "a.txt - Notepad"), rule_at("notepad.exe", "DISPLAY2", half, "b.txt - Notepad")]);
        apply(&d, &p, &opts()).unwrap();
        let ws = d.windows.borrow();
        assert_eq!(ws[1].rect.x, 0, "a.txt on screen 1");
        assert_eq!(ws[0].rect.x, 1920, "b.txt on screen 2");
    }

    #[test]
    fn titles_compare_by_start_and_end() {
        assert!(title_likeness("notes.txt - Notepad", "notes.txt* - Notepad") > 0.9);
        assert!(title_likeness("a.txt - Notepad", "b.txt - Notepad") < title_likeness("a.txt - Notepad", "a.txt* - Notepad"));
        assert_eq!(title_likeness("", ""), 0.0);
    }

    #[test]
    fn saving_again_keeps_a_swap_made_by_hand() {
        let d = two_screens();
        d.windows
            .borrow_mut()
            .extend([FakeDesktop::window(1, "app.exe", "A", Rect::new(0, 0, 100, 100)), FakeDesktop::window(2, "app.exe", "B", Rect::new(1920, 0, 100, 100))]);
        let file = std::env::temp_dir().join(format!("paneful-forget-{}.json", std::process::id()));
        let opts = ApplyOptions { remember: Some(file.clone()), ..opts() };
        let first = capture(&d, "p", &CaptureOptions::default()).unwrap();
        apply(&d, &first, &opts).unwrap();
        // Swap by hand, save again, apply: the swap stays.
        d.windows.borrow_mut()[0].rect = Rect::new(1920, 0, 100, 100);
        d.windows.borrow_mut()[1].rect = Rect::new(0, 0, 100, 100);
        let second = capture(&d, "p", &CaptureOptions::default()).unwrap();
        forget_windows(&file, "p");
        apply(&d, &second, &opts).unwrap();
        let _ = std::fs::remove_file(&file);
        let ws = d.windows.borrow();
        assert_eq!(ws[0].rect.x, 1920);
        assert_eq!(ws[1].rect.x, 0);
    }
}

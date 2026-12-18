//! Browsers: which tabs each window has, read from the browser's own session file,
//! and how to open a window with those tabs again.
//!
//! Chromium browsers (Chrome, Edge, Brave, Vivaldi, Opera) keep an append-only log of
//! commands in `<profile>\Sessions\Session_*` ("SNSS"). Firefox keeps JSON compressed
//! with LZ4 in `<profile>\sessionstore-backups\recovery.jsonlz4`. Both are read only.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

use crate::model::{Rect, Window};

/// One tab to open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tab {
    pub url: String,
    /// The page title when it was saved; helps find the window again.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
}

/// A browser window as the browser's session file describes it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BrowserWindow {
    pub bounds: Option<Rect>,
    pub tabs: Vec<Tab>,
    /// The tab in front.
    pub active: usize,
}

impl BrowserWindow {
    pub fn active_title(&self) -> &str {
        self.tabs.get(self.active).map_or("", |t| t.title.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    Chromium,
    Firefox,
}

/// A browser paneful knows, by its program name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Browser {
    pub exe: &'static str,
    pub family: Family,
    /// Where its profiles are, under `%LOCALAPPDATA%` for Chromium and `%APPDATA%` for Firefox.
    dir: &'static str,
}

const BROWSERS: &[Browser] = &[
    Browser { exe: "chrome.exe", family: Family::Chromium, dir: r"Google\Chrome\User Data" },
    Browser { exe: "msedge.exe", family: Family::Chromium, dir: r"Microsoft\Edge\User Data" },
    Browser { exe: "brave.exe", family: Family::Chromium, dir: r"BraveSoftware\Brave-Browser\User Data" },
    Browser { exe: "vivaldi.exe", family: Family::Chromium, dir: r"Vivaldi\User Data" },
    Browser { exe: "opera.exe", family: Family::Chromium, dir: r"Opera Software\Opera Stable" },
    Browser { exe: "firefox.exe", family: Family::Firefox, dir: r"Mozilla\Firefox\Profiles" },
];

pub fn browser(exe: &str) -> Option<Browser> {
    BROWSERS.iter().copied().find(|b| b.exe.eq_ignore_ascii_case(exe))
}

/// Arguments that open one new window with `tabs`.
pub fn launch_args(exe: &str, tabs: &[Tab]) -> Vec<String> {
    let Some(b) = browser(exe) else { return Vec::new() };
    if tabs.is_empty() {
        return Vec::new();
    }
    let flag = match b.family {
        Family::Chromium => "--new-window",
        Family::Firefox => "-new-window",
    };
    std::iter::once(flag.to_string()).chain(tabs.iter().map(|t| t.url.clone())).collect()
}

/// Every open window of a browser. What the Paneful extension last reported comes
/// first; otherwise the browser's own session files, from all its profiles. Missing
/// files give no windows.
pub fn read(b: Browser) -> Vec<BrowserWindow> {
    if let Some(windows) = from_extension(b) {
        return windows;
    }
    let base = match b.family {
        Family::Chromium => dirs::data_local_dir(),
        Family::Firefox => dirs::config_dir(),
    };
    let Some(root) = base.map(|d| d.join(b.dir)) else { return Vec::new() };
    let mut out = Vec::new();
    for profile in subdirs(&root).into_iter().chain(Some(root.clone())) {
        let parsed = match b.family {
            Family::Chromium => newest_session(&profile.join("Sessions")).and_then(|f| std::fs::read(f).ok()).map(|bytes| parse_snss(&bytes)),
            Family::Firefox => std::fs::read(profile.join("sessionstore-backups").join("recovery.jsonlz4")).ok().map(|b| parse_firefox(&b)),
        };
        if let Some(Ok(windows)) = parsed {
            out.extend(windows);
        }
    }
    out
}

/// The extension reports at least once a minute while the browser runs, so an older
/// file is from a browser that has since closed.
const EXTENSION_FRESH: std::time::Duration = std::time::Duration::from_secs(180);

/// Where the extension's helper (tabs-host) saves the tabs of `exe`.
pub fn extension_file(exe: &str) -> Option<PathBuf> {
    dirs::data_local_dir().map(|d| d.join("paneful").join("tabs").join(format!("{}.json", exe.to_ascii_lowercase())))
}

fn from_extension(b: Browser) -> Option<Vec<BrowserWindow>> {
    if b.family != Family::Chromium {
        return None;
    }
    let path = extension_file(b.exe)?;
    let age = std::fs::metadata(&path).ok()?.modified().ok()?.elapsed().unwrap_or_default();
    if age > EXTENSION_FRESH {
        return None;
    }
    parse_extension(&std::fs::read(path).ok()?).ok()
}

/// Whether the Paneful extension has reported recently for this browser.
pub fn extension_active(exe: &str) -> bool {
    browser(exe).and_then(from_extension).is_some()
}

#[derive(Deserialize)]
struct ExtReport {
    windows: Vec<ExtWindow>,
}

#[derive(Deserialize)]
struct ExtWindow {
    left: Option<i32>,
    top: Option<i32>,
    width: Option<i32>,
    height: Option<i32>,
    #[serde(default)]
    tabs: Vec<ExtTab>,
}

#[derive(Deserialize)]
struct ExtTab {
    #[serde(default)]
    url: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    active: bool,
}

/// The extension's report. Its window bounds are in the browser's scaled units, not
/// screen pixels; [`pair`] allows for that.
pub fn parse_extension(bytes: &[u8]) -> Result<Vec<BrowserWindow>> {
    let report: ExtReport = serde_json::from_slice(bytes)?;
    Ok(report
        .windows
        .into_iter()
        .map(|w| {
            let active = w.tabs.iter().position(|t| t.active).unwrap_or(0);
            let tabs: Vec<Tab> = w.tabs.into_iter().map(|t| Tab { url: t.url, title: t.title }).collect();
            let bounds = match (w.left, w.top, w.width, w.height) {
                (Some(x), Some(y), Some(width), Some(height)) => Some(Rect::new(x, y, width, height)),
                _ => None,
            };
            BrowserWindow { bounds, active, tabs }
        })
        .collect())
}

fn subdirs(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.is_dir()).collect()
}

fn newest_session(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().starts_with("Session_"))
        .max_by_key(|e| e.metadata().and_then(|m| m.modified()).ok())
        .map(|e| e.path())
}

/// Pair OS windows of one browser with the browser's own windows: by the title of the
/// tab in front, then by position, then in order. Returns, for each OS window, the
/// index of its browser window.
pub fn pair(os: &[&Window], browser: &[BrowserWindow]) -> Vec<Option<usize>> {
    // Browsers report bounds in their own scaled units (screen pixels divided by the
    // display scale), so try the usual scales and keep the one that fits best.
    let scales = [1.0, 1.25, 1.5, 1.75, 2.0, 2.25, 2.5, 3.0];
    let mut best: Option<(i64, Vec<Option<usize>>)> = None;
    for scale in scales {
        let (cost, out) = pair_at(os, browser, scale);
        if best.as_ref().is_none_or(|(c, _)| cost < *c) {
            best = Some((cost, out));
        }
        if browser.iter().all(|b| b.bounds.is_none()) {
            break;
        }
    }
    best.map(|(_, out)| out).unwrap_or_default()
}

/// Pair at one scale: by title and distance together, closest pairs first. Returns the
/// summed distance of the pairs made by position, and the pairing.
fn pair_at(os: &[&Window], browser: &[BrowserWindow], scale: f64) -> (i64, Vec<Option<usize>>) {
    let mut pairs: Vec<(bool, i64, usize, usize)> = Vec::new();
    for (i, w) in os.iter().enumerate() {
        let (cx, cy) = w.rect.center();
        for (j, b) in browser.iter().enumerate() {
            let titled = !b.active_title().is_empty() && w.title.starts_with(b.active_title());
            let distance = b.bounds.map_or(i64::MAX / 4, |r| {
                let (bx, by) = r.center();
                let (bx, by) = ((f64::from(bx) * scale) as i64, (f64::from(by) * scale) as i64);
                (bx - i64::from(cx)).pow(2) + (by - i64::from(cy)).pow(2)
            });
            pairs.push((!titled, distance, i, j));
        }
    }
    pairs.sort();
    let mut out = vec![None; os.len()];
    let mut taken = vec![false; browser.len()];
    let mut cost = 0i64;
    for (_, distance, i, j) in pairs {
        if out[i].is_none() && !taken[j] {
            out[i] = Some(j);
            taken[j] = true;
            cost = cost.saturating_add(distance.min(i64::MAX / 4));
        }
    }
    (cost, out)
}

// ---- Chromium ----

// Command ids from Chromium's components/sessions/core/session_service_commands.cc.
const SET_TAB_WINDOW: u8 = 0;
const SET_TAB_INDEX_IN_WINDOW: u8 = 2;
const UPDATE_TAB_NAVIGATION: u8 = 6;
const SET_SELECTED_NAVIGATION_INDEX: u8 = 7;
const SET_SELECTED_TAB_IN_INDEX: u8 = 8;
const SET_WINDOW_TYPE: u8 = 9;
const SET_WINDOW_BOUNDS_2: u8 = 10;
const SET_WINDOW_BOUNDS_3: u8 = 14;
const TAB_CLOSED: u8 = 16;
const WINDOW_CLOSED: u8 = 17;

#[derive(Default)]
struct CTab {
    window: i32,
    index: i32,
    navigations: HashMap<i32, Tab>,
    selected: i32,
}

#[derive(Default)]
struct CWindow {
    bounds: Option<Rect>,
    selected: i32,
    normal: bool,
}

fn i32_at(b: &[u8], at: usize) -> Option<i32> {
    Some(i32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// Reads Chromium's `base::Pickle`: a u32 size, then 4-byte aligned fields.
struct Pickle<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Pickle<'a> {
    fn new(b: &'a [u8]) -> Self {
        Self { b, at: 4 }
    }
    fn int(&mut self) -> Option<i32> {
        let v = i32_at(self.b, self.at)?;
        self.at += 4;
        Some(v)
    }
    fn bytes(&mut self, len: usize) -> Option<&'a [u8]> {
        let s = self.b.get(self.at..self.at + len)?;
        self.at += len.div_ceil(4) * 4;
        Some(s)
    }
    fn string(&mut self) -> Option<String> {
        let len = usize::try_from(self.int()?).ok()?;
        Some(String::from_utf8_lossy(self.bytes(len)?).into_owned())
    }
    fn string16(&mut self) -> Option<String> {
        let len = usize::try_from(self.int()?).ok()?;
        let raw = self.bytes(len * 2)?;
        let units: Vec<u16> = raw.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        Some(String::from_utf16_lossy(&units))
    }
}

pub fn parse_snss(bytes: &[u8]) -> Result<Vec<BrowserWindow>> {
    if bytes.get(..4) != Some(b"SNSS") {
        bail!("not a Chromium session file");
    }
    let mut tabs: HashMap<i32, CTab> = HashMap::new();
    let mut windows: HashMap<i32, CWindow> = HashMap::new();
    let mut at = 8;
    while at + 2 <= bytes.len() {
        let size = usize::from(u16::from_le_bytes([bytes[at], bytes[at + 1]]));
        at += 2;
        let Some(cmd) = bytes.get(at..at + size) else { break };
        at += size;
        let Some((&id, p)) = cmd.split_first() else { continue };
        let int = |n: usize| i32_at(p, n * 4);
        match id {
            SET_TAB_WINDOW => {
                if let (Some(w), Some(t)) = (int(0), int(1)) {
                    tabs.entry(t).or_default().window = w;
                    windows.entry(w).or_insert_with(|| CWindow { normal: true, ..Default::default() });
                }
            }
            SET_TAB_INDEX_IN_WINDOW => {
                if let (Some(t), Some(i)) = (int(0), int(1)) {
                    tabs.entry(t).or_default().index = i;
                }
            }
            UPDATE_TAB_NAVIGATION => {
                let mut pk = Pickle::new(p);
                let parsed = (|| Some((pk.int()?, pk.int()?, pk.string()?, pk.string16()?)))();
                if let Some((t, index, url, title)) = parsed {
                    tabs.entry(t).or_default().navigations.insert(index, Tab { url, title });
                }
            }
            SET_SELECTED_NAVIGATION_INDEX => {
                if let (Some(t), Some(i)) = (int(0), int(1)) {
                    tabs.entry(t).or_default().selected = i;
                }
            }
            SET_SELECTED_TAB_IN_INDEX => {
                if let (Some(w), Some(i)) = (int(0), int(1)) {
                    windows.entry(w).or_insert_with(|| CWindow { normal: true, ..Default::default() }).selected = i;
                }
            }
            SET_WINDOW_TYPE => {
                if let (Some(w), Some(kind)) = (int(0), int(1)) {
                    windows.entry(w).or_default().normal = kind == 0;
                }
            }
            SET_WINDOW_BOUNDS_2 | SET_WINDOW_BOUNDS_3 => {
                if let (Some(w), Some(x), Some(y), Some(wd), Some(h)) = (int(0), int(1), int(2), int(3), int(4)) {
                    windows.entry(w).or_insert_with(|| CWindow { normal: true, ..Default::default() }).bounds = Some(Rect::new(x, y, wd, h));
                }
            }
            TAB_CLOSED => {
                if let Some(t) = int(0) {
                    tabs.remove(&t);
                }
            }
            WINDOW_CLOSED => {
                if let Some(w) = int(0) {
                    windows.remove(&w);
                }
            }
            _ => {}
        }
    }

    let mut ids: Vec<i32> = windows.iter().filter(|(_, w)| w.normal).map(|(id, _)| *id).collect();
    ids.sort_unstable();
    Ok(ids
        .into_iter()
        .filter_map(|id| {
            let w = &windows[&id];
            let mut own: Vec<&CTab> = tabs.values().filter(|t| t.window == id && !t.navigations.is_empty()).collect();
            own.sort_by_key(|t| t.index);
            let tabs: Vec<Tab> = own
                .iter()
                .filter_map(|t| t.navigations.get(&t.selected).or_else(|| t.navigations.iter().max_by_key(|(i, _)| **i).map(|(_, n)| n)).cloned())
                .filter(|t| !t.url.is_empty())
                .collect();
            if tabs.is_empty() {
                return None;
            }
            let active = usize::try_from(w.selected).unwrap_or(0).min(tabs.len() - 1);
            Some(BrowserWindow { bounds: w.bounds, tabs, active })
        })
        .collect())
}

// ---- Firefox ----

#[derive(Deserialize)]
struct FfSession {
    #[serde(default)]
    windows: Vec<FfWindow>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FfWindow {
    #[serde(default)]
    tabs: Vec<FfTab>,
    /// 1-based.
    #[serde(default)]
    selected: usize,
    screen_x: Option<i32>,
    screen_y: Option<i32>,
    width: Option<i32>,
    height: Option<i32>,
}

#[derive(Deserialize)]
struct FfTab {
    #[serde(default)]
    entries: Vec<FfEntry>,
    /// 1-based.
    #[serde(default)]
    index: usize,
}

#[derive(Deserialize)]
struct FfEntry {
    #[serde(default)]
    url: String,
    #[serde(default)]
    title: String,
}

/// `mozLz40\0`, then the size and an LZ4 block.
pub fn parse_firefox(bytes: &[u8]) -> Result<Vec<BrowserWindow>> {
    let Some(body) = bytes.strip_prefix(b"mozLz40\0") else { bail!("not a Firefox session file") };
    let json = lz4_flex::block::decompress_size_prepended(body)?;
    parse_firefox_json(&json)
}

pub fn parse_firefox_json(json: &[u8]) -> Result<Vec<BrowserWindow>> {
    let s: FfSession = serde_json::from_slice(json)?;
    Ok(s.windows
        .into_iter()
        .filter_map(|w| {
            let tabs: Vec<Tab> = w
                .tabs
                .iter()
                .filter_map(|t| t.entries.get(t.index.max(1) - 1).or(t.entries.last()))
                .filter(|e| !e.url.is_empty())
                .map(|e| Tab { url: e.url.clone(), title: e.title.clone() })
                .collect();
            if tabs.is_empty() {
                return None;
            }
            let bounds = match (w.screen_x, w.screen_y, w.width, w.height) {
                (Some(x), Some(y), Some(wd), Some(h)) => Some(Rect::new(x, y, wd, h)),
                _ => None,
            };
            Some(BrowserWindow { bounds, active: w.selected.max(1).min(tabs.len()) - 1, tabs })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::WindowState;

    /// Builds SNSS files the way Chromium writes them.
    struct Snss(Vec<u8>);

    impl Snss {
        fn new() -> Self {
            Self(b"SNSS\x03\0\0\0".to_vec())
        }
        fn cmd(&mut self, id: u8, payload: &[u8]) -> &mut Self {
            self.0.extend(u16::try_from(payload.len() + 1).unwrap().to_le_bytes());
            self.0.push(id);
            self.0.extend(payload);
            self
        }
        fn ints(&mut self, id: u8, v: &[i32]) -> &mut Self {
            let p: Vec<u8> = v.iter().flat_map(|i| i.to_le_bytes()).collect();
            self.cmd(id, &p)
        }
        fn nav(&mut self, tab: i32, index: i32, url: &str, title: &str) -> &mut Self {
            let mut p = Vec::new();
            let pad = |p: &mut Vec<u8>| p.resize(p.len().div_ceil(4) * 4, 0);
            p.extend(tab.to_le_bytes());
            p.extend(index.to_le_bytes());
            p.extend((url.len() as i32).to_le_bytes());
            p.extend(url.as_bytes());
            pad(&mut p);
            let t: Vec<u16> = title.encode_utf16().collect();
            p.extend((t.len() as i32).to_le_bytes());
            p.extend(t.iter().flat_map(|u| u.to_le_bytes()));
            pad(&mut p);
            p.extend(0i32.to_le_bytes()); // page state, unread
            let mut out = (p.len() as u32).to_le_bytes().to_vec();
            out.extend(p);
            self.cmd(UPDATE_TAB_NAVIGATION, &out)
        }
    }

    #[test]
    fn reads_chromium_windows_and_tabs() {
        let mut s = Snss::new();
        s.ints(SET_WINDOW_BOUNDS_3, &[1, 0, 0, 1280, 1400, 1])
            .ints(SET_TAB_WINDOW, &[1, 10])
            .ints(SET_TAB_INDEX_IN_WINDOW, &[10, 0])
            .nav(10, 0, "https://old.example", "Old")
            .nav(10, 1, "https://mail.example", "Inbox")
            .ints(SET_SELECTED_NAVIGATION_INDEX, &[10, 1])
            .ints(SET_TAB_WINDOW, &[1, 11])
            .ints(SET_TAB_INDEX_IN_WINDOW, &[11, 1])
            .nav(11, 0, "https://docs.rs", "Docs.rs")
            .ints(SET_SELECTED_TAB_IN_INDEX, &[1, 1])
            // A second window, then closed.
            .ints(SET_TAB_WINDOW, &[2, 20])
            .nav(20, 0, "https://gone.example", "Gone")
            .ints(WINDOW_CLOSED, &[2, 0, 0, 0])
            // A closed tab in the first window.
            .ints(SET_TAB_WINDOW, &[1, 12])
            .nav(12, 0, "https://closed.example", "Closed")
            .ints(TAB_CLOSED, &[12, 0, 0, 0]);
        let w = parse_snss(&s.0).unwrap();
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].bounds, Some(Rect::new(0, 0, 1280, 1400)));
        let urls: Vec<&str> = w[0].tabs.iter().map(|t| t.url.as_str()).collect();
        assert_eq!(urls, ["https://mail.example", "https://docs.rs"]);
        assert_eq!(w[0].active_title(), "Docs.rs");
    }

    #[test]
    fn skips_popups_and_garbage() {
        let mut s = Snss::new();
        s.ints(SET_TAB_WINDOW, &[5, 50]).nav(50, 0, "https://popup.example", "P").ints(SET_WINDOW_TYPE, &[5, 1]);
        assert!(parse_snss(&s.0).unwrap().is_empty());
        assert!(parse_snss(b"nope").is_err());
        // Cut off in the middle of a command.
        let mut s = Snss::new();
        s.ints(SET_TAB_WINDOW, &[1, 10]).nav(10, 0, "https://a.example", "A");
        let cut = &s.0[..s.0.len() - 5];
        assert!(parse_snss(cut).unwrap().is_empty());
    }

    #[test]
    fn reads_firefox_session() {
        let json = br#"{"windows":[{"selected":2,"screenX":1920,"screenY":0,"width":1280,"height":1000,
            "tabs":[{"index":2,"entries":[{"url":"https://a.example","title":"A"},{"url":"https://b.example","title":"B"}]},
                    {"index":1,"entries":[{"url":"https://c.example","title":"C"}]}]}]}"#;
        let compressed = lz4_flex::block::compress_prepend_size(json);
        let mut file = b"mozLz40\0".to_vec();
        file.extend(compressed);
        let w = parse_firefox(&file).unwrap();
        assert_eq!(w[0].tabs, vec![Tab { url: "https://b.example".into(), title: "B".into() }, Tab { url: "https://c.example".into(), title: "C".into() }]);
        assert_eq!(w[0].active_title(), "C");
        assert_eq!(w[0].bounds, Some(Rect::new(1920, 0, 1280, 1000)));
    }

    fn os(id: u64, title: &str, rect: Rect) -> Window {
        Window { id, title: title.into(), exe_path: "chrome.exe".into(), rect, state: WindowState::Normal }
    }

    fn bw(title: &str, bounds: Option<Rect>) -> BrowserWindow {
        BrowserWindow { bounds, tabs: vec![Tab { url: "u".into(), title: title.into() }], active: 0 }
    }

    #[test]
    fn pairs_by_title_then_position() {
        let a = os(1, "Inbox - Google Chrome", Rect::new(0, 0, 100, 100));
        let b = os(2, "Untitled - Google Chrome", Rect::new(2000, 0, 100, 100));
        let c = os(3, "Something - Google Chrome", Rect::new(5000, 0, 100, 100));
        let browser = [bw("Far", Some(Rect::new(2010, 0, 100, 100))), bw("Inbox", None), bw("Other", None)];
        assert_eq!(pair(&[&a, &b, &c], &browser), vec![Some(1), Some(0), Some(2)]);
    }

    #[test]
    fn launch_args_per_family() {
        let tabs = [Tab { url: "https://a".into(), title: String::new() }, Tab { url: "https://b".into(), title: String::new() }];
        assert_eq!(launch_args("MSEDGE.EXE", &tabs), ["--new-window", "https://a", "https://b"]);
        assert_eq!(launch_args("firefox.exe", &tabs)[0], "-new-window");
        assert!(launch_args("notepad.exe", &tabs).is_empty());
        assert!(launch_args("chrome.exe", &[]).is_empty());
    }

    #[test]
    fn reads_the_extension_report() {
        let json = br#"{"browser":"chrome.exe","windows":[
            {"left":0,"top":0,"width":800,"height":600,"state":"normal","tabs":[
                {"url":"https://a","title":"A","active":false},{"url":"https://b","title":"B","active":true}]},
            {"tabs":[]}]}"#;
        let w = parse_extension(json).unwrap();
        assert_eq!(w.len(), 2);
        assert_eq!(w[0].tabs.len(), 2);
        assert_eq!(w[0].active_title(), "B");
        assert!(w[1].tabs.is_empty());
    }

    #[test]
    fn same_titles_pair_by_scaled_position() {
        // Two windows both showing "New Tab", reported at 150% scale.
        let a = os(1, "New Tab - Google Chrome", Rect::new(3840, 0, 1920, 1000));
        let b = os(2, "New Tab - Google Chrome", Rect::new(0, 0, 1920, 1000));
        let browser = [bw("New Tab", Some(Rect::new(0, 0, 1280, 667))), bw("New Tab", Some(Rect::new(2560, 0, 1280, 667)))];
        assert_eq!(pair(&[&a, &b], &browser), vec![Some(1), Some(0)]);
    }
}

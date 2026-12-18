//! The presets file: `%APPDATA%\paneful\presets.toml` on Windows.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::model::Preset;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Start apps that are in a preset but not running.
    pub launch_missing: bool,
    /// How long to wait for a started app to open its window.
    pub launch_timeout_secs: u64,
    /// Keep a tray icon running for hotkeys, started with Windows.
    pub run_in_background: bool,
    /// Apply this preset when Windows starts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub startup_preset: Option<String>,
    /// Seconds to wait after signing in before applying it, so other apps can start.
    pub startup_delay_secs: u64,
    /// Snap windows that fill a half or a quarter of a screen the way Windows does,
    /// so they resize together and get their size back when dragged out.
    pub snap: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self { launch_missing: true, launch_timeout_secs: 20, run_in_background: false, startup_preset: None, startup_delay_secs: 10, snap: true }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub settings: Settings,
    #[serde(default, rename = "preset")]
    pub presets: Vec<Preset>,
}

impl Config {
    pub fn preset(&self, name: &str) -> Option<&Preset> {
        self.presets.iter().find(|p| p.name.eq_ignore_ascii_case(name))
    }

    /// Add a preset, replacing one with the same name.
    pub fn upsert(&mut self, preset: Preset) {
        match self.presets.iter_mut().find(|p| p.name.eq_ignore_ascii_case(&preset.name)) {
            Some(existing) => {
                // A new capture keeps what was set by hand.
                let description = existing.description.take();
                let hotkey = existing.hotkey.take();
                *existing = Preset { description: preset.description.or(description), hotkey: preset.hotkey.or(hotkey), ..preset };
            }
            None => self.presets.push(preset),
        }
    }

    pub fn remove(&mut self, name: &str) -> bool {
        let before = self.presets.len();
        self.presets.retain(|p| !p.name.eq_ignore_ascii_case(name));
        self.presets.len() != before
    }

    /// A name that no preset has yet, like "Preset 3".
    pub fn free_name(&self, base: &str) -> String {
        (1..).map(|i| if i == 1 { base.to_string() } else { format!("{base} {i}") }).find(|n| self.preset(n).is_none()).expect("unbounded")
    }
}

pub fn default_path() -> PathBuf {
    dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("paneful").join("presets.toml")
}

/// Where paneful remembers which window each rule got last time, beside the presets.
pub fn remember_path(presets: &Path) -> PathBuf {
    presets.with_file_name("windows.json")
}

/// Read the file. A missing file is an empty config.
pub fn load(path: &Path) -> Result<Config> {
    match std::fs::read_to_string(path) {
        Ok(text) => toml::from_str(&text).with_context(|| format!("{} is not valid", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
        Err(e) => Err(e).with_context(|| format!("could not read {}", path.display())),
    }
}

/// Write the file through a temporary file, so a crash never leaves half a file.
pub fn save(path: &Path, cfg: &Config) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = toml::to_string_pretty(cfg)?;
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path).with_context(|| format!("could not write {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::*;

    fn sample() -> Config {
        Config {
            settings: Settings::default(),
            presets: vec![Preset {
                name: "Coding".into(),
                description: Some("Editor left, browser right".into()),
                hotkey: Some("Ctrl+Alt+1".into()),
                windows: vec![WindowRule {
                    app: AppMatch { exe: "Code.exe".into(), title_contains: None },
                    monitor: MonitorRef { device: Some(r"\\.\DISPLAY1".into()), index: Some(0), primary: false },
                    placement: Placement { x: 0.0, y: 0.0, width: 0.5, height: 1.0 },
                    state: WindowState::Normal,
                    launch: Some(Launch { path: r"C:\Code\Code.exe".into(), args: vec![] }),
                    tabs: vec![],
                    title: String::new(),
                }],
            }],
        }
    }

    #[test]
    fn round_trips_through_toml() {
        let cfg = sample();
        let text = toml::to_string_pretty(&cfg).unwrap();
        assert!(text.contains("[[preset.window]]"), "{text}");
        assert_eq!(toml::from_str::<Config>(&text).unwrap(), cfg);
    }

    #[test]
    fn reads_hand_written_file() {
        let text = r#"
            [[preset]]
            name = "Streaming"

            [[preset.window]]
            match = { exe = "obs64.exe" }
            monitor = { primary = true }
            placement = { x = 0, y = 0, width = 1, height = 1 }
            state = "maximized"
        "#;
        let cfg: Config = toml::from_str(text).unwrap();
        assert_eq!(cfg.settings, Settings::default());
        let w = &cfg.presets[0].windows[0];
        assert!(w.monitor.primary);
        assert_eq!(w.state, WindowState::Maximized);
        assert_eq!(w.launch, None);
    }

    #[test]
    fn save_and_load_file() {
        let dir = std::env::temp_dir().join(format!("paneful-test-{}", std::process::id()));
        let path = dir.join("presets.toml");
        save(&path, &sample()).unwrap();
        assert_eq!(load(&path).unwrap(), sample());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn upsert_replaces_by_name_and_keeps_description() {
        let mut cfg = sample();
        cfg.upsert(Preset { name: "coding".into(), description: None, hotkey: None, windows: vec![] });
        assert_eq!(cfg.presets.len(), 1);
        assert!(cfg.presets[0].windows.is_empty());
        assert_eq!(cfg.presets[0].description.as_deref(), Some("Editor left, browser right"));
        assert_eq!(cfg.free_name("Coding"), "Coding 2");
        assert!(cfg.remove("CODING"));
    }
}

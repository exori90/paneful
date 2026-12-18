//! `paneful --background`: a tray icon that applies presets from their hotkeys or its
//! menu, and the preset chosen for when Windows starts. It follows the presets file, so
//! changes made in the window take effect at once, and it quits when the window turns
//! "Run in the background" off.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use anyhow::Result;
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows_sys::Win32::UI::WindowsAndMessaging::{DispatchMessageW, GetMessageW, MSG, PostQuitMessage, SetTimer, TranslateMessage};

use crate::config::{self, Config};
use crate::engine::{self, ApplyOptions};
use crate::{hotkey, icon, platform};

struct App {
    path: PathBuf,
    cfg: Config,
    modified: Option<SystemTime>,
    tray: TrayIcon,
    open_id: MenuId,
    quit_id: MenuId,
    /// Menu items and the presets they apply.
    menu_presets: Vec<(MenuId, String)>,
    hotkeys: GlobalHotKeyManager,
    /// Registered hotkeys and their presets.
    registered: Vec<(HotKey, String)>,
    /// Apply the startup preset at this moment.
    startup_at: Option<Instant>,
    busy: Arc<AtomicBool>,
}

fn modified(path: &std::path::Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

pub fn run(path: PathBuf, startup: bool) -> Result<()> {
    // One at a time; the guard keeps the claim until we return.
    let Some(_claim) = platform::claim_background() else { return Ok(()) };
    let cfg = config::load(&path).unwrap_or_default();
    if !cfg.settings.run_in_background {
        return Ok(());
    }
    let icon = tray_icon::Icon::from_rgba(icon::rgba(32), 32, 32)?;
    let tray = TrayIconBuilder::new().with_tooltip("Paneful").with_icon(icon).with_menu_on_left_click(false).build()?;
    let mut app = App {
        modified: modified(&path),
        path,
        startup_at: startup.then(|| Instant::now() + Duration::from_secs(cfg.settings.startup_delay_secs)),
        cfg,
        tray,
        open_id: MenuId::new("open"),
        quit_id: MenuId::new("quit"),
        menu_presets: Vec::new(),
        hotkeys: GlobalHotKeyManager::new()?,
        registered: Vec::new(),
        busy: Arc::new(AtomicBool::new(false)),
    };
    app.refresh();

    // SAFETY: a thread timer without a window; plain message loop on this thread, which
    // also serves the tray icon's and the hotkeys' hidden windows.
    unsafe {
        SetTimer(std::ptr::null_mut(), 0, 500, None);
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
            if !app.tick() {
                PostQuitMessage(0);
            }
        }
    }
    Ok(())
}

impl App {
    /// Menu and hotkeys from the presets.
    fn refresh(&mut self) {
        let menu = Menu::new();
        let _ = menu.append(&MenuItem::with_id(self.open_id.clone(), "Open Paneful", true, None));
        let _ = menu.append(&PredefinedMenuItem::separator());
        self.menu_presets.clear();
        for p in &self.cfg.presets {
            let text = match &p.hotkey {
                Some(k) => format!("{}\t{k}", p.name),
                None => p.name.clone(),
            };
            let item = MenuItem::new(text, !p.windows.is_empty(), None);
            self.menu_presets.push((item.id().clone(), p.name.clone()));
            let _ = menu.append(&item);
        }
        if self.cfg.presets.is_empty() {
            let _ = menu.append(&MenuItem::new("No presets yet", false, None));
        }
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&MenuItem::with_id(self.quit_id.clone(), "Quit", true, None));
        self.tray.set_menu(Some(Box::new(menu)));

        let old: Vec<HotKey> = self.registered.drain(..).map(|(h, _)| h).collect();
        let _ = self.hotkeys.unregister_all(&old);
        for p in &self.cfg.presets {
            let Some(text) = p.hotkey.as_deref().and_then(hotkey::for_global_hotkey) else { continue };
            let Ok(key) = text.parse::<HotKey>() else { continue };
            // Taken by another program, or by another preset: skip it.
            if self.hotkeys.register(key).is_ok() {
                self.registered.push((key, p.name.clone()));
            }
        }
    }

    /// Returns false to quit.
    fn tick(&mut self) -> bool {
        let now = modified(&self.path);
        if now != self.modified {
            self.modified = now;
            if let Ok(cfg) = config::load(&self.path) {
                if !cfg.settings.run_in_background {
                    return false;
                }
                self.cfg = cfg;
                self.refresh();
            }
        }
        while let Ok(e) = GlobalHotKeyEvent::receiver().try_recv() {
            if e.state == HotKeyState::Pressed
                && let Some((_, name)) = self.registered.iter().find(|(h, _)| h.id() == e.id)
            {
                self.apply(&name.clone());
            }
        }
        while let Ok(e) = MenuEvent::receiver().try_recv() {
            if e.id == self.open_id {
                open_window();
            } else if e.id == self.quit_id {
                return false;
            } else if let Some((_, name)) = self.menu_presets.iter().find(|(id, _)| *id == e.id) {
                self.apply(&name.clone());
            }
        }
        while let Ok(e) = TrayIconEvent::receiver().try_recv() {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                open_window();
            }
        }
        if self.startup_at.is_some_and(|t| Instant::now() >= t) {
            self.startup_at = None;
            if let Some(name) = self.cfg.settings.startup_preset.clone() {
                self.apply(&name);
            }
        }
        true
    }

    /// Apply a preset on a thread of its own, so the tray stays responsive while apps start.
    fn apply(&self, name: &str) {
        let Some(preset) = self.cfg.preset(name).cloned() else { return };
        if self.busy.swap(true, Ordering::SeqCst) {
            return;
        }
        let opts = ApplyOptions {
            remember: Some(config::remember_path(&self.path)),
            launch: self.cfg.settings.launch_missing,
            launch_timeout: Duration::from_secs(self.cfg.settings.launch_timeout_secs),
            snap: self.cfg.settings.snap,
            ..Default::default()
        };
        let busy = self.busy.clone();
        std::thread::spawn(move || {
            if let Ok(d) = platform::native() {
                let _ = engine::apply(&*d, &preset, &opts);
            }
            busy.store(false, Ordering::SeqCst);
        });
    }
}

/// Bring the window to the front when it is open, else start it.
fn open_window() {
    if platform::window_open() && platform::show_window(crate::ui::TITLE, 2000) {
        return;
    }
    let _ = platform::start_self(&[]);
}

//! The window: a list of presets, an editor for one, the screens, and settings.
//! Like Hidra's settings window, changes save by themselves a moment after they are made.

mod map;
mod presets;
pub mod theme;

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use anyhow::Result;
use eframe::egui::{self, Color32, RichText};
use egui_phosphor::regular as icon;

use crate::config::{self, Config};
use crate::engine::{self, ApplyOptions, CaptureOptions, Outcome};
use crate::model::{Monitor, Preset, Window, WindowState};
use crate::platform::{self, Desktop, fake::FakeDesktop};

pub const TITLE: &str = "Paneful";
/// Seconds after the last change before saving, so typing a name is one save.
const SAVE_DELAY: f64 = 0.4;
/// Seconds between looks at the screens and windows.
const LOOK_EVERY: f64 = 2.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Presets,
    Screens,
    Settings,
}

const PAGES: &[(Page, &str, &str)] =
    &[(Page::Presets, "Presets", icon::SQUARES_FOUR), (Page::Screens, "Screens", icon::MONITOR), (Page::Settings, "Settings", icon::GEAR_SIX)];

/// Open the window.
pub fn run(path: PathBuf, demo: bool) -> eframe::Result {
    // One window at a time: another start brings the open one to the front instead.
    #[cfg(windows)]
    let _claim = if demo {
        None
    } else {
        match crate::platform::claim_window() {
            Some(c) => Some(c),
            None => {
                crate::platform::show_window(TITLE, 5000);
                return Ok(());
            }
        }
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(TITLE)
            .with_app_id("paneful")
            .with_icon(egui::IconData { rgba: crate::icon::rgba(64), width: 64, height: 64 })
            .with_inner_size([1000.0, 720.0])
            .with_min_inner_size([820.0, 520.0]),
        ..Default::default()
    };
    eframe::run_native(
        "paneful",
        options,
        Box::new(move |cc| {
            theme::apply(&cc.egui_ctx);
            Ok(Box::new(App::open(path, demo)))
        }),
    )
}

pub struct App {
    path: PathBuf,
    cfg: Config,
    /// What is on disk.
    saved: Config,
    /// The file couldn't be read: nothing is saved until the user agrees to start over.
    load_error: Option<String>,
    error: Option<String>,
    /// Something worth knowing after saving a setup.
    notice: Option<String>,
    changed_at: Option<f64>,
    had_focus: bool,
    page: Page,
    presets: presets::State,
    desktop: Option<Box<dyn Desktop>>,
    /// Why there is no desktop to work with.
    desktop_error: Option<String>,
    demo: bool,
    monitors: Vec<Monitor>,
    windows: Vec<Window>,
    looked_at: Option<f64>,
    /// A preset being applied in the background.
    job: Option<(String, Receiver<Result<Vec<Outcome>>>)>,
    /// What happened the last time a preset was applied.
    report: Option<(String, Vec<Outcome>)>,
    /// The tray app is running, for hotkeys and startup.
    background_running: bool,
}

impl App {
    pub fn open(path: PathBuf, demo: bool) -> Self {
        let (cfg, load_error) = match config::load(&path) {
            Ok(c) => (c, None),
            Err(e) => (Config::default(), Some(format!("{e:#}"))),
        };
        let (desktop, desktop_error): (Option<Box<dyn Desktop>>, _) = if demo {
            (Some(Box::new(FakeDesktop::demo())), None)
        } else {
            match platform::native() {
                Ok(d) => (Some(d), None),
                Err(e) => (None, Some(e.to_string())),
            }
        };
        Self {
            path,
            saved: cfg.clone(),
            cfg,
            load_error,
            error: None,
            notice: None,
            changed_at: None,
            had_focus: false,
            page: Page::Presets,
            presets: presets::State::default(),
            desktop,
            desktop_error,
            demo,
            monitors: Vec::new(),
            windows: Vec::new(),
            looked_at: None,
            job: None,
            report: None,
            background_running: false,
        }
        .keep_startup_entry()
    }

    /// Windows starts the background app from where this exe is now, in case it moved.
    fn keep_startup_entry(mut self) -> Self {
        if !self.demo && self.cfg.settings.run_in_background {
            self.error = platform::set_start_with_windows(true).err().map(|e| e.to_string());
        }
        self
    }

    /// Run in the tray from now on and whenever Windows starts.
    fn turn_on_background(&mut self) {
        self.cfg.settings.run_in_background = true;
        // The background app reads this setting when it starts.
        self.save();
        let started = platform::set_start_with_windows(true).and_then(|()| if self.background_running { Ok(()) } else { platform::start_background() });
        match started {
            Ok(()) => self.background_running = true,
            Err(e) => self.error = Some(e.to_string()),
        }
    }

    /// The background app quits by itself once it sees the setting off in the file.
    fn turn_off_background(&mut self) {
        self.cfg.settings.run_in_background = false;
        self.save();
        self.error = platform::set_start_with_windows(false).err().map(|e| e.to_string());
    }

    fn look(&mut self) {
        self.background_running = !self.demo && platform::background_running();
        let Some(d) = &self.desktop else { return };
        match d.monitors().and_then(|m| Ok((m, d.windows()?))) {
            Ok((m, w)) => {
                self.monitors = m;
                self.windows = w;
            }
            Err(e) => self.error = Some(format!("{e:#}")),
        }
    }

    fn save(&mut self) {
        self.changed_at = None;
        if self.cfg == self.saved || self.load_error.is_some() {
            return;
        }
        match config::save(&self.path, &self.cfg) {
            Ok(()) => {
                self.saved = self.cfg.clone();
                self.error = None;
            }
            Err(e) => self.error = Some(format!("{e:#}")),
        }
    }

    /// Back in the window: `paneful capture` may have changed the file meanwhile.
    fn on_focus(&mut self) {
        self.looked_at = None;
        if self.cfg != self.saved || self.load_error.is_some() {
            return;
        }
        if let Ok(c) = config::load(&self.path)
            && c != self.saved
        {
            self.cfg = c.clone();
            self.saved = c;
            self.presets.editing = self.presets.editing.filter(|i| *i < self.cfg.presets.len());
        }
    }

    /// Save the open windows as a preset.
    fn capture(&mut self, name: &str) -> Option<Preset> {
        let d = self.desktop.as_ref()?;
        match engine::capture(&**d, name, &CaptureOptions::default()) {
            Ok(p) => {
                self.notice = engine::missing_tabs_note(&p);
                if !self.demo {
                    engine::forget_windows(&config::remember_path(&self.path), name);
                }
                Some(p)
            }
            Err(e) => {
                self.error = Some(format!("{e:#}"));
                None
            }
        }
    }

    fn start_apply(&mut self, ctx: &egui::Context, preset: Preset) {
        if self.job.is_some() {
            return;
        }
        let opts = ApplyOptions {
            remember: (!self.demo).then(|| config::remember_path(&self.path)),
            launch: self.cfg.settings.launch_missing,
            launch_timeout: Duration::from_secs(self.cfg.settings.launch_timeout_secs),
            snap: self.cfg.settings.snap,
            ..Default::default()
        };
        let name = preset.name.clone();
        let (tx, rx) = mpsc::channel();
        if self.demo {
            if let Some(d) = &self.desktop {
                let _ = tx.send(engine::apply(&**d, &preset, &opts));
            }
        } else {
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let result = platform::native().and_then(|d| engine::apply(&*d, &preset, &opts));
                let _ = tx.send(result);
                ctx.request_repaint();
            });
        }
        self.job = Some((name, rx));
        self.report = None;
    }

    fn poll_job(&mut self) {
        let Some((name, rx)) = &self.job else { return };
        match rx.try_recv() {
            Ok(Ok(outcomes)) => {
                self.report = Some((name.clone(), outcomes));
                self.job = None;
                self.looked_at = None;
            }
            Ok(Err(e)) => {
                self.error = Some(format!("{e:#}"));
                self.job = None;
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => self.job = None,
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui) {
        let focused = ui.input(|i| i.focused);
        if focused && !self.had_focus {
            self.on_focus();
        }
        self.had_focus = focused;
        let now = ui.input(|i| i.time);
        if self.looked_at.is_none_or(|t| now - t > LOOK_EVERY) {
            self.looked_at = Some(now);
            self.look();
        }
        ui.request_repaint_after(Duration::from_secs_f64(LOOK_EVERY));
        self.poll_job();

        let before = self.cfg.clone();
        presets::record_hotkey(self, ui);
        egui::Panel::left("nav").exact_size(176.0).resizable(false).show(ui, |ui| self.nav(ui));
        egui::CentralPanel::default().frame(egui::Frame::central_panel(ui.style()).inner_margin(20)).show(ui, |ui| {
            self.banners(ui);
            match self.page {
                Page::Presets => presets::show(self, ui),
                Page::Screens => self.screens_page(ui),
                Page::Settings => self.settings_page(ui),
            }
        });

        if self.cfg != before {
            self.changed_at = Some(now);
        }
        if let Some(t) = self.changed_at {
            let left = t + SAVE_DELAY - now;
            if left <= 0.0 {
                self.save();
                ui.request_repaint();
            } else {
                ui.request_repaint_after(Duration::from_secs_f64(left));
            }
        }
    }

    fn nav(&mut self, ui: &mut egui::Ui) {
        ui.add_space(14.0);
        ui.label(RichText::new("Paneful").size(20.0).family(theme::bold()));
        let screens = match self.monitors.len() {
            1 => "1 screen".to_string(),
            n => format!("{n} screens"),
        };
        ui.label(RichText::new(screens).small().weak());
        ui.add_space(8.0);
        for (page, name, icon) in PAGES {
            let selected = self.page == *page;
            let text = format!("{icon}   {name}");
            let r = ui.add(egui::Button::selectable(selected, (text.as_str(), egui::Atom::grow())).min_size([ui.available_width(), 38.0].into()));
            r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, *name));
            if r.clicked() {
                self.page = *page;
                if *page == Page::Presets {
                    self.presets.editing = None;
                }
            }
        }
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            ui.add_space(12.0);
            if let Some(e) = &self.error {
                ui.colored_label(ui.visuals().error_fg_color, format!("Something went wrong: {e}"));
            } else if self.load_error.is_none() {
                let text = if self.cfg == self.saved { "Changes save by themselves" } else { "Saving..." };
                ui.label(RichText::new(text).small().weak());
            }
        });
    }

    fn banners(&mut self, ui: &mut egui::Ui) {
        if let Some(e) = self.load_error.clone() {
            banner(ui, |ui| {
                ui.strong("Your presets file can't be read, so changes are not saved.");
                ui.label(RichText::new(e).small());
                if ui.button("Start over with no presets").clicked() {
                    let _ = std::fs::copy(&self.path, self.path.with_extension("toml.bak"));
                    self.load_error = None;
                    match config::save(&self.path, &self.cfg) {
                        Ok(()) => self.saved = self.cfg.clone(),
                        Err(e) => self.error = Some(format!("{e:#}")),
                    }
                }
            });
        }
        if let Some(e) = &self.desktop_error {
            banner(ui, |ui| {
                ui.label(format!("{e}. You can still look at and edit presets."));
            });
        }
        if let Some(n) = self.notice.clone() {
            banner(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(n);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button(icon::X).on_hover_text("Close").clicked() {
                            self.notice = None;
                        }
                    });
                });
            });
        }
        if self.demo {
            banner(ui, |ui| {
                ui.label("Demo: these screens and apps are made up, and no real window moves.");
            });
        }
        if let Some((name, _)) = &self.job {
            banner(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(format!("Putting {name} in place. Apps that are starting can take a few seconds."));
                });
            });
        }
        if let Some((name, outcomes)) = self.report.clone() {
            let problems: Vec<&Outcome> = outcomes.iter().filter(|o| !matches!(o, Outcome::Placed { .. })).collect();
            let fill = if problems.is_empty() { Some(theme::GOOD) } else { None };
            banner_with(ui, fill, |ui| {
                ui.horizontal(|ui| {
                    let placed = outcomes.len() - problems.len();
                    let started = outcomes.iter().filter(|o| matches!(o, Outcome::Placed { launched: true, .. })).count();
                    let mut text = format!("{name}: {placed} of {} windows in place", outcomes.len());
                    if started > 0 {
                        text.push_str(&format!(", {started} of them started"));
                    }
                    ui.label(RichText::new(text + ".").strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button(icon::X).on_hover_text("Close").clicked() {
                            self.report = None;
                        }
                    });
                });
                for p in problems {
                    ui.label(RichText::new(p.to_string()).small());
                }
            });
        }
    }

    fn screens_page(&mut self, ui: &mut egui::Ui) {
        heading(ui, icon::MONITOR, "Screens", "Your screens as Windows arranges them, with the apps that are open on them now.");
        let items: Vec<map::Item> = self
            .windows
            .iter()
            // Windows lists the front window first; draw it last.
            .rev()
            .filter(|w| w.state != WindowState::Minimized)
            .map(|w| map::Item { rect: w.rect, label: map::app_name(w.exe_name()).to_string(), highlighted: false })
            .collect();
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            theme::card(ui, |ui| {
                map::show(ui, &self.monitors, &items, 320.0);
            });
            for (i, m) in self.monitors.iter().enumerate() {
                let title = if m.primary { format!("Screen {} · main", i + 1) } else { format!("Screen {}", i + 1) };
                let on_it = self.windows.iter().filter(|w| m.bounds.contains(w.rect.center())).count();
                theme::section(ui, icon::MONITOR, &title, "", |ui| {
                    ui.label(format!("{} × {}, {} open {}", m.bounds.width, m.bounds.height, on_it, if on_it == 1 { "window" } else { "windows" }));
                    ui.label(RichText::new(format!("{} at {}, {}", m.device, m.bounds.x, m.bounds.y)).small().weak());
                });
            }
        });
    }

    fn settings_page(&mut self, ui: &mut egui::Ui) {
        heading(ui, icon::GEAR_SIX, "Settings", "How presets are put back.");
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| self.settings_cards(ui));
    }

    fn settings_cards(&mut self, ui: &mut egui::Ui) {
        let s = &mut self.cfg.settings;
        theme::section(ui, icon::ROCKET_LAUNCH, "Apps that aren't open", "", |ui| {
            ui.checkbox(&mut s.launch_missing, "Start them when a preset needs them");
            ui.add_enabled_ui(s.launch_missing, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Wait for their window up to");
                    ui.add(egui::Slider::new(&mut s.launch_timeout_secs, 5..=120).suffix(" s"));
                });
            });
        });
        theme::section(
            ui,
            icon::MAGNET,
            "Snapping",
            "Like dragging a window to the edge of the screen: snapped windows resize together, and get their size back when you drag them out.",
            |ui| {
                ui.checkbox(&mut self.cfg.settings.snap, "Snap windows that fill a half or a quarter of a screen");
                ui.label(RichText::new("Windows only snaps halves and quarters. Other spots are placed exactly, without snapping.").small().weak());
            },
        );
        let mut on = self.cfg.settings.run_in_background;
        theme::section(
            ui,
            icon::TRAY,
            "In the background",
            "A small icon next to the clock. It makes hotkeys work, applies a preset when Windows starts, and has your presets in its menu.",
            |ui| {
                ui.add_enabled_ui(!self.demo, |ui| ui.checkbox(&mut on, "Run in the background, and start with Windows"));
                if self.cfg.settings.run_in_background {
                    ui.horizontal(|ui| {
                        if self.background_running {
                            ui.label(RichText::new(format!("{}  Running", icon::CHECK_CIRCLE)).color(theme::GOOD));
                        } else {
                            ui.label(RichText::new("Not running right now.").weak());
                            if ui.button("Start it").clicked() {
                                self.turn_on_background();
                            }
                        }
                    });
                }
            },
        );
        if on != self.cfg.settings.run_in_background {
            if on { self.turn_on_background() } else { self.turn_off_background() }
        }
        let names: Vec<String> = self.cfg.presets.iter().map(|p| p.name.clone()).collect();
        let s = &mut self.cfg.settings;
        theme::section(ui, icon::POWER, "When Windows starts", "Put a preset in place once you've signed in.", |ui| {
            ui.add_enabled_ui(s.run_in_background, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Apply");
                    let shown = s.startup_preset.clone().unwrap_or_else(|| "Nothing".into());
                    egui::ComboBox::from_id_salt("startup").width(240.0).selected_text(shown).show_ui(ui, |ui| {
                        ui.selectable_value(&mut s.startup_preset, None, "Nothing");
                        for n in &names {
                            ui.selectable_value(&mut s.startup_preset, Some(n.clone()), n);
                        }
                    });
                });
                ui.horizontal(|ui| {
                    ui.label("after");
                    ui.add(egui::Slider::new(&mut s.startup_delay_secs, 0..=120).suffix(" s"));
                });
                ui.label(RichText::new("The wait gives apps that start with Windows time to open their windows first.").small().weak());
            });
            if !s.run_in_background {
                ui.label(RichText::new("Needs Paneful to run in the background.").small().weak());
            }
        });
        theme::section(ui, icon::GLOBE, "Browser tabs", "Chrome, Edge and Brave hide their tabs while they run. The Paneful extension tells Paneful.", |ui| {
            let on: Vec<&str> = ["chrome.exe", "msedge.exe", "brave.exe"].into_iter().filter(|e| crate::browsers::extension_active(e)).collect();
            if on.is_empty() {
                ui.label("Not set up yet. In the browser, open chrome://extensions (edge://extensions in Edge), turn on Developer mode, choose Load unpacked and pick the folder below.");
            } else {
                ui.label(format!("Working in {}.", on.join(", ")));
            }
            let dir = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("chrome-extension")));
            if let Some(dir) = dir.filter(|d| d.is_dir()) {
                ui.label(RichText::new(dir.display().to_string()).monospace().small());
                if ui.button(format!("{}  Show it", icon::FOLDER_OPEN)).clicked() {
                    self.error = platform::open(&dir).err().map(|e| e.to_string());
                }
            } else {
                ui.label(RichText::new("The extension comes with the installed Paneful.").small().weak());
            }
        });
        theme::section(ui, icon::TERMINAL_WINDOW, "Shortcuts", "Put a preset behind a desktop shortcut, a hotkey tool or a script.", |ui| {
            let name = self.cfg.presets.first().map_or("Coding", |p| p.name.as_str());
            ui.label(RichText::new(format!("paneful apply \"{name}\"")).monospace());
        });
        theme::section(ui, icon::FILE_TEXT, "Presets file", "Plain text. You can edit it by hand, or copy it to another computer.", |ui| {
            ui.label(RichText::new(self.path.display().to_string()).monospace().small());
            if ui.button(format!("{}  Show it", icon::FOLDER_OPEN)).clicked()
                && let Some(dir) = self.path.parent()
            {
                let _ = std::fs::create_dir_all(dir);
                self.error = platform::open(dir).err().map(|e| e.to_string());
            }
        });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        self.show(ui);
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.save();
    }
}

fn banner(ui: &mut egui::Ui, content: impl FnOnce(&mut egui::Ui)) {
    banner_with(ui, None, content)
}

/// A strip across the top. `tint` colours it instead of the usual warning yellow.
fn banner_with(ui: &mut egui::Ui, tint: Option<Color32>, content: impl FnOnce(&mut egui::Ui)) {
    let dark = ui.visuals().dark_mode;
    let fill = match tint {
        Some(c) => c.gamma_multiply(if dark { 0.35 } else { 0.2 }),
        None if dark => Color32::from_rgb(72, 54, 18),
        None => Color32::from_rgb(255, 240, 205),
    };
    egui::Frame::new().fill(fill).corner_radius(6).inner_margin(12).show(ui, |ui| {
        ui.set_width(ui.available_width());
        content(ui);
    });
    ui.add_space(8.0);
}

/// Page title with one line of help.
fn heading(ui: &mut egui::Ui, icon: &str, title: &str, help: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(icon).size(22.0).color(theme::ACCENT));
        ui.heading(title);
    });
    ui.label(RichText::new(help).weak());
    ui.add_space(10.0);
}

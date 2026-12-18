//! The Presets page: a card for each preset, and the editor for one.

use eframe::egui::{self, RichText};
use egui_phosphor::regular as icon;

use super::{App, heading, map, theme};
use crate::browsers::{self, Tab};
use crate::engine::{self, resolve_monitor};
use crate::hotkey;
use crate::model::{Launch, Monitor, MonitorRef, Placement, Preset, Window, WindowRule, WindowState};

#[derive(Default)]
pub struct State {
    /// The preset open in the editor.
    pub editing: Option<usize>,
    /// Name for the next saved layout.
    new_name: String,
    /// The rule under the pointer, in the list or the drawing.
    hovered_rule: Option<usize>,
    /// "Delete" was clicked once.
    confirm_delete: bool,
    /// Waiting for the keys of this preset's hotkey.
    pub recording: Option<usize>,
    hotkey_problem: Option<String>,
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    match app.presets.editing {
        Some(i) if i < app.cfg.presets.len() => editor(app, ui, i),
        _ => list(app, ui),
    }
}

/// Where each rule's window would go on the screens connected now.
fn items(preset: &Preset, monitors: &[Monitor], hovered: Option<usize>) -> Vec<map::Item> {
    preset
        .windows
        .iter()
        .enumerate()
        .filter_map(|(i, r)| {
            let m = resolve_monitor(monitors, &r.monitor)?;
            let rect = if r.state == WindowState::Maximized { m.work_area } else { r.placement.to_rect(m.work_area) };
            Some(map::Item { rect, label: map::app_name(&r.app.exe).to_string(), highlighted: hovered == Some(i) })
        })
        .collect()
}

fn summary(preset: &Preset) -> String {
    let apps = preset.windows.len();
    let mut screens: Vec<String> =
        preset.windows.iter().map(|r| if r.monitor.primary { "main".into() } else { r.monitor.device.clone().unwrap_or_default() }).collect();
    screens.sort();
    screens.dedup();
    let apps = if apps == 1 { "1 app".to_string() } else { format!("{apps} apps") };
    let text = match screens.len() {
        0 => return "No apps yet".into(),
        1 => format!("{apps} on 1 screen"),
        n => format!("{apps} on {n} screens"),
    };
    match preset.windows.iter().map(|r| r.tabs.len()).sum::<usize>() {
        0 => text,
        1 => format!("{text}, 1 browser tab"),
        t => format!("{text}, {t} browser tabs"),
    }
}

fn list(app: &mut App, ui: &mut egui::Ui) {
    heading(ui, icon::SQUARES_FOUR, "Presets", "Save where your apps are on every screen, and put them back in one click.");
    let can_capture = app.desktop.is_some();
    theme::section(
        ui,
        icon::CAMERA,
        "Save your current setup",
        "Every open window, its screen and its place on it, and the tabs of your browsers. Remove what you don't want afterwards.",
        |ui| {
            ui.horizontal(|ui| {
                if app.presets.new_name.is_empty() {
                    app.presets.new_name = app.cfg.free_name("Preset");
                }
                ui.add(egui::TextEdit::singleline(&mut app.presets.new_name).desired_width(240.0).hint_text("Name"));
                let name = app.presets.new_name.trim().to_string();
                let exists = app.cfg.preset(&name).is_some();
                let label = if exists { format!("{}  Replace {name}", icon::FLOPPY_DISK) } else { format!("{}  Save current setup", icon::FLOPPY_DISK) };
                if ui.add_enabled(can_capture && !name.is_empty(), theme::primary_button(&label)).clicked()
                    && let Some(p) = app.capture(&name)
                {
                    app.cfg.upsert(p);
                    app.presets.new_name.clear();
                    app.presets.editing = app.cfg.presets.iter().position(|p| p.name.eq_ignore_ascii_case(&name));
                }
            });
        },
    );

    if app.cfg.presets.is_empty() {
        ui.add_space(20.0);
        ui.vertical_centered(|ui| {
            ui.label(RichText::new(icon::SQUARES_FOUR).size(40.0).weak());
            ui.label(RichText::new("No presets yet. Arrange your apps the way you like them, then save your current setup above.").weak());
        });
        return;
    }

    let ctx = ui.ctx().clone();
    let mut apply = None;
    let mut edit = None;
    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        for (i, p) in app.cfg.presets.iter().enumerate() {
            theme::card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.allocate_ui(egui::vec2(240.0, 110.0), |ui| {
                        map::show(ui, &app.monitors, &items(p, &app.monitors, None), 110.0);
                    });
                    ui.add_space(12.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&p.name).family(theme::bold()).size(17.0));
                        if let Some(d) = p.description.as_deref().filter(|d| !d.is_empty()) {
                            ui.label(RichText::new(d).weak());
                        }
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(summary(p)).small().weak());
                            if let Some(k) = &p.hotkey {
                                ui.label(RichText::new(format!("{}  {k}", icon::KEYBOARD)).small().color(theme::ACCENT));
                            }
                        });
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            let busy = app.job.is_some();
                            if ui.add_enabled(!busy && !p.windows.is_empty(), theme::primary_button(&format!("{}  Apply", icon::PLAY))).clicked() {
                                apply = Some(p.clone());
                            }
                            if ui.button(format!("{}  Edit", icon::PENCIL_SIMPLE)).clicked() {
                                edit = Some(i);
                            }
                        });
                    });
                });
            });
        }
    });
    if let Some(p) = apply {
        app.start_apply(&ctx, p);
    }
    if let Some(i) = edit {
        app.presets.editing = Some(i);
        app.presets.confirm_delete = false;
    }
}

enum RuleAction {
    Remove,
    Up,
}

fn editor(app: &mut App, ui: &mut egui::Ui, index: usize) {
    let ctx = ui.ctx().clone();
    ui.horizontal(|ui| {
        if ui.button(format!("{}  All presets", icon::ARROW_LEFT)).clicked() {
            app.presets.editing = None;
        }
    });
    ui.add_space(6.0);

    let old_name = app.cfg.presets[index].name.clone();
    let preset = &mut app.cfg.presets[index];
    ui.horizontal(|ui| {
        ui.label(RichText::new(icon::SQUARES_FOUR).size(22.0).color(theme::ACCENT));
        ui.add(egui::TextEdit::singleline(&mut preset.name).font(egui::TextStyle::Heading).desired_width(320.0).hint_text("Name"));
    });
    if preset.name != old_name && app.cfg.settings.startup_preset.as_deref() == Some(old_name.as_str()) {
        app.cfg.settings.startup_preset = Some(app.cfg.presets[index].name.clone());
    }
    let preset = &mut app.cfg.presets[index];
    let mut description = preset.description.clone().unwrap_or_default();
    if ui.add(egui::TextEdit::singleline(&mut description).desired_width(f32::INFINITY).hint_text("What it is for (optional)")).changed() {
        preset.description = Some(description).filter(|d| !d.trim().is_empty());
    }
    hotkey_row(app, ui, index);
    ui.add_space(6.0);
    let preset = &mut app.cfg.presets[index];

    // Actions on the whole preset.
    let mut apply = false;
    let mut recapture = false;
    let mut add: Option<Window> = None;
    let mut delete = false;
    ui.horizontal(|ui| {
        let can = app.job.is_none() && !preset.windows.is_empty();
        apply = ui.add_enabled(can, theme::primary_button(&format!("{}  Apply", icon::PLAY))).clicked();
        recapture = ui
            .add_enabled(app.desktop.is_some(), egui::Button::new(format!("{}  Use my current setup", icon::CAMERA)))
            .on_hover_text("Replace the windows in this preset with the ones open now")
            .clicked();
        ui.menu_button(format!("{}  Add an open window", icon::PLUS), |ui| {
            if app.windows.is_empty() {
                ui.label(RichText::new("No windows found").weak());
            }
            egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                for w in &app.windows {
                    let text = format!("{}  ·  {}", map::app_name(w.exe_name()), w.title);
                    if ui.button(text).clicked() {
                        add = Some(w.clone());
                        ui.close();
                    }
                }
            });
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let text = if app.presets.confirm_delete { format!("{}  Click again to delete", icon::TRASH) } else { format!("{}  Delete", icon::TRASH) };
            if ui.button(text).clicked() {
                delete = app.presets.confirm_delete;
                app.presets.confirm_delete = true;
            }
        });
    });
    ui.add_space(8.0);

    if delete {
        let gone = app.cfg.presets.remove(index);
        if app.cfg.settings.startup_preset.as_deref() == Some(gone.name.as_str()) {
            app.cfg.settings.startup_preset = None;
        }
        app.presets.editing = None;
        return;
    }
    if apply {
        let p = app.cfg.presets[index].clone();
        app.start_apply(&ctx, p);
    }
    if recapture {
        let name = app.cfg.presets[index].name.clone();
        if let Some(p) = app.capture(&name) {
            app.cfg.presets[index].windows = p.windows;
        }
    }
    if let Some(w) = add
        && let Some(mut rule) = engine::rule_for(&w, &app.monitors)
    {
        if rule.state == WindowState::Minimized {
            rule.state = WindowState::Normal;
        }
        if let Some(d) = &app.desktop {
            rule.tabs = engine::tabs_by_window(&**d, &app.windows).remove(&w.id).unwrap_or_default();
        }
        app.cfg.presets[index].windows.push(rule);
    }

    let monitors = app.monitors.clone();
    let preset = &mut app.cfg.presets[index];
    let mut hovered_now = None;
    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        theme::card(ui, |ui| {
            if let Some(i) = map::show(ui, &monitors, &items(preset, &monitors, app.presets.hovered_rule), 260.0) {
                hovered_now = Some(i);
            }
            ui.label(RichText::new("How it looks on the screens you have now. A screen that isn't connected falls back to the main one.").small().weak());
        });
        if preset.windows.is_empty() {
            ui.label(RichText::new("No windows in this preset. Add an open window, or use your current setup.").weak());
        }
        let mut action = None;
        for (i, rule) in preset.windows.iter_mut().enumerate() {
            let r = ui.scope(|ui| {
                if let Some(a) = rule_card(ui, rule, &monitors, i) {
                    action = Some((i, a));
                }
            });
            if r.response.contains_pointer() {
                hovered_now = Some(i);
            }
        }
        match action {
            Some((i, RuleAction::Remove)) => {
                preset.windows.remove(i);
            }
            Some((i, RuleAction::Up)) if i > 0 => preset.windows.swap(i, i - 1),
            _ => {}
        }
    });
    app.presets.hovered_rule = hovered_now;
}

fn screen_name(monitors: &[Monitor], r: &MonitorRef) -> String {
    if r.primary {
        return "Main screen".into();
    }
    let found = r.device.as_ref().and_then(|d| monitors.iter().position(|m| m.device.eq_ignore_ascii_case(d)));
    match (found, r.index) {
        (Some(i), _) => format!("Screen {}", i + 1),
        (None, Some(i)) if i < monitors.len() => format!("Screen {} (was another screen)", i + 1),
        _ => "Main screen (its screen isn't connected)".into(),
    }
}

/// Snap positions, as fractions of the screen.
const SNAPS: &[(&str, Placement)] = &[
    ("Whole screen", Placement { x: 0.0, y: 0.0, width: 1.0, height: 1.0 }),
    ("Left half", Placement { x: 0.0, y: 0.0, width: 0.5, height: 1.0 }),
    ("Right half", Placement { x: 0.5, y: 0.0, width: 0.5, height: 1.0 }),
    ("Top half", Placement { x: 0.0, y: 0.0, width: 1.0, height: 0.5 }),
    ("Bottom half", Placement { x: 0.0, y: 0.5, width: 1.0, height: 0.5 }),
    ("Left third", Placement { x: 0.0, y: 0.0, width: 1.0 / 3.0, height: 1.0 }),
    ("Middle third", Placement { x: 1.0 / 3.0, y: 0.0, width: 1.0 / 3.0, height: 1.0 }),
    ("Right third", Placement { x: 2.0 / 3.0, y: 0.0, width: 1.0 / 3.0, height: 1.0 }),
    ("Left two thirds", Placement { x: 0.0, y: 0.0, width: 2.0 / 3.0, height: 1.0 }),
    ("Right two thirds", Placement { x: 1.0 / 3.0, y: 0.0, width: 2.0 / 3.0, height: 1.0 }),
    ("Top left quarter", Placement { x: 0.0, y: 0.0, width: 0.5, height: 0.5 }),
    ("Top right quarter", Placement { x: 0.5, y: 0.0, width: 0.5, height: 0.5 }),
    ("Bottom left quarter", Placement { x: 0.0, y: 0.5, width: 0.5, height: 0.5 }),
    ("Bottom right quarter", Placement { x: 0.5, y: 0.5, width: 0.5, height: 0.5 }),
];

/// A small screen with the part `p` covers filled in.
fn snap_button(ui: &mut egui::Ui, name: &str, selected: bool, p: Placement) -> egui::Response {
    let (rect, r) = ui.allocate_exact_size(egui::vec2(36.0, 26.0), egui::Sense::click());
    let v = ui.visuals();
    let line = if selected || r.hovered() { theme::ACCENT } else { v.widgets.noninteractive.bg_stroke.color };
    let bg = if selected { theme::ACCENT.gamma_multiply(0.15) } else { egui::Color32::TRANSPARENT };
    let painter = ui.painter();
    painter.rect(rect, 4, bg, egui::Stroke::new(1.0, line), egui::StrokeKind::Inside);
    let inner = rect.shrink(4.0);
    let fill = egui::Rect::from_min_size(
        inner.min + egui::vec2(p.x as f32 * inner.width(), p.y as f32 * inner.height()),
        egui::vec2(p.width as f32 * inner.width(), p.height as f32 * inner.height()),
    );
    let color = if selected { theme::ACCENT } else { v.weak_text_color() };
    painter.rect_filled(fill.shrink(0.5), 2, color);
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, name));
    r
}

fn rule_card(ui: &mut egui::Ui, rule: &mut WindowRule, monitors: &[Monitor], i: usize) -> Option<RuleAction> {
    let mut action = None;
    theme::card(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(icon::APP_WINDOW).size(18.0).color(theme::ACCENT));
            ui.label(RichText::new(map::app_name(&rule.app.exe)).family(theme::bold()));
            ui.label(RichText::new(&rule.app.exe).small().weak());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button(icon::TRASH).on_hover_text("Take it out of this preset").clicked() {
                    action = Some(RuleAction::Remove);
                }
                if i > 0 && ui.small_button(icon::ARROW_UP).on_hover_text("Earlier: it gets the first matching window").clicked() {
                    action = Some(RuleAction::Up);
                }
            });
        });

        egui::Grid::new(("rule", i)).num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
            ui.label("Screen");
            egui::ComboBox::from_id_salt(("screen", i)).width(280.0).selected_text(screen_name(monitors, &rule.monitor)).show_ui(ui, |ui| {
                if ui.selectable_label(rule.monitor.primary, "Main screen").clicked() {
                    rule.monitor.primary = true;
                }
                for (n, m) in monitors.iter().enumerate() {
                    let selected = !rule.monitor.primary && rule.monitor.device.as_deref().is_some_and(|d| d.eq_ignore_ascii_case(&m.device));
                    let main = if m.primary { " · main" } else { "" };
                    let text = format!("Screen {}{main}  ({} × {})", n + 1, m.bounds.width, m.bounds.height);
                    if ui.selectable_label(selected, text).clicked() {
                        rule.monitor = MonitorRef { device: Some(m.device.clone()), index: Some(n), primary: false };
                    }
                }
            });
            ui.end_row();

            ui.label("Show it");
            ui.horizontal(|ui| {
                ui.selectable_value(&mut rule.state, WindowState::Normal, "In its place");
                ui.selectable_value(&mut rule.state, WindowState::Maximized, "Maximized");
                ui.selectable_value(&mut rule.state, WindowState::Minimized, "Minimized");
            });
            ui.end_row();

            if rule.state != WindowState::Maximized {
                ui.label("Place");
                ui.horizontal(|ui| {
                    for (name, p) in SNAPS {
                        if snap_button(ui, name, close(rule.placement, *p), *p).on_hover_text(*name).clicked() {
                            rule.placement = *p;
                        }
                    }
                });
                ui.end_row();

                ui.label("");
                ui.horizontal(|ui| {
                    let p = &mut rule.placement;
                    percent(ui, "Left", &mut p.x);
                    percent(ui, "Top", &mut p.y);
                    percent(ui, "Width", &mut p.width);
                    percent(ui, "Height", &mut p.height);
                });
                ui.end_row();
            }

            ui.label("Window title has");
            let mut title = rule.app.title_contains.clone().unwrap_or_default();
            let r = ui.add(egui::TextEdit::singleline(&mut title).desired_width(280.0).hint_text("Any window of this app"));
            if r.on_hover_text("For apps with several windows, like a browser with one window per project").changed() {
                rule.app.title_contains = Some(title).filter(|t| !t.trim().is_empty());
            }
            ui.end_row();

            ui.label("If it isn't open");
            ui.horizontal(|ui| {
                let mut start = rule.launch.is_some();
                if ui.checkbox(&mut start, "Start it").changed() {
                    rule.launch = start.then(|| Launch { path: rule.app.exe.clone(), args: Vec::new() });
                }
                if let Some(l) = &mut rule.launch {
                    ui.add(egui::TextEdit::singleline(&mut l.path).desired_width(f32::INFINITY).hint_text("Program to start"));
                }
            });
            ui.end_row();

            if browsers::browser(&rule.app.exe).is_some() {
                ui.label("Tabs");
                ui.vertical(|ui| tabs_editor(ui, &mut rule.tabs, i));
                ui.end_row();
            }
        });
    });
    action
}

fn close(a: Placement, b: Placement) -> bool {
    let near = |x: f64, y: f64| (x - y).abs() < 0.005;
    near(a.x, b.x) && near(a.y, b.y) && near(a.width, b.width) && near(a.height, b.height)
}

/// A fraction shown and edited as a percentage.
fn percent(ui: &mut egui::Ui, name: &str, v: &mut f64) {
    ui.label(RichText::new(name).small().weak());
    let mut p = *v * 100.0;
    if ui.add(egui::DragValue::new(&mut p).range(-50.0..=150.0).speed(0.5).max_decimals(1).suffix(" %")).changed() {
        *v = p / 100.0;
    }
}

/// The tabs a browser window opens with when it has to be started.
fn tabs_editor(ui: &mut egui::Ui, tabs: &mut Vec<Tab>, i: usize) {
    let help = if tabs.is_empty() {
        "No tabs saved. Started, it opens a window the way the browser usually does."
    } else {
        "Opened in a new window when no window of this browser is left to move. A window already open keeps its own tabs."
    };
    ui.label(RichText::new(help).small().weak());
    let mut remove = None;
    for (n, t) in tabs.iter().enumerate() {
        ui.horizontal(|ui| {
            if ui.small_button(icon::X).on_hover_text("Don't open this tab").clicked() {
                remove = Some(n);
            }
            let name = if t.title.is_empty() { t.url.as_str() } else { t.title.as_str() };
            ui.add(egui::Label::new(name).truncate()).on_hover_text(&t.url);
        });
    }
    if let Some(n) = remove {
        tabs.remove(n);
    }
    let id = ui.scope_id().with(("new-tab", i));
    let mut url: String = ui.data_mut(|d| d.get_temp(id).unwrap_or_default());
    ui.horizontal(|ui| {
        let r = ui.add(egui::TextEdit::singleline(&mut url).desired_width(320.0).hint_text("https://..."));
        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if (ui.button(format!("{}  Add tab", icon::PLUS)).clicked() || enter) && !url.trim().is_empty() {
            tabs.push(Tab { url: url.trim().to_string(), title: String::new() });
            url.clear();
        }
    });
    ui.data_mut(|d| d.insert_temp(id, url));
}

/// Take the next key press while a hotkey is being recorded, before any widget sees it.
pub fn record_hotkey(app: &mut App, ui: &egui::Ui) {
    let Some(index) = app.presets.recording else { return };
    let pressed = ui.input_mut(|i| {
        let mut found = None;
        i.events.retain(|e| match e {
            egui::Event::Key { key, pressed, modifiers, .. } => {
                // Ctrl, Alt and Shift come as keys of their own; wait for the real one.
                let modifier = ["Control", "Alt", "Shift", "Meta", "Super"].iter().any(|m| format!("{key:?}").starts_with(m));
                if *pressed && !modifier && found.is_none() {
                    found = Some((*key, *modifiers));
                }
                false
            }
            egui::Event::Text(_) => false,
            _ => true,
        });
        found
    });
    let Some((key, m)) = pressed else { return };
    if key == egui::Key::Escape {
        app.presets.recording = None;
        return;
    }
    let mods = hotkey::Mods { ctrl: m.ctrl || m.command, alt: m.alt, shift: m.shift, win: false };
    // egui's names, in the words the hotkey text uses.
    let name = match key {
        egui::Key::ArrowUp => "ArrowUp",
        egui::Key::ArrowDown => "ArrowDown",
        egui::Key::ArrowLeft => "ArrowLeft",
        egui::Key::ArrowRight => "ArrowRight",
        egui::Key::Equals => "Equal",
        egui::Key::OpenBracket => "BracketLeft",
        egui::Key::CloseBracket => "BracketRight",
        egui::Key::Backtick => "Backquote",
        k => k.name(),
    };
    let Some(text) = hotkey::format(mods, name) else {
        app.presets.hotkey_problem = Some("That key can't be a hotkey.".into());
        return;
    };
    if let Some(p) = hotkey::problem(&text) {
        app.presets.hotkey_problem = Some(p.into());
        return;
    }
    if let Some(other) = app.cfg.presets.iter().enumerate().find(|(i, p)| *i != index && p.hotkey.as_deref() == Some(text.as_str())) {
        app.presets.hotkey_problem = Some(format!("{text} already applies {}.", other.1.name));
        return;
    }
    app.cfg.presets[index].hotkey = Some(text);
    app.presets.recording = None;
    app.presets.hotkey_problem = None;
}

fn hotkey_row(app: &mut App, ui: &mut egui::Ui, index: usize) {
    let recording = app.presets.recording == Some(index);
    ui.horizontal(|ui| {
        ui.label(RichText::new(icon::KEYBOARD).size(18.0).color(theme::ACCENT));
        let current = app.cfg.presets[index].hotkey.clone();
        let text = match (&current, recording) {
            (_, true) => "Press the keys now...".to_string(),
            (Some(k), false) => k.clone(),
            (None, false) => "Set a hotkey".to_string(),
        };
        let b = ui.add(egui::Button::new(text).selected(recording).min_size([180.0, 30.0].into()));
        if b.on_hover_text("Applies this preset from any program. Esc stops recording.").clicked() {
            app.presets.recording = (!recording).then_some(index);
            app.presets.hotkey_problem = None;
        }
        if current.is_some() && !recording && ui.button("Remove").clicked() {
            app.cfg.presets[index].hotkey = None;
        }
        if let Some(p) = &app.presets.hotkey_problem {
            ui.colored_label(ui.visuals().error_fg_color, p);
        } else if current.is_some() && !app.background_running && !app.demo {
            ui.label(RichText::new("Works while Paneful runs in the background.").small().weak());
            if ui.small_button("Turn it on").clicked() {
                app.turn_on_background();
            }
        }
    });
}

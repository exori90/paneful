//! Look of the window: Windows' own font, roomy spacing, one accent colour.
//! The same look as Hidra's settings window.

use std::sync::Arc;

use eframe::egui::{self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, RichText, Stroke, TextStyle, Theme, Vec2};

pub const ACCENT: Color32 = Color32::from_rgb(0x2F, 0x7D, 0xE1);
pub const GOOD: Color32 = Color32::from_rgb(0x3F, 0xA9, 0x5A);

/// Family for headings; falls back to the normal font.
pub fn bold() -> FontFamily {
    FontFamily::Name("bold".into())
}

pub fn card_fill(dark: bool) -> Color32 {
    if dark { Color32::from_gray(35) } else { Color32::WHITE }
}

/// A group of things that belong together.
pub fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let v = ui.visuals();
    let frame =
        egui::Frame::new().fill(card_fill(v.dark_mode)).stroke(Stroke::new(1.0, v.widgets.noninteractive.bg_stroke.color)).corner_radius(10).inner_margin(16);
    let r = frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui)
    });
    ui.add_space(10.0);
    r.inner
}

/// A card with an icon, a title and a line of help.
pub fn section<R>(ui: &mut egui::Ui, icon: &str, title: &str, help: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    card(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(icon).size(18.0).color(ACCENT));
            ui.label(RichText::new(title).family(bold()));
        });
        if !help.is_empty() {
            ui.label(RichText::new(help).small().weak());
        }
        ui.add_space(4.0);
        add(ui)
    })
}

/// A button in the accent colour, for the main thing to do.
pub fn primary_button(text: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).color(Color32::WHITE)).fill(ACCENT)
}

pub fn apply(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    let mut bold_family = fonts.families[&FontFamily::Proportional].clone();
    for (name, file) in [("segoe", "segoeui.ttf"), ("segoe-bold", "seguisb.ttf")] {
        let dir = std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into());
        let Ok(bytes) = std::fs::read(std::path::Path::new(&dir).join("Fonts").join(file)) else { continue };
        fonts.font_data.insert(name.into(), Arc::new(FontData::from_owned(bytes)));
        if name == "segoe" {
            fonts.families.get_mut(&FontFamily::Proportional).unwrap().insert(0, name.into());
        }
        bold_family.insert(0, name.into());
    }
    fonts.families.insert(bold(), bold_family);
    ctx.set_fonts(fonts);

    for theme in [Theme::Dark, Theme::Light] {
        ctx.style_mut_of(theme, |s| style(s, theme == Theme::Dark));
    }
}

fn style(s: &mut egui::Style, dark: bool) {
    s.text_styles = [
        (TextStyle::Heading, FontId::new(22.0, bold())),
        (TextStyle::Body, FontId::new(15.0, FontFamily::Proportional)),
        (TextStyle::Button, FontId::new(15.0, FontFamily::Proportional)),
        (TextStyle::Small, FontId::new(12.5, FontFamily::Proportional)),
        (TextStyle::Monospace, FontId::new(14.0, FontFamily::Monospace)),
    ]
    .into();
    s.spacing.item_spacing = Vec2::new(8.0, 8.0);
    s.spacing.button_padding = Vec2::new(12.0, 6.0);
    s.spacing.interact_size.y = 30.0;
    s.spacing.slider_width = 260.0;

    let g = Color32::from_gray;
    let (panel, card, hover, line, weak, text) =
        if dark { (g(28), g(43), g(54), g(62), g(165), g(235)) } else { (g(246), g(255), g(236), g(214), g(95), g(25)) };
    let v = &mut s.visuals;
    v.panel_fill = panel;
    v.window_fill = panel;
    v.weak_text_color = Some(weak);
    v.selection.bg_fill = ACCENT;
    v.selection.stroke = Stroke::new(1.0, Color32::WHITE);
    for (w, fill) in [
        (&mut v.widgets.noninteractive, panel),
        (&mut v.widgets.inactive, card),
        (&mut v.widgets.hovered, hover),
        (&mut v.widgets.active, hover),
        (&mut v.widgets.open, hover),
    ] {
        w.bg_fill = fill;
        w.weak_bg_fill = fill;
        w.bg_stroke = Stroke::new(1.0, line);
        w.fg_stroke = Stroke::new(1.0, text);
        w.corner_radius = CornerRadius::same(6);
        w.expansion = 0.0;
    }
    v.widgets.inactive.bg_fill = if dark { g(78) } else { line };
    v.slider_trailing_fill = true;
}

//! A small drawing of the screens as they are arranged, with app windows on them.

use eframe::egui::{self, Align2, Color32, FontId, Pos2, Sense, Stroke, StrokeKind, Vec2};

use super::theme;
use crate::model::{Monitor, Rect};

/// One window to draw.
pub struct Item {
    pub rect: Rect,
    pub label: String,
    pub highlighted: bool,
}

/// Draw `monitors` scaled into the available width and at most `max_height` tall.
/// Returns the index of the item under the pointer.
pub fn show(ui: &mut egui::Ui, monitors: &[Monitor], items: &[Item], max_height: f32) -> Option<usize> {
    let width = ui.available_width();
    let Some(world) = bounding(monitors) else {
        ui.label(egui::RichText::new("No screens found.").weak());
        return None;
    };
    let scale = (width / world.width as f32).min(max_height / world.height as f32);
    let size = Vec2::new(world.width as f32 * scale, world.height as f32 * scale);
    let (area, response) = ui.allocate_exact_size(Vec2::new(width, size.y), Sense::hover());
    let origin = Pos2::new(area.center().x - size.x / 2.0, area.top());
    let to_screen = |r: Rect| {
        egui::Rect::from_min_size(
            origin + Vec2::new((r.x - world.x) as f32 * scale, (r.y - world.y) as f32 * scale),
            Vec2::new(r.width as f32 * scale, r.height as f32 * scale),
        )
    };

    let v = ui.visuals();
    let dark = v.dark_mode;
    let painter = ui.painter_at(area);
    let screen_fill = if dark { Color32::from_gray(22) } else { Color32::from_gray(232) };
    let screen_line = v.widgets.noninteractive.bg_stroke.color;
    let weak = v.weak_text_color();
    for m in monitors {
        painter.rect(to_screen(m.bounds).shrink(2.0), 6, screen_fill, Stroke::new(1.5, screen_line), StrokeKind::Inside);
    }

    let hover = response.hover_pos();
    let mut hovered = None;
    // Items come in drawing order, so the last one under the pointer is on top.
    for (i, item) in items.iter().enumerate() {
        let r = to_screen(item.rect).shrink(3.0);
        if hover.is_some_and(|p| r.contains(p)) {
            hovered = Some(i);
        }
    }
    for (i, item) in items.iter().enumerate() {
        let r = to_screen(item.rect).shrink(3.0).intersect(area);
        let strong = item.highlighted || hovered == Some(i);
        // Opaque, so a window on top hides the one under it.
        let fill = screen_fill.lerp_to_gamma(theme::ACCENT, if strong { 0.6 } else { 0.3 });
        painter.rect(r, 4, fill, Stroke::new(1.0, theme::ACCENT), StrokeKind::Inside);
        let text_color = if dark { Color32::from_gray(235) } else { Color32::from_gray(20) };
        let clip = painter.with_clip_rect(r.shrink(2.0));
        clip.text(r.left_top() + Vec2::new(6.0, 4.0), Align2::LEFT_TOP, &item.label, FontId::proportional(12.0), text_color);
    }
    // Screen numbers last, so windows don't hide them.
    for (i, m) in monitors.iter().enumerate() {
        let r = to_screen(m.bounds).shrink(2.0);
        let name = if m.primary { format!("{} · main", i + 1) } else { (i + 1).to_string() };
        painter.text(r.right_bottom() + Vec2::new(-8.0, -6.0), Align2::RIGHT_BOTTOM, name, FontId::proportional(12.0), weak);
    }
    if let Some(i) = hovered {
        response.on_hover_text(&items[i].label);
    }
    hovered
}

fn bounding(monitors: &[Monitor]) -> Option<Rect> {
    let first = monitors.first()?.bounds;
    let (mut x0, mut y0, mut x1, mut y1) = (first.x, first.y, first.x + first.width, first.y + first.height);
    for m in monitors {
        let b = m.bounds;
        x0 = x0.min(b.x);
        y0 = y0.min(b.y);
        x1 = x1.max(b.x + b.width);
        y1 = y1.max(b.y + b.height);
    }
    Some(Rect::new(x0, y0, (x1 - x0).max(1), (y1 - y0).max(1)))
}

/// The program's name without `.exe`.
pub fn app_name(exe: &str) -> &str {
    exe.strip_suffix(".exe").or_else(|| exe.strip_suffix(".EXE")).unwrap_or(exe)
}

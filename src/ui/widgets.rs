//! Small drawing helpers and controls shared by the views.

use std::sync::Arc;

use egui::epaint::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{
    Align2, Color32, CornerRadius, CursorIcon, FontId, Galley, Id, Painter, Pos2, Rect, Response, Role, Sense, Shape,
    Stroke, StrokeKind, Ui, Vec2, WidgetInfo, pos2, vec2,
};

use super::theme::{self, Palette};
use crate::model::format;
use crate::model::group::Sum;

/// One line of text, cut with an ellipsis if it is too long.
pub fn fit(p: &Painter, text: &str, font: FontId, colour: Color32, width: f32) -> Arc<Galley> {
    let mut job = LayoutJob::single_section(text.into(), TextFormat::simple(font, colour));
    job.wrap = TextWrapping::truncate_at_width(width.max(0.0));
    p.layout_job(job)
}

/// Draws a line of text centred on `y`, starting at `x`. Returns where it is.
pub fn line(p: &Painter, x: f32, y: f32, width: f32, text: &str, font: FontId, colour: Color32) -> Rect {
    let galley = fit(p, text, font, colour, width);
    let pos = pos2(x, y - galley.size().y / 2.0);
    let rect = Rect::from_min_size(pos, galley.size());
    p.galley(pos, galley, colour);
    rect
}

pub fn line_right(p: &Painter, x: f32, y: f32, text: &str, font: FontId, colour: Color32) -> Rect {
    p.text(pos2(x, y), Align2::RIGHT_CENTER, text, font, colour)
}

pub fn symbol(p: &Painter, centre: Pos2, text: &str, size: f32, colour: Color32) {
    p.text(centre, Align2::CENTER_CENTER, text, theme::symbol(size), colour);
}

/// An arrow that turns from right to down as `open` goes from 0 to 1.
pub fn chevron(p: &Painter, centre: Pos2, open: f32, colour: Color32) {
    let turn = egui::emath::Rot2::from_angle(open * std::f32::consts::FRAC_PI_2);
    let points = [vec2(-1.5, -3.5), vec2(2.0, 0.0), vec2(-1.5, 3.5)].map(|v| centre + turn * v);
    p.add(Shape::line(points.to_vec(), Stroke::new(1.2, colour)));
}

/// A size in a column that ends at `right`. Units have their own place, so the
/// numbers above and below line up.
pub fn value(p: &Painter, pal: &Palette, right: f32, y: f32, sum: Option<Sum>, font: FontId, colour: Color32) {
    let edge = right - theme::UNIT;
    match sum {
        None => {
            line_right(p, edge, y, "–", font, pal.tertiary);
        }
        Some(Sum { bytes: 0, unknown }) if unknown > 0 => {
            line_right(p, right, y, "Unknown", theme::small(), pal.tertiary);
        }
        Some(Sum { bytes, unknown }) => {
            let (number, unit) = format::size(bytes);
            let at = line_right(p, edge, y, &number, font, colour);
            if unknown > 0 {
                line_right(p, at.left() - 3.0, y, "≥", theme::small(), pal.tertiary);
            }
            p.text(pos2(edge + 4.0, y), Align2::LEFT_CENTER, unit, theme::small(), pal.tertiary);
        }
    }
}

pub fn focus_ring(ui: &Ui, pal: &Palette, r: &Response, rect: Rect) {
    if r.has_focus() {
        let stroke = Stroke::new(1.5, pal.accent);
        ui.painter().rect_stroke(rect, CornerRadius::same(theme::RADIUS), stroke, StrokeKind::Inside);
    }
}

/// A square button that is only an icon. `name` is its tooltip and what a screen
/// reader says.
pub fn icon_button(ui: &Ui, pal: &Palette, id: Id, centre: Pos2, icon: &str, name: &str) -> Response {
    let rect = Rect::from_center_size(centre, Vec2::splat(30.0));
    let r = ui.interact(rect, id, Sense::click());
    r.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
    let lit = ui.ctx().animate_bool(id.with("hover"), r.hovered());
    ui.painter().rect_filled(rect, theme::RADIUS, pal.hover.gamma_multiply(lit));
    symbol(ui.painter(), centre, icon, 14.0, if r.hovered() { pal.text } else { pal.secondary });
    focus_ring(ui, pal, &r, rect);
    r.on_hover_text(name)
}

/// A word that acts as a button. `left` is where the text starts.
pub fn text_button(ui: &Ui, pal: &Palette, id: Id, left: Pos2, text: &str) -> Response {
    let galley = ui.painter().layout_no_wrap(text.into(), theme::body(), pal.accent);
    let rect = Rect::from_min_size(left - vec2(0.0, 13.0), vec2(galley.size().x, 26.0));
    let r = ui.interact(rect.expand2(vec2(6.0, 0.0)), id, Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    r.widget_info(|| WidgetInfo::labeled(Role::Button, true, text));
    let at = pos2(rect.left(), rect.center().y - galley.size().y / 2.0);
    if r.hovered() {
        let y = at.y + galley.size().y - 1.0;
        ui.painter().hline(rect.x_range(), y, Stroke::new(1.0, pal.accent));
    }
    ui.painter().galley(at, galley, pal.accent);
    focus_ring(ui, pal, &r, rect.expand2(vec2(6.0, 0.0)));
    r
}

/// A few choices side by side, ending at `right`. Returns the one clicked.
pub fn choices(ui: &Ui, pal: &Palette, id: Id, right: f32, y: f32, options: &[&str], chosen: usize) -> Option<usize> {
    let p = ui.painter();
    let widths: Vec<f32> = options
        .iter()
        .map(|o| (p.layout_no_wrap(o.to_string(), theme::strong(), pal.text).size().x + 20.0).ceil())
        .collect();
    let all = Rect::from_min_max(pos2(right - widths.iter().sum::<f32>(), y - 14.0), pos2(right, y + 14.0));
    p.rect_stroke(all, theme::RADIUS, Stroke::new(1.0, pal.line), StrokeKind::Inside);
    let mut clicked = None;
    let mut x = all.left();
    for (i, (option, width)) in options.iter().zip(widths).enumerate() {
        let rect = Rect::from_min_size(pos2(x, all.top()), vec2(width, all.height()));
        x += width;
        let r = ui.interact(rect, id.with(i), Sense::click());
        r.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, i == chosen, *option));
        let (font, colour) =
            if i == chosen { (theme::strong(), pal.text) } else { (theme::body(), pal.secondary) };
        if i == chosen {
            p.rect_filled(rect.shrink(2.0), 4, pal.segment_system);
        } else if r.hovered() {
            p.rect_filled(rect.shrink(2.0), 4, pal.hover);
        }
        p.text(rect.center(), Align2::CENTER_CENTER, option, font, colour);
        focus_ring(ui, pal, &r, rect);
        if r.clicked() {
            clicked = Some(i);
        }
    }
    clicked
}

/// The Windows mark, drawn so that it follows the theme.
pub fn windows_mark(p: &Painter, centre: Pos2, colour: Color32) {
    for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
        let square = Rect::from_center_size(centre + vec2(x, y) * 4.0, Vec2::splat(7.0));
        p.rect_filled(square, 1, colour);
    }
}

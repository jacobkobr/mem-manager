//! What happened earlier: how full memory was, who used it, and when it ran low.

use egui::{Id, Rect, Role, ScrollArea, Sense, Stroke, Ui, WidgetInfo, pos2, vec2};

use super::app::App;
use super::list::area;
use super::theme;
use super::widgets::*;
use crate::model::activity::{Incident, Level, Moment, Resource, TOP, User};
use crate::model::format;

const RANGES: [(&str, u64); 3] = [("Hour", 3600), ("Day", 86_400), ("Week", 7 * 86_400)];
const CHART: f32 = 84.0;

impl App {
    pub(super) fn activity_view(&mut self, ui: &mut Ui, rect: Rect) {
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).id_salt("activity"));
        ScrollArea::vertical().id_salt("activity scroll").auto_shrink(false).show(&mut child, |ui| {
            let origin = ui.min_rect().min;
            let height = self.activity_content(ui, Rect::from_min_size(origin, rect.size()));
            ui.allocate_space(vec2(rect.width(), height));
        });
    }

    fn activity_content(&mut self, ui: &Ui, rect: Rect) -> f32 {
        let pal = self.pal;
        let (left, right) = (rect.left() + theme::EDGE, rect.right() - theme::EDGE);
        let mut y = rect.top() + 14.0;
        let names: Vec<&str> = RANGES.iter().map(|r| r.0).collect();
        if let Some(i) = choices(ui, &pal, Id::unique("range"), right, y, &names, self.range) {
            self.range = i;
            self.pinned = None;
        }
        let now = self.data.as_ref().map_or(0, |d| d.at).max(self.activity.moments.last().map_or(0, |m| m.at));
        let span = RANGES[self.range].1;
        let from = now.saturating_sub(span);
        let has_gpu = self.activity.moments.iter().any(|m| m.gpu.is_some());

        // One pointer position serves both charts.
        y += 26.0;
        let rows = if has_gpu { 2 } else { 1 };
        let charts = Rect::from_min_max(pos2(left, y), pos2(right, y + rows as f32 * (CHART + 34.0)));
        let r = ui.interact(charts, Id::unique("charts"), Sense::click());
        r.widget_info(|| WidgetInfo::labeled(Role::Image, true, "Memory in use over time"));
        let x_of = |at: u64| left + (at.saturating_sub(from)) as f32 / span as f32 * (right - left);
        let nearest = |x: f32| {
            self.activity.moments.iter().filter(|m| m.at >= from).min_by(|a, b| {
                (x_of(a.at) - x).abs().total_cmp(&(x_of(b.at) - x).abs())
            })
        };
        let hovered = r.hover_pos().and_then(|p| nearest(p.x)).cloned();
        if r.clicked() {
            // A second click on the same place lets go again.
            let at = hovered.as_ref().map(|m| m.at);
            self.pinned = if self.pinned == at { None } else { at };
        }
        let pinned = self.pinned.and_then(|at| self.activity.moments.iter().min_by_key(|m| m.at.abs_diff(at))).cloned();
        let chosen = hovered.or(pinned);

        for (resource, name) in [(Resource::Ram, "Memory"), (Resource::Gpu, "GPU memory")].into_iter().take(rows) {
            let shown = chosen.as_ref().or(self.activity.moments.last());
            let level = shown.and_then(|m| level_of(m, resource));
            let title = y + 10.0;
            line(ui.painter(), left, title, 200.0, name, theme::small(), pal.secondary);
            if let Some(l) = level {
                let text = format!("{} available of {}", format::size_text(l.free()), format::size_text(l.total));
                line_right(ui.painter(), right, title, &text, theme::small(), pal.secondary);
            }
            let chart = Rect::from_min_max(pos2(left, y + 24.0), pos2(right, y + 24.0 + CHART));
            self.timeline(ui, chart, resource, from, &x_of);
            if let Some(m) = &chosen {
                ui.painter().vline(x_of(m.at), chart.y_range(), Stroke::new(1.0, pal.accent));
            }
            y = chart.bottom() + 10.0;
        }
        for (at, align_right) in [(from, false), (now, true)] {
            let text = if align_right { "Now".into() } else { self.env.clock.moment(at, now) };
            if align_right {
                line_right(ui.painter(), right, y + 2.0, &text, theme::small(), pal.tertiary);
            } else {
                line(ui.painter(), left, y + 2.0, 160.0, &text, theme::small(), pal.tertiary);
            }
        }
        y += 28.0;

        // Always the same height, so moving over the chart shifts nothing.
        let moment = chosen.as_ref().or(self.activity.moments.last()).cloned();
        let title = match &chosen {
            Some(m) => format!("Largest at {}", self.env.clock.moment(m.at, now)),
            None => "Largest now".into(),
        };
        line(ui.painter(), left, y, right - left, &title, theme::strong(), pal.text);
        y += 18.0;
        let half = if has_gpu { (right - left - 24.0) / 2.0 } else { right - left };
        if let Some(m) = &moment {
            self.users(ui, left, y, half, &m.top_ram);
            if has_gpu {
                self.users(ui, left + half + 24.0, y, half, &m.top_gpu);
            }
        }
        y += TOP as f32 * 24.0 + 14.0;
        ui.painter().hline(left..=right, y, Stroke::new(1.0, pal.line));
        y += 22.0;

        line(ui.painter(), left, y, right - left, "Times memory ran low", theme::strong(), pal.text);
        y += 18.0;
        let reports: Vec<Incident> = self.activity.incidents.iter().rev().cloned().collect();
        if reports.is_empty() {
            let text = format!("None yet. Recorded when availability falls below {}%.", self.settings.low);
            line(ui.painter(), left, y + 10.0, right - left, &text, theme::body(), pal.secondary);
            y += 30.0;
        }
        for x in &reports {
            y += self.report(ui, x, Rect::from_min_size(pos2(rect.left(), y), vec2(rect.width(), 48.0)), now);
        }
        y + 16.0 - rect.top()
    }

    /// Used memory as an area under a ceiling. The gap above it is the headroom.
    fn timeline(&self, ui: &Ui, rect: Rect, resource: Resource, from: u64, x_of: &impl Fn(u64) -> f32) {
        let pal = &self.pal;
        let p = ui.painter();
        let mut marks = Vec::new();
        let every = 60 * (RANGES[self.range].1 / 3600);
        for x in self.activity.incidents.iter().filter(|x| x.resource == resource && x.end.is_none_or(|e| e >= from)) {
            let end = x.end.map_or(rect.right(), x_of);
            let start = x_of(x.start.max(from));
            marks.push(Rect::from_min_max(pos2(start, rect.top() - 1.0), pos2(end.max(start + 3.0), rect.top() + 2.0)));
        }
        p.hline(rect.x_range(), rect.top(), Stroke::new(1.0, pal.line));
        // Along the ceiling, where memory ran out.
        for mark in marks {
            p.rect_filled(mark, 1, pal.low);
        }
        p.hline(rect.x_range(), rect.bottom(), Stroke::new(1.0, pal.line));

        // Several points can share a pixel. The highest is kept, so that a short
        // peak is not lost. A longer gap means mem-manager was not running.
        let mut run: Vec<egui::Pos2> = Vec::new();
        let mut last_at = 0;
        let draw = |run: &mut Vec<egui::Pos2>| {
            if run.len() > 1 {
                area(ui, rect, run.drain(..), pal.segment_system, pal.secondary);
            } else if let Some(at) = run.pop() {
                p.vline(at.x, at.y..=rect.bottom(), Stroke::new(1.5, pal.segment));
            }
        };
        for m in self.activity.moments.iter().filter(|m| m.at >= from) {
            let Some(l) = level_of(m, resource) else { continue };
            if m.at > last_at + (4 * 60).max(every / 4) {
                draw(&mut run);
            }
            last_at = m.at;
            let share = l.used as f32 / l.total.max(1) as f32;
            let at = pos2(x_of(m.at), rect.bottom() - share * rect.height());
            match run.last_mut() {
                Some(before) if at.x - before.x < 0.75 => before.y = before.y.min(at.y),
                _ => run.push(at),
            }
        }
        draw(&mut run);
    }

    fn users(&self, ui: &Ui, left: f32, top: f32, width: f32, users: &[User]) {
        for (i, u) in users.iter().enumerate() {
            let y = top + (i as f32 + 0.5) * 24.0;
            let (number, unit) = format::size(u.bytes);
            line(ui.painter(), left, y, width - 70.0, &u.name, theme::body(), self.pal.secondary);
            line_right(ui.painter(), left + width - theme::UNIT, y, &number, theme::body(), self.pal.text);
            line(ui.painter(), left + width - theme::UNIT + 4.0, y, 24.0, unit, theme::small(), self.pal.tertiary);
        }
    }

    fn report(&mut self, ui: &Ui, x: &Incident, rect: Rect, now: u64) -> f32 {
        let pal = self.pal;
        let (left, right) = (rect.left() + theme::EDGE, rect.right() - theme::EDGE);
        let id = Id::unique(("report", x.start, x.resource as u8));
        let open = self.open_report == Some(x.start);
        let shape = rect.shrink2(vec2(8.0, 1.0));
        let r = ui.interact(shape, id, Sense::click());
        let name = match x.resource {
            Resource::Ram => "Memory",
            Resource::Gpu => "GPU memory",
            Resource::Commit => "Memory including the page file",
        };
        let lasted = match x.end {
            Some(end) => format!("for {}", format::duration(end - x.start)),
            None => "still low".into(),
        };
        let detail = format!("{} left at the lowest, {lasted}", format::size_text(x.least_free));
        r.widget_info(|| WidgetInfo::selected(Role::Button, true, open, format!("{name}, {detail}")));
        let lit = ui.ctx().animate_bool(id.with("lit"), r.hovered());
        ui.painter().rect_filled(shape, theme::RADIUS, pal.hover.gamma_multiply(lit));
        let turn = ui.ctx().animate_bool(id.with("open"), open);
        chevron(ui.painter(), pos2(left + 5.0, rect.top() + 16.0), turn, pal.tertiary);
        let when = line_right(
            ui.painter(), right, rect.top() + 16.0, &self.env.clock.moment(x.start, now), theme::small(), pal.tertiary,
        );
        line(ui.painter(), left + 20.0, rect.top() + 16.0, when.left() - left - 30.0, name, theme::body(), pal.text);
        line(ui.painter(), left + 20.0, rect.top() + 33.0, right - left - 20.0, &detail, theme::small(), pal.secondary);
        focus_ring(ui, &pal, &r, shape);
        if r.clicked() {
            self.open_report = if open { None } else { Some(x.start) };
            // The charts show the same time, if it is in range.
            self.pinned = if open { None } else { Some(x.start).filter(|s| now - s <= RANGES[self.range].1) };
        }
        if !open {
            return rect.height();
        }
        self.users(ui, left + 20.0, rect.bottom() + 2.0, right - left - 20.0, &x.top);
        rect.height() + x.top.len() as f32 * 24.0 + 12.0
    }
}

fn level_of(m: &Moment, resource: Resource) -> Option<Level> {
    if resource == Resource::Gpu { m.gpu } else { Some(m.ram) }
}

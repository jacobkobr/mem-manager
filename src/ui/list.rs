//! The list of apps. Rows are placed by hand, because their order is animated and
//! must hold still while the user is pointing at them.

use std::collections::HashSet;

use egui::{
    EventFilter, Id, Key, Modifiers, Rect, Response, Role, ScrollArea, Sense, Stroke,
    TextEdit, Ui, Vec2, WidgetInfo, pos2, vec2,
};

use super::app::{Action, App, Column};
use super::theme::{self, glyph};
use super::widgets::*;
use crate::model::activity::{Levels, Resource};
use crate::model::format;
use crate::model::group::{App as AppUse, Part, Sum, UNNAMED};
use crate::model::role;
use crate::model::history::Point;

const HEADER: f32 = 36.0;
/// Apps below the first size are folded away. One that is already shown stays
/// until it falls below the second, so rows do not come and go.
const SMALL: u64 = 25 << 20;
const SMALLER: u64 = 15 << 20;
/// Where names start.
const NAME: f32 = theme::EDGE + 48.0;

/// One line inside an open app.
enum Line {
    Charts,
    Startup(usize),
    /// The second value marks a warning.
    Note(String, bool),
    Expected,
    Part(usize),
    Member(usize, usize),
    /// How to get the names of extensions.
    Hint,
    MoreParts(usize, Sum, Option<Sum>),
    Links,
}

impl Line {
    fn height(&self) -> f32 {
        match self {
            Line::Charts => 82.0,
            Line::Startup(_) => 32.0,
            Line::Note(..) => 26.0,
            Line::Part(_) | Line::MoreParts(..) => theme::SUB_ROW,
            Line::Member(..) | Line::Hint => 24.0,
            Line::Expected | Line::Links => 40.0,
        }
    }
}

impl App {
    pub(super) fn sorted_by(&self) -> Column {
        self.sort.unwrap_or(self.auto_sort)
    }

    /// Updates which apps are listed and in which order, moving as little as it can.
    pub(super) fn arrange(&mut self, levels: &Levels) {
        // The tighter resource decides, and a near tie changes nothing.
        let ram = levels.ram.free_share();
        let gpu = levels.gpu.map_or(1.0, |g| g.free_share());
        if gpu < ram - 0.05 {
            self.auto_sort = Column::Gpu;
        } else if ram < gpu - 0.05 {
            self.auto_sort = Column::Ram;
        }
        self.reorder(false);
    }

    fn reorder(&mut self, exact: bool) {
        let Some(data) = &self.data else { return };
        let resource = match self.sorted_by() {
            Column::Ram => Resource::Ram,
            Column::Gpu => Resource::Gpu,
        };
        let apps: Vec<&AppUse> = data.apps.apps.iter().filter(|a| !a.is_windows).collect();
        let mut shown = HashSet::new();
        for a in &apps {
            let most = a.ram.bytes.max(self.bytes(a, Resource::Gpu));
            let least = if self.shown.contains(&a.id) { SMALLER } else { SMALL };
            if most >= least || self.open.contains(&a.id) {
                shown.insert(a.id.clone());
            }
        }
        let size = |id: &String| apps.iter().find(|a| a.id == *id).map_or(0, |a| self.bytes(a, resource));
        let mut order: Vec<String> = self.order.iter().filter(|id| apps.iter().any(|a| a.id == **id)).cloned().collect();
        let known: HashSet<String> = order.iter().cloned().collect();
        let mut new: Vec<&AppUse> = apps.iter().filter(|a| !known.contains(&a.id)).copied().collect();
        new.sort_by_key(|a| std::cmp::Reverse(self.bytes(a, resource)));

        if exact || known.is_empty() {
            order.extend(new.iter().map(|a| a.id.clone()));
            order.sort_by_key(|id| std::cmp::Reverse(size(id)));
        } else {
            if !self.pointer_in_list {
                // Two neighbours swap only when the lower one is clearly larger.
                for _ in 0..order.len() {
                    let mut moved = false;
                    for i in 1..order.len() {
                        let (above, below) = (size(&order[i - 1]), size(&order[i]));
                        if below > above + above / 12 + (8 << 20) {
                            order.swap(i - 1, i);
                            moved = true;
                        }
                    }
                    if !moved {
                        break;
                    }
                }
            }
            for a in new {
                let b = self.bytes(a, resource);
                let at = order.iter().position(|id| size(id) < b).unwrap_or(order.len());
                order.insert(at, a.id.clone());
            }
        }
        self.shown = shown;
        self.order = order;
    }

    pub(super) fn list(&mut self, ui: &mut Ui, rect: Rect, pointed: &mut Option<String>) {
        let header = Rect::from_min_size(rect.min, vec2(rect.width(), HEADER));
        self.list_header(ui, header);
        let body = Rect::from_min_max(pos2(rect.left(), header.bottom()), rect.max);
        self.pointer_in_list = ui.rect_contains_pointer(body) && ui.input(|i| i.pointer.has_pointer());

        if self.data.is_none() {
            for i in 0..8 {
                let y = body.top() + (i as f32 + 0.5) * theme::ROW;
                let bar = |x: f32, w: f32| Rect::from_center_size(pos2(x + w / 2.0, y), vec2(w, 10.0));
                let p = ui.painter();
                p.rect_filled(Rect::from_center_size(pos2(theme::EDGE + 30.0, y), Vec2::splat(18.0)), 4, self.pal.hover);
                p.rect_filled(bar(NAME, 90.0 + (i * 37 % 70) as f32), 4, self.pal.hover);
                p.rect_filled(bar(rect.right() - theme::EDGE - 54.0, 54.0), 4, self.pal.hover);
            }
            return;
        }
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(body).id_salt("list"));
        child.set_clip_rect(body);
        ScrollArea::vertical().id_salt("apps").auto_shrink(false).show(&mut child, |ui| self.rows(ui, rect.width(), pointed));
    }

    fn list_header(&mut self, ui: &mut Ui, rect: Rect) {
        let pal = self.pal;
        let y = rect.center().y;
        ui.painter().hline(rect.left() + theme::EDGE..=rect.right() - theme::EDGE, rect.bottom() - 0.5, Stroke::new(1.0, pal.line));

        // The search field takes the place of a column title.
        let id = Id::unique("search");
        symbol(ui.painter(), pos2(theme::EDGE + 30.0, y + 0.5), glyph::SEARCH, 13.0, pal.tertiary);
        let right = rect.right() - theme::EDGE;
        let field = Rect::from_min_max(pos2(NAME, y - 13.0), pos2(right - 2.0 * theme::COLUMN - 8.0, y + 13.0));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(field).id_salt("field"));
        let edit = TextEdit::singleline(&mut self.search)
            .id(id)
            .frame(egui::Frame::NONE)
            .margin(egui::Margin { left: 0, right: 20, top: 0, bottom: 0 })
            .align(egui::Align2::LEFT_CENTER)
            .min_size(field.size())
            .desired_width(field.width())
            .font(theme::body())
            .text_color(pal.text)
            .hint_text(egui::RichText::new("Search").font(theme::body()).color(pal.tertiary));
        let r = child.add(edit);
        if r.has_focus() {
            ui.painter().hline(NAME..=field.right(), rect.bottom() - 0.5, Stroke::new(1.5, pal.accent));
        }
        if !self.search.is_empty() {
            let at = pos2(field.right() - 10.0, y);
            if icon_button(ui, &pal, Id::unique("clear"), at, glyph::CLEAR, "Clear search").clicked()
                || (r.lost_focus() && ui.input(|i| i.key_pressed(Key::Escape)))
            {
                self.search.clear();
            }
        }

        let has_gpu = self.has_gpu();
        for (column, name) in [(Column::Ram, "Private RAM"), (Column::Gpu, "GPU memory")] {
            if column == Column::Gpu && !has_gpu {
                continue;
            }
            let edge = self.column_edge(column, right);
            let chosen = self.sorted_by() == column && self.data.is_some();
            let hit = Rect::from_min_max(pos2(edge - theme::COLUMN + 4.0, y - 13.0), pos2(edge + 4.0, y + 13.0));
            let r = ui.interact(hit, Id::unique(("sort", name)), Sense::click());
            r.widget_info(|| WidgetInfo::selected(Role::Button, true, chosen, format!("Sort by {name}")));
            let colour = if chosen || r.hovered() { pal.text } else { pal.tertiary };
            let text = line_right(ui.painter(), edge, y, name, theme::small(), colour);
            if chosen {
                symbol(ui.painter(), pos2(text.left() - 8.0, y + 0.5), glyph::SORTED, 9.0, pal.secondary);
            }
            focus_ring(ui, &pal, &r, hit);
            if r.clicked() {
                self.sort = Some(column);
                self.reorder(true);
            }
        }
    }

    fn column_edge(&self, column: Column, right: f32) -> f32 {
        match column {
            Column::Ram if self.has_gpu() => right - theme::COLUMN - 4.0,
            _ => right,
        }
    }

    /// Both numbers of a row.
    fn values(&self, ui: &Ui, right: f32, y: f32, ram: Option<Sum>, gpu: Option<Sum>, main: bool) {
        let pal = &self.pal;
        for (column, sum) in [(Column::Ram, ram), (Column::Gpu, gpu)] {
            if column == Column::Gpu && self.adapter().is_none() {
                continue;
            }
            let strong = main && self.sorted_by() == column;
            let colour = if strong { pal.text } else { pal.secondary };
            value(ui.painter(), pal, self.column_edge(column, right), y, sum, theme::body(), colour);
        }
    }

    fn rows(&mut self, ui: &mut Ui, width: f32, pointed: &mut Option<String>) {
        let Some(data) = self.data.clone() else { return };
        let pal = self.pal;
        let origin = ui.min_rect().min;
        let right = origin.x + width - theme::EDGE;
        if self.memory.reveal {
            self.search.clear();
            self.memory.open = true;
        }
        let wanted = self.search.trim().to_lowercase();
        let find = |id: &str| data.apps.apps.iter().find(|a| a.id == id);
        // A part, such as a service, can be what the user is looking for.
        let matches = |a: &AppUse| {
            let has = |s: &str| s.to_lowercase().contains(&wanted);
            wanted.is_empty() || has(&a.name) || a.parts.iter().any(|p| p.members.iter().any(|m| has(&m.name)))
        };

        // A click on a bar segment opens that app.
        let reveal: Option<String> = ui.data_mut(|d| d.remove_temp(Id::unique("reveal")));
        if let Some(id) = &reveal {
            self.search.clear();
            self.open.insert(id.clone());
            self.shown.insert(id.clone());
        }

        let listed: Vec<&AppUse> = self.order.iter().filter_map(|id| find(id)).filter(|a| matches(a)).collect();
        let fold = wanted.is_empty();
        let (large, small): (Vec<&AppUse>, Vec<&AppUse>) = listed.into_iter().partition(|a| !fold || self.shown.contains(&a.id));

        let mut y = origin.y + 4.0;
        let mut ids = Vec::new();
        let mut focused = None;
        for (slot, a) in large.iter().enumerate() {
            self.app_row(ui, a, slot, &mut y, origin.x, width, pointed, &mut ids, &mut focused, reveal.as_ref());
        }
        if !small.is_empty() {
            let mut total = (Sum::default(), Sum::default());
            for a in &small {
                add(&mut total.0, Some(a.ram));
                add(&mut total.1, self.gpu_sum(&a.gpu));
            }
            let row = Rect::from_min_size(pos2(origin.x, y), vec2(width, theme::ROW));
            let id = Id::unique("small apps");
            let text = format!("{} smaller apps", small.len());
            let r = self.row(ui, row, id, &text, self.show_small, false);
            symbol(ui.painter(), pos2(origin.x + theme::EDGE + 30.0, row.center().y), glyph::MORE_APPS, 14.0, pal.tertiary);
            line(ui.painter(), origin.x + NAME, row.center().y, 160.0, &text, theme::body(), pal.secondary);
            self.values(ui, right, row.center().y, Some(total.0), Some(total.1).filter(|s| s.bytes > 0), false);
            if r.clicked() {
                self.show_small = !self.show_small;
            }
            self.track_focus(ui, &r, &mut ids, &mut focused);
            y += theme::ROW;
            if self.show_small {
                for (i, a) in small.iter().enumerate() {
                    self.app_row(ui, a, large.len() + 1 + i, &mut y, origin.x, width, pointed, &mut ids, &mut focused, None);
                }
            }
        }

        let windows = data.apps.apps.iter().find(|a| a.is_windows && matches(a));
        if let Some(a) = windows {
            y += 6.0;
            ui.painter().hline(origin.x + theme::EDGE..=right, y, Stroke::new(1.0, pal.line));
            y += 6.0;
            self.app_row(ui, a, usize::MAX, &mut y, origin.x, width, pointed, &mut ids, &mut focused, None);
        }
        if fold {
            let p = ui.painter();
            let left = origin.x + theme::EDGE;
            y += 6.;
            p.hline(left..=right, y, Stroke::new(1., pal.line));
            y += 20.;
            line(p, left, y, width - 130., "RAM in use", theme::strong(), pal.text);
            line_right(p, right, y, &format::size_text(data.ram.used()), theme::strong(), pal.text);
            y += 18.;
            let private = data.apps.apps.iter().fold(Sum::default(), |mut total, app| {
                add(&mut total, Some(app.ram));
                total
            });
            for (name, sum, why) in [
                ("Apps and Windows", private, "Private RAM across all app rows, including Windows."),
                ("Compressed memory", data.apps.compressed, "Physical RAM used by the Windows compression store."),
            ] {
                let rect = Rect::from_min_size(pos2(origin.x, y), vec2(width, theme::SUB_ROW));
                let mid = rect.center().y;
                let amount = format::sum_text(Some(sum));
                let r = ui.interact(rect, Id::unique(name), Sense::hover());
                r.widget_info(|| WidgetInfo::labeled(Role::Label, true, format!("{name}, {amount}")));
                line(p, left + 20., mid, width - 158., name, theme::body(), pal.secondary);
                line_right(p, right, mid, &amount, theme::body(), pal.secondary);
                r.on_hover_text(why);
                y += theme::SUB_ROW;
            }
            let row = Rect::from_min_size(pos2(origin.x, y), vec2(width, theme::ROW));
            let name = "Shared and system memory";
            let amount = u64::try_from(data.apps.unowned).map_or_else(|_| "Unknown".into(), format::size_text);
            let r = self.row(ui, row, Id::unique("system memory"), &format!("{name}, {amount}"), self.memory.open, false);
            self.track_focus(ui, &r, &mut ids, &mut focused);
            let mid = row.center().y;
            line(p, left + 20., mid, width - 140., name, theme::body(), pal.text);
            line_right(p, right, mid, &amount, theme::body(), pal.text);
            if r.clicked() {
                self.memory.open = !self.memory.open;
            }
            if r.has_focus() {
                if ui.input(|i| i.key_pressed(Key::ArrowLeft)) { self.memory.open = false; }
                if ui.input(|i| i.key_pressed(Key::ArrowRight)) { self.memory.open = true; }
            }
            let reveal = std::mem::take(&mut self.memory.reveal);
            let start = y;
            y += theme::ROW;
            if self.memory.open {
                y = self.memory.draw(ui, &data, &pal, &mut self.actions, row, self.env.clock);
                if reveal || r.clicked() {
                    ui.scroll_to_rect(Rect::from_min_max(pos2(origin.x, start), pos2(right, y)), Some(egui::Align::Min));
                }
            } else {
                self.memory.clear();
            }
        } else if large.is_empty() && windows.is_none() {
            let text = format!("Nothing running matches “{}”", self.search.trim());
            line(ui.painter(), origin.x + NAME, y + 20.0, width - NAME - theme::EDGE, &text, theme::body(), pal.secondary);
            y += theme::ROW;
        }
        self.move_focus(ui, &ids, focused);
        y += 8.0;
        ui.allocate_space(vec2(width, y - origin.y));
    }

    /// The parts every row has: highlight, arrow and how it answers.
    fn row(&self, ui: &Ui, rect: Rect, id: Id, spoken: &str, open: bool, hot: bool) -> Response {
        let pal = &self.pal;
        let r = ui.interact(rect, id, Sense::click());
        r.widget_info(|| {
            let state = if open { "expanded" } else { "collapsed" };
            WidgetInfo::selected(Role::Button, true, open, format!("{spoken}, {state}"))
        });
        let shape = rect.shrink2(vec2(8.0, 1.0));
        let lit = ui.ctx().animate_bool(id.with("lit"), hot || r.hovered());
        ui.painter().rect_filled(shape, theme::RADIUS, pal.hover.gamma_multiply(lit));
        let time = if self.env.motion { theme::SLOW } else { 0.0 };
        let turn = ui.ctx().animate_bool_with_time_and_easing(id.with("open"), open, time, egui::emath::easing::cubic_out);
        chevron(ui.painter(), pos2(rect.left() + theme::EDGE + 5.0, rect.center().y), turn, pal.tertiary);
        focus_ring(ui, pal, &r, shape);
        r
    }

    #[expect(clippy::too_many_arguments, reason = "only called by `rows`, with its local state")]
    fn app_row(
        &mut self, ui: &mut Ui, a: &AppUse, slot: usize, y: &mut f32, left: f32, width: f32,
        pointed: &mut Option<String>, ids: &mut Vec<Id>, focused: &mut Option<usize>, reveal: Option<&String>,
    ) {
        let pal = self.pal;
        let id = Id::unique(("app", &a.id));
        let is_open = self.open.contains(&a.id);
        let (motion, ease) = (self.env.motion, egui::emath::easing::cubic_out);
        let time = if motion { theme::SLOW } else { 0.0 };

        // Slides to its place when the order changes.
        let mut top = *y;
        if slot != usize::MAX {
            let place = slot as f32 * theme::ROW;
            top += ui.ctx().animate_value_with_time(id.with("slot"), place, time) - place;
        }
        let row = Rect::from_min_size(pos2(left, top), vec2(width, theme::ROW));
        let gpu = self.gpu_sum(&a.gpu);
        let hot = self.hot.as_deref() == Some(&a.id);

        let grow = ui.ctx().animate_bool_with_time_and_easing(id.with("grow"), is_open, time, ease);
        let lines = if grow > 0.0 { self.lines(a) } else { Vec::new() };
        let full: f32 = lines.iter().map(Line::height).sum::<f32>() + if lines.is_empty() { 0.0 } else { 6.0 };
        let height = (full * grow).round();
        if grow > 0.0 {
            let all = Rect::from_min_max(row.min + vec2(8.0, 1.0), pos2(row.right() - 8.0, row.bottom() + height));
            ui.painter().rect_filled(all, theme::RADIUS, pal.open.gamma_multiply(grow));
        }

        let mut spoken = format!(
            "{}, {} of private RAM, {} of GPU memory", a.name, format::sum_text(Some(a.ram)), format::sum_text(gpu)
        );
        if let Some(report) = self.diagnostics.reports.get(&a.id) {
            spoken.push_str(", ");
            spoken.push_str(report.label);
            if is_open {
                spoken.push_str(". ");
                spoken.push_str(&report.notes.join(". "));
            }
        }
        let starts = self.startup.ids(&a.id).iter().any(|&i| self.startup.entries[i].enabled());
        if starts {
            spoken.push_str(", starts with Windows");
        }
        let r = self.row(ui, row, id, &spoken, is_open, hot);
        let mid = row.center().y;
        let right = row.right() - theme::EDGE;
        if ui.is_rect_visible(row) {
            self.draw_icon(ui, a, pos2(left + theme::EDGE + 30.0, mid), theme::ICON, pal.secondary);
            let report = self.diagnostics.reports.get(&a.id);
            let numbers = if self.adapter().is_some() { 2.0 * theme::COLUMN } else { theme::COLUMN };
            let mut room = right - numbers - (left + NAME);
            // With space to spare, the last ten minutes fit in the row.
            if width >= 600.0 {
                room -= 130.0;
                let chart = Rect::from_min_size(pos2(right - numbers - 118.0, mid - 9.0), vec2(100.0, 18.0));
                let sorted = self.sorted_by();
                let points = self.history.of(&a.id);
                // Less than a minute is a speck, not a trend.
                if points.len() > 12 {
                    self.trend(ui, chart, points, |p| if sorted == Column::Ram { p.ram } else { p.gpu });
                }
            }
            let mark = if report.is_some() { 84.0 } else { 0.0 };
            let font = if is_open { theme::strong() } else { theme::body() };
            let badge = if starts { 21.0 } else { 0.0 };
            let name = line(ui.painter(), left + NAME, mid, room - mark - badge, &a.name, font, pal.text);
            let after = name.right() + badge;
            if starts {
                let centre = pos2(name.right() + 12., mid);
                symbol(ui.painter(), centre, glyph::STARTUP, 13., pal.accent);
                let area = Rect::from_center_size(centre, vec2(20., 24.));
                if ui.rect_contains_pointer(area) {
                    r.clone().on_hover_text("Starts with Windows. Expand or right-click to manage startup.");
                }
            }
            // Found by one of its parts: say which.
            let wanted = self.search.trim().to_lowercase();
            if !wanted.is_empty() && !a.name.to_lowercase().contains(&wanted) {
                let found = a.parts.iter().flat_map(|p| &p.members).find(|m| m.name.to_lowercase().contains(&wanted));
                if let Some(m) = found {
                    // A service process can run several; show the one that matched.
                    let text = m.name.split(", ").find(|s| s.to_lowercase().contains(&wanted)).unwrap_or(&m.name);
                    let x = after + 8.0;
                    line(ui.painter(), x, mid, left + NAME + room - x - 8.0, text, theme::small(), pal.tertiary);
                }
            } else if let Some(report) = report {
                symbol(ui.painter(), pos2(after + 13.0, mid + 0.5), glyph::GROWING, 10.0, pal.low);
                line(ui.painter(), after + 20.0, mid, 68.0, report.label, theme::small(), pal.low);
            }
            self.values(ui, right, mid, Some(a.ram), gpu, true);
        }
        if r.hovered() {
            let edge = self.column_edge(Column::Ram, right);
            if ui.rect_contains_pointer(Rect::from_min_max(pos2(edge - theme::COLUMN, row.top()), pos2(edge, row.bottom()))) {
                r.clone().on_hover_text(format!("{} private RAM\n{} across working sets\nShared pages can appear in multiple processes.",
                    format::sum_text(Some(a.ram)),format::sum_text(Some(a.resident))));
            }
            *pointed = Some(a.id.clone());
        }
        if r.clicked() {
            self.toggle(&a.id);
        }
        if reveal == Some(&a.id) {
            r.request_focus();
            ui.scroll_to_rect(row.expand(40.0), None);
        }
        self.track_focus(ui, &r, ids, focused);
        self.menu(&r, a);
        *y += theme::ROW;

        if grow > 0.0 {
            // Pointing at the details is pointing at the app.
            let details = Rect::from_min_max(row.left_bottom(), pos2(row.right(), row.bottom() + height));
            if pointed.is_none() && ui.rect_contains_pointer(details) {
                *pointed = Some(a.id.clone());
            }
            let area = Rect::from_min_max(pos2(left, row.bottom()), pos2(row.right(), row.bottom() + height));
            let clip = ui.clip_rect();
            ui.set_clip_rect(clip.intersect(area));
            let mut at = area.top();
            for item in &lines {
                let rect = Rect::from_min_size(pos2(left, at), vec2(width, item.height()));
                if ui.is_rect_visible(rect) {
                    self.detail(ui, a, item, rect);
                }
                at += item.height();
            }
            ui.set_clip_rect(clip);
            *y += height;
        }
    }

    fn toggle(&mut self, id: &str) {
        if !self.open.remove(id) {
            self.open.insert(id.into());
        }
    }

    fn can_end(a: &AppUse) -> bool {
        a.parts.iter().flat_map(|p| &p.members).any(|m| super::process_control::eligible(a, m))
    }

    fn menu(&mut self, r: &Response, a: &AppUse) {
        egui::Popup::context_menu(r).show(|ui| {
            ui.set_min_width(180.0);
            ui.spacing_mut().button_padding = vec2(10.0, 6.0);
            if ui.button(if self.open.contains(&a.id) { "Hide details" } else { "Show details" }).clicked() {
                self.toggle(&a.id);
            }
            if let Some(path) = a.lead.path.as_ref().filter(|_| !a.is_windows)
                && ui.button("Open file location").clicked()
            {
                self.actions.push(Action::ShowFile(path.clone()));
            }
            if ui.button("Copy details").clicked() {
                ui.ctx().copy_text(self.describe(a));
            }
            let ids = self.startup.ids(&a.id);
            for &index in ids {
                let entry = &self.startup.entries[index];
                let label = if ids.len() == 1 {
                    entry.label().to_owned()
                } else {
                    format!("{} · {}", entry.label(), entry.name)
                };
                if ui.button(label).on_hover_text(&entry.name).clicked() {
                    self.actions.push(entry.action(index));
                }
            }
            if Self::can_end(a) && ui.button("End task…").clicked() {
                self.task = Some(super::task_dialog::TaskDialog::for_group(a));
            }
        });
    }

    fn describe(&self, a: &AppUse) -> String {
        let row = |name: &str, ram: Sum, gpu: Option<Sum>| {
            format!("{name}\t{}\t{}\n", format::sum_text(Some(ram)), format::sum_text(gpu))
        };
        let mut out = String::from("\tPrivate RAM\tGPU memory\n") + &row(&a.name, a.ram, self.gpu_sum(&a.gpu));
        for p in &a.parts {
            out += &row(&format!("  {} ({})", p.label, p.members.len()), p.ram, self.gpu_sum(&p.gpu));
        }
        if let Some(report) = self.diagnostics.reports.get(&a.id) {
            out += &report.notes.join("\n");
        }
        out
    }

    /// What an open app shows, from the most to the least useful.
    fn lines(&self, a: &AppUse) -> Vec<Line> {
        let mut out = vec![Line::Charts];
        out.extend(self.startup.ids(&a.id).iter().copied().map(Line::Startup));
        if let Some(report) = self.diagnostics.reports.get(&a.id) {
            out.extend(report.notes.iter().enumerate().map(|(i, text)| Line::Note(text.clone(), i == 0)));
            if !report.workers.is_empty() {
                out.push(Line::Expected);
            }
        }
        if let Some(shared) = a.shareable() {
            let label = if a.processes > 1 { "Summed working sets" } else { "Working set" };
            out.push(Line::Note(format!("{label} {} - {} shareable",
                format::size_text(a.resident.bytes), format::size_text(shared)), false));
            if a.processes > 1 {
                out.push(Line::Note("Shared pages can appear in several processes.".into(), false));
            }
        }
        if self.gpu_sum(&a.gpu).is_some_and(|s| s.unknown > 0) {
            out.push(Line::Note("Part of its GPU memory is unknown: Windows gave an impossible value".into(), false));
        }
        // One process has nothing more to break down.
        if a.processes == 1 {
            out.push(Line::Links);
            return out;
        }
        let size = |i: usize| a.parts[i].ram.bytes.max(self.gpu_sum(&a.parts[i].gpu).map_or(0, |s| s.bytes));
        let key = (a.id.clone(), String::new());
        let all = self.open_parts.contains(&key);
        let (large, small): (Vec<usize>, Vec<usize>) =
            (0..a.parts.len()).partition(|&i| all || size(i) >= 10 << 20 || a.parts.len() <= 3);
        for i in large {
            out.push(Line::Part(i));
            let part = &a.parts[i];
            if opens(part) && self.open_parts.contains(&(a.id.clone(), part.label.clone())) {
                out.extend((0..part.members.len()).map(|m| Line::Member(i, m)));
                if a.is_chrome() && part.members.iter().any(|m| m.name == UNNAMED) {
                    out.push(Line::Hint);
                }
            }
        }
        if !small.is_empty() {
            let mut sums = (Sum::default(), Sum::default());
            for &i in &small {
                add(&mut sums.0, Some(a.parts[i].ram));
                add(&mut sums.1, self.gpu_sum(&a.parts[i].gpu));
            }
            out.push(Line::MoreParts(small.len(), sums.0, Some(sums.1).filter(|s| s.bytes > 0)));
        }
        out.push(Line::Links);
        out
    }

    fn detail(&mut self, ui: &mut Ui, a: &AppUse, item: &Line, rect: Rect) {
        let pal = self.pal;
        let (left, mid) = (rect.left() + NAME, rect.center().y);
        let right = rect.right() - theme::EDGE;
        let numbers = if self.adapter().is_some() { 2.0 * theme::COLUMN } else { theme::COLUMN };
        let room = right - numbers - left;
        match item {
            Line::Charts => self.charts(ui, a, Rect::from_min_max(pos2(left, rect.top() + 4.0), pos2(right, rect.bottom() - 10.0))),
            Line::Startup(index) => {
                let entry = &self.startup.entries[*index];
                let id = Id::unique(("startup", &a.id, index));
                let b = text_button(ui, &pal, id, pos2(left, mid), entry.label());
                if b.clicked() {
                    self.actions.push(entry.action(*index));
                }
                let x = b.rect.right() + 12.;
                let state = if entry.enabled() { "On" } else { "Off" };
                let text = format!("{}  ·  {}", entry.name, state);
                line(ui.painter(), x, mid, right - x, &text, theme::small(), pal.secondary);
                b.on_hover_text(format!("{}\nApplies at sign-in. Running apps stay open.", entry.name));
            }
            Line::Expected => {
                let r = text_button(ui, &pal, Id::unique(("expected", &a.id)), pos2(left, mid), "Expected this run");
                if r.clicked() {
                    self.diagnostics.acknowledge(&a.id);
                }
            }
            Line::Note(text, warn) => {
                ui.interact(rect, Id::unique(("note", &a.id, text, mid.to_bits())), Sense::hover()).on_hover_text(text);
                let colour = if *warn { pal.low } else { pal.secondary };
                line(ui.painter(), left, mid - 2.0, right - left, text, theme::small(), colour);
            }
            Line::Part(i) => {
                let part = &a.parts[*i];
                let many = opens(part);
                let key = (a.id.clone(), part.label.clone());
                let open = self.open_parts.contains(&key);
                let id = Id::unique(("part row", &key));
                if many {
                    let r = self.sub_row(ui, rect, id, &format!("{}, {} processes", part.label, part.members.len()), open);
                    if r.clicked() && !self.open_parts.remove(&key) {
                        self.open_parts.insert(key);
                    }
                }
                let name = line(ui.painter(), left, mid, room - 30.0, &part.label, theme::body(), pal.secondary);
                if many {
                    line(ui.painter(), name.right() + 7.0, mid, 40.0, &part.members.len().to_string(), theme::small(), pal.tertiary);
                }
                self.values(ui, right, mid, Some(part.ram), self.gpu_sum(&part.gpu), false);
            }
            Line::Member(i, m) => {
                let member = &a.parts[*i].members[*m];
                let mut x = left + 16.0;
                if let Some(id) = &member.extension {
                    self.draw_image(ui, &extension_icon(id), pos2(x + 7.0, mid), 14.0, pal.tertiary);
                    x += 21.0;
                }
                let name = line(ui.painter(), x, mid, left + room - 6.0 - x, &member.name, theme::small(), pal.tertiary);
                self.values(ui, right, mid, Some(member.ram), self.gpu_sum(&member.gpu), false);
                ui.interact(name, Id::unique(("member", member.key.pid)), Sense::hover())
                    .on_hover_text(format!("{}\nProcess {}", member.name, member.key.pid));
            }
            Line::Hint => {
                let text = "For names, press Shift+Esc in Chrome and pick All tasks";
                line(ui.painter(), left + 16.0, mid, right - left - 16.0, text, theme::small(), pal.secondary);
            }
            Line::MoreParts(n, ram, gpu) => {
                let id = Id::unique(("more parts", &a.id));
                let text = if *n == 1 { "1 smaller part".into() } else { format!("{n} smaller parts") };
                if self.sub_row(ui, rect, id, &text, false).clicked() {
                    self.open_parts.insert((a.id.clone(), String::new()));
                }
                line(ui.painter(), left, mid, room, &text, theme::body(), pal.tertiary);
                self.values(ui, right, mid, Some(*ram), *gpu, false);
            }
            Line::Links => {
                let mut x = left;
                if let Some(path) = a.lead.path.as_ref().filter(|_| !a.is_windows) {
                    let label = if right - left < 320. { "File location" } else { "Open file location" };
                    let r = text_button(ui, &pal, Id::unique(("file", &a.id)), pos2(x, mid), label);
                    x = r.rect.right() + 14.0;
                    if r.clicked() {
                        self.actions.push(Action::ShowFile(path.clone()));
                    }
                    r.on_hover_text(path);
                }
                let label = if right - left < 320. { "Copy" } else { "Copy details" };
                let copy = text_button(ui, &pal, Id::unique(("copy", &a.id)), pos2(x, mid), label);
                if copy.clicked() {
                    ui.ctx().copy_text(self.describe(a));
                }
                x = copy.rect.right() + 14.;
                if Self::can_end(a) {
                    let end = text_button(ui, &pal, Id::unique(("end", &a.id)), pos2(x, mid), "End task…");
                    x = end.rect.right() + 14.;
                    if end.clicked() {
                        self.task = Some(super::task_dialog::TaskDialog::for_group(a));
                    }
                }
                let now = self.data.as_ref().map_or(0, |d| d.at);
                let up = now.saturating_sub((a.started / 10_000_000).saturating_sub(11_644_473_600));
                if a.started != 0 && right - x > 140.0 {
                    line_right(ui.painter(), right, mid, &format!("Open for {}", format::duration(up)), theme::small(), pal.tertiary);
                }
            }
        }
    }

    /// A row inside an open app that opens further.
    fn sub_row(&self, ui: &Ui, rect: Rect, id: Id, spoken: &str, open: bool) -> Response {
        let shape = Rect::from_min_max(pos2(rect.left() + NAME - 22.0, rect.top() + 1.0), pos2(rect.right() - 12.0, rect.bottom() - 1.0));
        let r = ui.interact(shape, id, Sense::click());
        r.widget_info(|| WidgetInfo::selected(Role::Button, true, open, spoken));
        let lit = ui.ctx().animate_bool(id.with("lit"), r.hovered());
        ui.painter().rect_filled(shape, 5, self.pal.hover.gamma_multiply(lit));
        let turn = ui.ctx().animate_bool(id.with("open"), open);
        chevron(ui.painter(), pos2(rect.left() + NAME - 12.0, rect.center().y), turn, self.pal.tertiary);
        focus_ring(ui, &self.pal, &r, shape);
        r
    }

    fn charts(&self, ui: &Ui, a: &AppUse, rect: Rect) {
        let pal = &self.pal;
        let points = self.history.of(&a.id);
        let uses_gpu = points.iter().any(|p| p.gpu > 0);
        let gap = 20.0;
        let width = if uses_gpu { (rect.width() - gap) / 2.0 } else { rect.width() };
        type Kind = (&'static str, fn(&Point) -> u64);
        let kinds: [Kind; 2] = [("Private RAM", |p| p.ram), ("GPU memory", |p| p.gpu)];
        for (i, (name, get)) in kinds.into_iter().take(if uses_gpu { 2 } else { 1 }).enumerate() {
            let area = Rect::from_min_size(pos2(rect.left() + i as f32 * (width + gap), rect.top()), vec2(width, rect.height()));
            let title = area.top() + 8.0;
            let chart = Rect::from_min_max(pos2(area.left(), area.top() + 22.0), area.max);
            let p = ui.painter();
            p.hline(chart.x_range(), chart.bottom(), Stroke::new(1.0, pal.line));
            if points.len() < 2 {
                line(p, area.left(), title, width, "The last ten minutes appear here", theme::small(), pal.tertiary);
                continue;
            }
            let r = ui.interact(area, Id::unique(("chart", &a.id, i)), Sense::hover());
            self.trend(ui, chart, points, get);
            let x_of = |at: u64| trend_x(chart, points, at);
            // Under the pointer: what it was then. Otherwise the peak.
            let near = r.hover_pos().and_then(|at| {
                points.iter().min_by(|a, b| (x_of(a.at) - at.x).abs().total_cmp(&(x_of(b.at) - at.x).abs()))
            });
            let caption = match near {
                Some(point) => {
                    p.vline(x_of(point.at), chart.y_range(), Stroke::new(1.0, pal.accent));
                    let ago = points[points.len() - 1].at - point.at;
                    let ago = if ago < 60 { format!("{ago} s ago") } else { format!("{} min ago", ago / 60) };
                    format!("{}, {ago}", format::size_text(get(point)))
                }
                None => format!("Peak {}", format::size_text(points.iter().map(get).max().unwrap_or(0))),
            };
            let end = line_right(p, area.right(), title, &caption, theme::small(), pal.secondary);
            line(p, area.left(), title, end.left() - area.left() - 6.0, name, theme::small(), pal.tertiary);
        }
    }

    /// Draws the last ten minutes, always starting from zero so that the height
    /// is honest.
    fn trend(&self, ui: &Ui, rect: Rect, points: &[Point], get: impl Fn(&Point) -> u64) {
        let most = points.iter().map(&get).max().unwrap_or(0);
        if points.len() >= 2 && most > 0 {
            let y_of = |v: u64| rect.bottom() - v as f32 / most as f32 * (rect.height() - 2.0);
            let line = points.iter().map(|p| pos2(trend_x(rect, points, p.at), y_of(get(p))));
            area(ui, rect, line, self.pal.segment_system, self.pal.secondary);
        }
    }

    fn track_focus(&self, ui: &Ui, r: &Response, ids: &mut Vec<Id>, focused: &mut Option<usize>) {
        if r.has_focus() {
            *focused = Some(ids.len());
            // Keeps egui from moving the focus by itself on arrow keys.
            let filter = EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() };
            ui.memory_mut(|m| m.set_focus_lock_filter(r.id, filter));
            if r.gained_focus() {
                ui.scroll_to_rect(r.rect.expand2(vec2(0.0, 8.0)), None);
            }
        }
        ids.push(r.id);
    }

    /// Up and down move between apps. Right and left open and close them.
    fn move_focus(&mut self, ui: &Ui, ids: &[Id], focused: Option<usize>) {
        if egui::Popup::is_any_open(ui.ctx()) || ids.is_empty() {
            return;
        }
        let pressed = |k| ui.input_mut(|i| i.consume_key(Modifiers::NONE, k));
        let in_search = ui.memory(|m| m.has_focus(Id::unique("search")));
        if focused.is_none() && !in_search && ui.memory(|m| m.focused().is_some()) {
            return;
        }
        let next = if pressed(Key::ArrowDown) {
            focused.map_or(0, |i| (i + 1).min(ids.len() - 1))
        } else if focused.is_some() && pressed(Key::ArrowUp) {
            match focused {
                Some(0) | None => return ui.memory_mut(|m| m.request_focus(Id::unique("search"))),
                Some(i) => i - 1,
            }
        } else if focused.is_some() && pressed(Key::Home) {
            0
        } else if focused.is_some() && pressed(Key::End) {
            ids.len() - 1
        } else {
            let Some(at) = focused else { return };
            let app = self.data.as_ref().and_then(|d| d.apps.apps.iter().find(|a| Id::unique(("app", &a.id)) == ids[at]));
            let Some(app) = app.map(|a| a.id.clone()) else { return };
            if pressed(Key::ArrowRight) {
                self.open.insert(app);
            } else if pressed(Key::ArrowLeft) {
                self.open.remove(&app);
            }
            return;
        };
        ui.memory_mut(|m| {
            m.request_focus(ids[next]);
            // egui would otherwise act on the same key and go one further.
            m.move_focus(egui::FocusDirection::None);
        });
        ui.ctx().request_repaint();
    }
}

/// The last point is at the right edge, and ten minutes fill the width.
fn trend_x(rect: Rect, points: &[Point], at: u64) -> f32 {
    let last = points.last().map_or(0, |p| p.at);
    rect.right() - last.saturating_sub(at) as f32 / 600.0 * rect.width()
}

/// Extensions open even when there is one, because the name is inside.
fn opens(part: &Part) -> bool {
    part.members.len() > 1 || part.role == role::Role::Extension
}

/// What the icon of an extension is stored under.
pub fn extension_icon(id: &str) -> String {
    format!("extension:{id}")
}

fn add(total: &mut Sum, sum: Option<Sum>) {
    if let Some(s) = sum {
        total.bytes += s.bytes;
        total.unknown += s.unknown;
    }
}

/// A line with the space below it filled.
pub(super) fn area(ui: &Ui, rect: Rect, points: impl Iterator<Item = egui::Pos2>, fill: egui::Color32, stroke: egui::Color32) {
    let points: Vec<_> = points.collect();
    let mut mesh = egui::Mesh::default();
    for (i, p) in points.iter().enumerate() {
        mesh.colored_vertex(*p, fill);
        mesh.colored_vertex(pos2(p.x, rect.bottom()), fill);
        if i > 0 {
            let n = i as u32 * 2;
            mesh.add_triangle(n - 2, n - 1, n);
            mesh.add_triangle(n - 1, n, n + 1);
        }
    }
    ui.painter().add(egui::Shape::mesh(mesh));
    ui.painter().add(egui::Shape::line(points, Stroke::new(1.25, stroke)));
}


//! Live local TCP listeners. One row per port and owner, ordered by port.
use super::{App, theme, widgets::*};
use crate::model::{format, snapshot::ProcessKey};
use egui::{Id, Rect, Role, ScrollArea, Sense, Stroke, TextEdit, Ui, WidgetInfo, pos2, vec2};

#[derive(Default)]
pub(super) struct PortView {
    search: String,
    all: bool,
    expanded: Option<(u16, ProcessKey)>,
}

impl App {
    pub(super) fn ports_view(&mut self, ui: &mut Ui, rect: Rect) {
        let pal = self.pal;
        let left = rect.left() + theme::EDGE;
        let right = rect.right() - theme::EDGE;
        let y = rect.top() + 16.;
        if let Some(i) = choices(
            ui,
            &pal,
            Id::unique("port mode"),
            right,
            y,
            &["Dev", "All TCP"],
            self.ports.all as usize,
        ) {
            self.ports.all = i == 1;
        }
        let title = if self.ports.all {
            "TCP listeners"
        } else {
            "Development servers"
        };
        line(
            ui.painter(),
            left,
            y,
            right - left - 140.,
            title,
            theme::strong(),
            pal.text,
        );
        let y = y + 40.;
        symbol(
            ui.painter(),
            pos2(left + 7., y),
            theme::glyph::SEARCH,
            13.,
            pal.tertiary,
        );
        let field = Rect::from_min_max(pos2(left + 23., y - 13.), pos2(right - 93., y + 13.));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(field).id_salt("port field"));
        let edit = TextEdit::singleline(&mut self.ports.search)
            .id(Id::unique("port search"))
            .frame(egui::Frame::NONE)
            .align(egui::Align2::LEFT_CENTER)
            .min_size(field.size())
            .desired_width(field.width())
            .font(theme::body())
            .text_color(pal.text)
            .hint_text(
                egui::RichText::new("Port, PID, app or folder")
                    .font(theme::body())
                    .color(pal.tertiary),
            );
        let response = child.add(edit);
        if !self.ports.search.is_empty()
            && icon_button(
                ui,
                &pal,
                Id::unique("clear ports"),
                pos2(right - 78., y),
                theme::glyph::CLEAR,
                "Clear search",
            )
            .clicked()
        {
            self.ports.search.clear();
        }
        line_right(ui.painter(), right, y, "Memory", theme::small(), pal.tertiary);
        ui.painter().hline(
            left..=right,
            y + 17.,
            Stroke::new(1., if response.has_focus() { pal.accent } else { pal.line }),
        );
        let mut top = y + 18.;
        let message = |y, text: &str| {
            line(
                ui.painter(),
                left,
                y + 19.,
                right - left,
                text,
                theme::body(),
                pal.secondary,
            );
        };
        if self.failure.is_some() {
            message(top, "Waiting for a new process reading.");
            return;
        }
        let Some((now, apps, ports)) = self
            .data
            .as_ref()
            .and_then(|d| Some((d.at, &d.apps, d.apps.ports.as_ref()?)))
        else {
            message(top, "Reading local TCP ports…");
            return;
        };
        if ports.incomplete {
            message(top, "Windows could not read all TCP listeners.");
            top += 36.;
        }
        let rows: Vec<_> = ports
            .listeners
            .iter()
            .filter(|r| r.matches(&self.ports.search, self.ports.all))
            .collect();
        if rows.is_empty() {
            if !self.ports.search.trim().is_empty() {
                message(top, "No matches in this view.");
            } else if !ports.incomplete {
                message(
                    top,
                    if self.ports.all {
                        "No TCP listeners found."
                    } else {
                        "No known development runtimes are listening."
                    },
                );
            }
            if !self.ports.all
                && text_button(
                    ui,
                    &pal,
                    Id::unique("all ports"),
                    pos2(left, top + 53.),
                    "Show all TCP listeners",
                )
                .clicked()
            {
                self.ports.all = true;
            }
            return;
        }
        let body = Rect::from_min_max(pos2(rect.left(), top), rect.max);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(body).id_salt("ports"));
        child.set_clip_rect(body);
        ScrollArea::vertical()
            .id_salt(("ports scroll", self.ports.all, &self.ports.search))
            .auto_shrink(false)
            .show(&mut child, |ui| {
                let origin = ui.min_rect().min;
                let mut y = origin.y;
                for r in rows {
                    let o = r.owner.as_ref();
                    let key = o.map(|owner| (r.port, owner.key));
                    let open = key.is_some() && self.ports.expanded == key;
                    let folder = o.and_then(|o| o.folder.as_deref());
                    let name = o.map_or("Owner unavailable", |o| o.name.as_str());
                    let ram = o.map(|o| o.ram);
                    let age = o
                        .and_then(|o| o.uptime(now))
                        .map(|secs| format!("Running for {}", format::duration(secs)));
                    let launcher = o.and_then(|o| self.diagnostics.launcher(o.key, apps, now));
                    let status = launcher.as_ref().or(age.as_ref());
                    let height = if status.is_some() && folder.is_some() { 82. } else { 62. };
                    let row = Rect::from_min_max(pos2(left - 8., y + 2.), pos2(right + 8., y + height - 2.));
                    let id = Id::unique(("port", r.port, r.pid, key));
                    let port = format!("Port {}", r.port);
                    let pid = format!("PID {}", r.pid);
                    let mut details = vec![port.clone(), name.to_owned(), pid.clone()];
                    if let Some(folder) = folder {
                        details.push(folder.to_owned());
                    }
                    if let Some(ram) = ram {
                        details.push(format::sum_text(Some(ram)));
                    }
                    details.extend(launcher.iter().chain(age.iter()).cloned());
                    if key.is_some() {
                        let response = ui.interact(row, id, Sense::click());
                        response.widget_info(|| WidgetInfo::selected(Role::Button, true, open, details.join(", ")));
                        if response.clicked() {
                            self.ports.expanded = if open { None } else { key };
                        }
                        if open || response.hovered() {
                            ui.painter()
                                .rect_filled(row, theme::RADIUS, if open { pal.open } else { pal.hover });
                        }
                        focus_ring(ui, &pal, &response, row);
                        response.on_hover_text(details.join("\n"));
                        chevron(ui.painter(), pos2(left + 5., y + 21.), f32::from(open), pal.tertiary);
                    }
                    let x = left + 105.;
                    line(ui.painter(), left + 17., y + 21., 85., &port, theme::strong(), pal.text);
                    line(
                        ui.painter(),
                        x,
                        y + 21.,
                        right - x - 78.,
                        name,
                        theme::strong(),
                        pal.text,
                    );
                    line(
                        ui.painter(),
                        left + 17.,
                        y + 42.,
                        85.,
                        &pid,
                        theme::small(),
                        pal.tertiary,
                    );
                    if let Some(folder) = folder {
                        line(
                            ui.painter(),
                            x,
                            y + 42.,
                            right - x,
                            folder,
                            theme::body(),
                            pal.secondary,
                        );
                    }
                    if let Some(text) = status {
                        line(
                            ui.painter(),
                            x,
                            y + if folder.is_some() { 62. } else { 42. },
                            right - x,
                            text,
                            theme::small(),
                            pal.secondary,
                        );
                    }
                    if ram.is_some() {
                        value(ui.painter(), &pal, right, y + 21., ram, theme::body(), pal.text);
                    }
                    y += height;
                    if open {
                        if launcher.is_some()
                            && let Some(age) = age
                        {
                            line(ui.painter(), x, y + 10., right - x, &age, theme::small(), pal.secondary);
                            y += 24.;
                        }
                        let mut at = left + 17.;
                        for (label, text) in [
                            ("Copy port", r.port.to_string()),
                            ("Copy PID", r.pid.to_string()),
                            ("Copy details", details.join("\n")),
                        ] {
                            let b = text_button(ui, &pal, id.with(label), pos2(at, y + 16.), label);
                            if b.clicked() {
                                ui.ctx().copy_text(text);
                            }
                            at = b.rect.right() + 23.;
                        }
                        if let Some(owner) = o && super::process_control::find(apps, owner.key).is_some() {
                            if at + 78. > right {
                                y += 32.;
                                at = left + 17.;
                            }
                            if text_button(ui, &pal, id.with("end"), pos2(at, y + 16.), "End task…").clicked() {
                                self.task = Some(super::task_dialog::TaskDialog::review(owner.key, apps));
                            }
                        }
                        y += 37.;
                    }
                    ui.painter().hline(left..=right, y, Stroke::new(1., pal.line));
                }
                ui.allocate_space(vec2(rect.width(), y - origin.y + 6.));
            });
    }
}

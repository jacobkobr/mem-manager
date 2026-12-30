//! Inline RAM reconciliation and optional, transient per-process file snapshots.
use super::app::{Action, Data};
use super::theme::{self, Palette};
use super::widgets::{focus_ring, line, line_right, text_button};
use crate::model::format::{Clock, size_text};
use crate::model::snapshot::{ProcessKey, Reading};
use crate::sampler::mappings::Report;
use egui::{Id, Rect, Role, Sense, Ui, WidgetInfo, pos2, vec2};

#[derive(Default)]
pub(super) struct Panel {
    pub open: bool,
    pub reveal: bool,
    scroll_files: bool,
    pending: Option<ProcessKey>,
    files: Option<(ProcessKey, Report, u64)>,
}

impl Panel {
    pub fn clear(&mut self) {
        self.files = None;
        self.scroll_files = false;
    }

    pub fn complete(&mut self, key: ProcessKey, report: Report, at: u64) {
        if self.pending == Some(key) {
            self.pending = None;
            if self.open {
                self.files = Some((key, report, at));
                self.scroll_files = true;
            }
        }
    }

    pub fn draw(
        &mut self,
        ui: &Ui,
        data: &Data,
        pal: &Palette,
        actions: &mut Vec<Action>,
        header: Rect,
        clock: Clock,
    ) -> f32 {
        let left = header.left() + theme::EDGE + 20.;
        let right = header.right() - theme::EDGE;
        let width = right - left;
        let mut y = header.bottom();
        let painter = ui.painter();
        let label = |top: f32, name: &str, amount: &str| {
            let text = line(
                painter,
                left,
                top + 12.,
                width - 83.,
                name,
                theme::body(),
                pal.secondary,
            );
            line_right(painter, right, top + 12., amount, theme::body(), pal.text);
            text
        };
        let rows = data.apps.breakdown(&data.ram);
        if rows.is_empty() {
            line(
                painter,
                left,
                y + 12.,
                width,
                "Counters changed during sampling",
                theme::body(),
                pal.secondary,
            );
            y += 25.;
        }
        let last = rows.len().saturating_sub(1);
        for (i, (name, bytes)) in rows.into_iter().enumerate() {
            let rest = i == last;
            let title = if rest { "Mapped files, shared and other" } else { name };
            let amount = size_text(bytes);
            let text = label(y, title, &amount);
            let row = Rect::from_min_size(pos2(left, y), vec2(width, 24.));
            let r = ui.interact(row, Id::unique(("ram pool", name)), Sense::hover());
            r.widget_info(|| WidgetInfo::labeled(Role::Label, true, format!("{title}, {amount}")));
            if rest {
                r.on_hover_text("Remaining RAM includes active file mappings, shared pages, page tables, driver allocations and any unreadable counters.");
            }
            let track_left = (left + 208.).max(text.right() + 10.);
            let track_right = right - 84.;
            if track_right - track_left >= 45. {
                let track = Rect::from_min_max(pos2(track_left, y + 10.), pos2(track_right, y + 14.));
                painter.rect_filled(track, 2, pal.segment_system);
                let fraction = bytes as f64 / data.apps.unowned.max(1) as f64;
                painter.rect_filled(
                    Rect::from_min_size(track.min, vec2(track.width() * fraction as f32, 4.)),
                    2,
                    pal.accent,
                );
            }
            y += 24.;
        }
        if data.ram.modified.is_none()
            || data.ram.paged_resident.is_none()
            || data.apps.apps.iter().any(|a| a.ram.unknown > 0)
            || data.apps.compressed.unknown > 0
        {
            line(
                painter,
                left,
                y + 11.,
                width,
                "Some counters unavailable - included in remainder",
                theme::small(),
                pal.tertiary,
            );
            y += 23.;
        }
        let mut members = Vec::new();
        for app in &data.apps.apps {
            for m in app.parts.iter().flat_map(|p| &p.members) {
                if let Reading::Bytes(ws) = m.working_set
                    && m.ram.unknown == 0
                    && let Some(diff) = ws.checked_sub(m.ram.bytes)
                    && diff >= 1 << 20
                {
                    members.push((diff, m, app));
                }
            }
        }
        members.sort_unstable_by_key(|(n, m, _)| (std::cmp::Reverse(*n), m.key.pid));
        if members.is_empty() && self.pending.is_none() && self.files.is_none() {
            return y;
        }
        y += 9.;
        painter.hline(left..=right, y, egui::Stroke::new(1., pal.line));
        y += 6.;
        line(
            painter,
            left,
            y + 12.,
            width,
            "Largest shareable working sets",
            theme::strong(),
            pal.text,
        );
        y += 21.;
        line(
            painter,
            left,
            y + 10.,
            width,
            "Pages can overlap. Select a process to inspect files.",
            theme::small(),
            pal.secondary,
        );
        y += 24.;
        let mut clicked = None;
        for (n, m, app) in members.iter().take(5) {
            let key = m.key;
            let row = Rect::from_min_size(pos2(left, y), vec2(width, 27.));
            let process = if app.is_windows { &m.name } else { &app.name };
            let name = format!("{process} - PID {}", key.pid);
            let bytes = size_text(*n);
            let can = key.started != 0 && key.pid > 4 && self.pending.is_none();
            let r = ui.interact(
                row,
                Id::unique(("inspect files", key)),
                if can { Sense::click() } else { Sense::hover() },
            );
            r.widget_info(|| {
                WidgetInfo::labeled(
                    Role::Button,
                    can,
                    format!("Inspect mappings for {name}, {bytes} shareable"),
                )
            });
            if r.hovered() {
                painter.rect_filled(row, 3, pal.hover);
            }
            if r.clicked() && can {
                clicked = Some(key);
            }
            focus_ring(ui, pal, &r, row);
            let amount = size_text(m.ram.bytes);
            let tip = format!(
                "{}\n{name}\n{amount} private + {bytes} shareable\nQuery resident file names once. No file contents are read.",
                m.name
            );
            if can {
                r.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip);
            }
            line(
                painter,
                left,
                y + 13.,
                width - 88.,
                &name,
                theme::body(),
                if can { pal.accent } else { pal.secondary },
            );
            line_right(painter, right, y + 13., &bytes, theme::body(), pal.text);
            y += 27.;
        }
        if let Some(key) = clicked {
            self.files = None;
            self.pending = Some(key);
            actions.push(Action::InspectMappings(key));
        }
        if let Some(key) = self.pending {
            line(
                painter,
                left,
                y + 12.,
                width,
                &format!("Reading file mappings for PID {}...", key.pid),
                theme::body(),
                pal.secondary,
            );
            y += 26.;
        }
        if let Some((key, report, at)) = &self.files {
            y += 6.;
            let top = y;
            let title = format!("PID {} - largest files at {}", key.pid, clock.time(*at));
            line(painter, left, y + 12., width - 60., &title, theme::strong(), pal.text);
            let close = text_button(
                ui,
                pal,
                Id::unique("hide file result"),
                pos2(right - 35., y + 12.),
                "Hide",
            );
            y += 28.;
            match report {
                Err(why) => {
                    line(painter, left, y + 10., width, why, theme::body(), pal.secondary);
                    y += 24.;
                }
                Ok(files) => {
                    if files.partial || files.largest.is_empty() {
                        let info = if files.partial {
                            "Partial scan - some mappings could not be named"
                        } else {
                            "No resident file mappings found"
                        };
                        line(painter, left, y + 10., width, info, theme::small(), pal.secondary);
                        y += 24.;
                    }
                    for (path, size) in &files.largest {
                        let file = path.rsplit('\\').next().unwrap_or(path);
                        let folder = path.rsplit('\\').nth(1).unwrap_or("");
                        let name = if folder.eq_ignore_ascii_case("dxcache") {
                            format!("DXCache / {file}")
                        } else {
                            file.to_owned()
                        };
                        let bytes = size_text(*size);
                        let text = label(y, &name, &bytes);
                        let r = ui.interact(text, Id::unique(("mapping", key, path)), Sense::hover());
                        r.widget_info(|| WidgetInfo::labeled(Role::Label, true, format!("{name}, {bytes} resident")));
                        r.on_hover_text(format!(
                            "{path}\nResident shareable pages at scan time. Multiple views can overlap."
                        ));
                        y += 24.;
                    }
                }
            }
            if std::mem::take(&mut self.scroll_files) {
                ui.scroll_to_rect(Rect::from_min_max(pos2(left, top), pos2(right, y)), None);
            }
            if close.clicked() {
                self.clear();
            }
        }
        y + 6.
    }
}

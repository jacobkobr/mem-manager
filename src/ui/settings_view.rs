//! Settings. Each is one line: what it is, and the choices.

use egui::{Id, Rect, Stroke, Ui, pos2};

use super::app::{Action, App};
use super::theme;
use super::widgets::*;
use crate::model::format;
use crate::model::settings::{EVERY, KEEP_DAYS, LOW, Theme};
use crate::model::snapshot::Reading;

impl App {
    pub(super) fn settings_view(&mut self, ui: &mut Ui, rect: Rect) {
        let pal = self.pal;
        let (left, right) = (rect.left() + theme::EDGE, rect.right() - theme::EDGE);
        let mut y = rect.top() + 18.0;
        let before = self.settings;
        const STEP: f32 = 46.0;

        let label = |y: f32, text: &str| line(ui.painter(), left, y, right - left - 190.0, text, theme::body(), pal.text);
        const THEMES: [Theme; 3] = [Theme::System, Theme::Light, Theme::Dark];
        label(y, "Theme");
        let chosen = THEMES.iter().position(|t| *t == self.settings.theme).unwrap_or(0);
        if let Some(i) = choices(ui, &pal, Id::unique("theme"), right, y, &["Windows", "Light", "Dark"], chosen) {
            self.settings.theme = THEMES[i];
        }

        let set = &mut self.settings;
        type Number<'a> = (&'a str, &'a str, &'a [u32; 3], &'a mut u32, [&'a str; 3]);
        let numbers: [Number; 3] = [
            ("Refresh", "every", &EVERY, &mut set.every, ["1 s", "2 s", "5 s"]),
            ("Warn when free memory is below", "low", &LOW, &mut set.low, ["5%", "10%", "15%"]),
            ("Keep activity for", "keep", &KEEP_DAYS, &mut set.keep_days, ["1 day", "7 days", "30 days"]),
        ];
        for (text, id, values, value, names) in numbers {
            y += STEP;
            label(y, text);
            let chosen = values.iter().position(|v| v == value).unwrap_or(0);
            if let Some(i) = choices(ui, &pal, Id::unique(id), right, y, &names, chosen) {
                *value = values[i];
            }
        }
        if self.settings != before {
            self.actions.push(Action::SaveSettings);
            self.restyle(ui.ctx());
            ui.ctx().request_repaint();
        }

        y += STEP;
        label(y, "Activity is stored on this PC only");
        let question = if self.confirm_clear { "Delete all activity" } else { "Clear activity" };
        let width = ui.painter().layout_no_wrap(question.into(), theme::body(), pal.accent).size().x;
        let r = text_button(ui, &pal, Id::unique("clear activity"), pos2(right - width, y), question);
        if r.clicked() {
            if self.confirm_clear {
                self.actions.push(Action::ClearActivity);
            }
            self.confirm_clear = !self.confirm_clear;
        } else if self.confirm_clear && ui.input(|i| i.pointer.any_click()) {
            self.confirm_clear = false;
        }

        y += 34.0;
        ui.painter().hline(left..=right, y, Stroke::new(1.0, pal.line));
        y += 26.0;
        let text = if self.show_details { "Hide diagnostics" } else { "Show diagnostics" };
        if text_button(ui, &pal, Id::unique("diagnostics"), pos2(left, y), text).clicked() {
            self.show_details = !self.show_details;
        }
        if !self.show_details {
            return;
        }
        let copy = "Copy";
        let width = ui.painter().layout_no_wrap(copy.into(), theme::body(), pal.accent).size().x;
        if text_button(ui, &pal, Id::unique("copy diagnostics"), pos2(right - width, y), copy).clicked() {
            ui.ctx().copy_text(self.diagnostics());
        }
        let Some(d) = &self.data else { return };
        let mut rows = vec![
            ("Last reading took".to_string(), format!("{:.1} ms", d.took)),
            ("Memory promised to programs".into(), format!("{} of {}", format::size_text(d.ram.commit_used), format::size_text(d.ram.commit_limit))),
        ];
        let me = std::process::id();
        let own = d.apps.apps.iter().flat_map(|a| &a.parts).flat_map(|p| &p.members).find(|m| m.key.pid == me);
        if let Some(own) = own {
            rows.insert(0, ("Headroom itself uses".into(), format::sum_text(Some(own.ram))));
        }
        for a in &d.adapters {
            let used = match a.dedicated_used {
                Reading::Bytes(b) => format::size_text(b),
                Reading::Unknown => "Unknown".into(),
            };
            rows.push((a.name.clone(), format!("{used} of {}", format::size_text(a.dedicated_capacity))));
        }
        y += 30.0;
        for (name, value) in rows {
            let end = line_right(ui.painter(), right, y, &value, theme::small(), pal.secondary);
            line(ui.painter(), left, y, end.left() - left - 10.0, &name, theme::small(), pal.tertiary);
            y += 24.0;
        }
        for problem in &d.problems {
            line(ui.painter(), left, y, right - left, problem, theme::small(), pal.low);
            y += 24.0;
        }
    }
}

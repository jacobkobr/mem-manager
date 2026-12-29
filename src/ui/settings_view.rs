//! Settings. Each is one line: what it is, and the choices.

use egui::{Align2, Event, Id, Key, Modifiers, Rect, Role, ScrollArea, Sense, Stroke, StrokeKind, Ui, WidgetInfo, pos2, vec2};

use super::app::{Action, App};
use super::theme;
use super::widgets::*;
use crate::model::format;
use crate::model::settings::{EVERY, KEEP_DAYS, LOW, Theme, TrayMode};
use crate::model::shortcut::Shortcut;
use crate::model::snapshot::Reading;

impl App {
    pub(super) fn settings_view(&mut self, ui: &mut Ui, rect: Rect) {
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).id_salt("settings"));
        ScrollArea::vertical().id_salt("settings scroll").auto_shrink(false).show(&mut child, |ui| {
            let origin = ui.min_rect().min;
            let bottom = self.settings_content(ui, Rect::from_min_size(origin, rect.size()));
            ui.allocate_space(vec2(rect.width(), bottom - origin.y));
        });
    }

    /// Returns where it ends.
    fn settings_content(&mut self, ui: &Ui, rect: Rect) -> f32 {
        let pal = self.pal;
        let (left, right) = (rect.left() + theme::EDGE, rect.right() - theme::EDGE);
        let mut y = rect.top() + 18.0;
        let before = self.settings;
        const STEP: f32 = 44.0;

        let label = |y: f32, text: &str| line(ui.painter(), left, y, right - left - 190.0, text, theme::body(), pal.text);
        const THEMES: [Theme; 3] = [Theme::System, Theme::Light, Theme::Dark];
        label(y, "Theme");
        let chosen = THEMES.iter().position(|t| *t == self.settings.theme).unwrap_or(0);
        if let Some(i) = choices(ui, &pal, Id::unique("theme"), right, y, &["Windows", "Light", "Dark"], chosen) {
            self.settings.theme = THEMES[i];
        }

        y += STEP;
        label(y, "Tray icon");
        if right - left < 404.0 {
            y += 34.0;
        }
        let mode = TrayMode::ALL.iter().position(|m| *m == self.settings.tray).unwrap_or(0);
        if let Some(i) = choices(ui, &pal, Id::unique("tray icon"), right, y,
            &["RAM %", "VRAM %", "Higher %", "Free GB", "Icon"], mode)
        {
            self.settings.tray = TrayMode::ALL[i];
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
        let rule = |y: f32| ui.painter().hline(left..=right, y, Stroke::new(1.0, pal.line));
        y += 34.0;
        rule(y);
        y += 34.0;
        label(y, "Open mem-manager with");
        self.shortcut_field(ui, right, y);
        let problem = if self.refused {
            "Use two of Ctrl, Alt and Shift with a letter or digit"
        } else if self.taken && !self.recording && self.settings.shortcut.is_some() {
            "Another program already uses these keys"
        } else {
            ""
        };
        if !problem.is_empty() {
            y += 24.0;
            line(ui.painter(), left, y, right - left, problem, theme::small(), pal.low);
        }
        let mut starts = self.starts;
        for (text, id, value) in [
            ("Button in Task Manager", "button", &mut self.settings.button),
            ("Keep running when closed", "stay", &mut self.settings.stay),
            ("Start with Windows", "starts", &mut starts),
        ] {
            y += STEP;
            label(y, text);
            if let Some(i) = choices(ui, &pal, Id::unique(id), right, y, &["Off", "On"], usize::from(*value)) {
                *value = i == 1;
            }
        }
        y += 34.;
        if text_button(ui, &pal, Id::unique("startup settings"), pos2(left, y), "Manage Windows startup apps").clicked() {
            self.actions.push(Action::StartupSettings);
        }
        if starts != self.starts {
            self.actions.push(Action::StartWithWindows(starts));
        }
        y += 34.0;
        rule(y);
        y -= 10.0;
        if self.settings != before {
            self.actions.push(Action::SaveSettings);
            self.restyle(ui.ctx());
            ui.ctx().request_repaint();
        }

        y += STEP;
        label(y, "Activity and baselines stay on this PC");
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

        y += 38.0;
        let text = if self.show_details { "Hide diagnostics" } else { "Show diagnostics" };
        if text_button(ui, &pal, Id::unique("diagnostics"), pos2(left, y), text).clicked() {
            self.show_details = !self.show_details;
        }
        if !self.show_details {
            return y + 26.0;
        }
        let copy = "Copy";
        let width = ui.painter().layout_no_wrap(copy.into(), theme::body(), pal.accent).size().x;
        if text_button(ui, &pal, Id::unique("copy diagnostics"), pos2(right - width, y), copy).clicked() {
            ui.ctx().copy_text(self.diagnostics());
        }
        let Some(d) = &self.data else { return y + 26.0 };
        let mut rows = vec![
            ("Last reading took".to_string(), format!("{:.1} ms", d.took)),
            ("Memory promised to programs".into(), format!("{} of {}", format::size_text(d.ram.commit_used), format::size_text(d.ram.commit_limit))),
        ];
        let me = std::process::id();
        let own = d.apps.apps.iter().flat_map(|a| &a.parts).flat_map(|p| &p.members).find(|m| m.key.pid == me);
        if let Some(own) = own {
            rows.insert(0, ("mem-manager itself uses".into(), format::sum_text(Some(own.ram))));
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
        y + 8.0
    }

    /// Shows the shortcut. After a click it takes the next keys pressed.
    fn shortcut_field(&mut self, ui: &Ui, right: f32, y: f32) {
        let pal = self.pal;
        let id = Id::unique("shortcut");
        let p = ui.painter();
        if self.recording {
            match ui.input_mut(|i| pressed(&mut i.events)) {
                Some((Key::Escape, _)) => self.stop_recording(),
                Some((Key::Backspace | Key::Delete, _)) => {
                    self.settings.shortcut = None;
                    self.stop_recording();
                }
                Some((key, m)) => {
                    let new = Shortcut::new(m.ctrl, m.alt, m.shift, key.name());
                    match new.filter(|s| s.is_safe()) {
                        Some(new) => {
                            self.settings.shortcut = Some(new);
                            self.stop_recording();
                        }
                        None => self.refused = true,
                    }
                }
                None => {}
            }
        }
        let text = match self.settings.shortcut {
            _ if self.recording => "Press keys".into(),
            Some(s) => s.to_string(),
            None => "None".into(),
        };
        let colour = if self.recording { pal.accent } else { pal.text };
        let width = p.layout_no_wrap(text.clone(), theme::body(), colour).size().x + 24.0;
        let rect = Rect::from_min_max(pos2(right - width.ceil(), y - 14.0), pos2(right, y + 14.0));
        let r = ui.interact(rect, id, Sense::click());
        r.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Open mem-manager with {text}")));
        if r.hovered() {
            p.rect_filled(rect, theme::RADIUS, pal.hover);
        }
        let edge = if self.recording { pal.accent } else { pal.line };
        p.rect_stroke(rect, theme::RADIUS, Stroke::new(1.0, edge), StrokeKind::Inside);
        p.text(rect.center(), Align2::CENTER_CENTER, &text, theme::body(), colour);
        if self.recording {
            line_right(p, rect.left() - 10.0, y, "Backspace for none", theme::small(), pal.tertiary);
        } else {
            focus_ring(ui, &pal, &r, rect);
        }
        if r.clicked() {
            self.recording = !self.recording;
            self.refused = false;
            ui.ctx().request_repaint();
        } else if self.recording && ui.input(|i| i.pointer.any_click() || !i.focused) {
            self.stop_recording();
        }
    }

    fn stop_recording(&mut self) {
        self.recording = false;
        self.refused = false;
    }
}

/// Takes the key presses out of `events`, so that nothing else acts on them.
/// egui turns Ctrl + C, X and V into events of their own.
fn pressed(events: &mut Vec<Event>) -> Option<(Key, Modifiers)> {
    let mut found = None;
    events.retain(|e| {
        match e {
            Event::Key { key, pressed: true, modifiers, .. } => found = Some((*key, *modifiers)),
            Event::Key { .. } | Event::Copy | Event::Cut | Event::Paste(_) | Event::Text(_) => {}
            _ => return true,
        }
        false
    });
    found
}

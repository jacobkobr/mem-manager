//! Keep a stable selection while samples update and reorder the app list.
use super::{
    Action, App,
    process_control::{Outcome, eligible, find},
    theme,
};
use crate::model::{
    format,
    group::{App as Group, Apps, Member},
    snapshot::ProcessKey,
};
use egui::{Id, Modal, RichText, ScrollArea, Ui};
use std::time::{Duration, Instant};

pub(super) enum TaskDialog {
    Pick(Vec<(ProcessKey, String)>),
    Confirm(ProcessKey),
    Waiting(ProcessKey, Instant),
    Force(ProcessKey),
    Error(&'static str),
}

fn executable(m: &Member) -> &str {
    m.identity
        .path
        .as_deref()
        .and_then(|p| p.rsplit('\\').next())
        .unwrap_or(&m.name)
}

impl TaskDialog {
    pub fn review(key: ProcessKey, apps: &Apps) -> Self {
        if apps.windows.as_ref().is_some_and(|pids| !pids.contains(&key.pid)) {
            Self::Force(key)
        } else {
            Self::Confirm(key)
        }
    }

    pub fn for_group(a: &Group, apps: &Apps) -> Self {
        let mut tasks = Vec::new();
        for part in &a.parts {
            for m in &part.members {
                if eligible(a, m) {
                    tasks.push((
                        m.key,
                        format!(
                            "{}   ·   PID {}   ·   {}\n{}",
                            executable(m),
                            m.key.pid,
                            format::sum_text(Some(m.ram)),
                            part.label
                        ),
                    ));
                }
            }
        }
        if a.processes == 1 && tasks.len() == 1 {
            Self::review(tasks[0].0, apps)
        } else {
            Self::Pick(tasks)
        }
    }

    pub fn result(key: ProcessKey, result: Result<Outcome, &'static str>) -> Option<Self> {
        match result {
            Err(why) => Some(Self::Error(why)),
            Ok(Outcome::Terminating) => None,
            Ok(Outcome::Requested) => Some(Self::Waiting(key, Instant::now())),
            Ok(Outcome::NoWindow) => Some(Self::Force(key)),
        }
    }
}

impl App {
    pub(super) fn task_dialog(&mut self, ui: &Ui) {
        let Some(dialog) = self.task.take() else {
            return;
        };
        let Some(data) = self.data.as_ref() else {
            return;
        };
        let mut next = None;
        let mut action = None;
        let mut dismiss = false;
        let pal = self.pal;
        let modal = Modal::new(Id::unique("end task")).show(ui.ctx(), |ui| {
            ui.set_width(290.);
            ui.spacing_mut().button_padding = egui::vec2(12., 6.);
            ui.spacing_mut().item_spacing.y = 8.;
            let heading = |ui: &mut Ui, text: &str| {
                ui.label(RichText::new(text).font(theme::strong()));
            };
            if self.failure.is_some() {
                heading(ui, "Task unavailable");
                ui.label("Wait for a new process reading.");
                dismiss = ui.button("Dismiss").clicked();
                return;
            }
            match &dialog {
                TaskDialog::Error(why) => {
                    heading(ui, "Couldn’t end task");
                    ui.label(*why);
                    dismiss = ui.button("Dismiss").clicked();
                }
                TaskDialog::Pick(tasks) => {
                    heading(ui, "Select a process");
                    ui.label("Choose one process to review before ending it.");
                    ScrollArea::vertical().max_height(208.).show(ui, |ui| {
                        for (key, label) in tasks {
                            let live = find(&data.apps, *key).is_some();
                            if ui
                                .push_id(key, |ui| {
                                    ui.add_enabled(
                                        live,
                                        egui::Button::new(label).wrap().min_size(egui::vec2(266., 42.)),
                                    )
                                })
                                .inner
                                .clicked()
                            {
                                next = Some(TaskDialog::review(*key, &data.apps));
                            }
                        }
                    });
                    dismiss = ui.button("Cancel").clicked();
                }
                TaskDialog::Confirm(key) | TaskDialog::Waiting(key, _) | TaskDialog::Force(key) => {
                    let Some((app, m)) = find(&data.apps, *key) else {
                        if matches!(dialog, TaskDialog::Waiting(..)) {
                            dismiss = true;
                            return;
                        }
                        heading(ui, "Process no longer available");
                        ui.label("The process exited or changed. No action taken.");
                        dismiss = ui.button("Dismiss").clicked();
                        return;
                    };
                    let waiting = matches!(dialog, TaskDialog::Waiting(..));
                    let force = matches!(dialog, TaskDialog::Force(_));
                    heading(
                        ui,
                        if waiting {
                            "Close requested"
                        } else if force {
                            "Force end task?"
                        } else {
                            "End task?"
                        },
                    );
                    ui.label(RichText::new(format!("{}  ·  PID {}", executable(m), key.pid)).font(theme::strong()))
                        .on_hover_text(m.identity.path.as_deref().unwrap_or_default());
                    ui.label(format!("{}  ·  {} RAM", app.name, format::sum_text(Some(m.ram))));
                    if let Some(ports) = &data.apps.ports {
                        let list: Vec<_> = ports
                            .listeners
                            .iter()
                            .filter(|l| l.owner.as_ref().is_some_and(|o| o.key == *key))
                            .take(6)
                            .map(|l| l.port.to_string())
                            .collect();
                        if !list.is_empty() {
                            let suffix = if list.len() > 5 { ", ..." } else { "" };
                            ui.label(format!(
                                "TCP ports   {}{}",
                                list[..list.len().min(5)].join(", "),
                                suffix
                            ));
                        }
                    }
                    if let TaskDialog::Waiting(_, since) = &dialog {
                        ui.label("Check the app for a save prompt. Only force it to quit if it won’t close.");
                        let delay = Duration::from_secs(5).saturating_sub(since.elapsed());
                        if !delay.is_zero() {
                            ui.ctx().request_repaint_after(delay);
                        }
                        ui.horizontal(|ui| {
                            dismiss = ui.button("Dismiss").clicked();
                            if delay.is_zero() && ui.button("Force close…").clicked() {
                                next = Some(TaskDialog::Force(*key));
                            }
                        });
                    } else {
                        if force {
                            let warning = "You may lose unsaved work or interrupt other tasks that depend on this process.";
                            ui.label(RichText::new(warning).color(pal.low));
                        } else {
                            ui.label("Ask the app to close its windows. It may prompt you to save your work.");
                        }
                        ui.horizontal(|ui| {
                            dismiss = ui.button("Cancel").clicked();
                            let label = if force { "Force end task" } else { "Close normally" };
                            let button =
                                egui::Button::new(RichText::new(label).color(egui::Color32::WHITE)).fill(if force {
                                    egui::Color32::from_rgb(172, 46, 42)
                                } else {
                                    egui::Color32::from_rgb(11, 114, 133)
                                });
                            if ui.push_id((key, force), |ui| ui.add(button)).inner.clicked() {
                                action = Some(Action::EndTask { key: *key, force });
                            }
                        });
                    }
                }
            }
        });
        if dismiss || modal.should_close() {
            return;
        }
        if let Some(action) = action {
            self.actions.push(action);
        } else {
            self.task = Some(next.unwrap_or(dialog));
        }
    }
}

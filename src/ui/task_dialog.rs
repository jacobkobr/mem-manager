//! Freeze the candidate list when the menu opens. A refresh can remove targets,
//! but must never add a new process to an existing confirmation.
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
use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

#[derive(Clone, Copy)]
enum Stage {
    Review,
    Pick(bool),
    Confirm,
    Waiting(Instant),
    Force,
    Failed,
}

pub(super) struct TaskDialog {
    keys: Vec<ProcessKey>,
    selected: HashSet<ProcessKey>,
    group: Option<(String, usize)>,
    stage: Stage,
    failure: Option<&'static str>,
}

fn executable(m: &Member) -> &str {
    m.identity
        .path
        .as_deref()
        .and_then(|p| p.rsplit('\\').next())
        .unwrap_or(&m.name)
}

impl TaskDialog {
    fn new(keys: Vec<ProcessKey>) -> Self {
        Self {
            selected: keys.iter().copied().collect(),
            keys,
            group: None,
            stage: Stage::Review,
            failure: None,
        }
    }

    pub fn review(key: ProcessKey) -> Self {
        Self::new(vec![key])
    }

    pub fn for_group(a: &Group) -> Self {
        let keys = a
            .parts
            .iter()
            .flat_map(|p| &p.members)
            .filter(|m| eligible(a, m))
            .map(|m| m.key)
            .collect();
        let mut task = Self::new(keys);
        if a.processes > 1 {
            task.group = Some((a.name.clone(), a.processes - task.keys.len()));
        }
        task
    }

    pub fn results(results: impl Iterator<Item = (ProcessKey, Result<Outcome, &'static str>)>) -> Option<Self> {
        let mut pending = Vec::new();
        let mut requested = false;
        let mut failure = None;
        for (key, result) in results {
            match result {
                Ok(Outcome::Requested) => {
                    requested = true;
                    pending.push(key);
                }
                Ok(Outcome::NoWindow) => pending.push(key),
                Ok(Outcome::Terminating) => {}
                Err(why) => failure = Some(why),
            }
        }
        let mut task = Self::new(pending);
        task.failure = failure;
        task.stage = if requested {
            Stage::Waiting(Instant::now())
        } else if !task.keys.is_empty() {
            Stage::Force
        } else if failure.is_some() {
            Stage::Failed
        } else {
            return None;
        };
        Some(task)
    }

    fn picker(&mut self, ui: &mut Ui, apps: &Apps) -> bool {
        ui.horizontal(|ui| {
            if ui.button("Select all").clicked() {
                self.selected.extend(self.keys.iter().copied());
            }
            if ui.button("Clear all").clicked() {
                self.selected.clear();
            }
        });
        ScrollArea::vertical().max_height(190.).show(ui, |ui| {
            for &key in &self.keys {
                let Some((a, m)) = find(apps, key) else {
                    continue;
                };
                let part = a
                    .parts
                    .iter()
                    .find(|p| p.members.iter().any(|m| m.key == key))
                    .map_or("", |p| p.label.as_str());
                let label = format!(
                    "{}  ·  PID {}  ·  {}\n{}",
                    executable(m),
                    key.pid,
                    format::sum_text(Some(m.ram)),
                    part
                );
                let mut checked = self.selected.contains(&key);
                if ui.push_id(key, |ui| ui.checkbox(&mut checked, label)).inner.changed() {
                    if checked {
                        self.selected.insert(key);
                    } else {
                        self.selected.remove(&key);
                    }
                }
            }
        });
        let mut cancel = false;
        ui.horizontal(|ui| {
            cancel = ui.button("Cancel").clicked();
            let count = self.selected.len();
            if ui
                .add_enabled(count > 0, egui::Button::new(format!("Review ({count})")))
                .clicked()
            {
                self.stage = if matches!(self.stage, Stage::Pick(true)) {
                    Stage::Force
                } else {
                    Stage::Review
                };
            }
        });
        cancel
    }
}

impl App {
    pub(super) fn task_dialog(&mut self, ui: &Ui) {
        let Some(mut dialog) = self.task.take() else {
            return;
        };
        let Some(data) = self.data.as_ref() else {
            return;
        };
        let apps = &data.apps;
        let mut action = None;
        let mut dismiss = false;
        let pal = self.pal;
        dialog.keys.retain(|&key| {
            find(apps, key).is_some_and(|(a, _)| dialog.group.as_ref().is_none_or(|(name, _)| a.name == *name))
        });
        dialog.selected.retain(|k| dialog.keys.contains(k));
        let keys: Vec<_> = dialog
            .keys
            .iter()
            .copied()
            .filter(|k| dialog.selected.contains(k))
            .collect();
        if matches!(dialog.stage, Stage::Review) {
            dialog.stage = if apps
                .windows
                .as_ref()
                .is_some_and(|pids| keys.iter().all(|k| !pids.contains(&k.pid)))
            {
                Stage::Force
            } else {
                Stage::Confirm
            };
        }
        let id = Id::unique(("end task", std::mem::discriminant(&dialog.stage)));
        let modal = Modal::new(id).show(ui.ctx(), |ui| {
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
            if matches!(dialog.stage, Stage::Pick(_)) && !dialog.keys.is_empty() {
                heading(ui, "Choose processes");
                dismiss = dialog.picker(ui, apps);
                return;
            }
            let waiting = matches!(dialog.stage, Stage::Waiting(_));
            let force = matches!(dialog.stage, Stage::Force);
            if keys.is_empty() {
                if let Some(why) = dialog.failure {
                    heading(ui, "Couldn’t end task");
                    ui.label(why);
                } else if waiting {
                    dismiss = true;
                    return;
                } else {
                    heading(ui, "Process no longer available");
                }
                dismiss = ui.button("Dismiss").clicked();
                return;
            }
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
            if let Some(why) = dialog.failure {
                ui.label(RichText::new(why).color(pal.low));
            }
            if let [key] = keys.as_slice() {
                let (app, m) = find(apps, *key).unwrap();
                ui.label(RichText::new(format!("{}  ·  PID {}", executable(m), key.pid)).font(theme::strong()))
                    .on_hover_text(m.identity.path.as_deref().unwrap_or_default());
                ui.label(format!("{}  ·  {} RAM", app.name, format::sum_text(Some(m.ram))));
                if let Some(ports) = &apps.ports {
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
            } else {
                let (app, _) = find(apps, keys[0]).unwrap();
                let count = keys.len();
                let text = if waiting {
                    format!("{count} processes still running")
                } else if count == dialog.keys.len() {
                    format!("{} · {count} processes selected", app.name)
                } else {
                    format!("{} · {count} of {} processes", app.name, dialog.keys.len())
                };
                ui.label(RichText::new(text).font(theme::strong()));
            }
            if let Some((_, excluded)) = &dialog.group
                && *excluded > 0
            {
                ui.label(format!("Excluded {excluded} unavailable or protected."));
            }
            if !waiting && dialog.keys.len() > 1 && ui.button("Choose processes…").clicked() {
                dialog.stage = Stage::Pick(force);
            }
            if let Stage::Waiting(since) = dialog.stage {
                ui.label("Check for save prompts before forcing any remaining processes to quit.");
                let delay = Duration::from_secs(5).saturating_sub(since.elapsed());
                if !delay.is_zero() {
                    ui.ctx().request_repaint_after(delay);
                }
                ui.horizontal(|ui| {
                    dismiss = ui.button("Dismiss").clicked();
                    if delay.is_zero() && ui.button("Force close…").clicked() {
                        dialog.stage = Stage::Force;
                    }
                });
            } else {
                if force {
                    let warning = "You may lose unsaved work or interrupt other tasks that depend on these processes.";
                    ui.label(RichText::new(warning).color(pal.low));
                } else {
                    ui.label("Ask the app to close its windows. You can review anything still running afterward.");
                }
                ui.horizontal(|ui| {
                    dismiss = ui.button("Cancel").clicked();
                    let label = if force { "Force end task" } else { "Close normally" };
                    let button = egui::Button::new(RichText::new(label).color(egui::Color32::WHITE)).fill(if force {
                        egui::Color32::from_rgb(172, 46, 42)
                    } else {
                        egui::Color32::from_rgb(11, 114, 133)
                    });
                    if ui.push_id((&keys, force), |ui| ui.add(button)).inner.clicked() {
                        action = Some(Action::EndTask { keys, force });
                    }
                });
            }
        });
        if dismiss || modal.should_close() {
            return;
        }
        if let Some(action) = action {
            self.actions.push(action);
        } else {
            self.task = Some(dialog);
        }
    }
}

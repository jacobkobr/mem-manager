//! How the interface behaves, driven without a window.

use egui::{Event, Key, Modifiers, PointerButton, Pos2, Rect, pos2, vec2};
use mem_manager::model::activity::Activity;
use mem_manager::model::format::Clock;
use mem_manager::model::group::group;
use mem_manager::model::recording;
use mem_manager::model::settings::Settings;
use mem_manager::model::snapshot::{Reading, Snapshot};
use mem_manager::ui::{Action, App, Data, Env, View, theme};

struct Test {
    ctx: egui::Context,
    app: App,
    time: f64,
    /// Every text drawn in the last frame, with where it is.
    texts: Vec<(String, Rect)>,
    /// How long the interface is content to wait before it draws again.
    wait: std::time::Duration,
}

impl Test {
    fn new() -> Self {
        let ctx = egui::Context::default();
        ctx.set_fonts(theme::fonts().unwrap());
        let env = Env { clock: Clock { offset: 0, hour24: true }, dark: false, motion: false };
        let mut app = App::new(env, Settings::default(), Activity::default());
        app.restyle(&ctx);
        Self { ctx, app, time: 0.0, texts: vec![], wait: Default::default() }
    }

    fn frame(&mut self, events: Vec<Event>) {
        self.time += 0.1;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(460.0, 900.0))),
            time: Some(self.time),
            focused: true,
            events,
            ..Default::default()
        };
        let app = &mut self.app;
        let mut out = self.ctx.run_ui(input, |ui| app.ui(ui));
        out.textures_delta.clear();
        self.wait = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        self.texts.clear();
        for s in &out.shapes {
            if let egui::Shape::Text(t) = &s.shape {
                let rect = t.galley.rect.translate(t.pos.to_vec2());
                if s.clip_rect.intersects(rect) {
                    self.texts.push((t.galley.job.text.to_string(), rect));
                }
            }
        }
    }

    fn receive(&mut self, snap: &Snapshot, at: u64) {
        self.app.receive(Data {
            at,
            ram: snap.ram,
            adapters: snap.adapters.clone(),
            apps: group(snap),
            problems: vec![],
            took: 1.0,
        });
        self.frame(vec![]);
        self.frame(vec![]);
    }

    fn find(&self, text: &str) -> Option<Rect> {
        self.texts.iter().find(|t| t.0 == text).map(|t| t.1)
    }

    fn click(&mut self, text: &str) {
        let at = self.find(text).unwrap_or_else(|| panic!("{text} is not on screen")).center();
        self.frame(vec![Event::PointerMoved(at)]);
        for pressed in [true, false] {
            let button = PointerButton::Primary;
            self.frame(vec![Event::PointerButton { pos: at, button, pressed, modifiers: Modifiers::NONE }]);
        }
        self.frame(vec![]);
    }

    fn key(&mut self, key: Key, modifiers: Modifiers) {
        for pressed in [true, false] {
            self.frame(vec![Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }]);
        }
        self.frame(vec![]);
    }

    fn above(&self, upper: &str, lower: &str) -> bool {
        self.find(upper).unwrap().top() < self.find(lower).unwrap().top()
    }
}

fn desktop() -> Snapshot {
    recording::read(include_str!("recordings/desktop.tsv")).unwrap()
}

fn scale(snap: &mut Snapshot, name: &str, percent: u64) {
    for p in snap.processes.iter_mut().filter(|p| p.name == name) {
        if let Reading::Bytes(b) = &mut p.private_ws {
            *b = *b * percent / 100;
        }
    }
}

#[test]
fn rows_only_move_for_a_real_difference_and_never_under_the_pointer() {
    let mut t = Test::new();
    let snap = desktop();
    t.receive(&snap, 1000);
    assert!(t.above("Discord", "Steam"));

    // Steam ends up slightly larger than Discord: not worth a jump.
    let ram = |s: &Snapshot, name: &str| group(s).apps.iter().find(|a| a.name == name).unwrap().ram.bytes;
    let mut close = snap.clone();
    let percent = ram(&snap, "Discord") * 104 / ram(&snap, "Steam");
    scale(&mut close, "steamwebhelper.exe", percent);
    scale(&mut close, "steam.exe", percent);
    assert!(ram(&close, "Steam") > ram(&close, "Discord"));
    t.receive(&close, 1001);
    assert!(t.above("Discord", "Steam"), "a near tie must not reorder");

    // Clearly larger, but the user is pointing at the list.
    let mut far = snap.clone();
    scale(&mut far, "steamwebhelper.exe", 300);
    t.frame(vec![Event::PointerMoved(pos2(200.0, 400.0))]);
    t.receive(&far, 1002);
    assert!(t.above("Discord", "Steam"), "rows must hold still under the pointer");

    t.frame(vec![Event::PointerGone]);
    t.receive(&far, 1003);
    assert!(t.above("Steam", "Discord"));
}

#[test]
fn sorting_searching_and_opening_with_the_mouse() {
    let mut t = Test::new();
    t.receive(&desktop(), 1000);
    t.click("GPU memory");
    assert!(t.above("Blender", "Google Chrome"), "Blender uses more GPU memory");
    assert!(t.find("Tabs").is_none());
    t.click("Google Chrome");
    assert!(t.find("Tabs").is_some() && t.find("Extensions").is_some());
    t.click("Google Chrome");
    assert!(t.find("Tabs").is_none());

    t.key(Key::F, Modifiers::CTRL);
    t.frame(vec![Event::Text("windows audio".into())]);
    t.frame(vec![]);
    assert!(t.find("Google Chrome").is_none());
    assert!(t.find("Windows").is_some() && t.find("Windows Audio").is_some(), "says which part matched");
    t.key(Key::Escape, Modifiers::NONE);
    assert!(t.find("Google Chrome").is_some(), "Escape clears the search");
}

#[test]
fn everything_in_the_list_works_from_the_keyboard() {
    let mut t = Test::new();
    t.receive(&desktop(), 1000);
    t.key(Key::ArrowDown, Modifiers::NONE);
    t.key(Key::ArrowDown, Modifiers::NONE);
    t.key(Key::ArrowRight, Modifiers::NONE);
    assert!(t.find("Tabs").is_some(), "the second app is Chrome, and right opens it");
    t.key(Key::ArrowLeft, Modifiers::NONE);
    assert!(t.find("Tabs").is_none());
    t.key(Key::Enter, Modifiers::NONE);
    assert!(t.find("Tabs").is_some());
}

#[test]
fn unknown_and_missing_values_are_said_in_words() {
    let mut t = Test::new();
    t.frame(vec![]);
    let mut snap = desktop();
    snap.adapters[0].dedicated_used = Reading::Unknown;
    t.receive(&snap, 1000);
    assert!(t.find("Not available").is_some());

    snap.adapters.clear();
    snap.gpu.clear();
    t.receive(&snap, 1001);
    assert!(!t.texts.iter().any(|x| x.0.contains("GPU")), "no GPU, no GPU column");

    let mut t = Test::new();
    t.app.failure = Some("reason".into());
    t.frame(vec![]);
    assert!(t.find("reason").is_some());
}

#[test]
fn deleting_activity_takes_two_clicks() {
    let mut t = Test::new();
    t.receive(&desktop(), 1000);
    t.app.view = View::Settings;
    t.frame(vec![]);
    t.click("Clear activity");
    assert!(t.app.actions.is_empty());
    t.click("Theme");
    assert!(t.find("Clear activity").is_some(), "clicking elsewhere cancels");
    t.click("Clear activity");
    t.click("Delete all activity");
    assert_eq!(t.app.actions, [Action::ClearActivity]);
}

#[test]
fn a_still_window_does_not_keep_drawing() {
    let mut t = Test::new();
    t.receive(&desktop(), 1000);
    t.app.env.motion = true;
    let mut busy = Vec::new();
    for view in [View::Now, View::Activity, View::Ports, View::Settings] {
        t.app.view = view;
        for y in (5..900).step_by(19) {
            for x in [12.0, 60.0, 130.0, 230.0, 330.0, 400.0, 448.0] {
                t.frame(vec![Event::PointerMoved(pos2(x, y as f32))]);
                // Three seconds: longer than any animation or tooltip delay.
                (0..30).for_each(|_| t.frame(vec![]));
                if t.wait < std::time::Duration::from_millis(500) {
                    busy.push((view, x, y, t.wait));
                }
            }
        }
    }
    assert!(busy.is_empty(), "{} places, such as {:?}", busy.len(), &busy[..busy.len().min(12)]);
}

#[test]
fn extensions_show_names_once_known_and_say_how_until_then() {
    let mut t = Test::new();
    t.receive(&desktop(), 1000);
    t.click("Google Chrome");
    t.click("Extensions");
    let hint = "For names, press Shift+Esc in Chrome and pick All tasks";
    assert!(t.find("Unnamed extension").is_some() && t.find(hint).is_some());

    let mut data = (**t.app.data.as_ref().unwrap()).clone();
    let chrome = data.apps.apps.iter_mut().find(|a| a.is_chrome()).unwrap();
    for (i, m) in chrome.parts.iter_mut().filter(|p| p.label == "Extensions").flat_map(|p| &mut p.members).enumerate() {
        m.name = format!("Extension number {i}");
    }
    t.app.receive(data);
    t.frame(vec![]);
    assert!(t.find("Extension number 0").is_some());
    assert!(t.find("Unnamed extension").is_none() && t.find(hint).is_none());
}

#[test]
fn a_new_shortcut_is_recorded_from_the_keyboard() {
    let mut t = Test::new();
    t.receive(&desktop(), 1000);
    t.app.view = View::Settings;
    t.frame(vec![]);
    let both = Modifiers { ctrl: true, command: true, shift: true, ..Modifiers::NONE };

    t.click("Ctrl + Alt + H");
    assert!(t.app.recording && t.find("Press keys").is_some());
    // Ctrl + F normally opens the search. Here it is only refused.
    t.key(Key::F, Modifiers::CTRL);
    assert!(t.app.recording && t.app.view == View::Settings);
    assert!(t.find("Use two of Ctrl, Alt and Shift with a letter or digit").is_some());
    t.key(Key::M, both);
    assert!(!t.app.recording);
    assert_eq!(t.app.settings.shortcut.unwrap().to_string(), "Ctrl + Shift + M");
    assert_eq!(t.app.actions, [Action::SaveSettings]);

    t.click("Ctrl + Shift + M");
    t.key(Key::Escape, Modifiers::NONE);
    assert!(!t.app.recording && t.app.view == View::Settings, "Escape only stops recording");
    t.click("Ctrl + Shift + M");
    t.click("Theme");
    assert!(!t.app.recording, "clicking elsewhere stops it too");
    t.click("Ctrl + Shift + M");
    t.key(Key::Backspace, Modifiers::NONE);
    assert_eq!(t.app.settings.shortcut, None);
    assert!(t.find("None").is_some());
}

#[test]
fn ports_filter_and_expand_the_listening_process() {
    use mem_manager::model::group::Sum;
    use mem_manager::model::ports::{Listener, Owner, Ports};
    use mem_manager::model::snapshot::ProcessKey;

    let mut t = Test::new();
    t.receive(&desktop(), 18_000);
    let mut data = (**t.app.data.as_ref().unwrap()).clone();
    let owner = Owner {
        key: ProcessKey { pid: 429, started: (11_644_473_600 + 3_600) * 10_000_000 },
        name: "python.exe".into(),
        ram: Sum { bytes: 284 << 20, unknown: 0 },
        development: true,
        folder: Some("api-server".into()),
    };
    data.apps.ports = Some(Ports {
        listeners: vec![
            Listener { port: 80, pid: 4, owner: None },
            Listener { port: 8000, pid: 429, owner: Some(owner) },
        ],
        incomplete: false,
    });
    t.app.receive(data);
    t.key(Key::Num3, Modifiers::CTRL);
    assert_eq!(t.app.view, View::Ports);
    for s in ["Port 8000", "PID 429", "api-server", "python.exe", "Running for 4 h", "284"] {
        assert!(t.find(s).is_some(), "missing {s}");
    }
    assert!(t.find("Port 80").is_none());
    t.click("Port 8000");
    assert!(t.find("Copy PID").is_some());
    assert!(t.find("End task…").is_none());
    t.click("All TCP");
    assert!(t.find("Port 80").is_some());
    t.key(Key::F, Modifiers::CTRL);
    t.frame(vec![Event::Text("api".into())]);
    assert!(t.find("Port 80").is_none());
    assert!(t.find("Port 8000").is_some());
}

#[test]
fn choosing_a_tray_metric_saves_it() {
    use mem_manager::model::settings::TrayMode;
    let mut t = Test::new();
    t.app.view = View::Settings;
    t.frame(vec![]);
    t.frame(vec![]);
    t.click("VRAM %");
    assert_eq!(t.app.settings.tray, TrayMode::Gpu);
    assert_eq!(t.app.actions, [Action::SaveSettings]);
}

#[test]
fn end_task_requires_confirmation_and_tracks_the_original_process() {
    let mut t = Test::new();
    let mut snap = desktop();
    snap.processes.retain(|p| p.name == "Discord.exe");
    snap.processes.truncate(1);
    let key = snap.processes[0].key;
    t.receive(&snap, 100);
    t.click("Discord");
    t.click("End task…");
    t.click("Cancel");
    assert!(t.app.actions.is_empty());
    t.click("End task…");
    snap.processes[0].key.started += 1;
    t.receive(&snap, 101);
    t.click("Dismiss");
    assert!(t.app.actions.is_empty());
    snap.processes[0].key = key;
    t.receive(&snap, 102);
    t.click("End task…");
    t.click("Close normally");
    assert_eq!(t.app.actions, [Action::EndTask { keys: vec![key], force: false }]);
}

#[test]
fn a_port_targets_only_its_verified_owner_after_a_force_warning() {
    use mem_manager::model::ports::{Listener, Owner, Ports};
    let mut t = Test::new();
    let snap = desktop();
    let key = snap.processes.iter().find(|p| p.name == "Discord.exe").unwrap().key;
    t.receive(&snap, 100);
    let mut data = (**t.app.data.as_ref().unwrap()).clone();
    data.apps.windows = Some(Default::default());
    let owner = Owner {
        key, name: "Discord.exe".into(), ram: Default::default(), development: true, folder: None,
    };
    data.apps.ports = Some(Ports {
        listeners: vec![Listener { port: 3000, pid: key.pid, owner: Some(owner) }],
        incomplete: false,
    });
    t.app.receive(data);
    t.key(Key::Num3, Modifiers::CTRL);
    t.click("Port 3000");
    t.click("End task…");
    assert!(t.find("Force end task?").is_some());
    assert!(t.app.actions.is_empty());
    t.click("Force end task");
    assert_eq!(t.app.actions, [Action::EndTask { keys: vec![key], force: true }]);
}

#[test]
fn grouped_apps_default_to_all_original_processes() {
    let mut t = Test::new();
    let mut snap = desktop();
    t.receive(&snap, 100);
    t.click("Discord");
    t.click("End task…");
    let apps = group(&snap);
    let discord = apps.apps.iter().find(|a| a.name == "Discord").unwrap();
    let mut expected: Vec<_> = discord.parts.iter().flat_map(|p| &p.members).map(|m| m.key).collect();
    assert!(expected.len() > 1);
    let mut new = snap.processes.iter().find(|p| p.key == expected[0]).unwrap().clone();
    new.key.pid = 900001;
    snap.processes.push(new);
    t.receive(&snap, 101);
    t.click("Close normally");
    let [Action::EndTask { keys, force: false }] = t.app.actions.as_mut_slice() else { panic!() };
    expected.sort_by_key(|k| k.pid);
    keys.sort_by_key(|k| k.pid);
    assert_eq!(*keys, expected);
}

#[test]
fn grouped_apps_allow_selecting_one_process() {
    let mut t = Test::new();
    t.receive(&desktop(), 100);
    t.click("Discord");
    t.click("End task…");
    t.click("Choose processes…");
    t.frame(vec![]);
    t.frame(vec![]);
    t.click("Clear all");
    assert!(t.find("Review (0)").is_some());
    let label = t.texts.iter().find(|(s, _)| s.contains("PID ")).unwrap().0.clone();
    t.click(&label);
    t.click("Review (1)");
    t.frame(vec![]);
    t.frame(vec![]);
    assert!(t.app.actions.is_empty());
    t.click("Close normally");
    let [Action::EndTask { keys, force: false }] = t.app.actions.as_slice() else { panic!() };
    assert_eq!(keys.len(), 1);
    assert!(label.contains(&format!("PID {}", keys[0].pid)));
}

#[test]
fn a_background_group_can_be_narrowed_before_force_confirmation() {
    let mut t = Test::new();
    t.receive(&desktop(), 100);
    let mut data = (**t.app.data.as_ref().unwrap()).clone();
    data.apps.windows = Some(Default::default());
    t.app.receive(data);
    t.click("Discord");
    t.click("End task…");
    t.click("Choose processes…");
    t.frame(vec![]);
    t.frame(vec![]);
    t.click("Clear all");
    let labels: Vec<_> = t.texts.iter().filter(|(s, _)| s.contains("PID ")).take(2).map(|(s, _)| s.clone()).collect();
    for label in &labels {
        t.click(label);
    }
    t.click("Review (2)");
    t.frame(vec![]);
    t.frame(vec![]);
    assert!(t.app.actions.is_empty());
    t.click("Force end task");
    let [Action::EndTask { keys, force: true }] = t.app.actions.as_slice() else { panic!() };
    assert_eq!(keys.len(), 2);
    for key in keys {
        assert!(labels.iter().any(|label| label.contains(&format!("PID {}", key.pid))));
    }
}

#[test]
fn ram_details_open_from_meter_and_collapse() {
    let mut t = Test::new();
    let mut s = desktop();
    s.ram.paged_resident = Some(800 << 20);
    s.ram.modified = Some(125 << 20);
    t.receive(&s, 100);
    t.click("GB RAM available");
    for _ in 0..8 { t.frame(vec![]); }
    assert!(t.find("Nonpaged pool").is_some());
    assert!(t.find("Paged pool in RAM").is_some());
    assert!(t.find("Modified pages").is_some());
    assert!(t.app.actions.is_empty());
    t.click("Shared and system memory");
    assert!(t.find("Modified pages").is_none());
    t.click("Shared and system memory");
    for _ in 0..8 { t.frame(vec![]); }
    assert!(t.find("Modified pages").is_some());
    let name = t.texts.iter().find(|(name,_)|name.contains(" - PID ")).unwrap().0.clone();
    t.click(&name);
    assert!(matches!(t.app.actions.as_slice(),[Action::InspectMappings(_)]));
}

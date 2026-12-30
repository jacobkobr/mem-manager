//! Draws the interface from a recording into image files, using the same renderer
//! as the window. No window opens.
//!
//! `cargo run --release --example shots -- FOLDER [part of a name]`

use std::path::Path;

use egui::{Event, Key, Modifiers, PointerButton, Pos2, Rect, Vec2, pos2, vec2};
use mem_manager::model::activity::{Activity, Incident, Level, Moment, Resource, User};
use mem_manager::model::format::Clock;
use mem_manager::model::group::group;
use mem_manager::model::recording;
use mem_manager::model::settings::{Settings, Theme};
use mem_manager::model::snapshot::{Reading, Snapshot};
use mem_manager::sampler::icons;
use mem_manager::ui::raster::{Canvas, Raster};
use mem_manager::ui::{App, Data, Env, View, extension_icon, theme};

/// Shortly after the recording was made.
const NOW: u64 = 1_798_528_114;
const MB: u64 = 1 << 20;

struct Stage {
    ctx: egui::Context,
    app: App,
    raster: Raster,
    size: Vec2,
    scale: f32,
    time: f64,
    pixels: Vec<u32>,
}

impl Stage {
    fn new(size: Vec2, scale: f32, dark: bool) -> Self {
        let ctx = egui::Context::default();
        ctx.set_fonts(theme::fonts().expect("Windows fonts"));
        let env = Env { clock: Clock { offset: 0, hour24: true }, dark, motion: true };
        let mut app = App::new(env, Settings { theme: Theme::System, ..Settings::default() }, Activity::default());
        app.restyle(&ctx);
        Self { ctx, app, raster: Raster::default(), size, scale, time: 0.0, pixels: Vec::new() }
    }

    fn frame(&mut self, events: Vec<Event>) {
        self.time += 0.05;
        let mut input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.time),
            focused: true,
            events,
            ..Default::default()
        };
        input.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(self.scale);
        let app = &mut self.app;
        let mut out = self.ctx.run_ui(input, |ui| app.ui(ui));
        self.raster.update(&mut out.textures_delta);
        let shapes = self.ctx.tessellate(out.shapes, out.pixels_per_point);
        let (width, height) = self.pixel_size();
        self.pixels.resize(width * height, 0);
        let mut canvas = Canvas { width, height, pixels: &mut self.pixels };
        self.raster.draw(&mut canvas, self.app.pal.background, out.pixels_per_point, &shapes);
        self.raster.free(&mut out.textures_delta);
    }

    fn pixel_size(&self) -> (usize, usize) {
        ((self.size.x * self.scale).round() as usize, (self.size.y * self.scale).round() as usize)
    }

    fn settle(&mut self) {
        (0..12).for_each(|_| self.frame(vec![]));
    }

    fn point(&mut self, x: f32, y: f32) {
        self.frame(vec![Event::PointerMoved(pos2(x, y))]);
        self.settle();
    }

    fn click(&mut self, x: f32, y: f32) {
        let at = pos2(x, y);
        for pressed in [true, false] {
            let press = Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            self.frame(vec![Event::PointerMoved(at), press]);
        }
        self.settle();
    }

    fn right_click(&mut self, x: f32, y: f32) {
        let at = pos2(x, y);
        for pressed in [true, false] {
            let press = Event::PointerButton { pos: at, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
            self.frame(vec![Event::PointerMoved(at), press]);
        }
        self.settle();
    }

    fn key(&mut self, key: Key, modifiers: Modifiers) {
        for pressed in [true, false] {
            self.frame(vec![Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }]);
        }
        self.settle();
    }

    fn icons(&mut self) {
        let side = (theme::ICON * self.scale).round() as usize * 2;
        let apps = self.app.data.as_ref().unwrap().apps.apps.clone();
        for a in &apps {
            let icon = a.lead.path.as_ref().and_then(|p| {
                // The recording does not say who the user is. This PC's own user may have
                // the same programs, and so their icons.
                let home = std::env::var("USERPROFILE").unwrap_or_default();
                icons::load(&p.replace(r"C:\Users\User", &home), side)
            });
            self.app.set_icon(&self.ctx, &a.id, icon);
        }
    }

    fn save(&self, folder: &Path, name: &str) {
        let (width, height) = self.pixel_size();
        let file = std::fs::File::create(folder.join(format!("{name}.png"))).unwrap();
        let mut out = png::Encoder::new(std::io::BufWriter::new(file), width as u32, height as u32);
        out.set_color(png::ColorType::Rgb);
        out.set_depth(png::BitDepth::Eight);
        let bytes: Vec<u8> = self.pixels.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
        out.write_header().unwrap().write_image_data(&bytes).unwrap();
    }
}

fn data(snap: &Snapshot, at: u64) -> Data {
    Data {
        at,
        ram: snap.ram,
        adapters: snap.adapters.clone(),
        apps: group(snap),
        problems: vec![],
        took: 7.4,
    }
}

/// Chrome open at its extensions, before and after their names are known.
fn extensions(stage: &mut Stage, known: bool) {
    let mut data = (**stage.app.data.as_ref().unwrap()).clone();
    let chrome = data.apps.apps.iter_mut().find(|a| a.is_chrome()).unwrap();
    let id = chrome.id.clone();
    if known {
        let names = ["ChatGPT", "Volume Master", "An extension with a name that is far too long to fit in here", "SingleFile, uBlock Origin"];
        let parts = chrome.parts.iter_mut().filter(|p| p.label == "Extensions");
        for (m, name) in parts.flat_map(|p| &mut p.members).zip(names) {
            m.name = name.into();
            m.extension = Some(name.into());
            let path = r"C:\Program Files\Google\Chrome\Application\chrome.exe";
            stage.app.set_icon(&stage.ctx, &extension_icon(name), icons::load(path, 28));
        }
    }
    stage.app.receive(data);
    stage.app.show(&id, "Extensions");
    stage.settle();
}

/// Two minutes of warm-up, then ten minutes in which Discord keeps growing.
fn live(stage: &mut Stage, snap: &Snapshot) {
    for tick in 0..=144u64 {
        let step = tick.saturating_sub(24);
        let mut s = snap.clone();
        for p in &mut s.processes {
            if let Reading::Bytes(b) = &mut p.private_ws {
                let wave = ((step + u64::from(p.key.pid)) % 40).abs_diff(20);
                *b = *b / 100 * (92 + wave * 8 / 20);
                if p.name == "Discord.exe" && *b > 200 * MB {
                    *b = *b * (40 + step / 2) / 100;
                    p.commit = Reading::Bytes((280 + step * 3) * MB);
                }
            }
        }
        stage.app.receive(data(&s, NOW - 720 + tick * 5));
    }
}

fn past(app: &mut App, snap: &Snapshot) {
    let ram = snap.ram.total;
    let gpu = snap.adapters[0].dedicated_capacity;
    let user = |name: &str, mb: u64| User { name: name.into(), bytes: mb * MB };
    let mut moments = Vec::new();
    for i in 0..60 * 30u64 {
        // Off for a few hours in the night.
        if (700..1100).contains(&i) {
            continue;
        }
        let playing = (300..520).contains(&i) || (1560..1790).contains(&i);
        let wave = i % 37 * 40 + i * i % 90 * 6;
        let used = if playing { 21_500 } else { 12_200 } + wave;
        let vram = if playing { 6_900 } else { 1_700 } + i * 7 % 60 * 5;
        let mut top_ram = vec![user("Google Chrome", 1100 + wave / 4), user("Windows", 1018), user("Discord", 557), user("Steam", 491), user("Stream Deck", 359)];
        let mut top_gpu = vec![user("Windows", 1100), user("Discord", 533), user("Blender", 351), user("Google Chrome", 189), user("Steam", 165)];
        if playing {
            top_ram.insert(0, user("Counter-Strike 2", 3780));
            top_gpu.insert(0, user("Counter-Strike 2", 4249));
            top_ram.pop();
            top_gpu.pop();
        }
        moments.push(Moment {
            at: NOW - 60 * (60 * 30 - i),
            ram: Level { used: used * MB, total: ram },
            gpu: Some(Level { used: vram * MB, total: gpu }),
            top_ram,
            top_gpu,
        });
    }
    app.activity = Activity::default();
    app.activity.moments = moments;
    let low = |resource, start: u64, minutes, least: u64, total| Incident {
        resource,
        start: NOW - start * 60,
        end: Some(NOW - (start - minutes) * 60),
        least_free: least * MB,
        total,
        top: vec![user("Counter-Strike 2", 4249), user("Windows", 1100), user("Discord", 533), user("Blender", 351)],
    };
    app.activity.incidents =
        vec![low(Resource::Ram, 1460, 4, 2400, ram), low(Resource::Gpu, 1400, 31, 410, gpu), low(Resource::Gpu, 120, 12, 655, gpu)];
}

fn main() {
    let mut args = std::env::args().skip(1);
    let folder = args.next().expect("a folder for the images");
    let folder = Path::new(&folder);
    std::fs::create_dir_all(folder).unwrap();
    let only = args.next().unwrap_or_default();
    let snap = recording::read(include_str!("../tests/recordings/desktop.tsv")).unwrap();
    let normal = vec2(460.0, 680.0);

    /// Name, size, scale, dark, and what to do before the picture.
    type Shot = (&'static str, Vec2, f32, bool, Box<dyn Fn(&mut Stage) + Sync>);
    let shots: Vec<Shot> = vec![
        ("memory-details", normal, 1.0, true, Box::new(|s| {
            let mut d = (**s.app.data.as_ref().unwrap()).clone();
            d.ram.modified = Some(90 * MB);
            d.ram.paged_resident = Some(754 * MB);
            s.app.receive(d);
            s.settle();
            s.click(50., 61.);
            s.point(7., 210.);
        })),
        ("memory-small", vec2(360., 520.), 1.0, false, Box::new(|s| {
            s.click(50., 61.);
            s.point(7., 210.);
        })),
        ("now-light", normal, 1.0, false, Box::new(|_| {})),
        ("ports", normal, 1.0, false, Box::new(|s| {
            use mem_manager::model::group::Sum;
            use mem_manager::model::ports::{Listener, Owner, Ports};
            use mem_manager::model::snapshot::ProcessKey;
            let mut data = (**s.app.data.as_ref().unwrap()).clone();
            let server = |port, pid, name: &str, folder: &str, mb: u64, age| Listener {
                port, pid, owner: Some(Owner {
                    key: ProcessKey { pid, started: (NOW + 11_644_473_600 - age) * 10_000_000 },
                    name: name.into(), folder: Some(folder.into()), development: true,
                    ram: Sum { bytes: mb * MB, unknown: 0 },
                }),
            };
            data.apps.ports = Some(Ports {
                listeners: vec![
                    server(3000, 16840, "node.exe", "portfolio", 412, 8500u64),
                    server(5173, 7432, "node.exe", "dashboard", 196, 1280),
                    server(8000, 29304, "python.exe", "api-server", 284, 14400),
                ],
                incomplete: false,
            });
            s.app.receive(data);
            s.app.view = View::Ports;
            s.settle();
            s.click(190., 228.);
        })),
        ("growth", normal, 1.0, false, Box::new(|s| {
            let id = s.app.diagnostics.reports.keys().next().expect("growing process").clone();
            s.app.show(&id, "");
        })),
        ("now-dark", normal, 1.5, true, Box::new(|_| {})),
        ("now-wide", vec2(820.0, 560.0), 1.0, true, Box::new(|_| {})),
        ("now-narrow", vec2(380.0, 460.0), 1.5, false, Box::new(|_| {})),
        ("open-light", normal, 1.5, false, Box::new(|s| {
            s.click(200.0, 260.0);
            s.point(330.0, 330.0);
        })),
        ("extensions-hint", vec2(460.0, 760.0), 1.0, true, Box::new(|s| extensions(s, false))),
        ("extensions", vec2(460.0, 760.0), 1.5, false, Box::new(|s| extensions(s, true))),
        ("open-dark", vec2(460.0, 760.0), 1.0, true, Box::new(|s| {
            s.click(200.0, 298.0);
        })),
        ("segment", normal, 1.5, true, Box::new(|s| {
            s.point(200.0, 170.0);
            for _ in 0..12 {
                s.frame(vec![]);
            }
        })),
        ("menu", normal, 1.0, false, Box::new(|s| s.right_click(150.0, 298.0))),
        ("search", normal, 1.0, true, Box::new(|s| {
            s.key(Key::F, Modifiers::CTRL);
            s.frame(vec![Event::Text("audio".into())]);
            s.settle();
        })),
        ("nothing-found", normal, 1.0, false, Box::new(|s| {
            s.key(Key::F, Modifiers::CTRL);
            s.frame(vec![Event::Text("zzz".into())]);
            s.settle();
        })),
        ("keyboard", normal, 1.0, true, Box::new(|s| {
            for _ in 0..3 {
                s.key(Key::ArrowDown, Modifiers::NONE);
            }
            s.key(Key::ArrowRight, Modifiers::NONE);
        })),
        ("windows", normal, 1.0, false, Box::new(|s| {
            s.key(Key::ArrowDown, Modifiers::NONE);
            s.key(Key::End, Modifiers::NONE);
            s.key(Key::ArrowRight, Modifiers::NONE);
            s.point(230.0, 500.0);
            for _ in 0..6 {
                s.frame(vec![Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: vec2(0.0, -120.0),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Wheel,
                    modifiers: Modifiers::NONE,
                }]);
            }
            s.settle();
        })),
        ("low", normal, 1.5, false, Box::new(|s| {
            let mut d = (**s.app.data.as_ref().unwrap()).clone();
            d.adapters[0].dedicated_used = Reading::Bytes(d.adapters[0].dedicated_capacity - 400 * MB);
            for i in 1..5 {
                d.at = NOW + i;
                s.app.receive(d.clone());
            }
        })),
        ("no-gpu-reading", normal, 1.0, true, Box::new(|s| {
            let mut d = (**s.app.data.as_ref().unwrap()).clone();
            d.adapters[0].dedicated_used = Reading::Unknown;
            s.app.receive(d);
        })),
        ("activity-light", normal, 1.0, false, Box::new(|s| {
            s.app.view = View::Activity;
            s.settle();
            s.click(385.0, 62.0);
            s.point(350.0, 140.0);
        })),
        ("activity-dark", vec2(460.0, 820.0), 1.5, true, Box::new(|s| {
            s.app.view = View::Activity;
            s.settle();
            s.click(385.0, 62.0);
            s.click(200.0, 555.0);
        })),
        ("settings", normal, 1.5, false, Box::new(|s| {
            s.app.view = View::Settings;
            s.settle();
            s.app.recording = true;
        })),
        ("settings-dark", vec2(460.0, 760.0), 1.0, true, Box::new(|s| {
            s.app.view = View::Settings;
            s.app.taken = true;
        })),
    ];
    std::thread::scope(|scope| {
        for (name, size, scale, dark, act) in shots.iter().filter(|s| s.0.contains(&only)) {
            let snap = &snap;
            scope.spawn(move || {
                let mut stage = Stage::new(*size, *scale, *dark);
                live(&mut stage, snap);
                past(&mut stage.app, snap);
                stage.icons();
                stage.settle();
                act(&mut stage);
                stage.settle();
                stage.save(folder, name);
            });
        }
        if "loading".contains(&only) {
            scope.spawn(|| {
                let mut stage = Stage::new(normal, 1.0, true);
                stage.settle();
                stage.save(folder, "loading");
            });
        }
        if "failed".contains(&only) {
            scope.spawn(|| {
                let mut stage = Stage::new(normal, 1.0, false);
                stage.app.failure = Some("The operation could not be completed (0xC0000001)".into());
                stage.settle();
                stage.save(folder, "failed");
            });
        }
    });
}

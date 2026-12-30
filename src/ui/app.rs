//! What the window shows, and the parts that stay put in every view.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use egui::{
    Align2, Color32, ColorImage, CornerRadius, Id, Key, Modifiers, Pos2, Rect, Role, Sense, Stroke, StrokeKind,
    TextureHandle, TextureOptions, Ui, Vec2, WidgetInfo, pos2, vec2,
};

use super::theme::{self, Palette, glyph};
use super::widgets::*;
use crate::model::activity::{Activity, Level, Levels, Resource};
use crate::model::format::{self, Clock};
use crate::model::group::{App as AppUse, Apps};
use crate::model::history::History;
use crate::model::settings::{Settings, Theme};
use crate::model::snapshot::{Adapter, AdapterId, Ram, Reading};
use crate::sampler::icons::Icon;

/// One reading, ready to show.
#[derive(Clone)]
pub struct Data {
    /// Unix time in seconds.
    pub at: u64,
    pub ram: Ram,
    pub adapters: Vec<Adapter>,
    pub apps: Apps,
    pub problems: Vec<String>,
    /// How long the reading took, in milliseconds.
    pub took: f32,
}

/// Facts about the PC that the views need.
#[derive(Clone, Copy)]
pub struct Env {
    pub clock: Clock,
    pub dark: bool,
    /// False if animations are turned off in Windows.
    pub motion: bool,
}

/// Things only the host can do.
#[derive(Debug, PartialEq)]
pub enum Action {
    EndTask { keys: Vec<crate::model::snapshot::ProcessKey>, force: bool },
    InspectMappings(crate::model::snapshot::ProcessKey),
    ShowFile(String),
    SaveSettings,
    ClearActivity,
    StartWithWindows(bool),
    ToggleStartup(usize),
    StartupSettings,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Now,
    Activity,
    Ports,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Column {
    Ram,
    Gpu,
}

pub struct App {
    pub env: Env,
    pub settings: Settings,
    pub view: View,
    pub(super) task: Option<super::task_dialog::TaskDialog>,
    pub(super) ports: super::ports_view::PortView,
    pub data: Option<Arc<Data>>,
    /// Set when readings fail, with the reason.
    pub failure: Option<String>,
    pub history: History,
    pub diagnostics: crate::model::diagnostics::Diagnostics,
    pub activity: Activity,
    pub actions: Vec<Action>,
    pub pal: Palette,
    /// The GPU the user picked. Otherwise the one with the most memory.
    pub gpu: Option<AdapterId>,

    pub(super) memory: super::memory::Panel,
    pub(super) search: String,
    /// The column the user picked. Otherwise the resource that is tighter.
    pub(super) sort: Option<Column>,
    pub(super) auto_sort: Column,
    pub(super) order: Vec<String>,
    pub(super) shown: HashSet<String>,
    pub(super) show_small: bool,
    pub(super) open: HashSet<String>,
    pub(super) open_parts: HashSet<(String, String)>,
    /// The app under the pointer, in the list or in a bar.
    pub(super) hot: Option<String>,
    pub(super) pointer_in_list: bool,
    icons: HashMap<String, Option<TextureHandle>>,

    pub(super) range: usize,
    pub(super) pinned: Option<u64>,
    pub(super) open_report: Option<u64>,
    seen_reports: u64,
    pub(super) confirm_clear: bool,
    /// Waiting for the user to press a new shortcut.
    pub recording: bool,
    /// The keys just tried would get in the way of other programs.
    pub(super) refused: bool,
    /// Another program already has the shortcut.
    pub taken: bool,
    /// Whether Windows starts mem-manager.
    pub starts: bool,
    pub(super) startup: super::startup::Catalog,
    pub(super) startup_error: bool,
    pub(super) show_details: bool,
}

pub const NAV: f32 = 48.0;

impl App {
    pub fn new(env: Env, settings: Settings, activity: Activity) -> Self {
        let seen_reports = activity.incidents.last().map_or(0, |x| x.start);
        Self {
            env,
            settings,
            view: View::Now,
            task: None,
            ports: Default::default(),
            data: None,
            failure: None,
            history: History::default(),
            diagnostics: Default::default(),
            activity,
            actions: Vec::new(),
            pal: theme::LIGHT,
            gpu: None,
            memory: Default::default(),
            search: String::new(),
            sort: None,
            auto_sort: Column::Ram,
            order: Vec::new(),
            shown: HashSet::new(),
            show_small: false,
            open: HashSet::new(),
            open_parts: HashSet::new(),
            hot: None,
            pointer_in_list: false,
            icons: HashMap::new(),
            range: 0,
            pinned: None,
            open_report: None,
            seen_reports,
            confirm_clear: false,
            recording: false,
            refused: false,
            taken: false,
            starts: false,
            startup: Default::default(),
            startup_error: false,
            show_details: false,
        }
    }

    /// Call when the theme may have changed, and once before the first frame.
    pub fn restyle(&mut self, ctx: &egui::Context) {
        let dark = match self.settings.theme {
            Theme::System => self.env.dark,
            Theme::Light => false,
            Theme::Dark => true,
        };
        self.pal = if dark { theme::DARK } else { theme::LIGHT };
        theme::apply(ctx, &self.pal, self.env.motion);
    }

    pub fn receive(&mut self, data: Data) {
        self.failure = None;
        let gpu = self.adapter_of(&data).map(|a| a.id);
        let levels = self.levels_of(&data);
        self.history.add(data.at, &data.apps, gpu);
        self.history.settle();
        self.diagnostics.add(data.at, &data.apps);
        self.activity.add(data.at, &levels, &data.apps, gpu, f64::from(self.settings.low) / 100.0);
        self.startup.index(&data.apps);
        self.data = Some(Arc::new(data));
        self.arrange(&levels);
    }

    pub(super) fn adapter_of<'a>(&self, data: &'a Data) -> Option<&'a Adapter> {
        let picked = data.adapters.iter().find(|a| Some(a.id) == self.gpu);
        picked.or(data.adapters.first())
    }

    /// Until the first reading, room is kept for the GPU column.
    pub(super) fn has_gpu(&self) -> bool {
        self.data.is_none() || self.adapter().is_some()
    }

    pub(super) fn adapter(&self) -> Option<&Adapter> {
        self.adapter_of(self.data.as_ref()?)
    }

    pub(super) fn levels_of(&self, data: &Data) -> Levels {
        Levels::new(&data.ram, self.adapter_of(data).map(|a| (a.dedicated_capacity, a.dedicated_used)))
    }

    /// Icons arrive once per app, some time after the app does.
    pub fn set_icon(&mut self, ctx: &egui::Context, app: &str, icon: Option<Icon>) {
        let texture = icon.map(|icon| {
            let image = ColorImage::from_rgba_unmultiplied([icon.side, icon.side], &icon.rgba);
            ctx.load_texture(app, image, TextureOptions::LINEAR)
        });
        self.icons.insert(app.into(), texture);
    }

    /// Opens an app at one of its parts.
    pub fn show(&mut self, app: &str, part: &str) {
        self.open.insert(app.into());
        self.open_parts.insert((app.into(), part.into()));
    }

    pub fn has_icon(&self, app: &str) -> bool {
        self.icons.contains_key(app)
    }

    pub fn forget_icons(&mut self) {
        self.icons.clear();
    }

    pub(super) fn draw_icon(&self, ui: &Ui, app: &AppUse, centre: Pos2, size: f32, colour: Color32) {
        if app.is_windows {
            return windows_mark(ui.painter(), centre, colour);
        }
        self.draw_image(ui, &app.id, centre, size, colour);
    }

    /// An icon by its name, or a plain one while there is none.
    pub(super) fn draw_image(&self, ui: &Ui, name: &str, centre: Pos2, size: f32, colour: Color32) {
        match self.icons.get(name) {
            Some(Some(texture)) => {
                // On whole pixels, so that icons stay sharp.
                let scale = ui.ctx().pixels_per_point();
                let corner = ((centre - Vec2::splat(size / 2.0)).to_vec2() * scale).round() / scale;
                let rect = Rect::from_min_size(corner.to_pos2(), Vec2::splat(size));
                let uv = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
                ui.painter().image(texture.id(), rect, uv, Color32::WHITE);
            }
            _ => symbol(ui.painter(), centre, glyph::APP, size * 0.8, colour),
        }
    }

    pub fn ui(&mut self, ui: &mut Ui) {
        let all = ui.max_rect();
        ui.painter().rect_filled(all, 0, self.pal.background);
        if self.view != View::Settings {
            self.recording = false;
        }
        if !self.recording && self.task.is_none() && !self.startup_error {
            self.shortcuts(ui);
        }
        self.navigation(ui, Rect::from_min_size(all.min, vec2(all.width(), NAV)));
        let body = Rect::from_min_max(pos2(all.left(), all.top() + NAV), all.max);
        match self.view {
            View::Now => self.now_view(ui, body),
            View::Activity => self.activity_view(ui, body),
            View::Ports => self.ports_view(ui, body),
            View::Settings => self.settings_view(ui, body),
        }
        self.task_dialog(ui);
        if self.startup_error {
            let modal = egui::Modal::new(Id::unique("startup error")).show(ui.ctx(), |ui| {
                ui.set_width(270.);
                ui.label("Couldn't change startup. Check Startup apps in Windows Settings.");
                ui.button("Dismiss").clicked()
            });
            if modal.inner || modal.should_close() {
                self.startup_error = false;
            }
        }
    }

    fn shortcuts(&mut self, ui: &Ui) {
        let pressed = |m, k| ui.input_mut(|i| i.consume_key(m, k));
        if pressed(Modifiers::CTRL, Key::F) {
            if self.view == View::Ports {
                ui.memory_mut(|m| m.request_focus(Id::unique("port search")));
            } else {
                self.view = View::Now;
                ui.memory_mut(|m| m.request_focus(Id::unique("search")));
            }
        }
        for (key, view) in [(Key::Num1, View::Now), (Key::Num2, View::Activity), (Key::Num3, View::Ports), (Key::Comma, View::Settings)] {
            if pressed(Modifiers::CTRL, key) {
                self.view = view;
            }
        }
        if self.view != View::Now && !egui::Popup::is_any_open(ui.ctx()) && pressed(Modifiers::NONE, Key::Escape) {
            self.view = View::Now;
        }
    }

    fn navigation(&mut self, ui: &Ui, rect: Rect) {
        let pal = self.pal;
        let y = rect.center().y;
        if self.view == View::Settings {
            let back = icon_button(ui, &pal, Id::unique("back"), pos2(EDGE_ICON, y), glyph::BACK, "Back");
            if back.clicked() {
                self.view = View::Now;
            }
            line(ui.painter(), EDGE_ICON + 24.0, y, 200.0, "Settings", theme::strong(), pal.text);
            return;
        }
        if self.view == View::Activity {
            self.seen_reports = self.activity.incidents.last().map_or(0, |x| x.start);
        }
        let news = self.activity.incidents.last().is_some_and(|x| x.start > self.seen_reports);
        let mut x = rect.left() + theme::EDGE;
        for (view, name) in [(View::Now, "Now"), (View::Activity, "Activity"), (View::Ports, "Ports")] {
            let chosen = self.view == view;
            // Both weights take the same room, so nothing moves when it changes.
            let width = ui.painter().layout_no_wrap(name.into(), theme::strong(), pal.text).size().x.ceil();
            let hit = Rect::from_min_max(pos2(x - 8.0, y - 15.0), pos2(x + width + 8.0, y + 15.0));
            let r = ui.interact(hit, Id::unique(name), Sense::click());
            r.widget_info(|| WidgetInfo::selected(Role::Tab, true, chosen, name));
            let (font, colour) = match (chosen, r.hovered()) {
                (true, _) => (theme::strong(), pal.text),
                (false, true) => (theme::body(), pal.text),
                (false, false) => (theme::body(), pal.secondary),
            };
            line(ui.painter(), x, y, width + 4.0, name, font, colour);
            if view == View::Activity && news {
                ui.painter().circle_filled(pos2(x + width + 6.0, y - 6.0), 3.0, pal.low);
                r.clone().on_hover_text("Memory ran low");
            }
            focus_ring(ui, &pal, &r, hit);
            if r.clicked() {
                self.view = view;
            }
            x += width + 22.0;
        }
        let at = pos2(rect.right() - EDGE_ICON, y);
        if icon_button(ui, &pal, Id::unique("settings"), at, glyph::SETTINGS, "Settings").clicked() {
            self.view = View::Settings;
        }
    }

    fn now_view(&mut self, ui: &mut Ui, rect: Rect) {
        if self.failure.is_some() && self.data.is_none() {
            return self.failed(ui, rect);
        }
        let inner = rect.shrink2(vec2(theme::EDGE, 0.0));
        let block = 74.0;
        let first = Rect::from_min_size(inner.min, vec2(inner.width(), block));
        let has_gpu = self.has_gpu();
        let mut pointed = None;
        self.meter(ui, first, Resource::Ram, &mut pointed);
        let mut top = first.bottom();
        if has_gpu {
            let second = first.translate(vec2(0.0, block + 4.0));
            self.meter(ui, second, Resource::Gpu, &mut pointed);
            top = second.bottom();
        }
        let list = Rect::from_min_max(pos2(rect.left(), top + 2.0), rect.max);
        self.list(ui, list, &mut pointed);
        if self.hot != pointed {
            self.hot = pointed;
            ui.ctx().request_repaint();
        }
    }

    fn failed(&self, ui: &Ui, rect: Rect) {
        let p = ui.painter();
        let x = rect.left() + theme::EDGE;
        let width = rect.width() - 2.0 * theme::EDGE;
        line(p, x, rect.top() + 24.0, width, "Windows is not returning memory readings", theme::strong(), self.pal.text);
        line(p, x, rect.top() + 46.0, width, "mem-manager tries again every few seconds.", theme::body(), self.pal.secondary);
        let why = self.failure.as_deref().unwrap_or("");
        line(p, x, rect.top() + 72.0, width, why, theme::small(), self.pal.tertiary);
    }

    /// The amount free, and a bar in which that amount is the empty part.
    fn meter(&mut self, ui: &Ui, rect: Rect, resource: Resource, pointed: &mut Option<String>) {
        let pal = self.pal;
        let is_ram = resource == Resource::Ram;
        let name = if is_ram { "RAM" } else { "GPU memory" };
        let text_y = rect.top() + 14.0;
        let bar = Rect::from_min_max(pos2(rect.left(), rect.top() + 33.0), pos2(rect.right(), rect.top() + 63.0));
        let p = ui.painter();
        let round = CornerRadius::same(theme::RADIUS);

        let Some(data) = &self.data else {
            line_right(p, rect.right(), text_y, name, theme::small(), pal.tertiary);
            p.rect_filled(Rect::from_min_size(pos2(rect.left(), text_y - 8.0), vec2(108.0, 16.0)), 4, pal.hover);
            p.rect_filled(bar, round, pal.hover);
            return;
        };
        let levels = self.levels_of(data);
        let adapter = self.adapter();
        let low = self.activity.is_low(resource);

        // Name and size, on the right. With several GPUs it is also the way to
        // choose one.
        let total = if is_ram { data.ram.total } else { adapter.map_or(0, |a| a.dedicated_capacity) };
        let several = !is_ram && data.adapters.len() > 1;
        let caption_right = rect.right() - if several { 14.0 } else { 0.0 };
        let caption_text = if is_ram {
            format!("{} / {} used", format::size_text(data.ram.used()), format::size_text(total))
        } else { format!("{name}, {}", format::size_text(total)) };
        let caption = line_right(p, caption_right, text_y, &caption_text, theme::small(), pal.secondary);
        let mut pick = None;
        if several {
            symbol(p, pos2(rect.right() - 4.0, text_y + 1.0), glyph::CHEVRON_DOWN, 8.0, pal.tertiary);
            let hit = Rect::from_min_max(caption.min - vec2(6.0, 5.0), pos2(rect.right() + 6.0, caption.max.y + 5.0));
            let r = ui.interact(hit, Id::unique("gpu"), Sense::click());
            r.widget_info(|| WidgetInfo::labeled(Role::ComboBox, true, "Choose GPU"));
            focus_ring(ui, &pal, &r, hit);
            egui::Popup::menu(&r).show(|ui| {
                for a in &data.adapters {
                    let chosen = adapter.is_some_and(|x| x.id == a.id);
                    let text = format!("{}, {}", a.name, format::size_text(a.dedicated_capacity));
                    let text = egui::RichText::new(text).font(if chosen { theme::strong() } else { theme::body() });
                    if ui.button(text).clicked() {
                        pick = Some(a.id);
                    }
                }
            });
            r.on_hover_text(adapter.map_or("", |a| &a.name));
        }

        let Some(level) = levels.of(resource) else {
            line(p, rect.left(), text_y, 220.0, "Not available", theme::strong(), pal.secondary);
            p.rect_stroke(bar, round, Stroke::new(1.0, pal.line), StrokeKind::Inside);
            let note = "Windows did not return a believable reading";
            p.text(bar.center(), Align2::CENTER_CENTER, note, theme::small(), pal.tertiary);
            return;
        };

        let (number, unit) = format::size(level.free());
        let colour = if low { pal.low } else { pal.text };
        let n = line(p, rect.left(), text_y, 120.0, &number, theme::figures(), colour);
        let label = if is_ram { "RAM available" } else { "VRAM free" };
        let rest = line(p, n.right() + 5.0, text_y + 2.5, caption.left() - n.right() - 10.0,
                        &format!("{unit} {label}"), theme::body(), pal.secondary);
        if low && caption.left() - rest.right() > 30.0 {
            symbol(p, pos2(rest.right() + 15.0, text_y + 2.5), glyph::WARNING, 12.0, pal.low);
        }
        if is_ram {
            let mut tip = format!("{} RAM in use", format::size_text(data.ram.used()));
            if let Some(standby) = data.ram.standby {
                tip += &format!("\n{} standby + {} free = {} available",
                    format::size_text(standby), format::size_text(data.ram.available.saturating_sub(standby)),
                    format::size_text(data.ram.available));
            }
            tip += "\nShow shared and system memory";
            let hit = Rect::from_min_max(rect.min, pos2(rect.right(), bar.top() - 2.0));
            let r = ui.interact(hit, Id::unique("ram details"), Sense::click());
            r.widget_info(|| WidgetInfo::labeled(Role::Button, true, &tip));
            if r.clicked() { self.memory.reveal = true; }
            r.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip);
        }
        let described = ui.interact(bar, Id::unique(name), Sense::hover());
        described.widget_info(|| {
            let low = if low { ", running low" } else { "" };
            WidgetInfo::labeled(
                Role::ProgressIndicator,
                true,
                format!("{name}: {} available of {}{low}", format::size_text(level.free()), format::size_text(level.total)),
            )
        });
        self.bar(ui, bar, resource, level, low, pointed);
        if let Some(gpu) = pick {
            self.gpu = Some(gpu);
            // Past points are for the other GPU.
            self.history = History::default();
        }
    }

    fn bar(&mut self, ui: &Ui, rect: Rect, resource: Resource, level: Level, low: bool, pointed: &mut Option<String>) {
        let pal = self.pal;
        let Some(data) = &self.data else { return };
        let bytes = |a: &AppUse| self.bytes(a, resource);
        let p = ui.painter();
        p.rect(
            rect,
            theme::RADIUS,
            if low { pal.low_fill } else { pal.background },
            Stroke::new(1.0, if low { pal.low } else { pal.line }),
            StrokeKind::Inside,
        );
        let inner = rect.shrink(3.0);
        let mut apps: Vec<&AppUse> = data.apps.apps.iter().filter(|a| !a.is_windows && bytes(a) > 0).collect();
        apps.sort_by_key(|a| std::cmp::Reverse(bytes(a)));
        // GPU memory shared between apps is counted for each of them, so the
        // parts can add up to more than the whole. The free part must stay true.
        let sum: u64 = data.apps.apps.iter().map(bytes).sum();
        let fit = if sum > level.used { level.used as f64 / sum as f64 } else { 1.0 };
        let width = |b: u64| (b as f64 * fit / level.total.max(1) as f64) as f32 * inner.width();

        let used = inner.left() + (level.used as f64 / level.total.max(1) as f64) as f32 * inner.width();
        let used = used.min(inner.right());
        // Windows and shared memory lie underneath and show wherever no app is.
        let below = Rect::from_min_max(inner.min, pos2(used, inner.bottom()));
        p.rect_filled(below, 3, pal.segment_system);

        let mut x = inner.left();
        for a in apps {
            let w = width(bytes(a));
            if w < 3.0 {
                break;
            }
            let part = Rect::from_min_max(pos2(x, inner.top()), pos2(x + w - 1.5, inner.bottom()));
            x += w;
            let id = Id::unique(("part", resource as u8, &a.id));
            let r = ui.interact(part.expand2(vec2(0.75, 3.0)), id, Sense::click());
            r.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Show {}", a.name)));
            let lit = ui.ctx().animate_bool(id.with("lit"), self.hot.as_deref() == Some(&a.id));
            p.rect_filled(part, 3, pal.segment.lerp_to_gamma(pal.accent_fill, lit));
            if part.width() >= 26.0 {
                self.draw_icon(ui, a, part.center(), 18.0, pal.secondary);
            }
            if r.hovered() {
                *pointed = Some(a.id.clone());
            }
            if r.clicked() {
                ui.data_mut(|d| d.insert_temp(Id::unique("reveal"), a.id.clone()));
            }
            focus_ring(ui, &pal, &r, part);
            let unit = if resource == Resource::Ram { "private RAM" } else { "dedicated GPU memory" };
            r.on_hover_text(format!("{} - {} {unit}", a.name, format::size_text(bytes(a))));
        }
        if used > x {
            let remainder = Rect::from_min_max(pos2(x, inner.top()), below.max);
            let ram = resource == Resource::Ram;
            let sense = if ram { Sense::click() } else { Sense::hover() };
            let r = ui.interact(remainder, Id::unique(("system", resource as u8)), sense);
            if ram {
                r.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Show shared and system memory"));
                if r.clicked() { self.memory.reveal = true; }
                let shared = u64::try_from(data.apps.unowned).map_or_else(|_| "Unavailable".into(), format::size_text);
                r.on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(format!("Shared and system memory  {shared}\nThis segment also covers Windows apps, compression and small apps.\nClick for RAM details"));
            } else {
                r.on_hover_text("Other GPU allocations and small apps");
            }
        }
    }

    pub(super) fn bytes(&self, a: &AppUse, resource: Resource) -> u64 {
        match resource {
            Resource::Gpu => self.gpu_sum(&a.gpu).map_or(0, |s| s.bytes),
            _ => a.ram.bytes,
        }
    }

    pub(super) fn gpu_sum(&self, sums: &crate::model::group::GpuSums) -> Option<crate::model::group::Sum> {
        self.adapter().and_then(|a| sums.get(&a.id)).copied().filter(|s| s.bytes > 0 || s.unknown > 0)
    }

    /// The names and versions to give someone who is helping with a problem.
    pub fn diagnostics(&self) -> String {
        let mut out = format!("mem-manager {}\n", env!("CARGO_PKG_VERSION"));
        let Some(d) = &self.data else { return out + "No readings yet\n" };
        out += &format!("Reading took {:.1} ms\n", d.took);
        out += &format!("Memory {} of {} available\n", format::size_text(d.ram.available), format::size_text(d.ram.total));
        out += &format!("RAM in use {}\n", format::size_text(d.ram.used()));
        for (label, bytes) in d.apps.breakdown(&d.ram) {
            out += &format!("{label} {}\n", format::size_text(bytes));
        }
        out += &format!("Commit {} of {}\n", format::size_text(d.ram.commit_used), format::size_text(d.ram.commit_limit));
        for a in &d.adapters {
            let used = match a.dedicated_used {
                Reading::Bytes(b) => format::size_text(b),
                Reading::Unknown => "unknown".into(),
            };
            out += &format!("{}: {used} of {} in use\n", a.name, format::size_text(a.dedicated_capacity));
        }
        for p in &d.problems {
            out += &format!("Problem: {p}\n");
        }
        out
    }
}

/// Distance from the window edge to the middle of an icon button.
const EDGE_ICON: f32 = 27.0;

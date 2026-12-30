//! The real window: events in, pixels out. Readings are taken on their own
//! thread, so the window keeps answering when Windows is slow.

use std::collections::HashSet;
use std::num::NonZeroU32;
use std::os::windows::process::CommandExt;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use egui_winit::accesskit_winit;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{Icon as WindowIcon, Window, WindowId};

use super::app::{Action, App, Data, Env};
use super::list::extension_icon;
use super::raster::{Canvas, Raster};
use super::shell::{self, Shell, Wanted};
use super::{mark, native, store, theme};
use crate::model::activity::Activity;
use crate::model::group::group;
use crate::model::history::History;
use crate::sampler::extensions::Extensions;
use crate::sampler::icons::{self, Icon};
use crate::sampler::{Sampler, clock};

type Error = Box<dyn std::error::Error>;

/// The shortest time between two frames.
const FRAME: Duration = Duration::from_millis(11);
/// Readings while the window cannot be seen.
const HIDDEN: Duration = Duration::from_secs(5);
const SAVE_EVERY: Duration = Duration::from_secs(300);

enum Message {
    Mappings(crate::model::snapshot::ProcessKey, crate::sampler::mappings::Report),
    Reading(Box<Data>),
    Startup(super::startup::Catalog),
    Failed(String),
    Icon(String, Option<Icon>),
    Access(accesskit_winit::Event),
    Shell(shell::Event),
}

impl From<accesskit_winit::Event> for Message {
    fn from(e: accesskit_winit::Event) -> Self {
        Message::Access(e)
    }
}

/// What the reading thread should do from now on.
enum Ask {
    Mappings(crate::model::snapshot::ProcessKey),
    Refresh,
    Startup,
    Ports(bool),
    Every(Duration),
    /// Width of icons in pixels. Sends all of them again.
    Icons(usize),
}

/// How to start.
#[derive(Clone, Copy, Default)]
pub struct Start {
    /// Does not take the focus.
    pub quiet: bool,
    /// Only in the tray.
    pub hidden: bool,
    /// Runs beside another mem-manager. For tests.
    pub separate: bool,
}

pub fn run(start: Start) -> Result<(), Error> {
    if !start.separate && shell::show_running() {
        return Ok(());
    }
    let events = EventLoop::<Message>::with_user_event().build()?;
    let mut host = Host { proxy: events.create_proxy(), start, live: None, failed: None };
    events.run_app(&mut host)?;
    host.failed.map_or(Ok(()), Err)
}

/// Shows why mem-manager cannot start.
pub fn fatal(why: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW};
    use windows::core::{HSTRING, w};
    // SAFETY: both texts outlive the call.
    unsafe { MessageBoxW(None, &HSTRING::from(why), w!("mem-manager could not start"), MB_ICONERROR) };
}

struct Host {
    proxy: EventLoopProxy<Message>,
    start: Start,
    live: Option<Live>,
    failed: Option<Error>,
}

struct Live {
    window: Arc<Window>,
    surface: softbuffer::Surface<Arc<Window>, Arc<Window>>,
    ctx: egui::Context,
    input: egui_winit::State,
    raster: Raster,
    app: App,
    ask: Sender<Ask>,
    painted: Instant,
    /// When to paint next, if anything asked for it.
    next: Option<Instant>,
    saved: Instant,
    visible: bool,
    /// Closed, but still running in the tray.
    hidden: bool,
    shell: Option<Shell>,
}

impl ApplicationHandler<Message> for Host {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        if self.live.is_some() {
            return;
        }
        match Live::open(events, &self.proxy, self.start) {
            Ok(live) => self.live = Some(live),
            Err(e) => {
                self.failed = Some(e);
                events.exit();
            }
        }
    }

    fn new_events(&mut self, _: &ActiveEventLoop, _: StartCause) {
        if let Some(live) = &mut self.live
            && live.next.is_some_and(|t| t <= Instant::now())
        {
            live.next = None;
            live.window.request_redraw();
        }
    }

    fn user_event(&mut self, events: &ActiveEventLoop, message: Message) {
        if let Some(live) = &mut self.live {
            if matches!(message, Message::Shell(shell::Event::Quit)) {
                return self.quit(events);
            }
            live.message(message);
        }
    }

    fn window_event(&mut self, events: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(live) = &mut self.live else { return };
        match &event {
            WindowEvent::Focused(true) => live.refresh_startup(),
            WindowEvent::CloseRequested => {
                if live.app.settings.stay && live.shell.is_some() {
                    return live.hide();
                }
                return self.quit(events);
            }
            WindowEvent::RedrawRequested => return live.paint(),
            WindowEvent::Resized(size) => {
                live.set_visible(size.width > 0 && size.height > 0);
                // Painted at once, so that the edge does not trail the pointer.
                live.window.request_redraw();
            }
            WindowEvent::Occluded(hidden) => live.set_visible(!hidden),
            WindowEvent::ThemeChanged(_) => live.look_again(),
            WindowEvent::ScaleFactorChanged { .. } => live.ask_for_icons(),
            _ => {}
        }
        if live.input.on_window_event(&live.window, &event).repaint {
            live.paint_soon(Duration::ZERO);
        }
    }

    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        let next = self.live.as_ref().and_then(|l| l.next);
        events.set_control_flow(next.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }
}

impl Host {
    fn quit(&mut self, events: &ActiveEventLoop) {
        if let Some(live) = &mut self.live {
            live.save();
            live.shell = None;
        }
        events.exit();
    }
}

impl Live {
    fn open(events: &ActiveEventLoop, proxy: &EventLoopProxy<Message>, start: Start) -> Result<Self, Error> {
        let mut look = Window::default_attributes()
            .with_title("mem-manager")
            .with_inner_size(LogicalSize::new(460.0, 680.0))
            .with_min_inner_size(LogicalSize::new(360.0, 420.0))
            .with_window_icon(WindowIcon::from_rgba(mark::rgba(32), 32, 32).ok())
            .with_active(!start.quiet)
            // Shown after the first frame, so it never flashes white.
            .with_visible(false);
        if let Some((x, y, width, height)) = store::window() {
            // Only where a screen still is.
            let on_screen = events.available_monitors().any(|m| {
                let (at, size) = (m.position(), m.size());
                x + 80 > at.x && x < at.x + size.width as i32 - 80 && y >= at.y && y < at.y + size.height as i32 - 80
            });
            if on_screen {
                look = look.with_position(PhysicalPosition::new(x, y)).with_inner_size(PhysicalSize::new(width, height));
            }
        }
        let window = Arc::new(events.create_window(look)?);
        let context = softbuffer::Context::new(window.clone())?;
        let surface = softbuffer::Surface::new(&context, window.clone())?;

        let ctx = egui::Context::default();
        ctx.set_fonts(theme::fonts()?);
        // For names in scripts that Segoe UI lacks. Loaded only when one appears.
        ctx.add_font_provider(Arc::new(egui_system_font_provider::SystemFontProvider::new()));
        let scale = window.scale_factor() as f32;
        let mut input =
            egui_winit::State::new(ctx.clone(), egui::ViewportId::ROOT, &window, Some(scale), None, Some(2048));
        input.init_accesskit(events, &window, proxy.clone());

        let env = Env { clock: clock::read(), dark: native::dark(), motion: native::motion() };
        let mut app = App::new(env, store::settings(), store::activity());
        let at = now();
        let oldest = at.saturating_sub(u64::from(app.settings.keep_days) * 86_400);
        app.diagnostics = crate::model::diagnostics::Diagnostics::read(&store::read("baselines.json"), oldest, at);
        // Without a tray icon mem-manager still works, and then closing it quits.
        let tell = proxy.clone();
        let shell = Shell::start(move |e| drop(tell.send_event(Message::Shell(e)))).ok();
        let hidden = start.hidden && shell.is_some();
        let (ask, asked) = channel();
        let to_window = proxy.clone();
        std::thread::Builder::new().name("readings".into()).spawn(move || read(&asked, &to_window))?;

        let mut live = Self {
            window,
            surface,
            ctx,
            input,
            raster: Raster::default(),
            app,
            ask,
            painted: Instant::now() - FRAME,
            next: None,
            saved: Instant::now(),
            visible: !hidden,
            hidden,
            shell,
        };
        live.restyle();
        live.refresh_startup();
        live.ask_for_icons();
        live.set_pace();
        live.tell_shell();
        if !hidden {
            live.paint();
            live.window.set_visible(true);
        }
        Ok(live)
    }

    fn message(&mut self, message: Message) {
        match message {
            Message::Mappings(key, report) => self.app.memory.complete(key, report, now()),
            Message::Startup(mut catalog) => {
                if let Some(data) = &self.app.data {
                    catalog.index(&data.apps);
                }
                self.app.startup = catalog;
            }
            Message::Reading(data) => {
                self.app.receive(*data);
                self.refresh_tray();
                if self.saved.elapsed() > SAVE_EVERY {
                    self.save();
                }
            }
            Message::Failed(why) => {
                self.app.failure = Some(why);
                self.refresh_tray();
            }
            Message::Icon(app, icon) => self.app.set_icon(&self.ctx, &app, icon),
            Message::Shell(e) => match e {
                shell::Event::Show => self.show(),
                shell::Event::Toggle if !native::is_in_front(self.handle()) => self.show(),
                shell::Event::Toggle if self.app.settings.stay => self.hide(),
                shell::Event::Toggle => self.window.set_minimized(true),
                shell::Event::Shortcut(accepted) => self.app.taken = !accepted,
                // Handled by the host.
                shell::Event::Quit => {}
            },
            Message::Access(e) => match e.window_event {
                accesskit_winit::WindowEvent::InitialTreeRequested => self.ctx.enable_accesskit(),
                accesskit_winit::WindowEvent::ActionRequested(request) => self.input.on_accesskit_action_request(request),
                accesskit_winit::WindowEvent::AccessibilityDeactivated => self.ctx.disable_accesskit(),
            },
        }
        self.paint_soon(Duration::ZERO);
    }

    fn paint_soon(&mut self, delay: Duration) {
        if !self.visible || delay > Duration::from_secs(3600) {
            return;
        }
        let at = (Instant::now() + delay).max(self.painted + FRAME);
        self.next = Some(self.next.map_or(at, |t| t.min(at)));
    }

    fn refresh_startup(&mut self) {
        self.app.starts = native::starts_with_windows();
        let _ = self.ask.send(Ask::Startup);
        self.paint_soon(Duration::ZERO);
    }

    fn show(&mut self) {
        self.hidden = false;
        if self.window.is_minimized() == Some(true) {
            self.window.set_minimized(false);
        }
        self.set_visible(true);
        // Painted first, so that old numbers never show.
        self.paint();
        self.window.set_visible(true);
        native::bring_to_front(self.handle());
    }

    fn hide(&mut self) {
        self.app.task = None;
        self.app.memory.open = false;
        self.app.memory.clear();
        self.save();
        self.set_visible(false);
        self.hidden = true;
        self.app.recording = false;
        self.tell_shell();
        self.window.set_visible(false);
    }

    fn handle(&self) -> isize {
        match self.window.window_handle().map(|h| h.as_raw()) {
            Ok(RawWindowHandle::Win32(h)) => h.hwnd.get(),
            _ => 0,
        }
    }

    fn refresh_tray(&self) {
        if let Some(shell) = &self.shell {
            shell.update_tray(super::tray::Tray::from_app(&self.app));
        }
    }

    fn tell_shell(&self) {
        if let Some(shell) = &self.shell {
            // While new keys are being chosen, the old ones must reach the window.
            let shortcut = self.app.settings.shortcut.filter(|_| !self.app.recording);
            shell.want(Wanted { shortcut, button: self.app.settings.button });
        }
    }

    fn paint(&mut self) {
        if self.hidden {
            return;
        }
        let size = self.window.inner_size();
        let (Some(width), Some(height)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else { return };
        self.painted = Instant::now();

        let input = self.input.take_egui_input(&self.window);
        let app = &mut self.app;
        let before = app.view;
        let tray_source = (app.settings.tray, app.gpu);
        let mut out = self.ctx.run_ui(input, |ui| app.ui(ui));
        if before != app.view && self.visible {
            let _ = self.ask.send(Ask::Ports(app.view == super::View::Ports));
        }
        self.input.handle_platform_output(&self.window, std::mem::take(&mut out.platform_output));
        self.raster.update(&mut out.textures_delta);
        let shapes = self.ctx.tessellate(out.shapes, out.pixels_per_point);
        if self.surface.resize(width, height).is_ok()
            && let Ok(mut buffer) = self.surface.buffer_mut()
        {
            let mut canvas =
                Canvas { width: size.width as usize, height: size.height as usize, pixels: &mut buffer };
            self.raster.draw(&mut canvas, self.app.pal.background, out.pixels_per_point, &shapes);
            let _ = buffer.present();
        }
        self.raster.free(&mut out.textures_delta);

        for action in std::mem::take(&mut self.app.actions) {
            self.act(action);
        }
        if tray_source != (self.app.settings.tray, self.app.gpu) {
            self.refresh_tray();
        }
        self.tell_shell();
        if let Some(view) = out.viewport_output.get(&egui::ViewportId::ROOT) {
            self.paint_soon(view.repaint_delay);
        }
    }

    fn act(&mut self, action: Action) {
        match action {
            Action::EndTask { keys, force } => {
                let data = self.app.data.as_ref().filter(|_| self.app.failure.is_none());
                self.app.task = super::task_dialog::TaskDialog::results(keys.into_iter().map(|key| {
                    let result = data.ok_or(super::process_control::GONE)
                        .and_then(|d| super::process_control::end(&d.apps, key, force));
                    (key, result)
                }));
                let _ = self.ask.send(Ask::Refresh);
                self.paint_soon(Duration::ZERO);
            }
            Action::InspectMappings(key) => {
                if self.ask.send(Ask::Mappings(key)).is_err() {
                    self.app.memory.complete(key, Err("Sampler unavailable"), now());
                }
            }
            Action::ShowFile(path) => {
                // Explorer reads its own command line and needs the quotes placed so.
                let _ = std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{path}\"")).spawn();
            }
            Action::SaveSettings => {
                let _ = store::save_settings(&self.app.settings);
                self.restyle();
                self.set_pace();
            }
            Action::StartWithWindows(on) => {
                native::start_with_windows(on);
                self.refresh_startup();
                self.app.startup_error = self.app.starts != on;
            }
            Action::ToggleStartup(index) => {
                self.app.startup_error = !self.app.startup.toggle(index);
                self.refresh_startup();
            }
            Action::StartupSettings => {
                self.app.startup_error = !super::startup::settings();
                self.paint_soon(Duration::ZERO);
            }
            Action::ClearActivity => {
                self.app.activity = Activity::default();
                self.app.diagnostics = Default::default();
                self.app.history = History::default();
                self.refresh_tray();
                self.save();
            }
        }
    }

    fn set_pace(&self) {
        let every = Duration::from_secs(self.app.settings.every.into());
        let _ = self.ask.send(Ask::Every(if self.visible { every } else { every.max(HIDDEN) }));
    }

    fn set_visible(&mut self, visible: bool) {
        let visible = visible && !self.hidden;
        if self.visible != visible {
            self.visible = visible;
            let _ = self.ask.send(Ask::Ports(visible && self.app.view == super::View::Ports));
            self.set_pace();
            if visible {
                self.paint_soon(Duration::ZERO);
            }
        }
    }

    /// The theme or animation setting in Windows may have changed.
    fn look_again(&mut self) {
        self.app.env.dark = native::dark();
        self.app.env.motion = native::motion();
        self.app.env.clock = clock::read();
        self.restyle();
        self.paint_soon(Duration::ZERO);
    }

    fn restyle(&mut self) {
        self.app.restyle(&self.ctx);
        native::blend_title_bar(self.handle(), &self.app.pal);
    }

    fn ask_for_icons(&mut self) {
        // Twice the size on screen, which scales down cleanly.
        let side = (f64::from(theme::ICON) * self.window.scale_factor()).round() as usize * 2;
        self.app.forget_icons();
        let _ = self.ask.send(Ask::Icons(side));
    }

    fn save(&mut self) {
        self.saved = Instant::now();
        let oldest = now().saturating_sub(u64::from(self.app.settings.keep_days) * 86_400);
        self.app.activity.forget_before(oldest);
        self.app.diagnostics.forget_before(oldest);
        let _ = store::write("baselines.json", &self.app.diagnostics.write());
        let _ = store::save_activity(&self.app.activity);
        if !self.window.is_maximized() && self.window.is_minimized() != Some(true)
            && let Ok(at) = self.window.outer_position()
        {
            let size = self.window.inner_size();
            let _ = store::save_window((at.x, at.y, size.width, size.height));
        }
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Takes readings until the window is gone.
fn read(asked: &Receiver<Ask>, window: &EventLoopProxy<Message>) {
    let mut sampler = Sampler::new();
    let mut extensions = Extensions::default();
    let mut ports = false;
    let mut every = Duration::from_secs(1);
    let mut side = 40;
    let mut sent: HashSet<String> = HashSet::new();
    let mut due = Instant::now();
    loop {
        match asked.recv_timeout(due.saturating_duration_since(Instant::now())) {
            Ok(Ask::Mappings(key)) => {
                let report = crate::sampler::mappings::inspect(key);
                if window.send_event(Message::Mappings(key, report)).is_err() { return; }
                continue;
            }
            Ok(Ask::Startup) => {
                if window.send_event(Message::Startup(super::startup::Catalog::read())).is_err() {
                    return;
                }
                continue;
            }
            Ok(Ask::Refresh) => {
                due = Instant::now();
                continue;
            }
            Ok(Ask::Ports(enabled)) => {
                ports = enabled;
                if enabled {
                    due = Instant::now();
                }
                continue;
            }
            Ok(Ask::Every(d)) => {
                every = d;
                due = due.min(Instant::now() + every);
                continue;
            }
            Ok(Ask::Icons(s)) => {
                side = s;
                sent.clear();
                due = Instant::now();
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {}
        }
        let start = Instant::now();
        due = start + every;
        let snap = match sampler.sample() {
            Ok(snap) => snap,
            Err(e) => {
                due = start + every.max(HIDDEN);
                if window.send_event(Message::Failed(e.to_string())).is_err() {
                    return;
                }
                continue;
            }
        };
        let mut apps = group(&snap);
        apps.windows = crate::sampler::visible_processes();
        if ports {
            apps.ports = Some(crate::sampler::ports::read(&snap.processes));
        }
        extensions.name(&mut apps);
        let members = apps.apps.iter().flat_map(|a| &a.parts).flat_map(|p| &p.members);
        let shown: HashSet<String> = members.filter_map(|m| m.extension.clone()).collect();
        sent.retain(|id| {
            apps.apps.iter().any(|a| a.id == *id) || id.strip_prefix("extension:").is_some_and(|e| shown.contains(e))
        });
        let missing: Vec<(String, Option<String>)> = apps
            .apps
            .iter()
            .filter(|a| !a.is_windows && !sent.contains(&a.id))
            .map(|a| (a.id.clone(), a.lead.path.clone()))
            .collect();
        let data = Data {
            at: now(),
            ram: snap.ram,
            adapters: snap.adapters,
            apps,
            problems: snap.problems,
            took: start.elapsed().as_secs_f32() * 1000.0,
        };
        // Numbers first. Icons can follow.
        if window.send_event(Message::Reading(Box::new(data))).is_err() {
            return;
        }
        for (id, path) in missing {
            let icon = path.and_then(|p| icons::load(&p, side));
            sent.insert(id.clone());
            if window.send_event(Message::Icon(id, icon)).is_err() {
                return;
            }
        }
        for id in shown {
            let name = extension_icon(&id);
            if sent.insert(name.clone()) && window.send_event(Message::Icon(name, extensions.icon(&id, side * 7 / 10))).is_err() {
                return;
            }
        }
    }
}

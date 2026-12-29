//! What mem-manager does outside its own window: the tray icon, the shortcut that
//! works everywhere, and the button beside Task Manager's window buttons.
//!
//! Task Manager takes no add-ons, and nothing is put into it. The button is a small
//! window of mem-manager's own that is kept in a free spot of the title bar. It follows
//! Windows location events, with a timer for discovery and missed changes.

use std::cell::{Cell, RefCell};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CAPTION_BUTTON_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CreateCompatibleDC,
    CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, SelectObject,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Controls::{TOOLTIPS_CLASSW, TTF_IDISHWND, TTF_SUBCLASS, TTM_ADDTOOLW, TTS_ALWAYSTIP, TTTOOLINFOW};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey, TME_LEAVE,
    TRACKMOUSEEVENT, TrackMouseEvent, UnregisterHotKey, VK_LBUTTON,
};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, PWSTR, w};

use super::{mark, native, tray::Tray};
use crate::model::shortcut::Shortcut;

/// What the user asked for out there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Show,
    /// The shortcut: shows the window, or puts it away if it is in front.
    Toggle,
    Quit,
    /// Whether Windows accepted the shortcut.
    Shortcut(bool),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Wanted {
    pub shortcut: Option<Shortcut>,
    pub button: bool,
}

pub struct Shell {
    window: isize,
    wanted: Arc<Mutex<Wanted>>,
    summary: Arc<Mutex<Tray>>,
    thread: Option<JoinHandle<()>>,
}

const CLASS: PCWSTR = w!("mem-manager.Shell");
const BUTTON: PCWSTR = w!("mem-manager.Button");
const TASK_MANAGER: PCWSTR = w!("TaskManagerWindow");

const CHANGED: u32 = WM_APP + 1;
const TRAY: u32 = WM_APP + 2;
const SHOW: u32 = WM_APP + 3;
const REFRESH_TRAY: u32 = WM_APP + 4;
const OPEN: usize = 1;
const QUIT: usize = 2;

/// Milliseconds between looks at Task Manager: closed, open, and being dragged.
const AWAY: u32 = 500;
const NEAR: u32 = 50;
const DRAGGED: u32 = 10;

/// Asks a running mem-manager to show its window. False if there is none.
pub fn show_running() -> bool {
    // SAFETY: plain window calls. The other program may take the focus this one has.
    unsafe {
        let Ok(window) = FindWindowW(CLASS, None) else { return false };
        let mut pid = 0;
        GetWindowThreadProcessId(window, Some(&mut pid));
        let _ = AllowSetForegroundWindow(pid);
        PostMessageW(Some(window), SHOW, WPARAM(0), LPARAM(0)).is_ok()
    }
}

impl Shell {
    pub fn start(tell: impl Fn(Event) + Send + 'static) -> std::io::Result<Self> {
        let wanted = Arc::new(Mutex::new(Wanted::default()));
        let (send, window) = std::sync::mpsc::channel();
        let theirs = wanted.clone();
        let summary = Arc::new(Mutex::new(Tray::default()));
        let shared = summary.clone();
        let thread = std::thread::Builder::new().name("shell".into()).spawn(move || {
            HERE.with(|h| {
                *h.wanted.borrow_mut() = theirs;
                *h.summary.borrow_mut() = shared;
                *h.tell.borrow_mut() = Some(Box::new(tell));
            });
            // SAFETY: the windows are made and used on this thread only.
            unsafe {
                run(|window| {
                    let _ = send.send(window.0 as isize);
                });
            }
        })?;
        let window = window.recv().map_err(|_| std::io::Error::last_os_error())?;
        Ok(Self { window, wanted, summary, thread: Some(thread) })
    }

    pub fn want(&self, wanted: Wanted) {
        let mut now = self.wanted.lock().unwrap_or_else(|e| e.into_inner());
        if *now != wanted {
            *now = wanted;
            self.post(CHANGED);
        }
    }

    pub fn update_tray(&self, summary: Tray) {
        let mut current = self.summary.lock().unwrap_or_else(|e| e.into_inner());
        if *current != summary {
            *current = summary;
            self.post(REFRESH_TRAY);
        }
    }

    fn post(&self, message: u32) {
        // SAFETY: if the window is gone, this only fails.
        let _ = unsafe { PostMessageW(Some(HWND(self.window as *mut _)), message, WPARAM(0), LPARAM(0)) };
    }
}

impl Drop for Shell {
    /// Waits, so that no dead icon stays in the tray.
    fn drop(&mut self) {
        self.post(WM_CLOSE);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

type Tell = Box<dyn Fn(Event)>;

/// State of the one thread that owns the windows. Windows calls back into `on_shell`
/// and `on_button` while other calls are running, so nothing stays borrowed.
#[derive(Default)]
struct Here {
    wanted: RefCell<Arc<Mutex<Wanted>>>,
    summary: RefCell<Arc<Mutex<Tray>>>,
    last_icon: RefCell<Option<(i32, Option<String>)>>,
    tell: RefCell<Option<Tell>>,
    shell: Cell<HWND>,
    button: Cell<HWND>,
    shortcut: Cell<Option<Shortcut>>,
    /// Sent by Windows when the taskbar has restarted and lost its icons.
    taskbar: Cell<u32>,
    hovered: Cell<bool>,
    /// What the button looks like now: size, hovered and dark.
    drawn: Cell<Option<(i32, i32, bool, bool)>>,
    pace: Cell<u32>,
    watch: Cell<Option<(HWND, u32, HWINEVENTHOOK)>>,
    enabled: Cell<bool>,
}

thread_local! {
    static HERE: Here = Here::default();
}

fn tell(event: Event) {
    HERE.with(|h| {
        if let Some(tell) = &*h.tell.borrow() {
            tell(event);
        }
    });
}

unsafe fn run(ready: impl FnOnce(HWND)) {
    unsafe {
        let Ok(module) = GetModuleHandleW(None) else { return };
        let class = |name, proc: WNDPROC| WNDCLASSW {
            lpfnWndProc: proc,
            hInstance: module.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: name,
            ..Default::default()
        };
        RegisterClassW(&class(CLASS, Some(on_shell)));
        RegisterClassW(&class(BUTTON, Some(on_button)));
        let make = |style, class, title| {
            CreateWindowExW(style, class, title, WS_POPUP, 0, 0, 0, 0, None, None, Some(module.into()), None)
        };
        let Ok(shell) = make(WS_EX_TOOLWINDOW, CLASS, w!("mem-manager")) else { return };
        let layered = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let Ok(button) = make(layered, BUTTON, w!("Open mem-manager")) else { return };
        add_tooltip(button);
        HERE.with(|h| {
            h.shell.set(shell);
            h.button.set(button);
            h.taskbar.set(RegisterWindowMessageW(w!("TaskbarCreated")));
        });
        tray(NIM_ADD);
        ready(shell);

        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

unsafe extern "system" fn on_shell(window: HWND, message: u32, wide: WPARAM, long: LPARAM) -> LRESULT {
    unsafe {
        match message {
            CHANGED => apply(window),
            REFRESH_TRAY | WM_DISPLAYCHANGE | WM_DPICHANGED => tray(NIM_MODIFY),
            SHOW => tell(Event::Show),
            WM_HOTKEY => tell(Event::Toggle),
            WM_TIMER => follow(),
            TRAY => match long.0 as u32 {
                WM_LBUTTONUP => tell(Event::Show),
                WM_RBUTTONUP => menu(window),
                _ => {}
            },
            WM_CLOSE => {
                HERE.with(|h| h.enabled.set(false));
                watch(None);
                tray(NIM_DELETE);
                let _ = DestroyWindow(HERE.with(|h| h.button.get()));
                let _ = DestroyWindow(window);
                PostQuitMessage(0);
            }
            _ if message != 0 && message == HERE.with(|h| h.taskbar.get()) => tray(NIM_ADD),
            _ => return DefWindowProcW(window, message, wide, long),
        }
        LRESULT(0)
    }
}

unsafe fn apply(window: HWND) {
    let wanted = HERE.with(|h| *h.wanted.borrow().lock().unwrap_or_else(|e| e.into_inner()));
    unsafe {
        if HERE.with(|h| h.shortcut.replace(wanted.shortcut)) != wanted.shortcut {
            let _ = UnregisterHotKey(Some(window), 1);
            let accepted = wanted.shortcut.is_none_or(|s| {
                let held = [(s.ctrl, MOD_CONTROL), (s.alt, MOD_ALT), (s.shift, MOD_SHIFT)];
                let held = held.iter().filter(|(h, _)| *h).fold(MOD_NOREPEAT, |all, (_, m)| HOT_KEY_MODIFIERS(all.0 | m.0));
                RegisterHotKey(Some(window), 1, held, u32::from(s.key)).is_ok()
            });
            tell(Event::Shortcut(accepted));
        }
        HERE.with(|h| h.enabled.set(wanted.button));
        if wanted.button {
            follow();
        } else {
            watch(None);
            let _ = KillTimer(Some(window), 1);
            HERE.with(|h| h.pace.set(0));
            let _ = ShowWindow(HERE.with(|h| h.button.get()), SW_HIDE);
        }
    }
}

/// Only subscribe to Task Manager's window thread. Out-of-context callbacks
/// run on the shell message loop, with no DLL loaded into the other process.
unsafe fn watch(target: Option<HWND>) {
    let next = target.and_then(|t| {
        let tid = unsafe { GetWindowThreadProcessId(t, None) };
        (tid != 0).then_some((t, tid))
    });
    HERE.with(|h| unsafe {
        if h.watch.get().map(|(w, tid, _)| (w, tid)) == next {
            return;
        }
        if let Some((_, _, old)) = h.watch.take() {
            let _ = UnhookWinEvent(old);
        }
        if let Some((w, tid)) = next {
            let event = EVENT_OBJECT_LOCATIONCHANGE;
            let hook = SetWinEventHook(event, event, None, Some(moved), 0, tid, WINEVENT_OUTOFCONTEXT);
            if !hook.is_invalid() {
                h.watch.set(Some((w, tid, hook)));
            }
        }
    });
}

unsafe extern "system" fn moved(
    hook: HWINEVENTHOOK, _: u32, target: HWND, object: i32, child: i32, tid: u32, _: u32,
) {
    // Ignore accessibility changes inside the window and stale queued events.
    if object != 0 || child != 0 || !HERE.with(|h| h.watch.get() == Some((target, tid, hook))) {
        return;
    }
    // Just translate the existing button. The timer handles repainting, DPI
    // and stacking, which needn't block each frame of an interactive drag.
    unsafe {
        let button = HERE.with(|h| h.button.get());
        if IsWindowVisible(button).as_bool() && IsWindowVisible(target).as_bool()
            && !IsIconic(target).as_bool() && let Some((x, y, _, _)) = spot(target)
        {
            let _ = SetWindowPos(button, None, x, y, 0, 0, SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER);
        }
    }
}

/// Keeps the button beside Task Manager's window buttons.
unsafe fn follow() {
    if !HERE.with(|h| h.enabled.get()) {
        return;
    }
    unsafe {
        let (shell, button) = HERE.with(|h| (h.shell.get(), h.button.get()));
        let target = FindWindowW(TASK_MANAGER, None).ok().filter(|t| IsWindowVisible(*t).as_bool() && !IsIconic(*t).as_bool());
        watch(target);
        let spot = target.and_then(|t| Some((t, spot(t)?)));
        let pace = match spot {
            None => {
                let _ = ShowWindow(button, SW_HIDE);
                AWAY
            }
            Some((target, (x, y, width, height))) => {
                draw(button, width, height);
                let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOSIZE;
                let (after, keep) = place_above(button, target);
                let _ = SetWindowPos(button, after, x, y, 0, 0, if keep { flags | SWP_NOZORDER } else { flags });
                let dragged = GetForegroundWindow() == target && GetAsyncKeyState(i32::from(VK_LBUTTON.0)) < 0;
                if dragged { DRAGGED } else { NEAR }
            }
        };
        if HERE.with(|h| h.pace.replace(pace)) != pace {
            SetTimer(Some(shell), 1, pace, None);
        }
    }
}

/// Position and size of the button, in pixels.
unsafe fn spot(target: HWND) -> Option<(i32, i32, i32, i32)> {
    let (mut frame, mut buttons) = (RECT::default(), RECT::default());
    // SAFETY: both calls fill in one RECT.
    unsafe {
        GetWindowRect(target, &mut frame).ok()?;
        let size = size_of::<RECT>() as u32;
        DwmGetWindowAttribute(target, DWMWA_CAPTION_BUTTON_BOUNDS, (&raw mut buttons).cast(), size).ok()?;
        let width = 40 * GetDpiForWindow(target) as i32 / 96;
        let height = buttons.bottom - buttons.top;
        // Too narrow a window has no free spot.
        (height > 0 && buttons.left > width * 4)
            .then_some((frame.left + buttons.left - width, frame.top + buttons.top, width, height))
    }
}

/// Where to put the button in the stack so that it is just above Task Manager and
/// below whatever covers it. The second value is true if it is there already.
unsafe fn place_above(button: HWND, target: HWND) -> (Option<HWND>, bool) {
    let on_top = |w| unsafe { GetWindowLongPtrW(w, GWL_EXSTYLE) } as u32 & WS_EX_TOPMOST.0 != 0;
    // Windows lets no background program put an ordinary window above the one in
    // use, so there the button has to be always on top. Only for as long as that.
    if unsafe { GetForegroundWindow() } == target {
        return (Some(HWND_TOPMOST), on_top(button) && unsafe { IsWindowVisible(button) }.as_bool());
    }
    let mut above = target;
    loop {
        above = match unsafe { GetWindow(above, GW_HWNDPREV) } {
            Ok(w) if w == button && unsafe { IsWindowVisible(w) }.as_bool() => return (None, on_top(button) == on_top(target)),
            Ok(w) if w != button && unsafe { IsWindowVisible(w) }.as_bool() => {
                // Following a window that is always on top would make this one so too.
                let after = if on_top(w) && !on_top(target) { HWND_NOTOPMOST } else { w };
                return (Some(if after == HWND_NOTOPMOST && !on_top(button) { HWND_TOP } else { after }), false);
            }
            Ok(w) => w,
            Err(_) => return (Some(if on_top(target) { HWND_TOPMOST } else { HWND_TOP }), false),
        }
    }
}

/// Paints the button if its look has changed.
unsafe fn draw(button: HWND, width: i32, height: i32) {
    let look = (width, height, HERE.with(|h| h.hovered.get()), native::dark());
    if HERE.with(|h| h.drawn.replace(Some(look))) == Some(look) {
        return;
    }
    let pixels = pixels(look);
    unsafe {
        let dc = CreateCompatibleDC(None);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                // Negative means rows from the top.
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        if let Ok(bitmap) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast::<u32>(), pixels.len());
            let before = SelectObject(dc, bitmap.into());
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
                ..Default::default()
            };
            let (size, zero) = (SIZE { cx: width, cy: height }, POINT::default());
            let _ = UpdateLayeredWindow(
                button, None, None, Some(&size), Some(dc), Some(&zero), COLORREF(0), Some(&blend), ULW_ALPHA,
            );
            SelectObject(dc, before);
            let _ = DeleteObject(bitmap.into());
        }
        let _ = DeleteDC(dc);
    }
}

/// Alpha in the top byte, and colours multiplied by it. Never fully see-through,
/// because Windows lets clicks fall through such pixels.
fn pixels((width, height, hovered, dark): (i32, i32, bool, bool)) -> Vec<u32> {
    let (grey, alpha) = (if dark { 255 } else { 0 }, if hovered { 20 } else { 1 });
    // As large as the symbols of the window buttons look.
    let side = (width * 2 / 5).min(height);
    let (left, top) = ((width - side) / 2, (height - side) / 2);
    let mark = mark::rgba(side as u32);
    (0..width * height)
        .map(|i| {
            let (x, y) = (i % width - left, i / width - top);
            let m = if (0..side).contains(&x) && (0..side).contains(&y) {
                let at = ((y * side + x) * 4) as usize;
                [mark[at], mark[at + 1], mark[at + 2], mark[at + 3]].map(u32::from)
            } else {
                [0; 4]
            };
            let under = alpha * (255 - m[3]) / 255;
            let colour = |c: u32| (c * m[3] + grey * under) / 255;
            (m[3] + under) << 24 | colour(m[0]) << 16 | colour(m[1]) << 8 | colour(m[2])
        })
        .collect()
}

unsafe extern "system" fn on_button(window: HWND, message: u32, wide: WPARAM, long: LPARAM) -> LRESULT {
    unsafe {
        match message {
            WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
            WM_MOUSEMOVE => {
                if !HERE.with(|h| h.hovered.replace(true)) {
                    let mut leave = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: window,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut leave);
                    follow();
                }
            }
            windows::Win32::UI::Controls::WM_MOUSELEAVE => {
                HERE.with(|h| h.hovered.set(false));
                follow();
            }
            WM_LBUTTONUP => tell(Event::Show),
            // It goes away with mem-manager, not by itself.
            WM_CLOSE => {}
            _ => return DefWindowProcW(window, message, wide, long),
        }
        LRESULT(0)
    }
}

unsafe fn add_tooltip(button: HWND) {
    let mut text: Vec<u16> = "Open mem-manager\0".encode_utf16().collect();
    unsafe {
        let style = WS_POPUP | WINDOW_STYLE(TTS_ALWAYSTIP);
        // Not owned by the button, or it would lift the button above other windows.
        let made = CreateWindowExW(WS_EX_TOPMOST, TOOLTIPS_CLASSW, None, style, 0, 0, 0, 0, None, None, None, None);
        let Ok(tip) = made else { return };
        let tool = TTTOOLINFOW {
            // Without the last field, which only newer versions of the control know.
            cbSize: (size_of::<TTTOOLINFOW>() - size_of::<usize>()) as u32,
            uFlags: TTF_IDISHWND | TTF_SUBCLASS,
            hwnd: button,
            uId: button.0 as usize,
            lpszText: PWSTR(text.as_mut_ptr()),
            ..Default::default()
        };
        SendMessageW(tip, TTM_ADDTOOLW, None, Some(LPARAM(&raw const tool as isize)));
    }
}

unsafe fn tray(what: windows::Win32::UI::Shell::NOTIFY_ICON_MESSAGE) {
    unsafe {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: HERE.with(|h| h.shell.get()),
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: TRAY,
            ..Default::default()
        };
        if what == NIM_DELETE {
            let _ = Shell_NotifyIconW(what, &data);
            return;
        }
        let summary = HERE.with(|h| h.summary.borrow().lock().unwrap_or_else(|e| e.into_inner()).clone());
        for (to, unit) in data.szTip.iter_mut().take(127).zip(summary.tip.encode_utf16()) {
            *to = unit;
        }
        let side = GetSystemMetrics(SM_CXSMICON).max(16);
        let key = (side, summary.number);
        let same = HERE.with(|h| h.last_icon.borrow().as_ref() == Some(&key));
        // A changed tooltip alone doesn't require a new HICON.
        if what == NIM_MODIFY && same && Shell_NotifyIconW(what, &data).as_bool() {
            return;
        }
        let mut bgra = key.1.as_deref()
            .and_then(|n| super::tray::rgba(side as u32, n))
            .unwrap_or_else(|| mark::rgba(side as u32));
        bgra.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p.swap(0, 2));
        // One bit per pixel, rows filled up to 16. The alpha above is what counts.
        let mask = vec![0u8; ((side + 15) / 16 * 2 * side) as usize];
        let icon = CreateIcon(None, side, side, 1, 32, mask.as_ptr(), bgra.as_ptr());
        if let Ok(icon) = icon {
            data.hIcon = icon;
            data.uFlags |= NIF_ICON;
            let sent = Shell_NotifyIconW(what, &data).as_bool()
                || (what == NIM_MODIFY && Shell_NotifyIconW(NIM_ADD, &data).as_bool());
            HERE.with(|h| *h.last_icon.borrow_mut() = sent.then_some(key));
            let _ = DestroyIcon(icon);
        }
    }
}

unsafe fn menu(window: HWND) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let _ = AppendMenuW(menu, MF_STRING, OPEN, w!("Open mem-manager"));
        let _ = AppendMenuW(menu, MF_STRING, QUIT, w!("Quit"));
        let _ = SetMenuDefaultItem(menu, OPEN as u32, 0);
        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        // Without the focus, the menu would not close when clicking elsewhere.
        let _ = SetForegroundWindow(window);
        let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, at.x, at.y, None, window, None);
        let _ = DestroyMenu(menu);
        match chosen.0 as usize {
            OPEN => tell(Event::Show),
            QUIT => tell(Event::Quit),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    #[ignore = "requires an interactive Windows desktop with DWM"]
    fn location_events_move_button_without_timer() {
        // Two off-screen windows. No timer or follow() runs during the test.
        unsafe {
            let make = |style, x| CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, w!("STATIC"), None, style,
                x, -2000, 800, 500, None, None, None, None,
            ).unwrap();
            let target = make(WS_OVERLAPPEDWINDOW | WS_VISIBLE, -3000);
            let button = make(WS_POPUP | WS_VISIBLE, -4000);
            HERE.with(|h| h.button.set(button));
            watch(Some(target));
            assert!(HERE.with(|h| h.watch.get().is_some()));
            for x in [-2700, -2500, -2900] {
                let start = Instant::now();
                SetWindowPos(target, None, x, -1900, 0, 0, SWP_NOZORDER | SWP_NOSIZE | SWP_NOACTIVATE).unwrap();
                let mut msg = MSG::default();
                let mut rect = RECT::default();
                loop {
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        DispatchMessageW(&msg);
                    }
                    GetWindowRect(button, &mut rect).unwrap();
                    if let Some((left, top, _, _)) = spot(target)
                        && (left, top) == (rect.left, rect.top) {
                        break;
                    }
                    assert!(start.elapsed() < Duration::from_secs(1), "missed movement");
                    std::thread::yield_now();
                }
            }
            watch(None);
            assert!(HERE.with(|h| h.watch.get().is_none()));
            DestroyWindow(button).unwrap();
            DestroyWindow(target).unwrap();
        }
    }
}

//! Names of browser extensions. Only Chrome knows which process runs which one,
//! and it says so in its Task Manager. When the user has that window open, its rows
//! are read the way a screen reader would. Nothing is pressed, scrolled or changed,
//! and rows of other processes, such as tabs, are dropped at once.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::Value;
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::Globalization::GetUserDefaultLocaleName;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation2, IUIAutomationGridPattern, TreeScope_Descendants, UIA_ControlTypePropertyId,
    UIA_DataGridControlTypeId, UIA_GridPatternId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
};
use windows::core::{BOOL, w};

use super::from_wide;
use super::icons::Icon;
use crate::model::extension::{self, Clue};
use crate::model::group::Apps;
use crate::model::role::Role;
use crate::model::snapshot::ProcessKey;

/// While a process has no name yet, and once all have one.
const SOON: Duration = Duration::from_secs(2);
const LATER: Duration = Duration::from_secs(30);

#[derive(Clone, Debug)]
struct Extension {
    id: String,
    name: String,
    folder: PathBuf,
}

type Found = Vec<(ProcessKey, Extension)>;

/// Remembers each name until its process ends.
#[derive(Default)]
pub struct Extensions {
    known: HashMap<ProcessKey, Vec<Extension>>,
    reading: Option<JoinHandle<Found>>,
    last: Option<Instant>,
}

impl Extensions {
    /// Puts the known names into `apps`, and looks for missing ones if Chrome's Task
    /// Manager is open. That happens on another thread and shows up next time.
    pub fn name(&mut self, apps: &mut Apps) {
        if let Some(done) = self.reading.take_if(|r| r.is_finished()) {
            for (key, found) in done.join().unwrap_or_default() {
                let known = self.known.entry(key).or_default();
                if !known.iter().any(|e| e.id == found.id) {
                    known.push(found);
                    known.sort_by(|a, b| a.name.cmp(&b.name));
                }
            }
        }

        let mut running = HashSet::new();
        let mut pids = HashSet::new();
        for app in apps.apps.iter_mut().filter(|a| a.is_chrome()) {
            pids.extend(app.parts.iter().flat_map(|p| &p.members).map(|m| m.key.pid));
            for m in app.parts.iter_mut().filter(|p| p.role == Role::Extension).flat_map(|p| &mut p.members) {
                running.insert(m.key);
                if let Some(known) = self.known.get(&m.key).filter(|k| !k.is_empty()) {
                    m.name = known.iter().map(|e| e.name.as_str()).collect::<Vec<_>>().join(", ");
                    m.extension = Some(known[0].id.clone());
                }
            }
        }
        self.known.retain(|k, _| running.contains(k));

        let wait = if running.iter().all(|k| self.known.contains_key(k)) { LATER } else { SOON };
        if running.is_empty() || self.reading.is_some() || self.last.is_some_and(|t| t.elapsed() < wait) {
            return;
        }
        if let Some(window) = task_manager(&pids) {
            self.last = Some(Instant::now());
            // A window handle is a number, not something the thread could free.
            let window = window.0 as usize;
            let start = std::thread::Builder::new().name("extensions".into());
            self.reading = start.spawn(move || read(window, &running)).ok();
        }
    }

    pub fn icon(&self, id: &str, side: usize) -> Option<Icon> {
        let found = self.known.values().flatten().find(|e| e.id == id)?;
        let path = found.folder.join(extension::icon(&json(&found.folder.join("manifest.json"))?, side)?);
        png(&path, side)
    }
}

/// Chrome's Task Manager window, if it is on screen. Browser windows are never
/// touched: asking them anything can make Chrome do extra work for screen readers.
fn task_manager(pids: &HashSet<u32>) -> Option<HWND> {
    struct Search<'a> {
        pids: &'a HashSet<u32>,
        found: Option<HWND>,
    }
    unsafe extern "system" fn each(window: HWND, search: LPARAM) -> BOOL {
        // SAFETY: `search` is the structure below, which outlives the enumeration.
        unsafe {
            let search = &mut *(search.0 as *mut Search);
            let mut pid = 0;
            GetWindowThreadProcessId(window, Some(&mut pid));
            if search.pids.contains(&pid) && IsWindowVisible(window).as_bool() {
                let mut title = [0u16; 64];
                GetWindowTextW(window, &mut title);
                // A web page can have the same title, but its window has a page area.
                let page = w!("Chrome_RenderWidgetHostHWND");
                if from_wide(&title) == "Task Manager - Google Chrome"
                    && FindWindowExW(Some(window), None, page, None).is_err()
                {
                    search.found = Some(window);
                }
            }
            BOOL::from(search.found.is_none())
        }
    }
    let mut search = Search { pids, found: None };
    // SAFETY: `each` runs only during this call. Stopping early counts as an error.
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&raw mut search as isize)) };
    search.found
}

fn read(window: usize, running: &HashSet<ProcessKey>) -> Found {
    let rows = grid(HWND(window as *mut _)).unwrap_or_default();
    let wanted = running.iter().map(|k| k.pid).collect();
    let clues = extension::clues(rows.iter().map(|(a, b)| (a.as_str(), b.as_str())), &wanted);
    if clues.is_empty() {
        return Vec::new();
    }
    let installed = installed();
    clues
        .into_iter()
        .filter_map(|(pid, clue)| {
            // A title counts only if an extension has that name. It could be a page.
            let (extension, _) = installed.iter().find(|(e, names)| match &clue {
                Clue::Id(id) => e.id == *id,
                Clue::Title(title) => names.contains(title),
            })?;
            Some((*running.iter().find(|k| k.pid == pid)?, extension.clone()))
        })
        .collect()
}

/// First and last column of every row: the task and its process ID.
fn grid(window: HWND) -> windows::core::Result<Vec<(String, String)>> {
    struct Com;
    impl Drop for Com {
        fn drop(&mut self) {
            // SAFETY: pairs with the successful call below, on the same thread.
            unsafe { CoUninitialize() };
        }
    }
    // SAFETY: plain COM calls. `_com` is declared first, so it is dropped last.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let _com = Com;
        let ui: IUIAutomation2 = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        // In case Chrome does not answer.
        ui.SetConnectionTimeout(2000)?;
        ui.SetTransactionTimeout(2000)?;
        let is_grid = ui.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_DataGridControlTypeId.0))?;
        let grid = ui.ElementFromHandle(window)?.FindFirst(TreeScope_Descendants, &is_grid)?;
        let grid: IUIAutomationGridPattern = grid.GetCurrentPatternAs(UIA_GridPatternId)?;
        let last = grid.CurrentColumnCount()? - 1;
        let text = |row, column| {
            let name = grid.GetItem(row, column)?.CurrentName()?;
            Ok::<_, windows::core::Error>(String::from_utf16_lossy(&name))
        };
        // If a row vanishes half way, the rest can no longer be told apart safely.
        (0..grid.CurrentRowCount()?.min(2000)).map(|row| Ok((text(row, 0)?, text(row, last)?))).collect()
    }
}

/// Every installed extension with the names it may go by.
fn installed() -> Vec<(Extension, Vec<String>)> {
    let Some(local) = std::env::var_os("LOCALAPPDATA") else { return Vec::new() };
    let mut locale = [0u16; 85];
    // SAFETY: the slice carries its own length.
    unsafe { GetUserDefaultLocaleName(&mut locale) };
    let locale = from_wide(&locale).replace('-', "_");

    let mut out = Vec::new();
    for profile in folders(&Path::new(&local).join(r"Google\Chrome\User Data")) {
        for folder in folders(&profile.join("Extensions")) {
            let Some(id) = folder.file_name().and_then(|n| n.to_str()).filter(|n| extension::is_id(n)) else { continue };
            // An update can leave the old version beside the new one for a while.
            let newest = folders(&folder).into_iter().max_by_key(|f| f.metadata().and_then(|m| m.modified()).ok());
            let Some(folder) = newest else { continue };
            let Some(manifest) = json(&folder.join("manifest.json")) else { continue };
            let default = manifest.get("default_locale").and_then(Value::as_str).unwrap_or("en");
            let mut names: Vec<String> = Vec::new();
            for language in [&locale, locale.split('_').next().unwrap_or("en"), default] {
                let messages = json(&folder.join("_locales").join(language).join("messages.json"));
                names.extend(extension::name(&manifest, messages.as_ref()).filter(|n| !names.contains(n)));
            }
            if let Some(name) = names.first().cloned() {
                out.push((Extension { id: id.into(), name, folder }, names));
            }
        }
    }
    out
}

fn folders(path: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(path).into_iter().flatten().flatten();
    entries.filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()).collect()
}

fn json(path: &Path) -> Option<Value> {
    // Some files start with a byte order mark.
    serde_json::from_str(std::fs::read_to_string(path).ok()?.trim_start_matches('\u{feff}')).ok()
}

/// A square PNG, shrunk to about `side` so that it stays smooth when drawn small.
fn png(path: &Path, side: usize) -> Option<Icon> {
    let mut decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).ok()?));
    decoder.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
    let mut reader = decoder.read_info().ok()?;
    let (width, height) = reader.info().size();
    if width != height || !(1..=1024).contains(&width) {
        return None;
    }
    let mut bytes = vec![0; reader.output_buffer_size()?];
    let frame = reader.next_frame(&mut bytes).ok()?;
    bytes.truncate(frame.buffer_size());
    let rgba: Vec<u8> = match frame.color_type {
        png::ColorType::Rgba => bytes,
        png::ColorType::GrayscaleAlpha => {
            bytes.as_chunks::<2>().0.iter().flat_map(|&[grey, alpha]| [grey, grey, grey, alpha]).collect()
        }
        _ => return None,
    };
    let width = width as usize;
    let step = (width / side.max(1)).max(1);
    let side = width / step;
    let mut out = Vec::with_capacity(side * side * 4);
    for i in 0..side * side {
        // Weighted by alpha, so see-through pixels do not bleed their colour.
        let mut sum = [0u32; 4];
        for j in 0..step * step {
            let (x, y) = (i % side * step + j % step, i / side * step + j / step);
            let at = (y * width + x) * 4;
            let alpha = u32::from(rgba[at + 3]);
            for c in 0..3 {
                sum[c] += u32::from(rgba[at + c]) * alpha;
            }
            sum[3] += alpha;
        }
        out.extend([0, 1, 2].map(|c| (sum[c] / sum[3].max(1)) as u8));
        out.push((sum[3] / (step * step) as u32) as u8);
    }
    Some(Icon { side, rgba: out })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs Chrome with its Task Manager open, so it only runs when asked for:
    /// `cargo test names_from_a_running_chrome -- --ignored --nocapture`
    #[test]
    #[ignore = "needs Chrome's Task Manager to be open"]
    fn names_from_a_running_chrome() {
        let mut sampler = crate::sampler::Sampler::new();
        let mut extensions = Extensions::default();
        for _ in 0..2 {
            let mut apps = crate::model::group::group(&sampler.sample().unwrap());
            extensions.name(&mut apps);
            match &extensions.reading {
                Some(r) => while !r.is_finished() { std::thread::sleep(Duration::from_millis(5)) },
                None => {
                    let members = apps.apps.iter().filter(|a| a.is_chrome()).flat_map(|a| &a.parts).filter(|p| p.role == Role::Extension).flat_map(|p| &p.members);
                    for m in members {
                        let icon = m.extension.as_ref().and_then(|id| extensions.icon(id, 28));
                        println!("{} {} icon {:?}", m.key.pid, m.name, icon.map(|i| i.side));
                    }
                }
            }
        }
        assert!(!extensions.known.is_empty(), "nothing was named");
    }
}

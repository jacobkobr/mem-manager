//! Turns processes into apps, and explains the parts of each app.
//!
//! What decides which app a process belongs to, first match wins:
//! 1. WebView2 belongs to the program that hosts it.
//! 2. Windows' own programs belong to Windows.
//! 3. Tools such as `node` or a console belong to the program that started them.
//! 4. A game belongs to itself, never to its launcher.
//! 5. Otherwise the Store package or the install folder decides.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use super::role::Role;
use super::snapshot::{AdapterId, Identity, Process, ProcessKey, Reading, Snapshot};

/// A sum that remembers whether part of it could not be read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sum {
    pub bytes: u64,
    pub unknown: u32,
}

impl Sum {
    pub fn add(&mut self, r: Reading) {
        match r {
            Reading::Bytes(b) => self.bytes += b,
            Reading::Unknown => self.unknown += 1,
        }
    }
}

pub type GpuSums = BTreeMap<AdapterId, Sum>;

#[derive(Clone, Debug)]
pub struct Member {
    pub cpu_ticks: Option<u64>,
    pub parent_pid: u32,
    pub commit: Reading,
    pub working_set: Reading,
    pub identity: Arc<Identity>,
    pub key: ProcessKey,
    /// File name, the services it runs, or its browser extensions.
    pub name: String,
    /// ID of its first browser extension, if known.
    pub extension: Option<String>,
    pub ram: Sum,
    pub gpu: GpuSums,
}

/// Processes of one app that do the same kind of work.
#[derive(Clone, Debug)]
pub struct Part {
    pub label: String,
    pub role: Role,
    pub ram: Sum,
    pub gpu: GpuSums,
    pub members: Vec<Member>,
}

#[derive(Clone, Debug)]
pub struct App {
    /// Stays the same between samples and between runs of the app.
    pub id: String,
    pub name: String,
    /// The process that best represents the app, for its icon and file.
    pub lead: Arc<Identity>,
    pub is_windows: bool,
    pub processes: usize,
    /// Start time of its oldest process, as a Windows FILETIME.
    pub started: u64,
    pub ram: Sum,
    /// Sum of working sets. A shared page may appear in more than one process.
    pub resident: Sum,
    pub gpu: GpuSums,
    pub parts: Vec<Part>,
}

impl App {
    pub fn shareable(&self) -> Option<u64> {
        if self.resident.unknown != 0 || self.ram.unknown != 0 { return None; }
        self.resident.bytes.checked_sub(self.ram.bytes)
    }

    pub fn is_chrome(&self) -> bool {
        self.lead.path.as_ref().is_some_and(|p| p.to_lowercase().ends_with(r"\google\chrome\application\chrome.exe"))
    }
}

#[derive(Clone, Debug, Default)]
pub struct Apps {
    pub ports: Option<super::ports::Ports>,
    /// PIDs with visible top-level windows on this desktop, if sampled.
    pub windows: Option<std::collections::HashSet<u32>>,
    /// Largest RAM first.
    pub apps: Vec<App>,
    /// Memory that Windows holds in compressed form for all apps.
    pub compressed: Sum,
    /// RAM outside known private working sets, including unreadable processes.
    /// Worked out as the remainder. Negative if readings moved between calls.
    pub unowned: i64,
    /// GPU memory of processes that are not in the process list.
    pub gpu_unmatched: GpuSums,
}

impl Apps {
    /// Only disjoint resident counters may be subtracted. File cache, GPU
    /// shared usage and per-process working sets can all overlap.
    pub fn breakdown(&self, ram: &super::snapshot::Ram) -> Vec<(&'static str, u64)> {
        let Ok(mut rest) = u64::try_from(self.unowned) else { return vec![] };
        let mut rows = Vec::new();
        for (name, bytes) in [
            ("Nonpaged pool", Some(ram.kernel_nonpaged)),
            ("Paged pool in RAM", ram.paged_resident),
            ("Modified pages", ram.modified),
        ] {
            if let Some(n) = bytes {
                let Some(left) = rest.checked_sub(n) else { return vec![] };
                rest = left;
                rows.push((name, n));
            }
        }
        // Always last, including when some counters are missing.
        rows.push(("Mapped files, shared pages and other RAM", rest));
        rows
    }
}

pub const WINDOWS: &str = "windows";
/// Stands for an extension until its name is known.
pub const UNNAMED: &str = "Unnamed extension";
const COMPRESSION: &str = "Memory Compression";

pub fn group(snap: &Snapshot) -> Apps {
    let mut out = Apps::default();
    let tree = Tree::new(&snap.processes);
    let mut gpu_of: HashMap<u32, GpuSums> = HashMap::new();
    for g in &snap.gpu {
        let sums = if tree.index.contains_key(&g.pid) {
            gpu_of.entry(g.pid).or_default()
        } else {
            &mut out.gpu_unmatched
        };
        sums.entry(g.adapter).or_default().add(g.dedicated);
    }

    let mut owned = 0u64;
    let mut members: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (i, p) in snap.processes.iter().enumerate() {
        // The idle process stands for unused processor time. It is not a program.
        if p.key.pid == 0 {
            continue;
        }
        if let Reading::Bytes(b) = p.private_ws {
            owned += b;
        }
        if p.name == COMPRESSION && p.id.path.is_none() {
            out.compressed.add(p.private_ws);
        } else {
            members.entry(tree.app_of(i, 0)).or_default().push(i);
        }
    }
    out.unowned = snap.ram.used() as i64 - owned as i64;
    // One app can be installed in two places, such as a Store part and a desktop
    // part. If people cannot tell them apart by name, they are one app here.
    let mut by_name: BTreeMap<String, (String, Vec<usize>)> = BTreeMap::new();
    for (id, list) in members {
        let name = display_name(&id, &list, &tree).to_lowercase();
        by_name.entry(name).or_insert_with(|| (id, Vec::new())).1.extend(list);
    }
    out.apps = by_name.into_values().map(|(id, list)| build(id, &list, &tree, &gpu_of)).collect();
    out.apps.sort_by(|a, b| b.ram.bytes.cmp(&a.ram.bytes).then_with(|| a.id.cmp(&b.id)));
    out
}

struct Tree<'a> {
    all: &'a [Process],
    index: HashMap<u32, usize>,
}

impl<'a> Tree<'a> {
    fn new(all: &'a [Process]) -> Self {
        Self { all, index: all.iter().enumerate().map(|(i, p)| (p.key.pid, i)).collect() }
    }

    /// The parent, if it is still the same program. Windows reuses PIDs, so a
    /// "parent" that started after its child is a stranger.
    fn parent(&self, i: usize) -> Option<usize> {
        let child = &self.all[i];
        let at = *self.index.get(&child.parent_pid)?;
        let parent = &self.all[at];
        let known = parent.key.started != 0 && child.key.started != 0;
        (at != i && known && parent.key.started <= child.key.started).then_some(at)
    }

    fn app_of(&self, i: usize, depth: u32) -> String {
        let p = &self.all[i];
        let stem = stem(&p.name).to_lowercase();
        // Processes start after their parents, so this cannot loop. The limit is
        // only there in case two start times are equal.
        let parent = self.parent(i).filter(|_| depth < 32);

        if stem == "msedgewebview2" {
            return match parent {
                Some(host) => self.app_of(host, depth + 1),
                None => "exe:msedgewebview2".into(),
            };
        }
        if TOOLS.contains(&stem.as_str())
            && let Some(host) = parent
        {
            let app = self.app_of(host, depth + 1);
            if app != WINDOWS {
                return app;
            }
        }
        if is_windows(p) && !SHELLS.contains(&stem.as_str()) {
            return WINDOWS.into();
        }
        if let Some(path) = &p.id.path {
            if let Some(game) = game_folder(path) {
                return format!("game:{game}");
            }
            if let Some(package) = package_of(p) {
                return format!("package:{package}");
            }
            if let Some(folder) = install_folder(path) {
                return format!("folder:{folder}");
            }
        }
        format!("exe:{stem}")
    }
}

/// Consoles and script runners that work for whatever started them.
const TOOLS: [&str; 20] = [
    "conhost", "openconsole", "cmd", "powershell", "pwsh", "bash", "sh", "git", "node", "python", "pythonw",
    "java", "javaw", "uv", "uvx", "crashpad_handler", "qtwebengineprocess", "npm", "deno", "bun",
];
/// Parts of Windows that a person starts and uses as apps.
const SHELLS: [&str; 4] = ["cmd", "powershell", "notepad", "taskmgr"];

/// Package family. Windows hides it for processes we may not open, but the folder
/// name holds the same parts: `Name_version_arch__publisher`.
fn package_of(p: &Process) -> Option<String> {
    if let Some(package) = &p.id.package {
        return Some(package.to_lowercase());
    }
    let path = p.id.path.as_deref()?.to_lowercase();
    let folder = path.split_once(r"\windowsapps\")?.1.split('\\').next()?;
    let (rest, publisher) = folder.rsplit_once("__")?;
    Some(format!("{}_{publisher}", rest.split('_').next()?))
}

fn is_windows(p: &Process) -> bool {
    let Some(path) = &p.id.path else {
        // Kernel processes have no file, and their names have no extension.
        return p.key.pid <= 4 || !p.name.contains('.') || !p.id.services.is_empty() || p.key.pid < 1000;
    };
    let path = path.to_lowercase();
    let rest = path.get(2..).unwrap_or("");
    let package = package_of(p).unwrap_or_default();
    rest.starts_with(r"\windows\")
        || rest.starts_with(r"\programdata\microsoft\windows defender\")
        || rest.starts_with(r"\program files\windows defender")
        || package.starts_with("microsoftwindows.")
        || package.starts_with("microsoft.windows.")
        || package.starts_with("microsoft.sechealthui")
        || package.starts_with("microsoft.widgetsplatformruntime")
        || package.starts_with("microsoft.startexperiencesapp")
}

/// `steamapps\common\Some Game` -> `some game`.
fn game_folder(path: &str) -> Option<String> {
    const LIBRARIES: [&str; 6] = [
        r"\steamapps\common\", r"\epic games\", r"\xboxgames\", r"\gog galaxy\games\", r"\gog games\", r"\ea games\",
    ];
    let path = path.to_lowercase();
    LIBRARIES.iter().find_map(|library| {
        let rest = path.split_once(library)?.1;
        let (folder, _) = rest.split_once('\\')?;
        // The Epic launcher sits next to the games it installs.
        (folder != "launcher").then(|| folder.to_string())
    })
}

/// The part of a path that names the app: `google\chrome`, `steam`. The same app
/// may keep files under several base folders, so the base is left out.
fn install_folder(path: &str) -> Option<String> {
    const BASES: [&str; 7] = [
        r"\program files\", r"\program files (x86)\", r"\appdata\local\programs\", r"\appdata\locallow\",
        r"\appdata\local\", r"\appdata\roaming\", r"\programdata\",
    ];
    /// Folders that hold several apps of one maker.
    const MAKERS: [&str; 17] = [
        "google", "microsoft", "adobe", "elgato", "nvidia corporation", "amd", "common files", "bravesoftware",
        "jetbrains", "autodesk", "logitech", "mozilla", "blender foundation", "samsung", "hp", "python", "vivaldi",
    ];
    let path = path.to_lowercase();
    if let Some((_, rest)) = path.rsplit_once(r"\node_modules\") {
        let mut parts = rest.split('\\');
        let first = parts.next()?;
        return Some(if first.starts_with('@') { format!("{first}\\{}", parts.next()?) } else { first.into() });
    }
    let rest = BASES.iter().find_map(|base| path.split_once(base).map(|(_, rest)| rest))?;
    let folders: Vec<&str> = rest.split('\\').collect();
    let folders = &folders[..folders.len() - 1];
    match *folders {
        [] => None,
        ["temp", ..] => None,
        ["common files", app, ..] => Some(app.into()),
        [maker, app, ..] if MAKERS.contains(&maker) => Some(format!("{maker}\\{app}")),
        [app, ..] => Some(app.into()),
    }
}

fn stem(name: &str) -> &str {
    match name.len().checked_sub(4).and_then(|n| name.split_at_checked(n)) {
        Some((stem, ext)) if ext.eq_ignore_ascii_case(".exe") => stem,
        _ => name,
    }
}

/// Letters and digits only, to compare `Stream Deck` with `StreamDeck`.
fn squash(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// The process that best represents an app.
fn lead(id: &str, list: &[usize], tree: &Tree) -> usize {
    // `folder:google\chrome` -> `chrome`, `package:openai.codex_2p2n` -> `codex`.
    let folder = match id.strip_prefix("package:") {
        Some(package) => squash(package.split('_').next().and_then(|n| n.rsplit('.').next()).unwrap_or("")),
        None => squash(last_part(id)),
    };
    list
        .iter()
        .copied()
        .max_by_key(|&i| {
            let p = &tree.all[i];
            let name = stem(&p.name);
            let matches = |s: &str| !folder.is_empty() && squash(s) == folder;
            let mut score = 0;
            score += 16 * i32::from(matches(name) || p.id.product.as_deref().is_some_and(matches));
            score += 8 * i32::from(!TOOLS.contains(&name.to_lowercase().as_str()));
            score += 4 * i32::from(p.id.services.is_empty());
            score += 2 * i32::from(p.id.role == Role::Main);
            score += i32::from(!tree.parent(i).is_some_and(|q| list.contains(&q)));
            (score, std::cmp::Reverse(p.key.started))
        })
        .expect("an app has at least one process")
}

fn last_part(id: &str) -> &str {
    id.rsplit(['\\', ':']).next().unwrap_or("")
}

fn display_name(id: &str, list: &[usize], tree: &Tree) -> String {
    if id == WINDOWS { "Windows".into() } else { app_name(&tree.all[lead(id, list, tree)], last_part(id)) }
}

fn build(id: String, list: &[usize], tree: &Tree, gpu_of: &HashMap<u32, GpuSums>) -> App {
    let is_windows = id == WINDOWS;
    let lead = &tree.all[lead(&id, list, tree)];
    let is_browser = ["chrome", "msedge", "firefox", "brave", "opera", "vivaldi"]
        .contains(&stem(&lead.name).to_lowercase().as_str());

    let mut app = App {
        name: display_name(&id, list, tree),
        id,
        lead: lead.id.clone(),
        is_windows,
        processes: list.len(),
        started: list.iter().map(|&i| tree.all[i].key.started).filter(|&s| s != 0).min().unwrap_or(0),
        ram: Sum::default(),
        resident: Sum::default(),
        gpu: GpuSums::new(),
        parts: Vec::new(),
    };
    for &i in list {
        let p = &tree.all[i];
        let gpu = gpu_of.get(&p.key.pid).cloned().unwrap_or_default();
        let label = if is_windows {
            windows_part(p).to_string()
        } else {
            part_label(p, lead, is_browser)
        };
        let at = app.parts.iter().position(|x| x.label == label).unwrap_or_else(|| {
            app.parts.push(Part {
                label,
                role: p.id.role,
                ram: Sum::default(),
                gpu: GpuSums::new(),
                members: Vec::new(),
            });
            app.parts.len() - 1
        });
        let part = &mut app.parts[at];
        let mut ram = Sum::default();
        ram.add(p.private_ws);
        for (into_ram, into_gpu) in [(&mut app.ram, &mut app.gpu), (&mut part.ram, &mut part.gpu)] {
            into_ram.bytes += ram.bytes;
            into_ram.unknown += ram.unknown;
            for (adapter, sum) in &gpu {
                let total = into_gpu.entry(*adapter).or_default();
                total.bytes += sum.bytes;
                total.unknown += sum.unknown;
            }
        }
        app.resident.add(p.working_set);
        part.members.push(Member {
            cpu_ticks: p.cpu_ticks,
            parent_pid: p.parent_pid,
            commit: p.commit,
            working_set: p.working_set,
            identity: p.id.clone(),
            key: p.key,
            name: member_name(p),
            extension: None,
            ram,
            gpu,
        });
    }
    for part in &mut app.parts {
        part.members.sort_by(|a, b| b.ram.bytes.cmp(&a.ram.bytes).then(a.key.pid.cmp(&b.key.pid)));
    }
    app.parts.sort_by(|a, b| b.ram.bytes.cmp(&a.ram.bytes).then_with(|| a.label.cmp(&b.label)));
    app
}

fn app_name(p: &Process, folder: &str) -> String {
    if let Some(game) = &p.id.game {
        return tidy(game);
    }
    // Programs that ship with Windows all carry the product name of Windows. A
    // name without a capital or a space, like `some-service`, is a file name.
    let is_name = |s: &&str| {
        !squash(s).starts_with("microsoftwindows") && s.chars().any(|c| c.is_uppercase() || c == ' ')
    };
    let own = p.id.product.as_deref().filter(is_name).or(p.id.description.as_deref().filter(is_name));
    if let Some(name) = own.map(tidy).filter(|s| !s.is_empty()) {
        return name;
    }
    // Folders are usually named by a person. `Maker.App_1.0_x64__hash` -> `App`.
    let path = p.id.path.as_deref().unwrap_or("");
    let store = path.split_once(r"\WindowsApps\").and_then(|(_, rest)| rest.split('_').next()?.rsplit('.').next());
    store.or(path.split('\\').find(|part| part.eq_ignore_ascii_case(folder))).unwrap_or(stem(&p.name)).into()
}

fn tidy(name: &str) -> String {
    let clean: String = name.chars().filter(|c| !matches!(c, '®' | '™' | '©')).collect();
    clean.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn member_name(p: &Process) -> String {
    if p.id.role == Role::Extension {
        UNNAMED.into()
    } else if p.id.services.is_empty() {
        p.name.clone()
    } else {
        p.id.services.join(", ")
    }
}

fn part_label(p: &Process, lead: &Process, is_browser: bool) -> String {
    let webview = p.name.eq_ignore_ascii_case("msedgewebview2.exe");
    let label = match p.id.role {
        Role::Page if is_browser => "Tabs",
        Role::Page if webview => "Web content",
        Role::Page => "Pages",
        Role::Extension => "Extensions",
        Role::Graphics => "Graphics",
        Role::Network => "Network",
        Role::Sound => "Sound",
        Role::Video => "Video",
        Role::Storage => "Storage",
        Role::Helper => "Helpers",
        Role::CrashReporter => "Crash reporting",
        Role::Main => {
            let name = stem(&p.name).to_lowercase();
            if p.name.eq_ignore_ascii_case(&lead.name) {
                "Main program"
            } else if webview {
                "Web content"
            } else if name == "crashpad_handler" {
                "Crash reporting"
            } else if ["conhost", "openconsole"].contains(&name.as_str()) {
                "Console windows"
            } else if !p.id.services.is_empty() {
                "Background services"
            } else {
                let windows = |s: &&str| !s.is_empty();
                return p.id.description.as_deref().filter(windows).map_or_else(|| stem(&p.name).into(), tidy);
            }
        }
    };
    label.into()
}

fn windows_part(p: &Process) -> &'static str {
    let path = p.id.path.as_deref().unwrap_or("").to_lowercase();
    match stem(&p.name).to_lowercase().as_str() {
        "dwm" | "csrss" => "Drawing the screen",
        "explorer" | "startmenuexperiencehost" | "shellexperiencehost" | "shellhost" | "sihost" | "searchhost"
        | "textinputhost" | "widgets" | "widgetboard" | "widgetservice" | "msedgewebview2" | "ctfmon" => {
            "Desktop and taskbar"
        }
        "searchindexer" | "searchprotocolhost" | "searchfilterhost" => "File indexing",
        "lsass" | "lsaiso" | "secure system" => "Security",
        "svchost" => "Background services",
        _ if path.contains("defender") || path.contains("securityhealth") => "Security",
        _ if path.contains(r"\driverstore\") => "Drivers",
        _ if !p.id.services.is_empty() => "Background services",
        _ => "System",
    }
}

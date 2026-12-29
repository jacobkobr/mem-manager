//! Match sign-in registrations to executable paths, never to display names.
//! Windows keeps the command and its Task Manager approval separately.
use crate::model::group::Apps;
use std::{
    collections::HashMap,
    time::{SystemTime, UNIX_EPOCH},
};
use windows_registry::{CURRENT_USER, Key, LOCAL_MACHINE, Type};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const WOW_RUN: &str = r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run";
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Entry {
    pub name: String,
    pub user: bool,
    source: &'static str,
    command: String,
    path: String,
    state: u8,
}

fn expand(s: &str) -> String {
    let mut parts = s.split('%');
    let mut result = parts.next().unwrap_or_default().to_owned();
    while let Some(var) = parts.next() {
        let Some(rest) = parts.next() else { return s.to_owned() };
        let Ok(value) = std::env::var(var) else {
            return s.to_owned();
        };
        result.push_str(&value);
        result.push_str(rest);
    }
    result
}

fn target(command: &str) -> Option<String> {
    let lower = command.trim().to_lowercase();
    let path = if let Some(q) = lower.strip_prefix('"') {
        q.split_once('"')?.0
    } else {
        let end = lower.find(".exe")? + 4;
        if !lower[end..].is_empty() && !lower[end..].starts_with(char::is_whitespace) {
            return None;
        }
        &lower[..end]
    };
    if !path.ends_with(".exe") || path.as_bytes().get(1..3) != Some(b":\\") {
        return None;
    }
    Some(path.to_owned())
}

fn state(root: &Key, source: &str, name: &str) -> Option<u8> {
    let value = root
        .open(format!(r"{APPROVED}\{source}"))
        .and_then(|k| k.get_value(name));
    match value {
        // No override means the Run entry is active.
        Err(e) if e.code().0 as u32 == 0x80070002 => Some(2),
        Ok(v) if v.ty() == Type::Bytes && v.len() == 12 && v[1..4] == [0; 3] && matches!(v[0], 2 | 3 | 6 | 7) => {
            Some(v[0])
        }
        _ => None,
    }
}

fn shortcut(path: &std::path::Path) -> Option<String> {
    use windows::{
        Win32::{
            System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ},
            UI::Shell::{IShellLinkW, SLGP_RAWPATH, ShellLink},
        },
        core::{HSTRING, Interface},
    };
    // SAFETY: read only the stored target. Never resolve, launch, or save the link.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        link.cast::<IPersistFile>()
            .ok()?
            .Load(&HSTRING::from(path.as_os_str()), STGM_READ)
            .ok()?;
        let mut buf = [0u16; 1024];
        link.GetPath(&mut buf, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)
            .ok()?;
        String::from_utf16(&buf[..buf.iter().position(|&u| u == 0)?]).ok()
    }
}

fn folder(user: bool) -> Option<std::path::PathBuf> {
    use windows::Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{FOLDERID_CommonStartup, FOLDERID_Startup, KF_FLAG_DONT_VERIFY, SHGetKnownFolderPath},
    };
    let id = if user { FOLDERID_Startup } else { FOLDERID_CommonStartup };
    // SAFETY: the known-folder API allocates a terminated string for the caller.
    unsafe {
        let p = SHGetKnownFolderPath(&id, KF_FLAG_DONT_VERIFY, None).ok()?;
        let path = p.to_string().ok();
        CoTaskMemFree(Some(p.as_ptr().cast()));
        path.filter(|s| s.as_bytes().get(1..3) == Some(b":\\")).map(Into::into)
    }
}

impl Entry {
    fn read_folder(root: &Key, user: bool, entries: &mut Vec<Self>) {
        let Some(dir) = folder(user) else { return };
        let Ok(files) = dir.read_dir() else { return };
        for file in files.flatten() {
            let Ok(name) = file.file_name().into_string() else {
                continue;
            };
            if !name.to_ascii_lowercase().ends_with(".lnk") {
                continue;
            }
            let source = "StartupFolder";
            let Some(state) = state(root, source, &name) else {
                continue;
            };
            let Some(command) = shortcut(&file.path()) else {
                continue;
            };
            let Some(path) = target(&expand(&command)) else {
                continue;
            };
            entries.push(Self {
                name,
                user,
                source,
                command,
                path,
                state,
            });
        }
    }

    pub fn enabled(&self) -> bool {
        self.state & 1 == 0
    }

    pub fn label(&self) -> &'static str {
        if !self.user {
            "Windows startup settings"
        } else if self.enabled() {
            "Disable startup"
        } else {
            "Enable startup"
        }
    }

    pub fn action(&self, index: usize) -> super::Action {
        if self.user {
            super::Action::ToggleStartup(index)
        } else {
            super::Action::StartupSettings
        }
    }

    fn matches(&self, path: &str, package: Option<&str>) -> bool {
        if self.path == path {
            return true;
        }
        // Squirrel launchers sit one directory above versioned executables.
        if let Some(base) = self.path.strip_suffix(r"\update.exe")
            && let Some((version, file)) = path
                .strip_prefix(base)
                .and_then(|p| p.strip_prefix('\\'))
                .and_then(|p| p.split_once('\\'))
            && version.starts_with("app-")
            && !file.contains('\\')
        {
            let command = self.command.to_lowercase();
            return command.split_once("--processstart ").is_some_and(|(_, tail)| {
                tail.split_whitespace()
                    .next()
                    .is_some_and(|arg| arg.trim_matches('"') == file)
            });
        }
        if let Some(package) = package
            && let Some((folder, file)) = self.path.rsplit_once('\\')
        {
            return folder.ends_with(&format!(r"\windowsapps\{}", package.to_lowercase()))
                && path.rsplit_once('\\').is_some_and(|(_, exe)| exe == file);
        }
        false
    }

    fn read_run(root: &Key, user: bool, source: &'static str, entries: &mut Vec<Self>) {
        let key = if source == "Run32" { WOW_RUN } else { RUN };
        let Ok(key) = root.open(key) else { return };
        let Ok(values) = key.values() else { return };
        for (name, value) in values {
            let expand_vars = value.ty() == Type::ExpandString;
            let Ok(command) = String::try_from(value) else { continue };
            let path = if expand_vars {
                target(&expand(&command))
            } else {
                target(&command)
            };
            if let (Some(path), Some(state)) = (path, state(root, source, &name)) {
                entries.push(Self {
                    name,
                    user,
                    source,
                    command,
                    path,
                    state,
                });
            }
        }
    }

    // Only change recognised per-user approvals. Leave commands and shortcuts intact.
    fn set(&self, root: &Key, on: bool) -> bool {
        if !self.user || state(root, self.source, &self.name) != Some(self.state) {
            return false;
        }
        let current = match self.source {
            "Run" => root.open(RUN).and_then(|k| k.get_string(&self.name)).ok(),
            "StartupFolder" => folder(true).and_then(|dir| shortcut(&dir.join(&self.name))),
            _ => None,
        };
        if current.as_ref() != Some(&self.command) {
            return false;
        }
        write_approval(root, self.source, &self.name, self.state, on)
    }
}

fn write_approval(root: &Key, source: &str, name: &str, old: u8, on: bool) -> bool {
    let mut bytes = [0u8; 12];
    bytes[0] = (old & !1) | u8::from(!on);
    if !on {
        let ticks = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
            / 100
            + 116444736000000000;
        bytes[4..].copy_from_slice(&(ticks as u64).to_le_bytes());
    }
    root.create(format!(r"{APPROVED}\{source}"))
        .and_then(|k| k.set_bytes(name, Type::Bytes, &bytes))
        .is_ok()
        && state(root, source, name) == Some(bytes[0])
}

pub(super) fn own_enabled() -> bool {
    state(CURRENT_USER, "Run", "mem-manager").is_some_and(|s| s & 1 == 0)
}

pub(super) fn enable_own() {
    if let Some(s @ (3 | 7)) = state(CURRENT_USER, "Run", "mem-manager") {
        write_approval(CURRENT_USER, "Run", "mem-manager", s, true);
    }
}

#[derive(Default)]
pub(super) struct Catalog {
    pub entries: Vec<Entry>,
    by_app: HashMap<String, Vec<usize>>,
}

impl Catalog {
    pub fn read() -> Self {
        let mut catalog = Self::default();
        Entry::read_run(CURRENT_USER, true, "Run", &mut catalog.entries);
        Entry::read_run(LOCAL_MACHINE, false, "Run", &mut catalog.entries);
        Entry::read_run(LOCAL_MACHINE, false, "Run32", &mut catalog.entries);
        use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
        // SAFETY: balance each successful initialization on the sampler thread.
        if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok() {
            Entry::read_folder(CURRENT_USER, true, &mut catalog.entries);
            Entry::read_folder(LOCAL_MACHINE, false, &mut catalog.entries);
            unsafe { CoUninitialize() };
        }
        catalog
    }

    pub fn index(&mut self, apps: &Apps) {
        self.by_app.clear();
        if self.entries.is_empty() {
            return;
        }
        for app in apps.apps.iter().filter(|a| !a.is_windows) {
            for m in app.parts.iter().flat_map(|p| &p.members) {
                let Some(path) = m.identity.path.as_ref() else { continue };
                let path = path.to_lowercase();
                for (i, e) in self.entries.iter().enumerate() {
                    if e.matches(&path, m.identity.package.as_deref()) {
                        let ids = self.by_app.entry(app.id.clone()).or_default();
                        if !ids.contains(&i) {
                            ids.push(i);
                        }
                    }
                }
            }
        }
    }

    pub fn ids(&self, id: &str) -> &[usize] {
        self.by_app.get(id).map(Vec::as_slice).unwrap_or_default()
    }

    pub fn toggle(&self, index: usize) -> bool {
        self.entries
            .get(index)
            .is_some_and(|e| e.set(CURRENT_USER, !e.enabled()))
    }
}

pub(super) fn settings() -> bool {
    use windows::{
        Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
        core::w,
    };
    // SAFETY: fixed Settings URI, no startup command is ever run.
    unsafe { ShellExecuteW(None, None, w!("ms-settings:startupapps"), None, None, SW_SHOWNORMAL).0 as usize > 32 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_only_the_matching_approval() {
        let key = format!(r"Software\mem-manager-startup-test-{}", std::process::id());
        let root = CURRENT_USER.create(&key).unwrap();
        let run = root.create(RUN).unwrap();
        let command = r#""C:\Example app\Update.exe" --processStart Example.exe"#;
        run.set_string("Example", command).unwrap();
        let read = || {
            let mut entries = vec![];
            Entry::read_run(&root, true, "Run", &mut entries);
            entries.pop().unwrap()
        };
        let entry = read();
        assert!(entry.enabled());
        assert!(entry.matches(r"c:\example app\app-1.2\example.exe", None));
        assert!(!entry.matches(r"c:\other\app-1.2\example.exe", None));
        assert!(entry.set(&root, false));
        assert!(!read().enabled());
        assert_eq!(run.get_string("Example").unwrap(), command);
        assert!(!entry.set(&root, false));
        assert!(read().set(&root, true));
        let mut machine = read();
        machine.user = false;
        assert!(!machine.set(&root, false));
        run.set_string("Example", r"D:\changed.exe").unwrap();
        assert!(!entry.set(&root, false));
        let approval = root.create(format!(r"{APPROVED}\Run")).unwrap();
        approval.set_bytes("Example", Type::Bytes, &[2, 0]).unwrap();
        assert!(state(&root, "Run", "Example").is_none());
        CURRENT_USER.remove_tree(key).unwrap();
    }

    #[test]
    fn matches_full_paths_not_executable_names() {
        assert_eq!(
            target(r#" "C:\My App\app.exe" /quiet"#).as_deref(),
            Some(r"c:\my app\app.exe")
        );
        assert_eq!(target(r"D:\My App\app.EXE -x").as_deref(), Some(r"d:\my app\app.exe"));
        assert!(target("app.exe").is_none());
        assert!(target(r"C:\path\app.exe.bak").is_none());
    }

    #[test]
    fn grouped_processes_share_one_startup_control() {
        let snap = crate::model::recording::read(include_str!("../../tests/recordings/desktop.tsv")).unwrap();
        let apps = crate::model::group::group(&snap);
        let app = apps.apps.iter().find(|a| a.name == "Discord").unwrap();
        let path = app.lead.path.as_ref().unwrap().to_lowercase();
        let mut catalog = Catalog::default();
        catalog.entries.push(Entry {
            name: "Example".into(),
            user: true,
            source: "Run",
            command: path.clone(),
            path,
            state: 2,
        });
        catalog.index(&apps);
        assert_eq!(catalog.ids(&app.id), &[0]);
        assert_eq!(catalog.by_app.len(), 1);
        assert_eq!(catalog.entries[0].label(), "Disable startup");
        catalog.entries[0].state = 3;
        assert_eq!(catalog.entries[0].label(), "Enable startup");
        assert!(!catalog.entries[0].enabled());

        use crate::{
            model::format::Clock,
            ui::{App, Data, Env, theme},
        };
        let ctx = egui::Context::default();
        ctx.set_fonts(theme::fonts().unwrap());
        let env = Env {
            clock: Clock {
                offset: 0,
                hour24: true,
            },
            dark: true,
            motion: false,
        };
        let mut view = App::new(env, Default::default(), Default::default());
        view.restyle(&ctx);
        view.startup = catalog;
        view.open.insert(app.id.clone());
        view.receive(Data {
            at: 100,
            ram: snap.ram,
            adapters: snap.adapters,
            apps,
            problems: vec![],
            took: 0.,
        });
        for (state, label) in [(2, "Disable startup"), (3, "Enable startup")] {
            view.startup.entries[0].state = state;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(460., 900.))),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| view.ui(ui));
            out.textures_delta.clear();
            let drawn = |text: &str| {
                out.shapes
                    .iter()
                    .any(|s| matches!(&s.shape,egui::Shape::Text(t) if t.galley.job.text==text))
            };
            assert!(drawn(label));
            assert_eq!(drawn(theme::glyph::STARTUP), state == 2);
        }
    }
}

//! Who a process is: file, product, Store package, game, role and services. None
//! of it changes while a process runs, so each process is looked up once.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::path::Path;
use std::sync::Arc;

use windows::Wdk::System::SystemInformation::{NtQuerySystemInformation, SYSTEM_INFORMATION_CLASS};
use windows::Wdk::System::Threading::{NtQueryInformationProcess, ProcessCommandLineInformation};
use windows::Win32::Foundation::{ERROR_SUCCESS, HANDLE, UNICODE_STRING};
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, QueryDosDeviceW, VerQueryValueW,
};
use windows::Win32::Storage::Packaging::Appx::GetPackageFamilyName;
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::core::{HSTRING, PWSTR};

use super::processes::RawProcess;
use super::{Handle, from_wide, services};
use crate::model::role::Role;
use crate::model::snapshot::{Identity, ProcessKey};

/// What a file says about itself. Shared by all processes of one executable.
#[derive(Clone, Default)]
struct FileInfo {
    version: Option<String>,
    product: Option<String>,
    description: Option<String>,
    game: Option<String>,
}

#[derive(Default)]
pub struct Identities {
    by_process: HashMap<ProcessKey, Arc<Identity>>,
    by_path: HashMap<String, FileInfo>,
    /// `\Device\HarddiskVolume3` and the like, with their drive letters.
    drives: Vec<(String, String)>,
}

impl Identities {
    /// One identity for each process, in the same order.
    pub fn resolve(&mut self, running: &[RawProcess]) -> Vec<Arc<Identity>> {
        let mut services = None;
        let out = running
            .iter()
            .map(|p| {
                if let Some(known) = self.by_process.get(&p.key) {
                    return known.clone();
                }
                // Only asked for when something new has started.
                let services = services.get_or_insert_with(services::by_pid);
                let mut id = self.look_up(p.key.pid);
                id.services = services.remove(&p.key.pid).unwrap_or_default();
                let id = Arc::new(id);
                self.by_process.insert(p.key, id.clone());
                id
            })
            .collect();

        // Forget what has exited, so the caches cannot grow for ever.
        let keys: HashSet<ProcessKey> = running.iter().map(|p| p.key).collect();
        self.by_process.retain(|k, _| keys.contains(k));
        let paths: HashSet<&String> = self.by_process.values().filter_map(|i| i.path.as_ref()).collect();
        self.by_path.retain(|k, _| paths.contains(k));
        out
    }

    fn look_up(&mut self, pid: u32) -> Identity {
        let mut id = Identity::default();
        // PIDs 0 and 4 are the idle process and the kernel. Neither has a file.
        if pid <= 4 {
            return id;
        }
        // SAFETY: asks for the lowest access that works.
        if let Ok(h) = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) } {
            let h = Handle(h);
            id.path = image_path(h.0);
            id.package = package_family(h.0);
            id.role = role(h.0);
        }
        if id.path.is_none() {
            id.path = self.path_without_access(pid);
        }
        if let Some(path) = &id.path {
            let file = self.by_path.entry(path.clone()).or_insert_with(|| {
                let (product, description, version) = version_info(path);
                FileInfo { version, product, description, game: steam_game(path) }
            });
            id.version = file.version.clone();
            id.product = file.product.clone();
            id.description = file.description.clone();
            id.game = file.game.clone();
        }
        id
    }

    /// Path of a process we may not open, such as a service. Windows gives it in
    /// device form. `SystemProcessIdInformation` is not documented; without it the
    /// process only loses its path.
    fn path_without_access(&mut self, pid: u32) -> Option<String> {
        const SYSTEM_PROCESS_ID_INFORMATION: SYSTEM_INFORMATION_CLASS = SYSTEM_INFORMATION_CLASS(88);
        #[repr(C)]
        struct Query {
            pid: usize,
            image: UNICODE_STRING,
        }
        let mut buf = vec![0u16; 2048];
        let mut query = Query {
            pid: pid as usize,
            image: UNICODE_STRING {
                Length: 0,
                MaximumLength: (buf.len() * 2) as u16,
                Buffer: PWSTR(buf.as_mut_ptr()),
            },
        };
        // SAFETY: the structure carries the real size of the text buffer.
        let status = unsafe {
            NtQuerySystemInformation(
                SYSTEM_PROCESS_ID_INFORMATION,
                (&raw mut query).cast::<c_void>(),
                size_of::<Query>() as u32,
                std::ptr::null_mut(),
            )
        };
        status.ok().ok()?;
        let device_path = String::from_utf16_lossy(buf.get(..usize::from(query.image.Length) / 2)?);
        if self.drives.is_empty() {
            self.drives = drives();
        }
        self.drives.iter().find_map(|(device, letter)| {
            let rest = device_path.strip_prefix(device.as_str())?;
            rest.starts_with('\\').then(|| format!("{letter}{rest}"))
        })
    }
}

fn drives() -> Vec<(String, String)> {
    (b'A'..=b'Z')
        .filter_map(|c| {
            let letter = format!("{}:", c as char);
            let mut buf = [0u16; 512];
            // SAFETY: the slice carries its own length.
            let len = unsafe { QueryDosDeviceW(&HSTRING::from(&letter), Some(&mut buf)) };
            (len > 0).then(|| (from_wide(&buf), letter))
        })
        .collect()
}

fn role(h: HANDLE) -> Role {
    command_line(h).as_deref().map(Role::from_command_line).unwrap_or(Role::Main)
}

/// Only derive short labels in memory. Never log or persist launch arguments.
pub(super) fn command_line(h: HANDLE) -> Option<String> {
    let mut buf = vec![0u64; 512];
    for _ in 0..2 {
        let mut needed = 0u32;
        // SAFETY: the length passed is the real size of the buffer. Windows puts a
        // `UNICODE_STRING` at the start, pointing at text in the same buffer.
        unsafe {
            let status = NtQueryInformationProcess(
                h,
                ProcessCommandLineInformation,
                buf.as_mut_ptr().cast::<c_void>(),
                (buf.len() * 8) as u32,
                &mut needed,
            );
            if status.is_ok() {
                let text = buf.as_ptr().cast::<UNICODE_STRING>().read();
                if text.Buffer.is_null() {
                    return None;
                }
                let text = std::slice::from_raw_parts(text.Buffer.0, usize::from(text.Length) / 2);
                return Some(String::from_utf16_lossy(text));
            }
        }
        if needed as usize <= buf.len() * 8 {
            break;
        }
        buf.resize((needed as usize).div_ceil(8), 0);
    }
    None
}

/// The name Steam shows for a game, from the manifest beside its folder.
fn steam_game(path: &str) -> Option<String> {
    let at = path.to_ascii_lowercase().find("\\steamapps\\common\\")?;
    let library = Path::new(path.get(..at + "\\steamapps".len())?);
    let folder = path.get(at + "\\steamapps\\common\\".len()..)?.split('\\').next()?;
    std::fs::read_dir(library).ok()?.flatten().find_map(|entry| {
        let name = entry.file_name();
        let name = name.to_str()?;
        if !name.starts_with("appmanifest_") || !name.ends_with(".acf") {
            return None;
        }
        let text = std::fs::read_to_string(entry.path()).ok()?;
        let value = |key: &str| {
            text.lines().find_map(|line| {
                let mut parts = line.trim().split('"').filter(|s| !s.trim().is_empty());
                (parts.next()? == key).then(|| parts.next()).flatten()
            })
        };
        value("installdir")?.eq_ignore_ascii_case(folder).then(|| value("name").map(str::to_string)).flatten()
    })
}

pub(crate) fn image_path(h: HANDLE) -> Option<String> {
    let mut buf = vec![0u16; 1024];
    loop {
        let mut len = buf.len() as u32;
        // SAFETY: `len` is the real size of the buffer.
        let done = unsafe { QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len) };
        match done {
            Ok(()) => return Some(from_wide(&buf)).filter(|s| !s.is_empty()),
            // The longest path Windows supports is 32,767 characters.
            Err(_) if buf.len() < 32 * 1024 => buf.resize(32 * 1024, 0),
            Err(_) => return None,
        }
    }
}

fn package_family(h: HANDLE) -> Option<String> {
    // PACKAGE_FAMILY_NAME_MAX_LENGTH is 64, plus the final zero.
    let mut buf = [0u16; 128];
    let mut len = buf.len() as u32;
    // SAFETY: `len` is the real size of the buffer. Ordinary programs return an error.
    let status = unsafe { GetPackageFamilyName(h, &mut len, Some(PWSTR(buf.as_mut_ptr()))) };
    (status == ERROR_SUCCESS).then(|| from_wide(&buf))
}

/// Product name, file description and version, when present.
fn version_info(path: &str) -> (Option<String>, Option<String>, Option<String>) {
    let path = HSTRING::from(path);
    // SAFETY: `block` has the size Windows asked for, and every pointer returned
    // by `VerQueryValueW` points into it and is used while it is alive.
    unsafe {
        let size = GetFileVersionInfoSizeW(&path, None);
        if size == 0 {
            return (None, None, None);
        }
        let mut block = vec![0u8; size as usize];
        if GetFileVersionInfoW(&path, None, size, block.as_mut_ptr().cast()).is_err() {
            return (None, None, None);
        }

        let query = |key: &str| -> Option<(*const c_void, u32)> {
            let mut value: *mut c_void = std::ptr::null_mut();
            let mut len = 0u32;
            let found = VerQueryValueW(block.as_ptr().cast(), &HSTRING::from(key), &mut value, &mut len);
            (found.as_bool() && !value.is_null() && len > 0).then_some((value.cast_const(), len))
        };

        // The file lists the languages it has; US English is the usual fallback.
        let mut languages = Vec::new();
        if let Some((value, bytes)) = query(r"\VarFileInfo\Translation") {
            let pairs = value.cast::<[u16; 2]>();
            languages.extend((0..bytes as usize / 4).map(|i| pairs.add(i).read_unaligned()));
        }
        languages.extend([[0x0409, 0x04b0], [0x0409, 0x04e4]]);

        let text = |field: &str| {
            languages.iter().find_map(|[lang, page]| {
                let (value, chars) = query(&format!(r"\StringFileInfo\{lang:04x}{page:04x}\{field}"))?;
                let text = std::slice::from_raw_parts(value.cast::<u16>(), chars as usize);
                Some(from_wide(text).trim().to_string()).filter(|s| !s.is_empty())
            })
        };
        (text("ProductName"), text("FileDescription"), text("FileVersion"))
    }
}

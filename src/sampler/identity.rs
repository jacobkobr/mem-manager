//! Who a process is: file path, product name and Store package. These never
//! change while a process runs, so each is looked up once.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;

use windows::Win32::Foundation::{ERROR_SUCCESS, HANDLE};
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows::Win32::Storage::Packaging::Appx::GetPackageFamilyName;
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::core::{HSTRING, PWSTR};

use super::processes::RawProcess;
use super::{Handle, from_wide};
use crate::model::snapshot::ProcessKey;

#[derive(Clone, Debug, Default)]
pub struct Identity {
    pub path: Option<String>,
    pub product: Option<String>,
    pub package: Option<String>,
}

#[derive(Default)]
pub struct Identities {
    by_process: HashMap<ProcessKey, Identity>,
    /// Shared by all processes of one executable.
    product_by_path: HashMap<String, Option<String>>,
}

impl Identities {
    pub fn get(&mut self, p: &RawProcess) -> Identity {
        if let Some(known) = self.by_process.get(&p.key) {
            return known.clone();
        }
        let mut id = Identity::default();
        // PIDs 0 and 4 are the idle process and the kernel. Neither has a file.
        if p.key.pid > 4 {
            // SAFETY: asks for the lowest access that works.
            if let Ok(h) = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, p.key.pid) } {
                let h = Handle(h);
                id.path = image_path(h.0);
                id.package = package_family(h.0);
            }
        }
        if let Some(path) = &id.path {
            id.product = match self.product_by_path.get(path) {
                Some(known) => known.clone(),
                None => {
                    let found = product_name(path);
                    self.product_by_path.insert(path.clone(), found.clone());
                    found
                }
            };
        }
        self.by_process.insert(p.key, id.clone());
        id
    }

    /// Forgets processes that have exited, so the cache cannot grow for ever.
    pub fn keep_only(&mut self, running: &[RawProcess]) {
        let keys: HashSet<ProcessKey> = running.iter().map(|p| p.key).collect();
        self.by_process.retain(|k, _| keys.contains(k));
        let paths: HashSet<&String> = self.by_process.values().filter_map(|i| i.path.as_ref()).collect();
        self.product_by_path.retain(|k, _| paths.contains(k));
    }
}

fn image_path(h: HANDLE) -> Option<String> {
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

fn product_name(path: &str) -> Option<String> {
    let path = HSTRING::from(path);
    // SAFETY: `block` has the size Windows asked for, and every pointer returned
    // by `VerQueryValueW` points into it and is used while it is alive.
    unsafe {
        let size = GetFileVersionInfoSizeW(&path, None);
        if size == 0 {
            return None;
        }
        let mut block = vec![0u8; size as usize];
        GetFileVersionInfoW(&path, None, size, block.as_mut_ptr().cast()).ok()?;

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

        languages.iter().find_map(|[lang, page]| {
            let (value, chars) = query(&format!(r"\StringFileInfo\{lang:04x}{page:04x}\ProductName"))?;
            let text = std::slice::from_raw_parts(value.cast::<u16>(), chars as usize);
            Some(from_wide(text).trim().to_string()).filter(|s| !s.is_empty())
        })
    }
}

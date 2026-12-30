//! One requested process at a time. Query mapping metadata, never page contents.
//! Windows requires VM_READ for QueryWorkingSet even for this read-only inventory.
use super::Handle;
use crate::model::snapshot::ProcessKey;
use std::collections::HashMap;
use windows::Win32::Foundation::{ERROR_BAD_LENGTH, FILETIME, GetLastError};
use windows::Win32::System::Memory::{MEM_IMAGE, MEM_MAPPED, MEMORY_BASIC_INFORMATION, VirtualQueryEx};
use windows::Win32::System::ProcessStatus::{K32GetMappedFileNameW, K32QueryWorkingSet};
use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_VM_READ};

#[derive(Debug)]
pub(crate) struct Files {
    pub largest: Vec<(String, u64)>,
    pub partial: bool,
}

pub(crate) type Report = Result<Files, &'static str>;

const GONE: &str = "Process ended or changed";
const DENIED: &str = "Mapping details unavailable for this process";

pub(crate) fn inspect(key: ProcessKey) -> Report {
    if key.started == 0 || key.pid <= 4 {
        return Err(DENIED);
    }
    // SAFETY: the handle is scoped to this query, with no permission to write.
    let h = Handle(
        unsafe { OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, false, key.pid) }.map_err(|_| DENIED)?,
    );
    let check = || {
        let (mut created, mut exited, mut k, mut u) = <(FILETIME, FILETIME, FILETIME, FILETIME)>::default();
        // SAFETY: four distinct writable times on the handle used throughout this scan.
        unsafe { GetProcessTimes(h.0, &mut created, &mut exited, &mut k, &mut u) }.map_err(|_| DENIED)?;
        let time = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
        if time != key.started || exited.dwLowDateTime != 0 || exited.dwHighDateTime != 0 {
            return Err(GONE);
        }
        Ok(())
    };
    check()?;
    // PSAPI_WORKING_SET_INFORMATION is a pointer-sized entry count followed by
    // pointer-sized blocks. Bound the temporary allocation even on very large hosts.
    let mut pages = vec![0usize; 32768];
    loop {
        // SAFETY: aligned, initialized words and their actual size in bytes.
        if unsafe { K32QueryWorkingSet(h.0, pages.as_mut_ptr().cast(), size_of_val(pages.as_slice()) as u32) }.as_bool()
        {
            break;
        }
        // SAFETY: read immediately after the failure on this thread.
        if unsafe { GetLastError() } != ERROR_BAD_LENGTH {
            return Err(DENIED);
        }
        if pages.len() >= 8 * 1024 * 1024 {
            return Err("Working set exceeds scan limit");
        }
        pages.resize(pages.len() * 2, 0);
    }
    if pages[0] >= pages.len() {
        return Err(DENIED);
    }
    pages.truncate(pages[0] + 1);
    pages.swap_remove(0);
    // Only shareable resident pages. Exclude private copies of file-backed pages.
    pages.retain(|v| v & (1 << 8) != 0);
    for v in &mut pages {
        *v &= !0xfff;
    }
    pages.sort_unstable();
    let mut remaining = pages.as_slice();
    let mut files = HashMap::<String, u64>::new();
    let mut partial = false;
    let mut path = vec![0u16; 4096];
    let mut regions = 0;
    while let Some(&addr) = remaining.first() {
        regions += 1;
        if regions > 32768 {
            partial = true;
            break;
        }
        let mut info = MEMORY_BASIC_INFORMATION::default();
        // SAFETY: remote addresses are passed as opaque values, never dereferenced.
        let n = unsafe { VirtualQueryEx(h.0, Some(addr as *const _), &mut info, size_of_val(&info)) };
        let end = (info.BaseAddress as usize).saturating_add(info.RegionSize);
        if n == 0 || end <= addr {
            partial = true;
            break;
        }
        let count = remaining.partition_point(|v| *v < end);
        remaining = &remaining[count..];
        if info.Type != MEM_MAPPED && info.Type != MEM_IMAGE {
            continue;
        }
        // SAFETY: path is writable for its entire advertised length.
        let n = unsafe { K32GetMappedFileNameW(h.0, addr as *const _, &mut path) } as usize;
        if n == 0 || n >= path.len() {
            partial = true;
            continue;
        }
        *files.entry(String::from_utf16_lossy(&path[..n])).or_default() += count as u64 * 4096;
    }
    check()?;
    let mut largest: Vec<_> = files.into_iter().collect();
    largest.sort_unstable_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    largest.truncate(6);
    Ok(Files { largest, partial })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn own_images_and_stale_identity() {
        let processes = super::super::processes::read(&mut vec![]).unwrap();
        let key = processes.iter().find(|p| p.key.pid == std::process::id()).unwrap().key;
        let result = inspect(key).unwrap();
        assert!(!result.largest.is_empty());
        assert!(result.largest.iter().all(|(_, n)| *n > 0 && n % 4096 == 0));
        assert_eq!(
            inspect(ProcessKey {
                started: key.started + 1,
                ..key
            })
            .unwrap_err(),
            GONE
        );
    }
}

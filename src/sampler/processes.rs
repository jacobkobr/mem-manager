//! Every process and its private working set, in one call.
//!
//! `NtQuerySystemInformation(SystemProcessInformation)` is what Task Manager is
//! built on. It needs no access to the processes themselves, so it also covers
//! protected ones. The fields used here have been stable since Windows Vista, but
//! Microsoft documents some of them only as "reserved".
//!
//! Fallback if it fails: the documented ToolHelp process list plus
//! `GetProcessMemoryInfo`. That must open each process, so processes we may not
//! open come back as unknown.

use std::ffi::c_void;

use windows::Wdk::System::SystemInformation::{NtQuerySystemInformation, SystemProcessInformation};
use windows::Win32::Foundation::{FILETIME, STATUS_INFO_LENGTH_MISMATCH};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::ProcessStatus::{
    K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2,
};
use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::System::WindowsProgramming::SYSTEM_PROCESS_INFORMATION;
use windows::core::Result;

use super::{Handle, from_wide};
use crate::model::snapshot::{ProcessKey, Reading};

#[derive(Debug)]
pub struct RawProcess {
    pub cpu_ticks: Option<u64>,
    pub key: ProcessKey,
    pub parent_pid: u32,
    pub name: String,
    pub private_ws: Reading,
    pub working_set: Reading,
    pub commit: Reading,
}

pub fn read(problems: &mut Vec<String>) -> Result<Vec<RawProcess>> {
    match read_native() {
        Ok(list) => Ok(list),
        Err(e) => {
            problems.push(format!("Fast process list failed ({e}); some processes may show as unknown."));
            read_documented()
        }
    }
}

/// What `Reserved1` holds in `SYSTEM_PROCESS_INFORMATION`.
#[repr(C)]
#[derive(Clone, Copy)]
struct Reserved1 {
    private_working_set: i64,
    hard_faults: u32,
    peak_threads: u32,
    cycles: u64,
    created: i64,
    user_time: i64,
    kernel_time: i64,
}
const _: () = assert!(size_of::<Reserved1>() == 48);

fn read_native() -> Result<Vec<RawProcess>> {
    // u64 elements keep the buffer aligned for the structures inside it.
    let mut buf: Vec<u64> = vec![0; 128 * 1024];
    let mut attempts = 0;
    let len = loop {
        let mut needed = 0u32;
        // SAFETY: the length passed is the real size of the buffer.
        let status = unsafe {
            NtQuerySystemInformation(
                SystemProcessInformation,
                buf.as_mut_ptr().cast::<c_void>(),
                (buf.len() * 8) as u32,
                &mut needed,
            )
        };
        attempts += 1;
        if status == STATUS_INFO_LENGTH_MISMATCH && attempts < 6 {
            // Leave room for processes that start before the next attempt.
            buf.resize((needed as usize + 64 * 1024).max(buf.len() * 8 + 64 * 1024).div_ceil(8), 0);
            continue;
        }
        status.ok()?;
        break (needed as usize).min(buf.len() * 8);
    };

    let base = buf.as_ptr().cast::<u8>();
    let mut out = Vec::with_capacity(512);
    let mut offset = 0usize;
    while offset + size_of::<SYSTEM_PROCESS_INFORMATION>() <= len {
        // SAFETY: the whole structure lies inside the buffer, checked above.
        let info = unsafe { base.add(offset).cast::<SYSTEM_PROCESS_INFORMATION>().read_unaligned() };
        // SAFETY: both types are plain data of 48 bytes, checked above.
        let extra: Reserved1 = unsafe { std::mem::transmute(info.Reserved1) };
        let pid = info.UniqueProcessId.0 as usize as u32;
        let name = if info.ImageName.Buffer.is_null() {
            "System Idle Process".to_string()
        } else {
            // SAFETY: Windows points this at text inside the same buffer.
            let text = unsafe {
                std::slice::from_raw_parts(info.ImageName.Buffer.0, usize::from(info.ImageName.Length) / 2)
            };
            String::from_utf16_lossy(text)
        };
        out.push(RawProcess {
            key: ProcessKey { pid, started: extra.created as u64 },
            cpu_ticks: extra.kernel_time.checked_add(extra.user_time).and_then(|n| n.try_into().ok()),
            parent_pid: info.Reserved2 as usize as u32,
            name,
            private_ws: u64::try_from(extra.private_working_set).map_or(Reading::Unknown, Reading::Bytes),
            working_set: Reading::Bytes(info.WorkingSetSize as u64),
            commit: Reading::Bytes(info.PrivatePageCount as u64),
        });
        if info.NextEntryOffset == 0 {
            break;
        }
        offset += info.NextEntryOffset as usize;
    }
    Ok(out)
}

fn read_documented() -> Result<Vec<RawProcess>> {
    // SAFETY: plain calls; the snapshot handle is closed by `Handle`.
    let snapshot = Handle(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)? });
    let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    let mut out = Vec::with_capacity(512);
    // SAFETY: `entry` carries its correct size, as the call requires.
    unsafe { Process32FirstW(snapshot.0, &mut entry)? };
    loop {
        let (started, cpu_ticks, [private_ws, working_set, commit]) = inspect(entry.th32ProcessID);
        out.push(RawProcess {
            key: ProcessKey { pid: entry.th32ProcessID, started },
            parent_pid: entry.th32ParentProcessID,
            cpu_ticks,
            name: from_wide(&entry.szExeFile),
            private_ws,
            working_set,
            commit,
        });
        // SAFETY: as above.
        if unsafe { Process32NextW(snapshot.0, &mut entry) }.is_err() {
            break;
        }
    }
    Ok(out)
}

/// Start time, CPU time, then private working set, working set and commit of one process.
fn inspect(pid: u32) -> (u64, Option<u64>, [Reading; 3]) {
    // SAFETY: asks for the lowest access that works.
    let Ok(h) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else {
        return (0, None, [Reading::Unknown; 3]);
    };
    let h = Handle(h);
    let (mut created, mut a, mut b, mut c) = <(FILETIME, FILETIME, FILETIME, FILETIME)>::default();
    let mut mem = PROCESS_MEMORY_COUNTERS_EX2::default();
    let size = size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
    // SAFETY: all outputs are ours, and `size` tells Windows which version of the
    // structure it is filling in.
    unsafe {
        let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
        let (started,cpu) = match GetProcessTimes(h.0, &mut created, &mut a, &mut b, &mut c) {
            Ok(()) => (ticks(created), ticks(b).checked_add(ticks(c))),
            Err(_) => (0, None),
        };
        let ok = K32GetProcessMemoryInfo(h.0, (&raw mut mem).cast::<PROCESS_MEMORY_COUNTERS>(), size).as_bool();
        let read = [mem.PrivateWorkingSetSize, mem.WorkingSetSize, mem.PrivateUsage];
        (started, cpu, read.map(|n| if ok { Reading::Bytes(n as u64) } else { Reading::Unknown }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The undocumented fields must agree with the documented calls.
    #[test]
    fn native_and_documented_agree_about_this_process() {
        let me = std::process::id();
        let native = read_native().unwrap();
        let documented = read_documented().unwrap();
        let a = native.iter().find(|p| p.key.pid == me).unwrap();
        let b = documented.iter().find(|p| p.key.pid == me).unwrap();
        assert_eq!(a.key, b.key);
        assert_eq!(a.parent_pid, b.parent_pid);
        assert_eq!(a.name, b.name);
        assert!(a.cpu_ticks.unwrap() <= b.cpu_ticks.unwrap());
        for (x, y) in [(a.private_ws, b.private_ws), (a.working_set, b.working_set), (a.commit, b.commit)] {
            let (Reading::Bytes(x), Reading::Bytes(y)) = (x, y) else {
                panic!("both should be readable: {a:?} {b:?}");
            };
            assert!(x > 0 && x.abs_diff(y) < 8 << 20, "{x} and {y}");
        }
    }
}

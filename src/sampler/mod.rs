//! Reads memory use from Windows. Every query is read-only.

pub mod clock;
pub mod extensions;
mod gpu;
pub mod icons;
mod identity;
pub(crate) mod mappings;
pub(crate) use identity::image_path;
pub(crate) mod ports;
mod processes;
mod ram;
mod services;

use crate::model::snapshot::{Process, Snapshot};

/// Presence is evidence of a window, never proof of interaction. Keep no titles.
pub(crate) fn visible_processes() -> Option<std::collections::HashSet<u32>> {
    use std::collections::HashSet;
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, IsWindowVisible};
    use windows::core::BOOL;

    unsafe extern "system" fn visit(window: HWND, data: LPARAM) -> BOOL {
        // SAFETY: EnumWindows calls synchronously with our live, exclusive set.
        unsafe {
            let mut pid = 0;
            if IsWindowVisible(window).as_bool() && GetWindowThreadProcessId(window, Some(&mut pid)) != 0 {
                (*(data.0 as *mut HashSet<u32>)).insert(pid);
            }
        }
        BOOL::from(true)
    }
    let mut pids = HashSet::new();
    // SAFETY: the callback does not retain the pointer.
    unsafe { EnumWindows(Some(visit), LPARAM(&raw mut pids as isize)) }.ok()?;
    Some(pids)
}

pub struct Sampler {
    gpu: gpu::GpuSampler,
    memory: Option<ram::Counters>,
    identities: identity::Identities,
}

impl Sampler {
    pub fn new() -> Self {
        Self { memory: ram::Counters::open(), gpu: gpu::GpuSampler::new(), identities: identity::Identities::default() }
    }

    /// Takes one snapshot. Fails only if RAM totals or the process list cannot be
    /// read; GPU trouble is reported in `Snapshot::problems`.
    pub fn sample(&mut self) -> windows::core::Result<Snapshot> {
        let mut problems = Vec::new();
        let ram = ram::read(self.memory.as_ref())?;
        let raw = processes::read(&mut problems)?;
        let (adapters, gpu) = self.gpu.read(&mut problems);

        let ids = self.identities.resolve(&raw);
        let processes = raw
            .into_iter()
            .zip(ids)
            .map(|(p, id)| Process {
                    key: p.key,
                    cpu_ticks: p.cpu_ticks,
                    parent_pid: p.parent_pid,
                    name: p.name,
                    id,
                    private_ws: p.private_ws,
                    working_set: p.working_set,
                    commit: p.commit,
            })
            .collect();
        Ok(Snapshot { ram, processes, adapters, gpu, problems })
    }
}

impl Default for Sampler {
    fn default() -> Self {
        Self::new()
    }
}

/// Text from a fixed-size, zero-terminated UTF-16 buffer.
fn from_wide(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

/// Closes a handle when dropped.
pub(crate) struct Handle(pub(crate) windows::Win32::Foundation::HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle was opened by us and is closed only here.
        let _ = unsafe { windows::Win32::Foundation::CloseHandle(self.0) };
    }
}

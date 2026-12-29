//! Reads memory use from Windows. Every query is read-only.

mod gpu;
mod identity;
mod processes;
mod ram;

use crate::model::snapshot::{Process, Snapshot};

pub struct Sampler {
    gpu: gpu::GpuSampler,
    identities: identity::Identities,
}

impl Sampler {
    pub fn new() -> Self {
        Self { gpu: gpu::GpuSampler::new(), identities: identity::Identities::default() }
    }

    /// Takes one snapshot. Fails only if RAM totals or the process list cannot be
    /// read; GPU trouble is reported in `Snapshot::problems`.
    pub fn sample(&mut self) -> windows::core::Result<Snapshot> {
        let mut problems = Vec::new();
        let ram = ram::read()?;
        let raw = processes::read(&mut problems)?;
        let (adapters, gpu) = self.gpu.read(&mut problems);

        self.identities.keep_only(&raw);
        let processes = raw
            .into_iter()
            .map(|p| {
                let id = self.identities.get(&p);
                Process {
                    key: p.key,
                    parent_pid: p.parent_pid,
                    name: p.name,
                    path: id.path,
                    product: id.product,
                    package: id.package,
                    private_ws: p.private_ws,
                    working_set: p.working_set,
                    commit: p.commit,
                }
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
struct Handle(windows::Win32::Foundation::HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle was opened by us and is closed only here.
        let _ = unsafe { windows::Win32::Foundation::CloseHandle(self.0) };
    }
}

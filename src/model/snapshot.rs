//! One moment in time, as measured. Sizes are bytes.

use std::sync::Arc;

use super::role::Role;

/// A PID alone is not an identity, because Windows reuses them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ProcessKey {
    pub pid: u32,
    /// Start time as a Windows FILETIME (100 ns units). 0 if unknown.
    pub started: u64,
}

/// Identifies a GPU until the next reboot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AdapterId(pub u64);

/// A measurement that may have failed. Never replace `Unknown` with a guess.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reading {
    Bytes(u64),
    Unknown,
}

/// Who a process is. None of this changes while it runs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Identity {
    pub path: Option<String>,
    /// Product name and file description from the executable's version information.
    pub product: Option<String>,
    pub version: Option<String>,
    pub description: Option<String>,
    /// Package family name, for Store apps.
    pub package: Option<String>,
    /// Name in the game library that installed it.
    pub game: Option<String>,
    pub role: Role,
    /// Display names of the Windows services it runs.
    pub services: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Process {
    /// Cumulative kernel and user CPU time, in 100 ns units. Live samples only.
    pub cpu_ticks: Option<u64>,
    pub key: ProcessKey,
    pub parent_pid: u32,
    /// Executable file name, e.g. `chrome.exe`.
    pub name: String,
    pub id: Arc<Identity>,
    /// Memory in RAM that only this process uses.
    pub private_ws: Reading,
    /// Everything it has in RAM, including pages other processes may share.
    pub working_set: Reading,
    /// Memory promised to this process alone, whether in RAM or not.
    pub commit: Reading,
}

impl Process {
    /// RAM that is probably this process's own although Windows files it under
    /// "shared". Games do this with gigabytes. It is an upper limit and not a
    /// measurement: it is in RAM, and the process has enough commit to own it.
    pub fn possibly_more(&self) -> u64 {
        match (self.private_ws, self.working_set, self.commit) {
            (Reading::Bytes(private), Reading::Bytes(ws), Reading::Bytes(commit)) => {
                ws.min(commit).saturating_sub(private)
            }
            _ => 0,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct GpuUse {
    pub pid: u32,
    pub adapter: AdapterId,
    pub dedicated: Reading,
    pub shared: Reading,
}

#[derive(Clone, Debug)]
pub struct Adapter {
    pub id: AdapterId,
    pub name: String,
    pub dedicated_capacity: u64,
    /// The most system RAM Windows lets this adapter borrow.
    pub shared_capacity: u64,
    pub dedicated_used: Reading,
}

#[derive(Clone, Copy, Debug)]
pub struct Ram {
    pub total: u64,
    /// Free now or on demand. Includes the file cache.
    pub available: u64,
    pub commit_used: u64,
    pub commit_limit: u64,
    /// Kernel memory that always stays in RAM.
    pub kernel_nonpaged: u64,
}

impl Ram {
    pub fn used(&self) -> u64 {
        self.total.saturating_sub(self.available)
    }
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub ram: Ram,
    pub processes: Vec<Process>,
    /// Ordered with the most dedicated memory first, so the first is the default.
    pub adapters: Vec<Adapter>,
    pub gpu: Vec<GpuUse>,
    /// Anything that could not be read, in words to show the user.
    pub problems: Vec<String>,
}

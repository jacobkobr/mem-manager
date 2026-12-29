//! System-wide RAM and commit totals.

use windows::Win32::System::ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::core::Result;

use crate::model::snapshot::Ram;

pub fn read() -> Result<Ram> {
    let mut status = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    let mut perf = PERFORMANCE_INFORMATION::default();
    // SAFETY: both structures are ours and carry their correct size.
    unsafe {
        GlobalMemoryStatusEx(&mut status)?;
        GetPerformanceInfo(&mut perf, size_of::<PERFORMANCE_INFORMATION>() as u32)?;
    }
    // `MEMORYSTATUSEX` page file fields can be limited per process, so commit
    // comes from the system-wide call, which counts in pages.
    let pages = |n: usize| n as u64 * perf.PageSize as u64;
    Ok(Ram {
        total: status.ullTotalPhys,
        available: status.ullAvailPhys,
        commit_used: pages(perf.CommitTotal),
        commit_limit: pages(perf.CommitLimit),
        kernel_nonpaged: pages(perf.KernelNonpaged),
    })
}

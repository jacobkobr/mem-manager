//! System-wide RAM and commit totals.

use windows::Win32::System::ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::core::Result;

use crate::model::snapshot::Ram;

use windows::Win32::System::Performance::{
    PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_VALID_DATA, PDH_FMT_COUNTERVALUE, PDH_FMT_LARGE, PDH_HCOUNTER, PDH_HQUERY,
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterValue, PdhOpenQueryW,
};
use windows::core::{HSTRING, PCWSTR};

pub struct Counters {
    query: PDH_HQUERY,
    handles: [PDH_HCOUNTER; 5],
}

impl Drop for Counters {
    fn drop(&mut self) {
        // SAFETY: the live query owns all counters and is closed once.
        unsafe { PdhCloseQuery(self.query) };
    }
}

impl Counters {
    pub fn open() -> Option<Self> {
        let mut query = PDH_HQUERY::default();
        // SAFETY: null selects the local live source. All output pointers are ours.
        if unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut query) } != 0 {
            return None;
        }
        let mut c = Self {
            query,
            handles: Default::default(),
        };
        for (counter, name) in c.handles.iter_mut().zip([
            "Pool Paged Resident Bytes",
            "Modified Page List Bytes",
            "Standby Cache Core Bytes",
            "Standby Cache Normal Priority Bytes",
            "Standby Cache Reserve Bytes",
        ]) {
            let path = HSTRING::from(format!(r"\Memory\{name}"));
            // SAFETY: the query and path live through the call.
            if unsafe { PdhAddEnglishCounterW(query, &path, 0, counter) } != 0 {
                return None;
            }
        }
        Some(c)
    }

    fn collect(&self) -> [Option<u64>; 5] {
        // SAFETY: only the sampling thread accesses this query. The requested
        // format selects largeValue, read only after checking both statuses.
        unsafe {
            if PdhCollectQueryData(self.query) != 0 {
                return [None; 5];
            }
            self.handles.map(|h| {
                let mut v = PDH_FMT_COUNTERVALUE::default();
                if PdhGetFormattedCounterValue(h, PDH_FMT_LARGE, None, &mut v) == 0
                    && matches!(v.CStatus, PDH_CSTATUS_NEW_DATA | PDH_CSTATUS_VALID_DATA)
                {
                    u64::try_from(v.Anonymous.largeValue).ok()
                } else {
                    None
                }
            })
        }
    }
}

pub fn read(counters: Option<&Counters>) -> Result<Ram> {
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    let mut perf = PERFORMANCE_INFORMATION::default();
    // SAFETY: both structures are ours and carry their correct size.
    unsafe {
        GlobalMemoryStatusEx(&mut status)?;
        GetPerformanceInfo(&mut perf, size_of::<PERFORMANCE_INFORMATION>() as u32)?;
    }
    // `MEMORYSTATUSEX` page file fields can be limited per process, so commit
    // comes from the system-wide call, which counts in pages.
    let pages = |n: usize| n as u64 * perf.PageSize as u64;
    let [paged_resident, modified, a, b, c] = counters.map_or([None; 5], Counters::collect);
    let standby = a
        .and_then(|n| n.checked_add(b?)?.checked_add(c?))
        .filter(|n| *n <= status.ullAvailPhys);
    Ok(Ram {
        paged_resident,
        modified,
        standby,
        total: status.ullTotalPhys,
        available: status.ullAvailPhys,
        commit_used: pages(perf.CommitTotal),
        commit_limit: pages(perf.CommitLimit),
        kernel_nonpaged: pages(perf.KernelNonpaged),
    })
}

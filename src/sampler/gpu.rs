//! GPU memory: DXGI for the adapters, performance counters for what is in use.

use std::collections::HashMap;

use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1};
use windows::Win32::System::Performance::{
    PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_VALID_DATA, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_LARGE, PDH_HCOUNTER,
    PDH_HQUERY, PDH_MORE_DATA, PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData,
    PdhGetFormattedCounterArrayW, PdhOpenQueryW,
};
use windows::core::{HSTRING, PCWSTR, Result};

use super::from_wide;
use crate::model::gpu::{parse_instance, plausible, process_limit};
use crate::model::snapshot::{Adapter, AdapterId, GpuUse, Reading};

pub struct GpuSampler {
    /// `None` until the first read, and again after a failure, so it is retried.
    counters: Option<Counters>,
}

impl GpuSampler {
    pub fn new() -> Self {
        Self { counters: None }
    }

    pub fn read(&mut self, problems: &mut Vec<String>) -> (Vec<Adapter>, Vec<GpuUse>) {
        // Asked every time, because a GPU can be added, removed or restarted.
        let mut adapters = match list_adapters() {
            Ok(a) => a,
            Err(e) => {
                problems.push(format!("Could not list GPUs: {e}"));
                return (Vec::new(), Vec::new());
            }
        };
        let values = match self.collect() {
            Ok(v) => v,
            Err(code) => {
                self.counters = None;
                problems.push(format!("Could not read GPU memory counters (PDH error 0x{code:08X})."));
                return (adapters, Vec::new());
            }
        };

        for (name, raw) in &values.adapter {
            if let Some((None, id)) = parse_instance(name)
                && let Some(a) = adapters.iter_mut().find(|a| a.id == id)
            {
                a.dedicated_used = plausible(*raw, a.dedicated_capacity);
            }
        }

        let mut uses: HashMap<(u32, AdapterId), GpuUse> = HashMap::new();
        for (list, is_dedicated) in [(&values.dedicated, true), (&values.shared, false)] {
            for (name, raw) in list {
                let Some((Some(pid), id)) = parse_instance(name) else { continue };
                // Software adapters are not listed, and have no memory of their own.
                let Some(a) = adapters.iter().find(|a| a.id == id) else { continue };
                let entry = uses.entry((pid, id)).or_insert(GpuUse {
                    pid,
                    adapter: id,
                    dedicated: Reading::Unknown,
                    shared: Reading::Unknown,
                });
                if is_dedicated {
                    entry.dedicated = plausible(*raw, process_limit(a.dedicated_capacity, a.dedicated_used));
                } else {
                    entry.shared = plausible(*raw, a.shared_capacity);
                }
            }
        }
        (adapters, uses.into_values().collect())
    }

    fn collect(&mut self) -> std::result::Result<Values, u32> {
        if self.counters.is_none() {
            self.counters = Some(Counters::open()?);
        }
        self.counters.as_ref().expect("just opened").collect()
    }
}

fn list_adapters() -> Result<Vec<Adapter>> {
    let mut out: Vec<Adapter> = Vec::new();
    // SAFETY: COM calls on objects we own.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        // The call fails with DXGI_ERROR_NOT_FOUND after the last adapter.
        for index in 0.. {
            let Ok(adapter) = factory.EnumAdapters1(index) else { break };
            let desc = adapter.GetDesc1()?;
            if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                continue;
            }
            let luid = desc.AdapterLuid;
            let id = AdapterId((u64::from(luid.HighPart as u32) << 32) | u64::from(luid.LowPart));
            if out.iter().any(|a| a.id == id) {
                continue;
            }
            out.push(Adapter {
                id,
                name: from_wide(&desc.Description),
                dedicated_capacity: desc.DedicatedVideoMemory as u64,
                shared_capacity: desc.SharedSystemMemory as u64,
                dedicated_used: Reading::Unknown,
            });
        }
    }
    out.sort_by_key(|a| std::cmp::Reverse(a.dedicated_capacity));
    Ok(out)
}

/// Counter instances by name. `None` means Windows marked the value as invalid.
type Named = Vec<(String, Option<i64>)>;

struct Values {
    adapter: Named,
    dedicated: Named,
    shared: Named,
}

struct Counters {
    query: PDH_HQUERY,
    adapter: PDH_HCOUNTER,
    dedicated: PDH_HCOUNTER,
    shared: PDH_HCOUNTER,
}

// SAFETY: PDH handles are not tied to the thread that opened them, and `&mut`
// access through `GpuSampler` means only one thread uses them at a time.
unsafe impl Send for Counters {}

impl Drop for Counters {
    fn drop(&mut self) {
        // SAFETY: the query was opened by us; closing it also frees its counters.
        unsafe { PdhCloseQuery(self.query) };
    }
}

impl Counters {
    fn open() -> std::result::Result<Self, u32> {
        let mut query = PDH_HQUERY::default();
        // SAFETY: a null source means live data.
        check(unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut query) })?;
        // Built now so that the query is closed if adding a counter fails.
        let mut c = Self {
            query,
            adapter: PDH_HCOUNTER::default(),
            dedicated: PDH_HCOUNTER::default(),
            shared: PDH_HCOUNTER::default(),
        };
        for (path, counter) in [
            (r"\GPU Adapter Memory(*)\Dedicated Usage", &mut c.adapter),
            (r"\GPU Process Memory(*)\Dedicated Usage", &mut c.dedicated),
            (r"\GPU Process Memory(*)\Shared Usage", &mut c.shared),
        ] {
            // SAFETY: the query is open and `counter` is ours.
            check(unsafe { PdhAddEnglishCounterW(query, &HSTRING::from(path), 0, counter) })?;
        }
        Ok(c)
    }

    fn collect(&self) -> std::result::Result<Values, u32> {
        // SAFETY: the query is open. These counters are plain amounts, so a single
        // collection is enough.
        check(unsafe { PdhCollectQueryData(self.query) })?;
        Ok(Values {
            adapter: values(self.adapter)?,
            dedicated: values(self.dedicated)?,
            shared: values(self.shared)?,
        })
    }
}

fn values(counter: PDH_HCOUNTER) -> std::result::Result<Named, u32> {
    let (mut bytes, mut count) = (0u32, 0u32);
    // SAFETY: with no buffer, this only reports the size needed.
    let status = unsafe { PdhGetFormattedCounterArrayW(counter, PDH_FMT_LARGE, &mut bytes, &mut count, None) };
    if status == 0 && count == 0 {
        return Ok(Vec::new());
    }
    if status != PDH_MORE_DATA {
        return Err(status);
    }
    // The names are stored after the items, in the same buffer. u64 keeps it aligned.
    let mut buf = vec![0u64; (bytes as usize).div_ceil(8)];
    let items = buf.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
    // SAFETY: the buffer has the size just asked for. Collected data does not
    // change until the next collection, so that size still holds.
    unsafe {
        check(PdhGetFormattedCounterArrayW(counter, PDH_FMT_LARGE, &mut bytes, &mut count, Some(items)))?;
        Ok(std::slice::from_raw_parts(items, count as usize)
            .iter()
            .map(|item| {
                let valid = matches!(item.FmtValue.CStatus, PDH_CSTATUS_VALID_DATA | PDH_CSTATUS_NEW_DATA);
                let value = valid.then_some(item.FmtValue.Anonymous.largeValue);
                (item.szName.to_string().unwrap_or_default(), value)
            })
            .collect())
    }
}

fn check(status: u32) -> std::result::Result<(), u32> {
    if status == 0 { Ok(()) } else { Err(status) }
}

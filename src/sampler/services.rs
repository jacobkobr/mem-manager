//! Which Windows services run in which process.

use std::collections::HashMap;

use windows::Win32::System::Services::{
    CloseServiceHandle, ENUM_SERVICE_STATUS_PROCESSW, EnumServicesStatusExW, OpenSCManagerW,
    SC_ENUM_PROCESS_INFO, SC_HANDLE, SC_MANAGER_ENUMERATE_SERVICE, SERVICE_ACTIVE, SERVICE_WIN32,
};
use windows::core::PCWSTR;

struct Manager(SC_HANDLE);

impl Drop for Manager {
    fn drop(&mut self) {
        // SAFETY: opened by us and closed only here.
        let _ = unsafe { CloseServiceHandle(self.0) };
    }
}

/// Display names of running services by PID. Empty if Windows will not say.
pub fn by_pid() -> HashMap<u32, Vec<String>> {
    let mut out: HashMap<u32, Vec<String>> = HashMap::new();
    // SAFETY: only the right to list services is requested.
    let Ok(m) = (unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_ENUMERATE_SERVICE) }) else {
        return out;
    };
    let m = Manager(m);
    // 256 KB is the most this call can use at once. u64 keeps it aligned.
    let mut buf = vec![0u64; 32 * 1024];
    let mut resume = 0u32;
    loop {
        let (mut needed, mut count) = (0u32, 0u32);
        // SAFETY: the byte view covers exactly `buf`, and the entries and their
        // text stay inside it until the next call.
        let done = unsafe {
            let bytes = std::slice::from_raw_parts_mut(buf.as_mut_ptr().cast::<u8>(), buf.len() * 8);
            let result = EnumServicesStatusExW(
                m.0,
                SC_ENUM_PROCESS_INFO,
                SERVICE_WIN32,
                SERVICE_ACTIVE,
                Some(bytes),
                &mut needed,
                &mut count,
                Some(&mut resume),
                PCWSTR::null(),
            );
            let entries = buf.as_ptr().cast::<ENUM_SERVICE_STATUS_PROCESSW>();
            for i in 0..count as usize {
                let e = entries.add(i).read();
                if let Ok(name) = e.lpDisplayName.to_string() {
                    out.entry(e.ServiceStatusProcess.dwProcessId).or_default().push(name);
                }
            }
            result.is_ok()
        };
        // Failing with entries returned means there is more to read.
        if done || count == 0 {
            break;
        }
    }
    for names in out.values_mut() {
        names.sort();
    }
    out
}

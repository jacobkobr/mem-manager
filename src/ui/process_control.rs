//! User-initiated actions on a single process. Never target a group or PID alone.
use crate::model::group::{App, Apps, Member};
use crate::model::snapshot::ProcessKey;
use crate::sampler::{Handle, image_path};
use windows::Win32::Foundation::{FILETIME, HWND, LPARAM, WAIT_TIMEOUT, WPARAM};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE,
};
use windows::core::BOOL;

pub(super) const GONE: &str = "This process has exited or changed. No action taken.";
const DENIED: &str = "Windows denied access or could not verify this process.";
const BLOCKED: &str = "This process is protected or outside your session.";

pub(super) fn eligible(app: &App, m: &Member) -> bool {
    !app.is_windows
        && m.identity.services.is_empty()
        && m.key.started != 0
        && m.key.pid > 4
        && m.key.pid != std::process::id()
        && m.identity.path.as_deref().is_some_and(ordinary_path)
}

fn ordinary_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let Some(file) = lower.rsplit('\\').next() else {
        return false;
    };
    if !file.ends_with(".exe")
        || !lower.as_bytes().get(1..3).is_some_and(|part| part == b":\\")
        || matches!(
            file,
            "mem-manager.exe"
                | "headroom.exe"
                | "explorer.exe"
                | "lsass.exe"
                | "services.exe"
                | "wininit.exe"
                | "csrss.exe"
                | "smss.exe"
                | "winlogon.exe"
                | "svchost.exe"
                | "dwm.exe"
                | "systemsettings.exe"
                | "msmpeng.exe"
                | "nissrv.exe"
                | "vgtray.exe"
                | "vgc.exe"
                | "beservice.exe"
                | "faceitclient.exe"
        )
    {
        return false;
    }
    ![
        r"\windows\",
        r"\windowsapps\microsoft.",
        "defender",
        "antivirus",
        "antimalware",
        "anti-malware",
        "anticheat",
        "anti-cheat",
        "battleye",
        "riot vanguard",
        "faceit",
        "securityhealth",
        "crowdstrike",
        "sentinelone",
        "malwarebytes",
        "bitdefender",
        "kaspersky",
        "sophos",
        "avast",
        "norton",
        "mcafee",
        "eset security",
        "secure system",
    ]
    .iter()
    .any(|part| lower.contains(part))
}

pub(super) fn find(apps: &Apps, key: ProcessKey) -> Option<(&App, &Member)> {
    apps.apps.iter().find_map(|a| {
        a.parts
            .iter()
            .flat_map(|p| &p.members)
            .find(|m| m.key == key && eligible(a, m))
            .map(|m| (a, m))
    })
}

#[derive(Debug, PartialEq)]
pub(super) enum Outcome {
    Requested,
    NoWindow,
    Terminating,
}

pub(super) fn end(apps: &Apps, key: ProcessKey, force: bool) -> Result<Outcome, &'static str> {
    let (_, m) = find(apps, key).ok_or(GONE)?;
    let path = m.identity.path.as_deref().ok_or(DENIED)?;
    verified_end(key, path, force)
}

fn verified_end(key: ProcessKey, path: &str, force: bool) -> Result<Outcome, &'static str> {
    if key.pid <= 4 || key.pid == std::process::id() || key.started == 0 || !ordinary_path(path) {
        return Err(BLOCKED);
    }
    let mut rights = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
    if force {
        rights |= PROCESS_TERMINATE;
    }
    // SAFETY: no privilege adjustments or handle inheritance. All checks and
    // termination use the same open handle, even if a PID is recycled.
    unsafe {
        let handle = Handle(OpenProcess(rights, false, key.pid).map_err(|_| DENIED)?);
        let h = handle.0;
        let [mut created, mut exit, mut kernel, mut user] = [FILETIME::default(); 4];
        GetProcessTimes(h, &mut created, &mut exit, &mut kernel, &mut user).map_err(|_| DENIED)?;
        let started = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
        if started != key.started || !image_path(h).is_some_and(|s| s.eq_ignore_ascii_case(path)) {
            return Err(GONE);
        }
        let mut critical = BOOL::default();
        let mut protection = PROCESS_PROTECTION_LEVEL_INFORMATION::default();
        let (mut ours, mut theirs) = (0, 0);
        ProcessIdToSessionId(std::process::id(), &mut ours).map_err(|_| DENIED)?;
        ProcessIdToSessionId(key.pid, &mut theirs).map_err(|_| DENIED)?;
        IsProcessCritical(h, &mut critical).map_err(|_| DENIED)?;
        GetProcessInformation(
            h,
            ProcessProtectionLevelInfo,
            (&raw mut protection).cast(),
            size_of::<PROCESS_PROTECTION_LEVEL_INFORMATION>() as u32,
        )
        .map_err(|_| DENIED)?;
        if critical.as_bool() || protection.ProtectionLevel != PROTECTION_LEVEL_NONE || ours != theirs || theirs == 0 {
            return Err(BLOCKED);
        }
        if WaitForSingleObject(h, 0) != WAIT_TIMEOUT {
            return Err(GONE);
        }
        if force {
            TerminateProcess(h, 1).map_err(|_| DENIED)?;
            return Ok(Outcome::Terminating);
        }
        let mut windows = Windows {
            pid: key.pid,
            handles: vec![],
        };
        EnumWindows(Some(collect), LPARAM(&raw mut windows as isize)).map_err(|_| DENIED)?;
        if windows.handles.is_empty() {
            return Ok(Outcome::NoWindow);
        }
        let mut sent = false;
        for hwnd in windows.handles {
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == key.pid && WaitForSingleObject(h, 0) == WAIT_TIMEOUT {
                sent |= PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)).is_ok();
            }
        }
        if sent {
            Ok(Outcome::Requested)
        } else {
            Err("Windows could not deliver the close request.")
        }
    }
}

struct Windows {
    pid: u32,
    handles: Vec<HWND>,
}

unsafe extern "system" fn collect(hwnd: HWND, param: LPARAM) -> BOOL {
    // SAFETY: EnumWindows runs synchronously and receives our exclusive list.
    unsafe {
        let windows = &mut *(param.0 as *mut Windows);
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == windows.pid && IsWindowVisible(hwnd).as_bool() {
            windows.handles.push(hwnd);
        }
    }
    BOOL::from(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::core::w;

    #[test]
    fn excludes_system_and_security_paths() {
        for p in [
            r"C:\Windows\notepad.exe",
            r"C:\Apps\mem-manager.exe",
            r"D:\game\EasyAntiCheat.exe",
            r"C:\Program Files\Windows Defender\MsMpEng.exe",
            "unknown.exe",
        ] {
            assert!(!ordinary_path(p), "{p}");
        }
    }

    // Spawn this one test in a separate process, never a user's app.
    #[test]
    fn dummy_task() {
        let Ok(mode) = std::env::var("MEM_MANAGER_TEST_TASK") else {
            return;
        };
        let end = Instant::now() + Duration::from_secs(12);
        if mode == "window" {
            unsafe {
                let window = CreateWindowExW(
                    WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                    w!("STATIC"),
                    None,
                    WS_POPUP | WS_VISIBLE,
                    -4000,
                    -4000,
                    40,
                    40,
                    None,
                    None,
                    None,
                    None,
                )
                .unwrap();
                let mut msg = MSG::default();
                while Instant::now() < end && IsWindow(Some(window)).as_bool() {
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        DispatchMessageW(&msg);
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        } else {
            std::thread::sleep(Duration::from_secs(12));
        }
    }

    #[test]
    fn only_the_selected_lifetime_can_be_closed() {
        let exe = std::env::current_exe().unwrap();
        for mode in ["window", "worker"] {
            let mut child = Command::new(&exe)
                .args(["--exact", "ui::process_control::tests::dummy_task"])
                .env("MEM_MANAGER_TEST_TASK", mode)
                .stdout(Stdio::null())
                .spawn()
                .unwrap();
            let pid = child.id();
            let deadline = Instant::now() + Duration::from_secs(5);
            while mode == "window" && !crate::sampler::visible_processes().unwrap().contains(&pid) {
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(10));
            }
            let path = exe.to_str().unwrap();
            let mut times = [FILETIME::default(); 4];
            unsafe {
                let handle = Handle(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).unwrap());
                let [created, exit, kernel, user] = &mut times;
                GetProcessTimes(handle.0, created, exit, kernel, user).unwrap();
            }
            let started = (u64::from(times[0].dwHighDateTime) << 32) | u64::from(times[0].dwLowDateTime);
            let key = ProcessKey { pid, started };
            assert_eq!(
                verified_end(
                    ProcessKey {
                        pid,
                        started: started + 1
                    },
                    path,
                    true
                ),
                Err(GONE)
            );
            assert_eq!(verified_end(key, r"C:\not-the-same.exe", true), Err(GONE));
            assert!(child.try_wait().unwrap().is_none());
            if mode == "window" {
                assert_eq!(verified_end(key, path, false), Ok(Outcome::Requested));
                assert!(child.wait().unwrap().success());
                assert!(Instant::now() < deadline);
            } else {
                assert_eq!(verified_end(key, path, false), Ok(Outcome::NoWindow));
                assert!(child.try_wait().unwrap().is_none());
                assert_eq!(verified_end(key, path, true), Ok(Outcome::Terminating));
                assert_eq!(child.wait().unwrap().code(), Some(1));
            }
        }
    }
}

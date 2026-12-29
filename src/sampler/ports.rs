//! Read Windows' TCP listener tables without opening network connections.
use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, FILETIME, HLOCAL, LocalFree};
use windows::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCP6TABLE_OWNER_PID, MIB_TCPROW_OWNER_PID, MIB_TCPTABLE_OWNER_PID,
    TCP_TABLE_OWNER_PID_LISTENER,
};
use windows::Win32::Networking::WinSock::{AF_INET, AF_INET6};
use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::Shell::CommandLineToArgvW;
use windows::core::HSTRING;

use super::{Handle, identity};
use crate::model::ports::{Listener, Owner, Ports, runtime};
use crate::model::snapshot::Process;

type Bindings = BTreeSet<(u16, u32)>;

fn table(v6: bool, out: &mut Bindings) -> Option<()> {
    let family = if v6 { AF_INET6 } else { AF_INET };
    let mut buf = vec![0u32; 1024];
    for _ in 0..4 {
        let mut bytes = std::mem::size_of_val(buf.as_slice()) as u32;
        // SAFETY: DWORD-aligned storage of the advertised size. Windows may
        // request more space when listeners change between calls.
        let status = unsafe {
            GetExtendedTcpTable(
                Some(buf.as_mut_ptr().cast()),
                &mut bytes,
                false,
                family.0.into(),
                TCP_TABLE_OWNER_PID_LISTENER,
                0,
            )
        };
        if status == ERROR_INSUFFICIENT_BUFFER.0 && bytes <= 16 * 1024 * 1024 {
            buf.resize((bytes as usize).div_ceil(4).max(1), 0);
            continue;
        }
        if status != 0 {
            return None;
        }
        // Both tables consist of a DWORD count followed by fixed-sized rows.
        // Use the SDK offsets, including any padding. No remote fields are read.
        let (offset, stride, port, pid) = if v6 {
            (
                std::mem::offset_of!(MIB_TCP6TABLE_OWNER_PID, table),
                size_of::<MIB_TCP6ROW_OWNER_PID>(),
                std::mem::offset_of!(MIB_TCP6ROW_OWNER_PID, dwLocalPort),
                std::mem::offset_of!(MIB_TCP6ROW_OWNER_PID, dwOwningPid),
            )
        } else {
            (
                std::mem::offset_of!(MIB_TCPTABLE_OWNER_PID, table),
                size_of::<MIB_TCPROW_OWNER_PID>(),
                std::mem::offset_of!(MIB_TCPROW_OWNER_PID, dwLocalPort),
                std::mem::offset_of!(MIB_TCPROW_OWNER_PID, dwOwningPid),
            )
        };
        let words = (stride / 4).checked_mul(buf[0] as usize)?;
        let rows = buf.get(offset / 4..)?.get(..words)?;
        for row in rows.chunks_exact(stride / 4) {
            let number = u16::from_be(row[port / 4] as u16);
            if number != 0 {
                out.insert((number, row[pid / 4]));
            }
        }
        return Some(());
    }
    None
}

// A folder is a hint, not an assertion about the user's workspace. Never
// resolve or open a path supplied by another process.
fn folder(path: &Path, script: bool) -> Option<String> {
    if !path.is_absolute() {
        return None;
    }
    let marker = path.ancestors().find(|p| {
        p.file_name().is_some_and(|s| {
            s.eq_ignore_ascii_case("node_modules") || s.eq_ignore_ascii_case(".venv") || s.eq_ignore_ascii_case("venv")
        })
    });
    let base = if let Some(root) = marker {
        root.parent()?
    } else if script
        && matches!(
            path.extension()?.to_str()?.to_ascii_lowercase().as_str(),
            "py" | "pyw" | "js" | "mjs" | "cjs" | "ts" | "tsx" | "php" | "rb" | "jar" | "dll"
        )
    {
        path.parent()?
    } else {
        return None;
    };
    let name = base.file_name()?.to_str()?;
    (!name.chars().any(char::is_control) && name.len() <= 128).then(|| name.to_owned())
}

fn script_folder(line: &str) -> Option<String> {
    let mut count = 0;
    // SAFETY: argv and its strings remain valid until the single LocalFree.
    unsafe {
        let argv = CommandLineToArgvW(&HSTRING::from(line), &mut count);
        if argv.is_null() {
            return None;
        }
        // Only inspect the script position. Inline code and option values
        // could be sensitive, so don't search the command line for a path.
        let result = if count >= 2 {
            let arg = argv.add(1).read().to_string().ok();
            arg.and_then(|s| folder(Path::new(&s), true))
        } else {
            None
        };
        LocalFree(Some(HLOCAL(argv.cast())));
        result
    }
}

fn verify(p: &Process) -> Option<Owner> {
    if p.key.started == 0 {
        return None;
    }
    // SAFETY: limited query access, with a handle scoped to this lookup.
    let h = Handle(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, p.key.pid) }.ok()?);
    let [mut created, mut exit, mut kernel, mut user] = [FILETIME::default(); 4];
    // SAFETY: Windows fills each of the four FILETIMEs.
    unsafe { GetProcessTimes(h.0, &mut created, &mut exit, &mut kernel, &mut user) }.ok()?;
    let started = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
    if p.key.started != started {
        return None;
    }
    let development = runtime(&p.name) && p.id.services.is_empty();
    let folder = if development {
        p.id.path
            .as_deref()
            .and_then(|s| folder(Path::new(s), false))
            .or_else(|| identity::command_line(h.0).and_then(|s| script_folder(&s)))
    } else {
        None
    };
    let mut ram = crate::model::group::Sum::default();
    ram.add(p.private_ws);
    Some(Owner {
        key: p.key,
        name: p.name.clone(),
        ram,
        folder,
        development,
    })
}

pub(crate) fn read(processes: &[Process]) -> Ports {
    let mut bindings = Bindings::new();
    let ipv4 = table(false, &mut bindings);
    let ipv6 = table(true, &mut bindings);
    let by_pid: HashMap<_, _> = processes.iter().map(|p| (p.key.pid, p)).collect();
    let mut owners = HashMap::new();
    let listeners = bindings
        .into_iter()
        .map(|(port, pid)| {
            let owner = owners.entry(pid).or_insert_with(|| verify(by_pid.get(&pid)?)).clone();
            Listener { port, pid, owner }
        })
        .collect();
    Ports {
        listeners,
        incomplete: ipv4.is_none() || ipv6.is_none(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    #[test]
    fn finds_own_listener_and_forgets_closed_socket() {
        let socket = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = socket.local_addr().unwrap().port();
        let mut rows = Bindings::new();
        table(false, &mut rows).unwrap();
        assert!(rows.contains(&(port, std::process::id())));
        drop(socket);
        rows.clear();
        table(false, &mut rows).unwrap();
        assert!(!rows.contains(&(port, std::process::id())));
    }

    #[test]
    fn checks_start_time_and_merges_dual_stack_listeners() {
        let socket = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = socket.local_addr().unwrap().port();
        let ipv6 = TcpListener::bind(("::1", port)).ok();
        let pid = std::process::id();
        if ipv6.is_some() {
            let mut rows = Bindings::new();
            table(true, &mut rows).unwrap();
            assert!(rows.contains(&(port, pid)));
        }
        let raw = super::super::processes::read(&mut vec![])
            .unwrap()
            .into_iter()
            .find(|p| p.key.pid == pid)
            .unwrap();
        let mut p = Process {
            key: raw.key,
            cpu_ticks: raw.cpu_ticks,
            parent_pid: raw.parent_pid,
            name: raw.name,
            id: Default::default(),
            commit: raw.commit,
            private_ws: raw.private_ws,
            working_set: raw.working_set,
        };
        let result = read(std::slice::from_ref(&p));
        let ours: Vec<_> = result
            .listeners
            .iter()
            .filter(|l| l.port == port && l.pid == pid)
            .collect();
        assert_eq!(ours.len(), 1);
        assert_eq!(ours[0].owner.as_ref().unwrap().key, p.key);
        p.key.started += 1;
        assert!(verify(&p).is_none());
    }

    #[test]
    fn project_hints_require_evidence() {
        assert_eq!(
            script_folder(r#"node.exe "D:\My Work\portfolio\node_modules\vite\bin\vite.js""#).as_deref(),
            Some("portfolio")
        );
        assert_eq!(
            script_folder(r"python.exe C:\work\api-server\serve.py").as_deref(),
            Some("api-server")
        );
        assert_eq!(
            folder(Path::new(r"D:\web\.venv\Scripts\python.exe"), false).as_deref(),
            Some("web")
        );
        assert_eq!(
            script_folder(r"python.exe -m http.server --token C:\private\secret.py"),
            None
        );
        assert_eq!(script_folder("node.exe server.js"), None);
    }
}

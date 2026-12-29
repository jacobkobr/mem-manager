//! Turns processes into apps.
//!
//! This is the simple first version: package, then product name, then file name.
//! Parent processes, WebView2 hosts and command lines are not used yet.

use std::collections::{BTreeMap, HashMap};

use super::snapshot::{AdapterId, Process, Reading, Snapshot};

/// A sum that remembers whether part of it could not be read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sum {
    pub bytes: u64,
    pub unknown: u32,
}

impl Sum {
    pub fn add(&mut self, r: Reading) {
        match r {
            Reading::Bytes(b) => self.bytes += b,
            Reading::Unknown => self.unknown += 1,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct App {
    pub name: String,
    pub pids: Vec<u32>,
    pub ram: Sum,
    /// See `Process::possibly_more`. Never part of `ram`.
    pub possibly_more: u64,
    pub gpu: BTreeMap<AdapterId, Sum>,
}

#[derive(Debug, Default)]
pub struct Apps {
    pub apps: Vec<App>,
    /// Memory that Windows holds in compressed form for all apps.
    pub compressed: Sum,
    /// RAM in use that no process owns alone: shared memory, kernel and drivers.
    /// Worked out as the remainder. Negative if readings moved between calls.
    pub unowned: i64,
    /// GPU memory of processes that are not in the process list.
    pub gpu_unmatched: BTreeMap<AdapterId, Sum>,
}

const COMPRESSION: &str = "Memory Compression";

pub fn group(snap: &Snapshot) -> Apps {
    let mut out = Apps::default();
    let mut apps: BTreeMap<String, App> = BTreeMap::new();
    let mut key_of: HashMap<u32, String> = HashMap::new();
    let mut owned = 0u64;

    for p in &snap.processes {
        if let Reading::Bytes(b) = p.private_ws {
            owned += b;
        }
        if p.name == COMPRESSION && p.path.is_none() {
            out.compressed.add(p.private_ws);
            continue;
        }
        let name = app_name(p);
        let key = name.to_lowercase();
        let app = apps.entry(key.clone()).or_insert_with(|| App { name, ..App::default() });
        app.pids.push(p.key.pid);
        app.ram.add(p.private_ws);
        app.possibly_more += p.possibly_more();
        key_of.insert(p.key.pid, key);
    }

    for g in &snap.gpu {
        let per_adapter = match key_of.get(&g.pid).and_then(|k| apps.get_mut(k)) {
            Some(app) => &mut app.gpu,
            None => &mut out.gpu_unmatched,
        };
        per_adapter.entry(g.adapter).or_default().add(g.dedicated);
    }

    out.unowned = snap.ram.used() as i64 - owned as i64;
    out.apps = apps.into_values().collect();
    out.apps.sort_by(|a, b| b.ram.bytes.cmp(&a.ram.bytes).then_with(|| a.name.cmp(&b.name)));
    out
}

fn app_name(p: &Process) -> String {
    if is_windows(p) {
        return "Windows".into();
    }
    if let Some(product) = p.product.as_deref().filter(|s| !s.is_empty()) {
        return product.into();
    }
    if let Some(package) = &p.package {
        // `Publisher.App_hash` -> `Publisher.App`
        return package.split('_').next().unwrap_or(package).into();
    }
    match p.name.len().checked_sub(4).and_then(|n| p.name.split_at_checked(n)) {
        Some((stem, ext)) if ext.eq_ignore_ascii_case(".exe") => stem.into(),
        _ => p.name.clone(),
    }
}

fn is_windows(p: &Process) -> bool {
    match &p.path {
        // Explorer and the shell live here too.
        Some(path) => {
            let path = path.to_lowercase();
            path.get(1..).is_some_and(|rest| rest.starts_with(":\\windows\\"))
        }
        // Kernel processes have no file, and their names have no extension.
        None => p.key.pid <= 4 || !p.name.contains('.'),
    }
}

#[cfg(test)]
mod tests {
    use super::super::snapshot::*;
    use super::*;

    fn process(pid: u32, name: &str, path: Option<&str>, product: Option<&str>, ram: Reading) -> Process {
        Process {
            key: ProcessKey { pid, started: 1 },
            parent_pid: 0,
            name: name.into(),
            path: path.map(Into::into),
            product: product.map(Into::into),
            package: None,
            private_ws: ram,
            working_set: ram,
            commit: ram,
        }
    }

    fn snapshot(processes: Vec<Process>, gpu: Vec<GpuUse>) -> Snapshot {
        let ram = Ram { total: 1000, available: 400, commit_used: 0, commit_limit: 0, kernel_nonpaged: 0 };
        Snapshot { ram, processes, adapters: vec![], gpu, problems: vec![] }
    }

    #[test]
    fn parts_add_up_to_ram_in_use() {
        let snap = snapshot(
            vec![
                process(10, "a.exe", Some(r"C:\Apps\a.exe"), Some("App A"), Reading::Bytes(200)),
                process(11, "a2.exe", Some(r"C:\Apps\a2.exe"), Some("App A"), Reading::Bytes(50)),
                process(12, "svchost.exe", Some(r"C:\Windows\System32\svchost.exe"), Some("Whatever"), Reading::Bytes(100)),
                process(13, "Memory Compression", None, None, Reading::Bytes(30)),
            ],
            vec![],
        );
        let got = group(&snap);
        let rows: Vec<_> = got.apps.iter().map(|a| (a.name.as_str(), a.ram.bytes)).collect();
        assert_eq!(rows, [("App A", 250), ("Windows", 100)]);
        assert_eq!(got.compressed.bytes, 30);
        let apps: u64 = got.apps.iter().map(|a| a.ram.bytes).sum();
        assert_eq!((apps + got.compressed.bytes) as i64 + got.unowned, snap.ram.used() as i64);
    }

    #[test]
    fn unknown_readings_stay_visible_and_are_not_added() {
        let gpu = AdapterId(1);
        let snap = snapshot(
            vec![process(10, "a.exe", None, None, Reading::Unknown)],
            vec![
                GpuUse { pid: 10, adapter: gpu, dedicated: Reading::Unknown, shared: Reading::Bytes(0) },
                GpuUse { pid: 10, adapter: gpu, dedicated: Reading::Bytes(7), shared: Reading::Bytes(0) },
                GpuUse { pid: 99, adapter: gpu, dedicated: Reading::Bytes(5), shared: Reading::Bytes(0) },
            ],
        );
        let got = group(&snap);
        assert_eq!(got.apps[0].name, "a");
        assert_eq!(got.apps[0].ram, Sum { bytes: 0, unknown: 1 });
        assert_eq!(got.apps[0].gpu[&gpu], Sum { bytes: 7, unknown: 1 });
        assert_eq!(got.gpu_unmatched[&gpu], Sum { bytes: 5, unknown: 0 });
    }

    #[test]
    fn possibly_more_needs_both_ram_and_commit() {
        let of = |private, ws, commit| {
            let mut p = process(10, "x.exe", None, None, Reading::Bytes(private));
            p.working_set = Reading::Bytes(ws);
            p.commit = Reading::Bytes(commit);
            p.possibly_more()
        };
        assert_eq!(of(3780, 8942, 8874), 5094); // a real game, in MB
        assert_eq!(of(100, 400, 100), 0); // only shared libraries
        assert_eq!(of(100, 100, 900), 0); // promised, but not in RAM
    }

    #[test]
    fn a_windows_folder_elsewhere_is_not_windows() {
        let p = process(10, "x.exe", Some(r"D:\Games\Windows\x.exe"), None, Reading::Bytes(1));
        assert_eq!(app_name(&p), "x");
    }
}

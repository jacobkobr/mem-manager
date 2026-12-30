//! Grouping, checked against a process list recorded on a real PC while a game
//! was running, plus small edits to it for cases that PC did not have.

use std::sync::Arc;

use mem_manager::model::group::{App, Apps, group};
use mem_manager::model::recording;
use mem_manager::model::role::Role;
use mem_manager::model::snapshot::*;

fn desktop() -> Snapshot {
    recording::read(include_str!("recordings/desktop.tsv")).expect("a valid recording")
}

fn app<'a>(apps: &'a Apps, name: &str) -> &'a App {
    let found: Vec<_> = apps.apps.iter().filter(|a| a.name == name).collect();
    assert_eq!(found.len(), 1, "apps called {name}: {:?}", apps.apps.iter().map(|a| &a.name).collect::<Vec<_>>());
    found[0]
}

fn labels(app: &App) -> Vec<&str> {
    app.parts.iter().map(|p| p.label.as_str()).collect()
}

fn pid_of(snap: &Snapshot, name: &str) -> u32 {
    snap.processes.iter().find(|p| p.name == name).unwrap().key.pid
}

fn owner(apps: &Apps, pid: u32) -> &str {
    let has = |a: &&App| a.parts.iter().flat_map(|p| &p.members).any(|m| m.key.pid == pid);
    &apps.apps.iter().find(has).expect("every process belongs to an app").name
}

fn add(snap: &mut Snapshot, pid: u32, parent: u32, started: u64, name: &str, id: Identity) {
    let mb = Reading::Bytes(100 << 20);
    snap.processes.push(Process {
        key: ProcessKey { pid, started },
        cpu_ticks: None,
        parent_pid: parent,
        name: name.into(),
        id: Arc::new(id),
        private_ws: mb,
        working_set: mb,
        commit: mb,
    });
}

const LATE: u64 = u64::MAX / 2;

#[test]
fn steam_with_39_helpers_is_one_app() {
    let mut snap = desktop();
    let root = pid_of(&snap, "steam.exe");
    let helper = snap.processes.iter().find(|p| p.name == "steamwebhelper.exe").unwrap().id.clone();
    let have = snap.processes.iter().filter(|p| p.name == "steamwebhelper.exe").count();
    for i in have..39 {
        let id = Identity { role: Role::Page, ..(*helper).clone() };
        add(&mut snap, 900_000 + i as u32, root, LATE, "steamwebhelper.exe", id);
    }
    let apps = group(&snap);
    let steam = app(&apps, "Steam");
    let helpers = steam.parts.iter().flat_map(|p| &p.members).filter(|m| m.name == "steamwebhelper.exe");
    assert_eq!(helpers.count(), 39);
    assert!(labels(steam).contains(&"Pages"));
}

#[test]
fn a_game_started_from_steam_is_its_own_app() {
    let snap = desktop();
    let game = pid_of(&snap, "cs2.exe");
    let parent = snap.processes.iter().find(|p| p.key.pid == game).unwrap().parent_pid;
    assert_eq!(parent, pid_of(&snap, "steam.exe"));
    let apps = group(&snap);
    assert_eq!(owner(&apps, game), "Counter-Strike 2");
    assert_eq!(app(&apps, "Counter-Strike 2").processes, 1);
}

#[test]
fn chrome_shows_tabs_and_extensions_separately() {
    let apps = group(&desktop());
    let chrome = app(&apps, "Google Chrome");
    for want in ["Tabs", "Extensions", "Graphics", "Network", "Main program"] {
        assert!(labels(chrome).contains(&want), "{want} missing from {:?}", labels(chrome));
    }
}

#[test]
fn webview2_belongs_to_its_host() {
    let snap = desktop();
    let apps = group(&snap);
    assert!(labels(app(&apps, "Microsoft Teams")).contains(&"Web content"));
    for p in snap.processes.iter().filter(|p| p.name == "msedgewebview2.exe") {
        let owner = owner(&apps, p.key.pid);
        assert!(["Microsoft Teams", "Windows"].contains(&owner), "{owner}");
    }
}

#[test]
fn a_reused_pid_is_not_a_parent() {
    let mut snap = desktop();
    let steam = snap.processes.iter().find(|p| p.name == "steam.exe").unwrap().key;
    let console = Identity { path: Some(r"C:\Windows\System32\conhost.exe".into()), ..Default::default() };
    // Same parent PID; one started after Steam, the other before Steam existed.
    add(&mut snap, 900_001, steam.pid, steam.started + 1, "conhost.exe", console.clone());
    add(&mut snap, 900_002, steam.pid, steam.started - 1, "conhost.exe", console);
    let apps = group(&snap);
    assert_eq!(owner(&apps, 900_001), "Steam");
    assert_eq!(owner(&apps, 900_002), "Windows");
}

#[test]
fn impossible_gpu_values_stay_unknown_in_the_app() {
    let snap = desktop();
    let clips = pid_of(&snap, "discord_clips.exe");
    let used = snap.gpu.iter().find(|g| g.pid == clips && g.adapter == snap.adapters[0].id).unwrap();
    assert_eq!(used.dedicated, Reading::Unknown, "Windows reported over 1 TB here");
    let apps = group(&snap);
    let sum = app(&apps, "Discord").gpu[&snap.adapters[0].id];
    assert_eq!(sum.unknown, 1);
    assert!(sum.bytes < snap.adapters[0].dedicated_capacity);
}

#[test]
fn apps_have_the_names_people_use() {
    let apps = group(&desktop());
    for name in ["Codex", "NordVPN", "Stream Deck", "Discord", "Unity Hub", "G HUB", "Blender", "Claude Code", "Claude"] {
        app(&apps, name);
    }
}

#[test]
fn windows_is_one_app_with_named_services() {
    let apps = group(&desktop());
    let windows = app(&apps, "Windows");
    assert!(windows.is_windows);
    assert!(labels(windows).contains(&"Security"));
    let services = windows.parts.iter().find(|p| p.label == "Background services").unwrap();
    assert!(services.members.iter().any(|m| m.name == "Windows Audio"), "{:?}", services.members);
}

#[test]
fn nothing_is_lost_or_counted_twice() {
    let snap = desktop();
    let apps = group(&snap);
    let sum: u64 = apps.apps.iter().map(|a| a.ram.bytes).sum::<u64>() + apps.compressed.bytes;
    assert_eq!(sum as i64 + apps.unowned, snap.ram.used() as i64);
    for a in &apps.apps {
        assert_eq!(a.ram.bytes, a.parts.iter().map(|p| p.ram.bytes).sum::<u64>());
        assert_eq!(a.processes, a.parts.iter().map(|p| p.members.len()).sum::<usize>());
        for p in &a.parts {
            assert_eq!(p.ram.bytes, p.members.iter().map(|m| m.ram.bytes).sum::<u64>());
        }
    }
}

#[test]
fn memory_reconciles_without_adding_mappings_or_standby() {
    let mut snap = desktop();
    snap.ram.modified = Some(64 << 20);
    snap.ram.standby = Some(512 << 20);
    let saved = recording::read(&recording::write(&snap)).unwrap();
    assert_eq!(saved.ram.standby, snap.ram.standby);
    assert_eq!(saved.ram.paged_resident, None);
    let before = group(&snap);
    for p in &mut snap.processes {
        if let Reading::Bytes(n) = p.private_ws {
            p.working_set = Reading::Bytes(n + (5 << 30));
            p.commit = Reading::Unknown;
        }
    }
    let apps = group(&snap);
    assert_eq!(before.unowned, apps.unowned);
    assert!(app(&apps, "Steam").shareable().unwrap() >= 5 << 30);
    let rows = apps.breakdown(&snap.ram);
    assert_eq!(rows.len(), 3);
    assert_eq!(rows.iter().map(|x| x.1).sum::<u64>(), apps.unowned as u64);
    snap.ram.paged_resident = Some(u64::MAX);
    assert!(apps.breakdown(&snap.ram).is_empty());
    snap.ram.available = snap.ram.total;
    assert!(group(&snap).breakdown(&snap.ram).is_empty());
}

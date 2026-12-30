use mem_manager::model::{
    diagnostics::Diagnostics,
    group::{Apps, group},
    snapshot::*,
};

const MB: u64 = 1 << 20;
fn process(name: &str, pid: u32, parent: u32, started: u64, mb: u64) -> Process {
    let bytes = Reading::Bytes(mb * MB);
    Process {
        key: ProcessKey { pid, started },
        cpu_ticks: None,
        parent_pid: parent,
        name: name.into(),
        id: Identity {
            path: Some(format!(r"C:\Program Files\{name}\{name}")),
            ..Default::default()
        }
        .into(),
        private_ws: bytes,
        working_set: bytes,
        commit: bytes,
    }
}
fn frame(processes: Vec<Process>, visible: &[u32]) -> Apps {
    let mut a = group(&Snapshot {
        processes,
        ram: Ram {
            total: 16 << 30,
            available: 4 << 30,
            commit_used: 0,
            commit_limit: 0,
            kernel_nonpaged: 0,
            paged_resident: None, modified: None, standby: None,
        },
        gpu: vec![],
        adapters: vec![],
        problems: vec![],
    });
    a.windows = Some(visible.iter().copied().collect());
    a
}
fn editor() -> Process {
    process("Editor.exe", 100, 0, 100, 500)
}
fn server() -> Process {
    process("node.exe", 200, 100, 200, 300)
}

#[test]
fn busy_small_worker_reports_only_cpu_spent_after_exit() {
    let mut d = Diagnostics::default();
    let mut p = server();
    p.private_ws = Reading::Bytes(20 * MB);
    for t in (0..=210).step_by(10) {
        p.cpu_ticks = Some((1000 + t / 2) * 10_000_000);
        let list = if t < 20 {
            vec![editor(), p.clone()]
        } else {
            vec![p.clone()]
        };
        d.add(t, &frame(list, &[100]));
    }
    let notes = d.reports.values().next().unwrap().notes.join(" ");
    assert!(notes.contains("CPU time since exit 95 s"));
    p.key.started += 1;
    d.add(211, &frame(vec![p], &[]));
    assert!(d.reports.is_empty());
}

#[test]
fn slow_commit_growth_needs_the_long_window() {
    let mut d = Diagnostics::default();
    for i in 0..=372 {
        let mut p = editor();
        p.commit = Reading::Bytes((200 + i) * MB);
        d.add(i * 10, &frame(vec![p], &[100]));
        if i < 372 {
            assert!(d.reports.is_empty());
        }
    }
    assert!(d.reports.values().next().unwrap().notes.join(" ").contains("60 min"));
}

#[test]
fn browser_helpers_and_services_are_not_inferred_from_window_loss() {
    for mut p in [server(), process("chrome.exe", 200, 100, 200, 400)] {
        let mut d = Diagnostics::default();
        if p.name == "node.exe" {
            std::sync::Arc::make_mut(&mut p.id).services.push("Sync".into());
        }
        let both = frame(vec![editor(), p.clone()], &[100]);
        d.add(0, &both);
        d.add(10, &both);
        for t in (20..400).step_by(10) {
            d.add(t, &frame(vec![p.clone()], &[]));
            assert!(d.reports.is_empty());
        }
    }
}

#[test]
fn survivor_keeps_original_owner_through_regrouping() {
    let mut d = Diagnostics::default();
    let mut child = server();
    child.parent_pid = 150;
    let both = frame(
        vec![editor(), process("cmd.exe", 150, 100, 150, 5), child.clone()],
        &[100],
    );
    let orphan = frame(vec![child], &[]);
    d.add(0, &both);
    d.add(10, &both);
    assert!(d.launcher(server().key, &both, 10).unwrap().contains("open"));
    for t in (20..200).step_by(10) {
        d.add(t, &orphan);
        assert!(d.reports.is_empty());
    }
    d.add(200, &orphan);
    assert!(d.launcher(server().key, &orphan, 200).unwrap().contains("exited 3 min ago"));
    let id = &orphan.apps[0].id;
    let r = &d.reports[id];
    assert_eq!(r.label, "After exit");
    assert!(r.notes.join(" ").contains("Editor"));
    d.acknowledge(id);
    assert!(d.reports.is_empty());
    d.add(210, &orphan);
    assert!(d.reports.is_empty());
}

#[test]
fn tray_restart_reuse_gap_and_missing_evidence_are_quiet() {
    for case in 0..8 {
        let mut d = Diagnostics::default();
        let both = frame(vec![editor(), server()], &[100]);
        d.add(0, &both);
        if case != 0 {
            d.add(10, &both);
        }
        let mut s = server();
        let mut e = editor();
        if case == 1 {
            s.key.started = 300;
        }
        if case == 2 {
            e.key.started = 300;
        }
        if case == 3 {
            s.private_ws = Reading::Bytes(10 * MB);
        }
        let mut after = frame(
            if matches!(case, 2 | 4) { vec![s, e] } else { vec![s] },
            if case == 5 { &[200] } else { &[] },
        );
        if case == 6 {
            after.windows = None;
        }
        for t in (if case == 7 { 100 } else { 20 }..400).step_by(10) {
            d.add(t, &after);
            assert!(d.reports.is_empty(), "case {case}");
        }
    }
}

#[test]
fn detects_commit_when_ram_is_flat_and_forgets_on_release() {
    let mut d = Diagnostics::default();
    let mut p = editor();
    for i in 0..=72 {
        p.commit = Reading::Bytes((500 + i * 6 + i % 4 * 10) * MB);
        d.add(i * 10, &frame(vec![p.clone()], &[100]));
    }
    let r = d.reports.values().next().unwrap();
    assert!(r.notes.join(" ").contains("Private commit"));
    d.add(730, &frame(vec![editor()], &[100]));
    assert!(d.reports.is_empty());
}

#[test]
fn sustained_ram_alone_is_not_a_leak_claim() {
    let mut d = Diagnostics::default();
    for i in 0..=72 {
        let mut p = editor();
        p.private_ws = Reading::Bytes((200 + i * 4) * MB);
        d.add(i * 10, &frame(vec![p], &[100]));
    }
    let notes = d.reports.values().next().unwrap().notes.join(" ");
    assert!(notes.contains("Private RAM") && !notes.contains("leak"));
}

#[test]
fn startup_steps_periodic_release_and_missing_data_are_quiet() {
    for case in 0..4 {
        let mut d = Diagnostics::default();
        for i in 0..=120 {
            let mut p = editor();
            p.commit = match case {
                0 => Reading::Bytes((500 + (i % 10) * 50) * MB),
                1 => Reading::Bytes(if i < 45 { 500 * MB } else { 3000 * MB }),
                2 => Reading::Bytes((500 + i.min(10) * 100) * MB),
                _ if i % 15 == 0 => Reading::Unknown,
                _ => Reading::Bytes((500 + i * 6) * MB),
            };
            d.add(i * 10, &frame(vec![p], &[100]));
            assert!(d.reports.is_empty());
        }
    }
}

#[test]
fn learned_reference_survives_reload_and_quarantines_outliers() {
    let mut d = Diagnostics::default();
    for i in 0..420 {
        let mut p = editor();
        p.key.started = 1 + i / 140;
        p.private_ws = Reading::Bytes(if i % 12 == 0 { 900 * MB } else { 200 * MB });
        d.add(i * 10, &frame(vec![p], &[100]));
    }
    let text = d.write();
    assert!(!text.contains("Editor"));
    let mut d = Diagnostics::read(&text, 0, 4200);
    let mut p = editor();
    p.private_ws = Reading::Bytes(850 * MB);
    for i in 420..600 {
        d.add(i * 10, &frame(vec![p.clone()], &[100]));
        assert_eq!(d.reports.is_empty(), i < 444);
    }
    assert_eq!(d.reports.values().next().unwrap().label, "High RAM");
    assert_eq!(d.write(), text);
    let mut updated = p.clone();
    std::sync::Arc::make_mut(&mut updated.id).version = Some("2.0".into());
    let mut update_history = Diagnostics::read(&text, 0, 6000);
    for i in 600..660 {
        update_history.add(i * 10, &frame(vec![updated.clone()], &[100]));
        assert!(update_history.reports.is_empty());
    }
    for i in 600..660 {
        d.add(i * 10, &frame(vec![p.clone()], &[]));
        assert!(d.reports.is_empty());
    }
    d.forget_before(7000);
    assert_eq!(d.write(), "{}");
    assert_eq!(Diagnostics::read("damaged", 0, 1).write(), "{}");
}

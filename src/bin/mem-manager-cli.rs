//! Prints apps with their RAM and GPU memory.

use std::time::{Duration, Instant};

use mem_manager::model::group::{App, Sum, group};
use mem_manager::model::recording;
use mem_manager::model::snapshot::{Reading, Snapshot};
use mem_manager::sampler::Sampler;

const USAGE: &str = "\
Usage: mem-manager-cli [--all] [--parts] [--processes] [--record] [--watch SECONDS]
  --all        list every app, not only the 25 largest
  --processes  list processes as tab-separated values, in bytes
  --parts      show what each app consists of
  --record     write one sample as a recording, without personal paths
  --watch N    repeat every N seconds";

fn main() {
    let (mut all, mut parts, mut processes, mut watch) = (false, false, false, None);
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--all" => all = true,
            "--parts" => parts = true,
            "--processes" => processes = true,
            "--record" => {
                let snap = Sampler::new().sample().unwrap_or_else(|e| fail(&e.to_string()));
                return print!("{}", recording::write(&snap));
            }
            "--watch" => match args.next().and_then(|n| n.parse::<u64>().ok()).filter(|&n| n > 0) {
                Some(n) => watch = Some(Duration::from_secs(n)),
                None => fail(USAGE),
            },
            "--help" | "-h" => return println!("{USAGE}"),
            _ => fail(USAGE),
        }
    }

    let mut sampler = Sampler::new();
    loop {
        let start = Instant::now();
        let snap = sampler.sample().unwrap_or_else(|e| fail(&format!("Could not read memory use: {e}")));
        let took = start.elapsed();
        if processes {
            print_processes(&snap);
        } else {
            print_apps(&snap, all, parts);
            println!("\nSampled in {:.1} ms", took.as_secs_f64() * 1000.0);
        }
        for p in &snap.problems {
            eprintln!("Note: {p}");
        }
        match watch {
            Some(interval) => std::thread::sleep(interval),
            None => break,
        }
    }
}

fn fail(message: &str) -> ! {
    eprintln!("{message}");
    std::process::exit(1)
}

fn print_apps(snap: &Snapshot, all: bool, parts: bool) {
    let r = &snap.ram;
    println!("RAM      {} in use / {} available / {} total", gb(r.used()), gb(r.available), gb(r.total));
    println!("Commit   {} left of {}", gb(r.commit_limit.saturating_sub(r.commit_used)), gb(r.commit_limit));
    for a in &snap.adapters {
        match a.dedicated_used {
            Reading::Bytes(used) => {
                let free = a.dedicated_capacity.saturating_sub(used);
                println!("GPU      {} free of {}  {}", gb(free), gb(a.dedicated_capacity), a.name);
            }
            Reading::Unknown => println!("GPU      unknown free of {}  {}", gb(a.dedicated_capacity), a.name),
        }
    }

    let gpu = snap.adapters.first();
    let gpu_cell = |app: &App| match gpu.and_then(|a| app.gpu.get(&a.id)) {
        Some(&sum) => cell(sum),
        None => "-".into(),
    };
    println!("\n{:<44} {:>5} {:>12} {:>12}", "App", "Procs", "Private RAM", "GPU memory");
    let grouped = group(snap);
    let limit = if all { usize::MAX } else { 25 };
    for app in grouped.apps.iter().take(limit) {
        let name: String = app.name.chars().take(44).collect();
        println!("{name:<44} {:>5} {:>12} {:>12}", app.processes, cell(app.ram), gpu_cell(app));
        for part in app.parts.iter().filter(|_| parts) {
            let used = gpu.and_then(|a| part.gpu.get(&a.id)).map_or("-".into(), |&s| cell(s));
            println!("    {:<40} {:>5} {:>12} {used:>12}", part.label, part.members.len(), cell(part.ram));
        }
    }
    if grouped.apps.len() > limit {
        let mut rest = Sum::default();
        let mut procs = 0;
        for app in &grouped.apps[limit..] {
            rest.bytes += app.ram.bytes;
            rest.unknown += app.ram.unknown;
            procs += app.processes;
        }
        let name = format!("{} smaller apps (--all lists them)", grouped.apps.len() - limit);
        println!("{name:<44} {procs:>5} {:>12}", cell(rest));
    }
    println!("{:<44} {:>5} {:>12}", "Compressed memory", "", cell(grouped.compressed));
    let unowned = match u64::try_from(grouped.unowned) {
        Ok(b) => mb(b),
        Err(_) => "unknown".into(),
    };
    println!("{:<44} {:>5} {unowned:>12}", "Shared, kernel and drivers (remainder)", "");
    println!("{:<44} {:>5} {:>12}", "In use", "", mb(r.used()));

    for (label, amount) in grouped.breakdown(r) {
        println!("  {label:<46} {:>14}", mb(amount));
    }
    if let Some(n) = r.standby { println!("Standby (included in available): {}", mb(n)); }
    println!("\nWorking sets include shared pages and may overlap:");
    for app in grouped.apps.iter().filter(|a| a.shareable().is_some_and(|n| n >= 256 << 20)) {
        println!("{}  {} private / {} resident", app.name, mb(app.ram.bytes), mb(app.resident.bytes));
    }

    if let Some(a) = gpu {
        if let Some(&sum) = grouped.gpu_unmatched.get(&a.id) {
            println!("{:<44} {:>5} {:>12} {:>12}", "GPU memory of processes not listed", "", "", cell(sum));
        }
        println!("\nGPU memory is for {}. '?' marks a sum with an unreadable part.", a.name);
    }
}

fn print_processes(snap: &Snapshot) {
    println!("pid\tparent\tstarted\tprivate_ws\tgpu_dedicated\tname\thas_path\tproduct");
    let gpu = snap.adapters.first().map(|a| a.id);
    let text = |r: Reading| match r {
        Reading::Bytes(b) => b.to_string(),
        Reading::Unknown => "unknown".into(),
    };
    for p in &snap.processes {
        let used = snap.gpu.iter().find(|g| g.pid == p.key.pid && Some(g.adapter) == gpu);
        println!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            p.key.pid,
            p.parent_pid,
            p.key.started,
            text(p.private_ws),
            used.map_or("-".into(), |g| text(g.dedicated)),
            p.name,
            p.id.path.is_some(),
            p.id.product.as_deref().unwrap_or("")
        );
    }
}

fn cell(sum: Sum) -> String {
    match sum {
        Sum { bytes, unknown: 0 } => mb(bytes),
        Sum { bytes: 0, .. } => "unknown".into(),
        Sum { bytes, .. } => format!("{} ?", mb(bytes)),
    }
}

fn mb(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / (1u64 << 20) as f64)
}

fn gb(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / (1u64 << 30) as f64)
}

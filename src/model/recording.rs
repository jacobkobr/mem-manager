//! One sample as text, for tests and screenshots. Personal folders are removed
//! when it is written, and launch flags are never part of a snapshot.

use std::sync::Arc;

use super::role::Role;
use super::snapshot::*;

pub fn write(snap: &Snapshot) -> String {
    let r = &snap.ram;
    let mut out = format!(
        "ram\t{}\t{}\t{}\t{}\t{}\n",
        r.total, r.available, r.commit_used, r.commit_limit, r.kernel_nonpaged
    );
    let resident = [r.paged_resident, r.modified, r.standby];
    if resident.iter().any(Option::is_some) {
        let [paged, modified, standby] = resident.map(|n| n.map_or("?".into(), |v| v.to_string()));
        out += &format!("resident\t{paged}\t{modified}\t{standby}\n");
    }
    for a in &snap.adapters {
        out += &format!(
            "gpu\t{}\t{}\t{}\t{}\t{}\n",
            a.id.0, a.name, a.dedicated_capacity, a.shared_capacity, number(a.dedicated_used)
        );
    }
    for p in &snap.processes {
        let text = |s: &Option<String>| s.clone().unwrap_or_default();
        out += &[
            "process".to_string(),
            p.key.pid.to_string(),
            p.key.started.to_string(),
            p.parent_pid.to_string(),
            p.name.clone(),
            p.id.path.as_deref().map(anonymous).unwrap_or_default(),
            text(&p.id.product),
            text(&p.id.description),
            text(&p.id.package),
            text(&p.id.game),
            p.id.role.code().into(),
            p.id.services.join("|"),
            number(p.private_ws),
            number(p.working_set),
            number(p.commit),
        ]
        .join("\t");
        out.push('\n');
    }
    for g in &snap.gpu {
        out += &format!("use\t{}\t{}\t{}\t{}\n", g.pid, g.adapter.0, number(g.dedicated), number(g.shared));
    }
    out
}

fn number(r: Reading) -> String {
    match r {
        Reading::Bytes(b) => b.to_string(),
        Reading::Unknown => "?".into(),
    }
}

/// Keeps what grouping needs and drops who the user is and where they work.
fn anonymous(path: &str) -> String {
    let Some(at) = path.to_ascii_lowercase().find(r"\users\") else { return path.into() };
    let (base, rest) = path.split_at(at + r"\users\".len());
    let Some((_, rest)) = rest.split_once('\\') else { return path.into() };
    let keep = rest.to_ascii_lowercase().starts_with(r"appdata\");
    let rest = if keep { rest } else { rest.rsplit('\\').next().unwrap_or(rest) };
    format!(r"{base}User\{rest}")
}

/// `None` if any line is not in the form `write` produces.
pub fn read(text: &str) -> Option<Snapshot> {
    let mut ram = None;
    let (mut processes, mut adapters, mut gpu) = (Vec::new(), Vec::new(), Vec::new());
    for line in text.lines().filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let f: Vec<&str> = line.split('\t').collect();
        let int = |i: usize| f.get(i)?.parse::<u64>().ok();
        let reading = |i: usize| match *f.get(i)? {
            "?" => Some(Reading::Unknown),
            n => n.parse().ok().map(Reading::Bytes),
        };
        let text = |i: usize| Some(Some(f.get(i)?.to_string()).filter(|s| !s.is_empty()));
        match f[0] {
            "ram" => {
                ram = Some(Ram {
                    total: int(1)?,
                    available: int(2)?,
                    commit_used: int(3)?,
                    commit_limit: int(4)?,
                    kernel_nonpaged: int(5)?,
                    paged_resident: None, modified: None, standby: None,
                });
            }
            "resident" => {
                let r = ram.as_mut()?;
                let optional = |i| match reading(i)? {
                    Reading::Bytes(n) => Some(Some(n)),
                    Reading::Unknown => Some(None),
                };
                r.paged_resident = optional(1)?;
                r.modified = optional(2)?;
                r.standby = optional(3)?;
            }
            "gpu" => adapters.push(Adapter {
                id: AdapterId(int(1)?),
                name: f.get(2)?.to_string(),
                dedicated_capacity: int(3)?,
                shared_capacity: int(4)?,
                dedicated_used: reading(5)?,
            }),
            "process" => processes.push(Process {
                key: ProcessKey { pid: int(1)? as u32, started: int(2)? },
                cpu_ticks: None,
                parent_pid: int(3)? as u32,
                name: f.get(4)?.to_string(),
                id: Arc::new(Identity {
                    path: text(5)?,
                    product: text(6)?,
                    description: text(7)?,
                    version: None,
                    package: text(8)?,
                    game: text(9)?,
                    role: Role::from_code(f.get(10)?),
                    services: f.get(11)?.split('|').filter(|s| !s.is_empty()).map(Into::into).collect(),
                }),
                private_ws: reading(12)?,
                working_set: reading(13)?,
                commit: reading(14)?,
            }),
            "use" => gpu.push(GpuUse {
                pid: int(1)? as u32,
                adapter: AdapterId(int(2)?),
                dedicated: reading(3)?,
                shared: reading(4)?,
            }),
            _ => return None,
        }
    }
    Some(Snapshot { ram: ram?, processes, adapters, gpu, problems: Vec::new() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn personal_folders_are_removed() {
        assert_eq!(anonymous(r"C:\Users\Someone\AppData\Local\App\a.exe"), r"C:\Users\User\AppData\Local\App\a.exe");
        assert_eq!(anonymous(r"C:\Users\Someone\Desktop\secret plan\a.exe"), r"C:\Users\User\a.exe");
        assert_eq!(anonymous(r"C:\Windows\a.exe"), r"C:\Windows\a.exe");
    }
}

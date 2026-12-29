//! What happened over hours and days: a timeline with one point a minute, and a
//! report for each time a resource ran low. Both are kept on this PC as text.
//! Only app names and sizes are stored.

use super::group::Apps;
use super::snapshot::{AdapterId, Ram, Reading};

pub const TOP: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resource {
    Ram,
    Gpu,
    /// Memory promised to programs, limited by RAM plus the page file.
    Commit,
}

const RESOURCES: [(Resource, &str); 3] =
    [(Resource::Ram, "ram"), (Resource::Gpu, "gpu"), (Resource::Commit, "commit")];

#[derive(Clone, Debug, PartialEq)]
pub struct User {
    pub name: String,
    pub bytes: u64,
}

/// How full one resource is. `None` if it could not be read.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Level {
    pub used: u64,
    pub total: u64,
}

impl Level {
    pub fn free(&self) -> u64 {
        self.total.saturating_sub(self.used)
    }

    pub fn free_share(&self) -> f64 {
        if self.total == 0 { 1.0 } else { self.free() as f64 / self.total as f64 }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Levels {
    pub ram: Level,
    pub gpu: Option<Level>,
    pub commit: Level,
}

impl Levels {
    pub fn new(ram: &Ram, gpu: Option<(u64, Reading)>) -> Self {
        Self {
            ram: Level { used: ram.used(), total: ram.total },
            gpu: gpu.and_then(|(total, used)| match used {
                Reading::Bytes(used) => Some(Level { used, total }),
                Reading::Unknown => None,
            }),
            commit: Level { used: ram.commit_used, total: ram.commit_limit },
        }
    }

    pub fn of(&self, r: Resource) -> Option<Level> {
        match r {
            Resource::Ram => Some(self.ram),
            Resource::Gpu => self.gpu,
            Resource::Commit => Some(self.commit),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Moment {
    pub at: u64,
    pub ram: Level,
    pub gpu: Option<Level>,
    pub top_ram: Vec<User>,
    pub top_gpu: Vec<User>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Incident {
    pub resource: Resource,
    pub start: u64,
    /// `None` while it is still going on.
    pub end: Option<u64>,
    /// The least that was free.
    pub least_free: u64,
    pub total: u64,
    /// The largest users at that point.
    pub top: Vec<User>,
}

#[derive(Default)]
pub struct Activity {
    pub moments: Vec<Moment>,
    /// Oldest first.
    pub incidents: Vec<Incident>,
    below: [u32; 3],
    /// Set when there is something new to save.
    pub changed: bool,
}

impl Activity {
    /// `low` is the share of free memory below which a resource counts as low.
    pub fn add(&mut self, now: u64, levels: &Levels, apps: &Apps, gpu: Option<AdapterId>, low: f64) {
        if self.moments.last().is_none_or(|m| now >= m.at + 60 || now < m.at) {
            self.moments.push(Moment {
                at: now,
                ram: levels.ram,
                gpu: levels.gpu,
                top_ram: top(apps, None),
                top_gpu: gpu.map_or(Vec::new(), |g| top(apps, Some(g))),
            });
            self.changed = true;
        }
        for (i, (resource, _)) in RESOURCES.iter().enumerate() {
            // A failed reading says nothing about whether memory is low.
            let Some(level) = levels.of(*resource) else { continue };
            let share = level.free_share();
            self.below[i] = if share < low { self.below[i] + 1 } else { 0 };
            let users = || match resource {
                Resource::Gpu => top(apps, gpu),
                _ => top(apps, None),
            };
            let open = self.incidents.iter_mut().rev().find(|x| x.resource == *resource && x.end.is_none());
            match open {
                // It has to recover clearly, so one episode is not reported many times.
                Some(x) if share > low + 0.03 => {
                    x.end = Some(now);
                    self.changed = true;
                }
                Some(x) => {
                    if level.free() < x.least_free {
                        x.least_free = level.free();
                        x.top = users();
                    }
                }
                // Three readings in a row, so a single spike is not reported.
                None if self.below[i] >= 3 => {
                    self.incidents.push(Incident {
                        resource: *resource,
                        start: now,
                        end: None,
                        least_free: level.free(),
                        total: level.total,
                        top: users(),
                    });
                    self.changed = true;
                }
                None => {}
            }
        }
    }

    pub fn is_low(&self, resource: Resource) -> bool {
        self.incidents.iter().any(|x| x.resource == resource && x.end.is_none())
    }

    pub fn forget_before(&mut self, oldest: u64) {
        self.moments.retain(|m| m.at >= oldest);
        self.incidents.retain(|x| x.end.unwrap_or(u64::MAX) >= oldest);
    }

    pub fn write(&self) -> String {
        let level = |l: Option<Level>| l.map_or("-".into(), |l| format!("{}/{}", l.used, l.total));
        let mut out = String::from("mem-manager activity 1\n");
        for m in &self.moments {
            let f = [
                "moment".into(),
                m.at.to_string(),
                level(Some(m.ram)),
                level(m.gpu),
                users_text(&m.top_ram),
                users_text(&m.top_gpu),
            ];
            out += &(f.join("\t") + "\n");
        }
        for x in &self.incidents {
            let code = RESOURCES.iter().find(|r| r.0 == x.resource).map_or("ram", |r| r.1);
            let end = x.end.map_or("-".into(), |e| e.to_string());
            let f = [
                "low".into(),
                code.into(),
                x.start.to_string(),
                end,
                x.least_free.to_string(),
                x.total.to_string(),
                users_text(&x.top),
            ];
            out += &(f.join("\t") + "\n");
        }
        out
    }

    /// Skips lines it does not understand, so a damaged file loses only those.
    pub fn read(text: &str) -> Self {
        let mut out = Self::default();
        for line in text.lines() {
            let f: Vec<&str> = line.split('\t').collect();
            match f[0] {
                "moment" => out.moments.extend(read_moment(&f)),
                "low" => out.incidents.extend(read_incident(&f)),
                _ => {}
            }
        }
        // mem-manager was closed during these, so when they ended is not known. The
        // last moment on record is the latest time they were seen.
        let last = out.moments.last().map_or(0, |m| m.at);
        for x in &mut out.incidents {
            x.end = x.end.or(Some(last.max(x.start)));
        }
        out
    }
}

fn read_moment(f: &[&str]) -> Option<Moment> {
    let level = |s: &str| {
        let (used, total) = s.split_once('/')?;
        Some(Level { used: used.parse().ok()?, total: total.parse().ok()? })
    };
    Some(Moment {
        at: f.get(1)?.parse().ok()?,
        ram: level(f.get(2)?)?,
        gpu: level(f.get(3)?),
        top_ram: read_users(f.get(4)?),
        top_gpu: read_users(f.get(5)?),
    })
}

fn read_incident(f: &[&str]) -> Option<Incident> {
    Some(Incident {
        resource: RESOURCES.iter().find(|r| r.1 == *f.get(1).unwrap_or(&""))?.0,
        start: f.get(2)?.parse().ok()?,
        end: f.get(3)?.parse().ok(),
        least_free: f.get(4)?.parse().ok()?,
        total: f.get(5)?.parse().ok()?,
        top: read_users(f.get(6)?),
    })
}

fn users_text(users: &[User]) -> String {
    let clean = |s: &str| s.replace(['\t', '|', '=', '\n', '\r'], " ");
    users.iter().map(|u| format!("{}={}", clean(&u.name), u.bytes)).collect::<Vec<_>>().join("|")
}

fn read_users(text: &str) -> Vec<User> {
    text.split('|')
        .filter_map(|s| {
            let (name, bytes) = s.split_once('=')?;
            Some(User { name: name.into(), bytes: bytes.parse().ok()? })
        })
        .collect()
}

fn top(apps: &Apps, gpu: Option<AdapterId>) -> Vec<User> {
    let mut all: Vec<User> = apps
        .apps
        .iter()
        .map(|a| User {
            name: a.name.clone(),
            bytes: match gpu {
                Some(g) => a.gpu.get(&g).map_or(0, |s| s.bytes),
                None => a.ram.bytes,
            },
        })
        .filter(|u| u.bytes > 0)
        .collect();
    all.sort_by_key(|u| std::cmp::Reverse(u.bytes));
    all.truncate(TOP);
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    fn levels(free: u64) -> Levels {
        let level = Level { used: 100 - free, total: 100 };
        let fine = Level { used: 10, total: 100 };
        Levels { ram: level, gpu: None, commit: fine }
    }

    fn run(free: &[u64]) -> Activity {
        let mut a = Activity::default();
        for (i, f) in free.iter().enumerate() {
            a.add(1000 + i as u64 * 60, &levels(*f), &Apps::default(), None, 0.10);
        }
        a
    }

    #[test]
    fn one_low_period_is_one_report() {
        let a = run(&[50, 9, 8, 7, 4, 9, 11, 12, 9, 30, 50]);
        assert_eq!(a.incidents.len(), 1, "11 and 12 percent are not yet a recovery");
        let x = &a.incidents[0];
        assert_eq!((x.start, x.end, x.least_free), (1000 + 3 * 60, Some(1000 + 9 * 60), 4));
        assert!(!a.is_low(Resource::Ram));
    }

    #[test]
    fn a_short_spike_is_not_reported() {
        assert!(run(&[50, 5, 5, 50, 5, 50]).incidents.is_empty());
    }

    #[test]
    fn survives_saving_and_damage() {
        let mut a = run(&[50, 9, 8, 7, 4]);
        a.moments[0].top_ram.push(User { name: "Odd|na=me\t".into(), bytes: 5 });
        let text = a.write();
        let b = Activity::read(&format!("{text}moment\tbroken\nnonsense\n"));
        assert_eq!(b.moments.len(), 5);
        assert_eq!(b.moments[0].top_ram, [User { name: "Odd na me ".into(), bytes: 5 }]);
        assert_eq!(b.incidents[0].end, Some(1000 + 4 * 60), "closed at the last moment seen");
    }
}

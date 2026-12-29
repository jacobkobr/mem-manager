//! Evidence for the Now view. Only compact, application-level reference samples
//! survive a restart. A break in observation invalidates all live inferences.
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};

use super::format::size_text;
use super::group::{App, Apps, Member};
use super::snapshot::{ProcessKey, Reading};

const MIB: u64 = 1 << 20;
const STEP: u64 = 10;
const GAP: u64 = 25;

#[derive(Default)]
pub struct Diagnostics {
    last: Option<u64>,
    processes: HashMap<ProcessKey, Track>,
    blocks: HashMap<String, Block>,
    // Context fingerprint -> (Unix seconds, launch fingerprint, private RAM).
    reference: HashMap<u64, VecDeque<(u64, u64, u64)>>,
    pub reports: HashMap<String, Report>,
}

#[derive(Default)]
pub struct Report {
    pub label: &'static str,
    pub notes: Vec<String>,
    pub workers: Vec<ProcessKey>,
    members: HashSet<ProcessKey>,
    worker_lines: usize,
    other_label: &'static str,
}

#[derive(Default)]
struct Track {
    first: u64,
    origin: Option<Origin>,
    expected: bool,
    series: VecDeque<Point>,
}

struct Origin {
    key: ProcessKey,
    path: String,
    name: String,
    confirmed: bool,
    gone: Option<u64>,
    busy_since: Option<u64>,
    peak: u64,
    first_cpu: Option<u64>,
    last_cpu: Option<(u64, u64)>,
    last_ram: Option<(u64, u64)>,
    byte_seconds: u128,
    measured: u64,
}

#[derive(Clone, Copy)]
struct Point {
    at: u64,
    commit: Option<u64>,
    ram: Option<u64>,
}

#[derive(Default)]
struct Block {
    context: u64,
    launch: u64,
    since: u64,
    samples: Vec<u64>,
    high_since: Option<u64>,
}

fn fingerprint(value: impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    value.hash(&mut h);
    h.finish()
}

fn median(mut v: Vec<u64>) -> u64 {
    let mid = v.len() / 2;
    *v.select_nth_unstable(mid).1
}

fn members(a: &App) -> impl Iterator<Item = &Member> {
    a.parts.iter().flat_map(|p| &p.members)
}

fn ram(m: &Member) -> Option<u64> {
    (m.ram.unknown == 0).then_some(m.ram.bytes)
}

// Only narrowly identifiable workers. In particular, a browser or a launcher
// losing its last window is never a reason to flag its remaining processes.
fn worker(m: &Member) -> bool {
    m.identity.services.is_empty()
        && m.identity.path.is_some()
        && matches!(
            m.name.to_ascii_lowercase().as_str(),
            "python.exe"
                | "pythonw.exe"
                | "node.exe"
                | "deno.exe"
                | "bun.exe"
                | "unityshadercompiler.exe"
                | "unitylightmapper.exe"
                | "unity.burst.codegen.exe"
                | "bee_backend.exe"
                | "unitypackagemanager.exe"
        )
}

type Tree<'a> = HashMap<u32, (&'a App, &'a Member)>;

fn owner<'a>(mut child: &'a Member, tree: &Tree<'a>, windows: &HashSet<u32>) -> Option<(&'a App, &'a Member)> {
    for _ in 0..12 {
        let &(app, parent) = tree.get(&child.parent_pid)?;
        if parent.key.started == 0
            || parent.key.started >= child.key.started
            || app.is_windows
            || !parent.identity.services.is_empty()
        {
            return None;
        }
        if windows.contains(&parent.key.pid) {
            let path = parent.identity.path.as_ref()?;
            if !worker(parent)
                && !parent.name.eq_ignore_ascii_case("explorer.exe")
                && app.lead.path.as_ref() == Some(path)
            {
                return Some((app, parent));
            }
            return None;
        }
        child = parent;
    }
    None
}

impl Track {
    fn survivor(
        &mut self,
        now: u64,
        m: &Member,
        tree: &Tree,
        windows: &HashSet<u32>,
        paths: &HashSet<String>,
    ) -> Option<Vec<String>> {
        if !worker(m) && !super::ports::runtime(&m.name) {
            return None;
        }
        if windows.contains(&m.key.pid) {
            self.origin = None;
            return None;
        }
        if let Some((app, parent)) = owner(m, tree, windows) {
            match &mut self.origin {
                Some(o) if o.key == parent.key => o.confirmed = true,
                _ => {
                    self.origin = Some(Origin {
                        key: parent.key,
                        path: parent.identity.path.as_ref()?.to_ascii_lowercase(),
                        name: app.name.clone(),
                        confirmed: false,
                        gone: None,
                        busy_since: None,
                        peak: 0,
                        first_cpu: None,
                        last_cpu: None,
                        last_ram: None,
                        byte_seconds: 0,
                        measured: 0,
                    })
                }
            }
        }
        let o = self.origin.as_mut()?;
        if !o.confirmed || tree.get(&o.key.pid).is_some_and(|(_, p)| p.key == o.key) {
            return None;
        }
        // A new instance may have taken over. Do not resurrect the old claim.
        if paths.contains(o.path.as_str()) {
            self.origin = None;
            return None;
        }
        let gone = *o.gone.get_or_insert(now);
        if self.expected || !worker(m) {
            return None;
        }
        // A busy server may keep very little in RAM. Require at least a quarter
        // of one logical CPU each interval, or substantial resident memory.
        if now == gone {
            o.first_cpu = m.cpu_ticks;
        }
        let previous = o.last_cpu.take();
        o.last_cpu = m.cpu_ticks.map(|ticks| (now, ticks));
        let busy = previous
            .zip(m.cpu_ticks)
            .is_some_and(|((at, old), ticks)| ticks.saturating_sub(old) >= (now - at) * 2_500_000);
        let current = ram(m);
        if let Some(bytes) = current {
            if let Some((at, previous)) = o.last_ram.replace((now, bytes)) {
                o.measured += now - at;
                o.byte_seconds += u128::from(previous) * u128::from(now - at);
            }
            o.peak = o.peak.max(bytes);
        } else {
            o.last_ram = None;
        }
        if !busy && current.is_none_or(|bytes| bytes < 192 * MIB) {
            o.busy_since = None;
            return None;
        }
        if now - *o.busy_since.get_or_insert(now) < 180 {
            return None;
        }
        let mut notes = vec![
            format!("{} (PID {}) still running", m.name, m.key.pid),
            format!("{} exited about {} min ago", o.name, (now - gone) / 60),
        ];
        if let Some(bytes) = current {
            notes.push(format!("RAM now {} · peak {}", size_text(bytes), size_text(o.peak)));
        }
        if o.measured > 0 {
            notes.push(format!(
                "Average RAM since exit {}",
                size_text((o.byte_seconds / u128::from(o.measured)) as u64)
            ));
        }
        if let Some(ticks) = o
            .first_cpu
            .zip(m.cpu_ticks)
            .and_then(|(first, last)| last.checked_sub(first))
        {
            notes.push(format!("CPU time since exit {} s", ticks / 10_000_000));
        }
        Some(notes)
    }
}

// Five consecutive time buckets. Compare low readings so periodic garbage
// collection can disprove a trend. A single allocation cannot pass four rises.
fn rise(points: &VecDeque<Point>, span: u64, value: fn(&Point) -> Option<u64>) -> Option<u64> {
    let end = points.back()?.at;
    let start = end.checked_sub(span)?;
    if points.front()?.at > start {
        return None;
    }
    let mut lows = [u64::MAX; 5];
    let mut counts = [0; 5];
    for p in points.iter().rev().take_while(|p| p.at >= start) {
        let i = (((p.at - start) * 5 / span) as usize).min(4);
        lows[i] = lows[i].min(value(p)?);
        counts[i] += 1;
    }
    let gain = lows[4].checked_sub(lows[0])?;
    if counts.iter().any(|&n| n < 3) || gain < (128 * MIB).max((lows[0] / 10).min(512 * MIB)) {
        return None;
    }
    lows.windows(2)
        .all(|w| w[1].saturating_sub(w[0]) >= gain / 12)
        .then_some(gain)
}

impl Track {
    fn growth(&mut self, now: u64, m: &Member) -> Option<(bool, u64, Vec<String>)> {
        if now - self.first < 120 {
            return None;
        }
        let point = Point {
            at: now,
            ram: ram(m),
            commit: match m.commit {
                Reading::Bytes(b) => Some(b),
                Reading::Unknown => None,
            },
        };
        self.series.push_back(point);
        while self.series.front().is_some_and(|p| now - p.at > 3600 + GAP) {
            self.series.pop_front();
        }
        for commit in [true, false] {
            for span in [600, 3600] {
                let metric: fn(&Point) -> Option<u64> = if commit { |p| p.commit } else { |p| p.ram };
                if let Some(gain) = rise(&self.series, span, metric) {
                    let kind = if commit { "Private commit" } else { "Private RAM" };
                    let mut notes = vec![
                        format!("{} · PID {}", m.name, m.key.pid),
                        format!("{kind} lows rose {} in {} min", size_text(gain), span / 60),
                    ];
                    if let (Some(c), Some(r)) = (point.commit, point.ram) {
                        notes.push(format!("Now {} committed · {} RAM", size_text(c), size_text(r)));
                    }
                    notes.push(
                        if commit {
                            "Could be a cache or leak. Recheck after idle."
                        } else {
                            "RAM can rise as pages return to memory."
                        }
                        .into(),
                    );
                    return Some((commit, gain, notes));
                }
            }
        }
        None
    }
}

// Each launch contributes at most four five-minute medians per context.
// Require independent launches before making comparisons. High observations
// never move an established boundary, even if the process runs for days.
impl Diagnostics {
    fn baseline(&mut self, now: u64, app: &App, windows: &HashSet<u32>, suspect: bool) -> Option<Vec<String>> {
        if app.ram.unknown > 0
            || app.lead.path.is_none()
            || members(app).any(|m| m.key.started == 0 || !m.identity.services.is_empty())
        {
            self.blocks.remove(&app.id);
            return None;
        }
        let visible = members(app).any(|m| windows.contains(&m.key.pid));
        let count = app.processes.max(1).ilog2();
        let context = fingerprint((&app.id, &app.lead.path, &app.lead.version, visible, count));
        let launch = fingerprint(app.started);
        let b = self.blocks.entry(app.id.clone()).or_default();
        if b.launch != launch || b.context != context {
            *b = Block {
                context,
                launch,
                since: now,
                ..Default::default()
            };
        }
        // Exclude startup and short-lived changes of context.
        if now - b.since < 120 {
            return None;
        }
        let sample = app.ram.bytes;
        let history = self.reference.entry(context).or_default();
        let mut limit = None;
        if history.len() >= 12 && history.iter().map(|x| x.1).collect::<HashSet<_>>().len() >= 3 {
            let mid = median(history.iter().map(|x| x.2).collect());
            let mad = median(history.iter().map(|x| x.2.abs_diff(mid)).collect());
            let margin = (192 * MIB).max(mid / 2).max(mad.saturating_mul(6));
            limit = Some((mid, mid.saturating_add(margin)));
        }
        if let Some((mid, upper)) = limit
            && sample > upper
        {
            b.samples.clear();
            let since = *b.high_since.get_or_insert(now);
            if now - since >= 120 {
                let state = if visible {
                    "with a window"
                } else {
                    "without a visible window"
                };
                return Some(vec![
                    format!("RAM {} · usual median {}", size_text(sample), size_text(mid)),
                    format!("{} samples {state}", history.len()),
                    "Compared with similar process counts.".into(),
                    "Check for extra work or open documents.".into(),
                ]);
            }
            return None;
        }
        b.high_since = None;
        if suspect {
            b.samples.clear();
            return None;
        }
        b.samples.push(sample);
        if b.samples.len() >= 30 {
            let value = median(std::mem::take(&mut b.samples));
            if history.iter().filter(|x| x.1 == launch).count() >= 4 {
                let i = history.iter().position(|x| x.1 == launch)?;
                history.remove(i);
            }
            history.push_back((now, launch, value));
            if history.len() > 72 {
                history.pop_front();
            }
        }
        None
    }

    pub fn add(&mut self, now: u64, apps: &Apps) {
        if let Some(last) = self.last {
            if now < last || now - last > GAP {
                self.processes.clear();
                self.blocks.clear();
            } else if now - last < STEP {
                // Never attach an old PID's finding to a replacement between ticks.
                self.reports.retain(|id, r| {
                    apps.apps.iter().any(|a| {
                        a.id == *id && a.processes == r.members.len() && members(a).all(|m| r.members.contains(&m.key))
                    })
                });
                return;
            }
        }
        self.last = Some(now);
        self.reports.clear();
        let tree: Tree = apps
            .apps
            .iter()
            .flat_map(|a| members(a).map(move |m| (m.key.pid, (a, m))))
            .collect();
        let paths: HashSet<_> = tree
            .values()
            .filter_map(|(_, m)| m.identity.path.as_deref())
            .map(str::to_ascii_lowercase)
            .collect();
        self.processes
            .retain(|k, _| tree.get(&k.pid).is_some_and(|(_, m)| m.key == *k));
        self.blocks
            .retain(|id, _| apps.windows.is_some() && apps.apps.iter().any(|a| a.id == *id));
        for app in apps.apps.iter().filter(|a| !a.is_windows) {
            let mut report = Report::default();
            let mut best = None;
            for m in members(app).filter(|m| m.key.started != 0) {
                let track = self.processes.entry(m.key).or_insert_with(|| Track {
                    first: now,
                    ..Default::default()
                });
                if let Some(windows) = &apps.windows {
                    if let Some(notes) = track.survivor(now, m, &tree, windows, &paths) {
                        report.label = "After exit";
                        report.workers.push(m.key);
                        if report.workers.len() <= 3 {
                            report.notes.extend(notes);
                        }
                    }
                } else {
                    track.origin = None;
                }
                if let Some(trend) = track.growth(now, m)
                    && best.as_ref().is_none_or(|&(c, g, _)| (trend.0, trend.1) > (c, g))
                {
                    best = Some(trend);
                }
            }
            if !report.workers.is_empty() {
                if report.workers.len() > 3 {
                    report.notes.push(format!("{} more workers", report.workers.len() - 3));
                }
                report.notes.push("Check for a server or job you still need.".into());
                report.worker_lines = report.notes.len();
            }
            if let Some((_, _, notes)) = best {
                report.other_label = "Growing";
                report.notes.extend(notes);
            }
            if let Some(windows) = &apps.windows
                && let Some(notes) = self.baseline(now, app, windows, !report.notes.is_empty())
            {
                if report.other_label.is_empty() {
                    report.other_label = "High RAM";
                }
                report.notes.extend(notes);
            }
            if report.label.is_empty() {
                report.label = report.other_label;
            }
            if !report.notes.is_empty() {
                report.members = members(app).map(|m| m.key).collect();
                self.reports.insert(app.id.clone(), report);
            }
        }
    }

    /// A visible ancestor is evidence about a launcher, not proof that a
    /// workspace is still open. A restarted process cannot inherit this link.
    pub fn launcher(&self, key: ProcessKey, apps: &Apps, now: u64) -> Option<String> {
        let o = self.processes.get(&key)?.origin.as_ref()?;
        if let Some(gone) = o.gone {
            let age = super::format::duration(now.checked_sub(gone)?);
            return Some(format!("{} exited {age} ago", o.name));
        }
        let live = apps.apps.iter().any(|app| members(app).any(|m| m.key == o.key));
        if !live {
            return None;
        }
        let state = if apps.windows.as_ref()?.contains(&o.key.pid) { "open" } else { "running" };
        Some(format!("{} {state}", o.name))
    }

    pub fn acknowledge(&mut self, id: &str) {
        if let Some(report) = self.reports.get_mut(id) {
            for key in &report.workers {
                if let Some(track) = self.processes.get_mut(key) {
                    track.expected = true;
                }
            }
            report.notes.drain(..report.worker_lines);
            report.workers.clear();
            report.worker_lines = 0;
            report.label = report.other_label;
            if report.notes.is_empty() {
                self.reports.remove(id);
            }
        }
    }

    pub fn forget_before(&mut self, oldest: u64) {
        self.reference.retain(|_, v| {
            v.retain(|x| x.0 >= oldest);
            !v.is_empty()
        });
        while self.reference.len() > 512 {
            if let Some((&key, _)) = self.reference.iter().min_by_key(|(_, v)| v.back().map(|x| x.0)) {
                self.reference.remove(&key);
            }
        }
    }
    pub fn write(&self) -> String {
        serde_json::to_string(&self.reference).unwrap_or_default()
    }
    pub fn read(text: &str, oldest: u64, now: u64) -> Self {
        let mut d = Self::default();
        if text.len() <= 4 * 1024 * 1024 {
            d.reference = serde_json::from_str(text).unwrap_or_default();
            d.reference.retain(|_, v| v.len() <= 72 && v.iter().all(|x| x.0 <= now));
            d.forget_before(oldest);
        }
        d
    }
}

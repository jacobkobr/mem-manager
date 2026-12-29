//! The last ten minutes of each app.

use std::collections::{HashMap, VecDeque};

use super::group::Apps;
use super::snapshot::AdapterId;

/// Seconds between stored points, and how many are kept: ten minutes.
pub const STEP: u64 = 5;
const POINTS: usize = 121;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub at: u64,
    pub ram: u64,
    pub ram_complete: bool,
    pub gpu: u64,
}

#[derive(Default)]
pub struct History {
    last: u64,
    apps: HashMap<String, VecDeque<Point>>,
}

impl History {
    pub fn add(&mut self, now: u64, apps: &Apps, gpu: Option<AdapterId>) {
        if now < self.last + STEP {
            return;
        }
        self.last = now;
        for app in &apps.apps {
            let gpu = gpu.and_then(|g| app.gpu.get(&g)).map_or(0, |s| s.bytes);
            let points = self.apps.entry(app.id.clone()).or_default();
            points.push_back(Point { at: now, ram: app.ram.bytes, ram_complete: app.ram.unknown == 0, gpu });
        }
        let oldest = now.saturating_sub(STEP * (POINTS as u64 - 1));
        self.apps.retain(|_, points| {
            while points.front().is_some_and(|p| p.at < oldest) {
                points.pop_front();
            }
            !points.is_empty()
        });
    }

    pub fn of(&self, app: &str) -> &[Point] {
        // Points are only added at the back, so one slice is the usual case.
        self.apps.get(app).map_or(&[], |p| p.as_slices().0)
    }

    /// Makes `of` return everything. Call after `add`.
    pub fn settle(&mut self) {
        self.apps.values_mut().for_each(|p| {
            p.make_contiguous();
        });
    }
}

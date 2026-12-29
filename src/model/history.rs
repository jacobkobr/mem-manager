//! The last ten minutes of each app, and whether it keeps growing.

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
            points.push_back(Point { at: now, ram: app.ram.bytes, gpu });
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

    /// How much RAM an app has steadily gained, if it has.
    pub fn growth(&self, app: &str) -> Option<u64> {
        growth(self.of(app))
    }
}

/// Splits the points into four parts and compares the lowest value of each. An app
/// that frees what it takes always returns to the same low point. One that keeps
/// growing does not.
fn growth(points: &[Point]) -> Option<u64> {
    const LEAST_TIME: u64 = 5 * 60;
    const LEAST: u64 = 150 << 20;
    let (first, last) = (points.first()?, points.last()?);
    if last.at - first.at < LEAST_TIME {
        return None;
    }
    let quarter = points.len() / 4;
    let lows: Vec<u64> =
        (0..4).filter_map(|i| points[i * quarter..(i + 1) * quarter].iter().map(|p| p.ram).min()).collect();
    let gained = lows.last()?.checked_sub(lows[0])?;
    let steady = lows.windows(2).all(|w| w[1] > w[0] + gained / 10);
    (steady && gained >= LEAST && gained >= lows[0] / 10).then_some(gained)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn points(ram: impl Fn(u64) -> u64) -> Vec<Point> {
        (0..121).map(|i| Point { at: i * STEP, ram: ram(i) << 20, gpu: 0 }).collect()
    }

    #[test]
    fn steady_growth_is_found() {
        assert!(growth(&points(|i| 500 + i * 5)).is_some());
        // Growing, with some of it freed every few samples.
        assert!(growth(&points(|i| 500 + i * 5 + (i % 7) * 20)).is_some());
    }

    #[test]
    fn ordinary_use_is_not_growth() {
        assert_eq!(growth(&points(|_| 500)), None);
        assert_eq!(growth(&points(|i| 500 + (i % 30) * 20)), None, "fills and frees");
        assert_eq!(growth(&points(|i| if i < 60 { 500 } else { 2000 })), None, "one jump");
        assert_eq!(growth(&points(|i| 5000 - i * 5)), None, "shrinking");
        assert_eq!(growth(&points(|i| 500 + i * 5)[..40]), None, "too short to tell");
        assert_eq!(growth(&[]), None);
    }
}

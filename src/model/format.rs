//! Numbers and times as people read them.

use super::group::Sum;

const MB: f64 = (1u64 << 20) as f64;
const GB: f64 = (1u64 << 30) as f64;

/// A size as number and unit, kept apart so that units line up in a column.
pub fn size(bytes: u64) -> (String, &'static str) {
    let b = bytes as f64;
    // 999.5 MB would round to "1000 MB".
    if b >= 999.5 * MB {
        (format!("{:.1}", b / GB), "GB")
    } else if b >= MB || bytes == 0 {
        (format!("{:.0}", b / MB), "MB")
    } else {
        ("<1".into(), "MB")
    }
}

pub fn size_text(bytes: u64) -> String {
    let (n, unit) = size(bytes);
    format!("{n} {unit}")
}

/// `None` for no use at all, which is shown as a dash.
pub fn sum_text(sum: Option<Sum>) -> String {
    match sum {
        None => "none".into(),
        Some(Sum { bytes: 0, unknown }) if unknown > 0 => "unknown".into(),
        Some(Sum { bytes, unknown: 0 }) => size_text(bytes),
        Some(Sum { bytes, .. }) => format!("at least {}", size_text(bytes)),
    }
}

pub fn duration(seconds: u64) -> String {
    match seconds {
        0..60 => "under a minute".into(),
        60..3600 => format!("{} min", seconds / 60),
        3600..86_400 => match (seconds / 3600, seconds % 3600 / 60) {
            (h, 0) => format!("{h} h"),
            (h, m) => format!("{h} h {m} min"),
        },
        _ => match seconds / 86_400 {
            1 => "1 day".into(),
            d => format!("{d} days"),
        },
    }
}

/// How this PC writes times.
#[derive(Clone, Copy, Debug)]
pub struct Clock {
    /// Seconds to add to UTC.
    pub offset: i64,
    pub hour24: bool,
}

impl Clock {
    pub fn time(&self, unix: u64) -> String {
        let s = (unix as i64 + self.offset).rem_euclid(86_400);
        let (h, m) = (s / 3600, s % 3600 / 60);
        if self.hour24 {
            format!("{h:02}:{m:02}")
        } else {
            format!("{}:{m:02} {}", (h + 11) % 12 + 1, if h < 12 { "AM" } else { "PM" })
        }
    }

    /// Days since 1970 in local time.
    pub fn day(&self, unix: u64) -> i64 {
        (unix as i64 + self.offset).div_euclid(86_400)
    }

    /// `21:14`, `Yesterday 21:14` or `Mon 21:14`.
    pub fn moment(&self, unix: u64, now: u64) -> String {
        const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
        let time = self.time(unix);
        match self.day(now) - self.day(unix) {
            0 => time,
            1 => format!("Yesterday {time}"),
            2..7 => format!("{} {time}", DAYS[self.day(unix).rem_euclid(7) as usize]),
            days => format!("{days} days ago"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        let mb = 1u64 << 20;
        assert_eq!(size_text(0), "0 MB");
        assert_eq!(size_text(10), "<1 MB");
        assert_eq!(size_text(63 * mb), "63 MB");
        assert_eq!(size_text(1023 * mb), "1.0 GB");
        assert_eq!(size_text(8 << 30), "8.0 GB");
        assert_eq!(sum_text(Some(Sum { bytes: 5 * mb, unknown: 1 })), "at least 5 MB");
        assert_eq!(sum_text(Some(Sum { bytes: 0, unknown: 1 })), "unknown");
    }

    #[test]
    fn times() {
        let c = Clock { offset: 3600, hour24: true };
        assert_eq!(c.time(0), "01:00");
        assert_eq!(Clock { offset: 0, hour24: false }.time(0), "12:00 AM");
        assert_eq!(Clock { offset: 0, hour24: false }.time(13 * 3600 + 60), "1:01 PM");
        let now = 86_400 * 10;
        assert_eq!(c.moment(now, now), "01:00");
        assert_eq!(c.moment(now - 86_400, now), "Yesterday 01:00");
        assert_eq!(c.moment(now - 86_400 * 3, now), "Thu 01:00");
        assert_eq!(duration(3600 * 2 + 60 * 5), "2 h 5 min");
    }
}

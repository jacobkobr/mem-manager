//! Choices the user made, stored as `name = value` lines.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Theme {
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub theme: Theme,
    /// Seconds between readings while the window is visible.
    pub every: u32,
    /// Percent free below which a resource counts as low.
    pub low: u32,
    pub keep_days: u32,
}

pub const EVERY: [u32; 3] = [1, 2, 5];
pub const LOW: [u32; 3] = [5, 10, 15];
pub const KEEP_DAYS: [u32; 3] = [1, 7, 30];

impl Default for Settings {
    fn default() -> Self {
        Self { theme: Theme::System, every: 1, low: 10, keep_days: 7 }
    }
}

const THEMES: [(Theme, &str); 3] = [(Theme::System, "system"), (Theme::Light, "light"), (Theme::Dark, "dark")];

impl Settings {
    pub fn write(&self) -> String {
        let theme = THEMES.iter().find(|t| t.0 == self.theme).map_or("system", |t| t.1);
        format!("theme = {theme}\nevery = {}\nlow = {}\nkeep_days = {}\n", self.every, self.low, self.keep_days)
    }

    /// Anything missing or not offered in the interface keeps its default.
    pub fn read(text: &str) -> Self {
        let mut s = Self::default();
        for (name, value) in text.lines().filter_map(|l| l.split_once('=')) {
            let value = value.trim();
            let pick = |from: &[u32], now: u32| value.parse().ok().filter(|v| from.contains(v)).unwrap_or(now);
            match name.trim() {
                "theme" => s.theme = THEMES.iter().find(|t| t.1 == value).map_or(s.theme, |t| t.0),
                "every" => s.every = pick(&EVERY, s.every),
                "low" => s.low = pick(&LOW, s.low),
                "keep_days" => s.keep_days = pick(&KEEP_DAYS, s.keep_days),
                _ => {}
            }
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_bad_values() {
        let s = Settings { theme: Theme::Dark, every: 5, low: 15, keep_days: 30 };
        assert_eq!(Settings::read(&s.write()), s);
        assert_eq!(Settings::read("every = 0\nlow = x\ntheme\nunknown = 1"), Settings::default());
    }
}

//! Choices the user made, stored as `name = value` lines.

use super::shortcut::Shortcut;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Theme {
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayMode {
    Ram,
    Gpu,
    Higher,
    Free,
    Icon,
}

impl TrayMode {
    pub const ALL: [Self; 5] = [Self::Ram, Self::Gpu, Self::Higher, Self::Free, Self::Icon];

    fn key(self) -> &'static str {
        match self {
            Self::Ram => "ram",
            Self::Gpu => "gpu",
            Self::Higher => "higher",
            Self::Free => "free",
            Self::Icon => "icon",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub theme: Theme,
    pub tray: TrayMode,
    /// Seconds between readings while the window is visible.
    pub every: u32,
    /// Percent free below which a resource counts as low.
    pub low: u32,
    pub keep_days: u32,
    /// Opens mem-manager from any program.
    pub shortcut: Option<Shortcut>,
    /// Shows a button in Task Manager's title bar.
    pub button: bool,
    /// Closing the window leaves mem-manager in the tray.
    pub stay: bool,
}

pub const EVERY: [u32; 3] = [1, 2, 5];
pub const LOW: [u32; 3] = [5, 10, 15];
pub const KEEP_DAYS: [u32; 3] = [1, 7, 30];

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: Theme::System,
            tray: TrayMode::Ram,
            every: 1,
            low: 10,
            keep_days: 7,
            shortcut: Some(Shortcut::DEFAULT),
            button: true,
            stay: true,
        }
    }
}

const THEMES: [(Theme, &str); 3] = [(Theme::System, "system"), (Theme::Light, "light"), (Theme::Dark, "dark")];

impl Settings {
    pub fn write(&self) -> String {
        let theme = THEMES.iter().find(|t| t.0 == self.theme).map_or("system", |t| t.1);
        let shortcut = self.shortcut.map_or("none".into(), |s| s.to_string());
        format!(
            "theme = {theme}\ntray = {}\nevery = {}\nlow = {}\nkeep_days = {}\nshortcut = {shortcut}\nbutton = {}\nstay = {}\n",
            self.tray.key(), self.every, self.low, self.keep_days, self.button, self.stay
        )
    }

    /// Anything missing or not offered in the interface keeps its default.
    pub fn read(text: &str) -> Self {
        let mut s = Self::default();
        for (name, value) in text.lines().filter_map(|l| l.split_once('=')) {
            let value = value.trim();
            let pick = |from: &[u32], now: u32| value.parse().ok().filter(|v| from.contains(v)).unwrap_or(now);
            match name.trim() {
                "theme" => s.theme = THEMES.iter().find(|t| t.1 == value).map_or(s.theme, |t| t.0),
                "tray" => s.tray = TrayMode::ALL.into_iter().find(|m| m.key() == value).unwrap_or(s.tray),
                "every" => s.every = pick(&EVERY, s.every),
                "low" => s.low = pick(&LOW, s.low),
                "keep_days" => s.keep_days = pick(&KEEP_DAYS, s.keep_days),
                "shortcut" if value == "none" => s.shortcut = None,
                "shortcut" => s.shortcut = value.parse().ok().or(s.shortcut),
                "button" => s.button = value.parse().unwrap_or(s.button),
                "stay" => s.stay = value.parse().unwrap_or(s.stay),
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
        let shortcut = "Ctrl + Shift + F5".parse().ok();
        let s = Settings { theme: Theme::Dark, tray: TrayMode::Higher, every: 5, low: 15, keep_days: 30, shortcut, button: false, stay: false };
        assert_eq!(Settings::read(&s.write()), s);
        let s = Settings { shortcut: None, ..s };
        assert_eq!(Settings::read(&s.write()), s);
        assert_eq!(Settings::read("every = 0\nlow = x\nshortcut = Ctrl + C\nstay = maybe\ntheme\nunknown = 1"), Settings::default());
    }
}

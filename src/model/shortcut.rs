//! A key combination that works in every program.

use std::fmt;
use std::str::FromStr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shortcut {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// Windows' number for the key. Always one that `key_name` knows.
    pub key: u16,
}

/// Keys other than letters, digits and F1 to F24.
const NAMED: [(&str, u16); 10] = [
    ("Space", 0x20), ("PageUp", 0x21), ("PageDown", 0x22), ("End", 0x23), ("Home", 0x24),
    ("Left", 0x25), ("Up", 0x26), ("Right", 0x27), ("Down", 0x28), ("Insert", 0x2D),
];
const F1: u16 = 0x70;

impl Shortcut {
    /// Ctrl + Alt + H.
    pub const DEFAULT: Self = Self { ctrl: true, alt: true, shift: false, key: b'H' as u16 };

    /// `None` if the key has no use in a shortcut.
    pub fn new(ctrl: bool, alt: bool, shift: bool, key: &str) -> Option<Self> {
        Some(Self { ctrl, alt, shift, key: key_number(key)? })
    }

    /// The combination is taken from every other program, so it must not be one
    /// that people type or that most programs use, such as Ctrl + C.
    pub fn is_safe(self) -> bool {
        let held = [self.ctrl, self.alt, self.shift].iter().filter(|h| **h).count();
        let typed = self.key < 0x80 && (self.key as u8).is_ascii_alphanumeric() && self.key < F1;
        self.key >= F1 || held >= 2 || (!typed && self.ctrl)
    }
}

fn key_number(name: &str) -> Option<u16> {
    if let [c] = name.as_bytes()
        && c.is_ascii_alphanumeric()
    {
        return Some(u16::from(c.to_ascii_uppercase()));
    }
    if let Some(n) = name.strip_prefix('F').and_then(|n| n.parse::<u16>().ok()) {
        return (1..=24).contains(&n).then_some(F1 + n - 1);
    }
    NAMED.iter().find(|(n, _)| *n == name).map(|(_, k)| *k)
}

fn key_name(key: u16) -> String {
    if (F1..F1 + 24).contains(&key) {
        return format!("F{}", key - F1 + 1);
    }
    let named = NAMED.iter().find(|(_, k)| *k == key).map(|(n, _)| n.to_string());
    named.unwrap_or_else(|| char::from(key as u8).to_string())
}

impl fmt::Display for Shortcut {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        for (held, name) in [(self.ctrl, "Ctrl"), (self.alt, "Alt"), (self.shift, "Shift")] {
            if held {
                write!(f, "{name} + ")?;
            }
        }
        f.write_str(&key_name(self.key))
    }
}

impl FromStr for Shortcut {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, ()> {
        let mut parts: Vec<&str> = s.split('+').map(str::trim).collect();
        let key = parts.pop().ok_or(())?;
        if parts.iter().any(|p| !["Ctrl", "Alt", "Shift"].contains(p)) {
            return Err(());
        }
        let held = |name| parts.contains(&name);
        Self::new(held("Ctrl"), held("Alt"), held("Shift"), key).filter(|s| s.is_safe()).ok_or(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_and_back() {
        for text in ["Ctrl + Alt + H", "Ctrl + Shift + 5", "F9", "Shift + F24", "Ctrl + Space", "Ctrl + Alt + Shift + PageUp"] {
            assert_eq!(text.parse::<Shortcut>().unwrap().to_string(), text);
        }
        assert_eq!("Ctrl + Alt + H".parse(), Ok(Shortcut::DEFAULT));
    }

    #[test]
    fn combinations_that_would_break_other_programs_are_refused() {
        for text in ["", "H", "Ctrl + C", "Shift + A", "Alt + F", "Space", "Shift + Home", "Win + Ctrl + H", "F25", "Ctrl + Alt + ?"] {
            assert!(text.parse::<Shortcut>().is_err(), "{text}");
        }
    }
}

//! Settings and activity, as text files in the user's local app data folder.

use std::path::PathBuf;

use crate::model::activity::Activity;
use crate::model::settings::Settings;

fn folder() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("mem-manager"))
}

pub(super) fn read(name: &str) -> String {
    folder().and_then(|f| std::fs::read_to_string(f.join(name)).ok()).unwrap_or_default()
}

/// Writes a new file first, so that a crash cannot leave half of one.
pub(super) fn write(name: &str, text: &str) -> std::io::Result<()> {
    let folder = folder().ok_or(std::io::ErrorKind::NotFound)?;
    std::fs::create_dir_all(&folder)?;
    let new = folder.join(format!("{name}.new"));
    std::fs::write(&new, text)?;
    std::fs::rename(new, folder.join(name))
}

pub fn settings() -> Settings {
    Settings::read(&read("settings.txt"))
}

pub fn save_settings(s: &Settings) -> std::io::Result<()> {
    write("settings.txt", &s.write())
}

pub fn activity() -> Activity {
    Activity::read(&read("activity.txt"))
}

pub fn save_activity(a: &Activity) -> std::io::Result<()> {
    write("activity.txt", &a.write())
}

/// Position and size of the window when it was last closed, in pixels.
pub fn window() -> Option<(i32, i32, u32, u32)> {
    let text = read("window.txt");
    let mut n = text.split_whitespace().map(|s| s.parse::<i32>().ok());
    let (x, y) = (n.next()??, n.next()??);
    let (width, height) = (u32::try_from(n.next()??).ok()?, u32::try_from(n.next()??).ok()?);
    (width >= 360 && height >= 420).then_some((x, y, width, height))
}

pub fn save_window((x, y, width, height): (i32, i32, u32, u32)) -> std::io::Result<()> {
    write("window.txt", &format!("{x} {y} {width} {height}\n"))
}

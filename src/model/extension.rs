//! Which extension a browser process runs, worked out from the rows of Chrome's
//! own Task Manager. Windows and the launch flags do not say.

use std::collections::HashSet;

use serde_json::Value;

/// What one row says about the extension behind it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Clue {
    /// The 32 letters that identify an extension.
    Id(String),
    /// Text after `Extension: `. Usually the name, but it can be a page title.
    Title(String),
}

pub fn is_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| (b'a'..=b'p').contains(&b))
}

fn clue(task: &str) -> Option<Clue> {
    if let Some((_, rest)) = task.split_once("chrome-extension://") {
        let id = rest.split('/').next()?;
        return is_id(id).then(|| Clue::Id(id.into()));
    }
    // Any other address belongs to a website, which is nobody's business here.
    if task.contains("://") {
        return None;
    }
    let title = task.split_once(": ")?.1.trim();
    (!title.is_empty()).then(|| Clue::Title(title.into()))
}

/// Reads rows of task and process ID, keeping only those of the wanted processes.
/// Chrome writes the ID once per process: the rows below without one share it.
pub fn clues<'a>(rows: impl IntoIterator<Item = (&'a str, &'a str)>, wanted: &HashSet<u32>) -> Vec<(u32, Clue)> {
    let mut current = None;
    let mut out = Vec::new();
    for (task, pid) in rows {
        let digits: String = pid.chars().filter(char::is_ascii_digit).collect();
        if !digits.is_empty() {
            current = digits.parse().ok();
        }
        if let Some(pid) = current.filter(|p| wanted.contains(p))
            && let Some(clue) = clue(task)
        {
            out.push((pid, clue));
        }
    }
    out
}

/// The name in a manifest. Translated ones refer to a file of messages.
pub fn name(manifest: &Value, messages: Option<&Value>) -> Option<String> {
    let name = manifest.get("name")?.as_str()?.trim();
    let name = match name.strip_prefix("__MSG_").and_then(|s| s.strip_suffix("__")) {
        // Keys are not case sensitive.
        Some(key) => {
            let (_, entry) = messages?.as_object()?.iter().find(|(k, _)| k.eq_ignore_ascii_case(key))?;
            entry.get("message")?.as_str()?.trim()
        }
        None => name,
    };
    (!name.is_empty()).then(|| name.into())
}

/// The smallest icon that is at least `side` wide, or else the largest.
pub fn icon(manifest: &Value, side: usize) -> Option<&str> {
    let mut icons: Vec<(usize, &str)> = manifest
        .get("icons")?
        .as_object()?
        .iter()
        .filter_map(|(size, path)| Some((size.parse().ok()?, path.as_str()?.trim_start_matches('/'))))
        // Never outside the extension's own folder.
        .filter(|(_, path)| !path.contains(':') && !path.split(['/', '\\']).any(|part| part == ".."))
        .collect();
    icons.sort_unstable();
    icons.iter().find(|(size, _)| *size >= side).or(icons.last()).map(|(_, path)| *path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const A: &str = "abcdefghijklmnopabcdefghijklmnop";

    #[test]
    fn rows_are_matched_by_process_and_everything_else_is_dropped() {
        let worker = format!("Service Worker: chrome-extension://{A}/background.js");
        let rows = [
            ("Tab: Private page", "10"),
            ("Subframe: https://example.com/", ""),
            ("Extension: Volume Master", "20"),
            (worker.as_str(), ""),
            ("Service Worker: https://example.com/", ""),
            ("Tab: Another page", "30"),
            ("Extension: Somewhere else", ""),
        ];
        let found = clues(rows, &HashSet::from([20]));
        assert_eq!(found, [(20, Clue::Title("Volume Master".into())), (20, Clue::Id(A.into()))]);
    }

    #[test]
    fn odd_rows_give_no_clue() {
        let wanted = HashSet::from([20]);
        assert!(clues([("Extension: Before any process", "")], &wanted).is_empty());
        assert!(clues([("Service Worker: chrome-extension://short/a.js", "20")], &wanted).is_empty());
        assert!(clues([("Extension: ", "20"), ("Browser", "20")], &wanted).is_empty());
    }

    #[test]
    fn names_plain_and_translated() {
        let messages = json!({ "ExtName": { "message": " Some Name " } });
        assert_eq!(name(&json!({ "name": "Plain" }), None).unwrap(), "Plain");
        assert_eq!(name(&json!({ "name": "__MSG_extname__" }), Some(&messages)).unwrap(), "Some Name");
        assert_eq!(name(&json!({ "name": "__MSG_other__" }), Some(&messages)), None);
        assert_eq!(name(&json!({}), None), None);
    }

    #[test]
    fn picks_an_icon_that_fits_and_stays_in_the_folder() {
        let m = json!({ "icons": { "16": "a.png", "48": "/b.png", "128": "c.png" } });
        assert_eq!([icon(&m, 28), icon(&m, 48), icon(&m, 500)], [Some("b.png"), Some("b.png"), Some("c.png")]);
        assert_eq!(icon(&json!({ "icons": { "48": "../../x.png" } }), 28), None);
    }
}

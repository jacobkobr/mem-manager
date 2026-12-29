//! What a helper process does, read from its launch flags. Only this answer is
//! kept. The command line itself can hold private data and is dropped at once.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Role {
    /// Not a helper, or its flags could not be read.
    #[default]
    Main,
    Page,
    Extension,
    Graphics,
    Network,
    Sound,
    Video,
    Storage,
    Helper,
    CrashReporter,
}

impl Role {
    pub fn from_command_line(line: &str) -> Self {
        let mut kind = None;
        let mut sub = "";
        let mut extension = false;
        for arg in line.split_ascii_whitespace() {
            if let Some(v) = arg.strip_prefix("--type=") {
                kind = Some(v);
            } else if let Some(v) = arg.strip_prefix("--utility-sub-type=") {
                sub = v;
            } else if arg == "--extension-process" {
                extension = true;
            } else if arg == "-contentproc" {
                // Firefox names the kind of helper in its last argument.
                return match line.split_ascii_whitespace().next_back() {
                    Some("tab") => Role::Page,
                    Some("gpu") => Role::Graphics,
                    Some("socket") => Role::Network,
                    Some("rdd") => Role::Video,
                    _ => Role::Helper,
                };
            }
        }
        match kind {
            None => Role::Main,
            Some("renderer") if extension => Role::Extension,
            Some("renderer") => Role::Page,
            Some("gpu-process") => Role::Graphics,
            Some("crashpad-handler") => Role::CrashReporter,
            Some("utility") => match sub.split('.').next().unwrap_or("") {
                "network" => Role::Network,
                "audio" => Role::Sound,
                "video_capture" | "media" => Role::Video,
                "storage" => Role::Storage,
                _ => Role::Helper,
            },
            Some(_) => Role::Helper,
        }
    }

    pub fn code(self) -> &'static str {
        ALL.iter().find(|(r, _)| *r == self).map_or("main", |(_, c)| c)
    }

    pub fn from_code(code: &str) -> Self {
        ALL.iter().find(|(_, c)| *c == code).map_or(Role::Main, |(r, _)| *r)
    }
}

const ALL: [(Role, &str); 10] = [
    (Role::Main, "main"),
    (Role::Page, "page"),
    (Role::Extension, "extension"),
    (Role::Graphics, "graphics"),
    (Role::Network, "network"),
    (Role::Sound, "sound"),
    (Role::Video, "video"),
    (Role::Storage, "storage"),
    (Role::Helper, "helper"),
    (Role::CrashReporter, "crash"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chromium_and_firefox_flags() {
        let of = Role::from_command_line;
        assert_eq!(of(r#""C:\x\chrome.exe" --profile=a"#), Role::Main);
        assert_eq!(of("chrome.exe --type=renderer --lang=en"), Role::Page);
        assert_eq!(of("chrome.exe --type=renderer --extension-process --lang=en"), Role::Extension);
        assert_eq!(of("chrome.exe --type=gpu-process"), Role::Graphics);
        assert_eq!(of("chrome.exe --type=utility --utility-sub-type=network.mojom.NetworkService"), Role::Network);
        assert_eq!(of("chrome.exe --type=utility --utility-sub-type=new.mojom.Thing"), Role::Helper);
        assert_eq!(of("chrome.exe --type=crashpad-handler"), Role::CrashReporter);
        assert_eq!(of("firefox.exe -contentproc -parentBuildID 1 tab"), Role::Page);
        assert_eq!(of(""), Role::Main);
    }
}

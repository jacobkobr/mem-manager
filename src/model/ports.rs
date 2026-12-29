//! Local TCP listeners. Keep addresses and launch arguments out of the model.
use super::group::Sum;
use super::snapshot::ProcessKey;

#[derive(Clone, Debug, Default)]
pub struct Ports {
    pub listeners: Vec<Listener>,
    pub incomplete: bool,
}

#[derive(Clone, Debug)]
pub struct Listener {
    pub port: u16,
    pub pid: u32,
    /// Missing if the owner exited or Windows couldn't verify its creation time.
    pub owner: Option<Owner>,
}

#[derive(Clone, Debug)]
pub struct Owner {
    pub key: ProcessKey,
    pub name: String,
    pub ram: Sum,
    pub folder: Option<String>,
    pub development: bool,
}

pub fn runtime(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "node.exe"
            | "nodejs.exe"
            | "python.exe"
            | "python3.exe"
            | "pythonw.exe"
            | "deno.exe"
            | "bun.exe"
            | "uvicorn.exe"
            | "php.exe"
            | "ruby.exe"
            | "rubyw.exe"
            | "dotnet.exe"
            | "java.exe"
            | "javaw.exe"
            | "flask.exe"
            | "vite.exe"
            | "iisexpress.exe"
            | "hugo.exe"
            | "air.exe"
    )
}

impl Owner {
    pub fn uptime(&self, now: u64) -> Option<u64> {
        // Windows FILETIME starts in 1601. Reject impossible or missing timestamps.
        now.checked_sub((self.key.started / 10_000_000).checked_sub(11_644_473_600)?)
    }
}

impl Listener {
    pub fn matches(&self, query: &str, all: bool) -> bool {
        if !all && !self.owner.as_ref().is_some_and(|o| o.development) {
            return false;
        }
        let q = query.trim().to_lowercase();
        self.port.to_string().contains(q.strip_prefix(':').unwrap_or(&q))
            || self.pid.to_string() == q
            || self.owner.as_ref().is_some_and(|o| {
                o.name.to_lowercase().contains(&q) || o.folder.as_ref().is_some_and(|s| s.to_lowercase().contains(&q))
            })
    }
}

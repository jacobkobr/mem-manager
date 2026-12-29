#![windows_subsystem = "windows"]

use mem_manager::ui::host::{Start, fatal, run};

fn main() {
    let has = |name: &str| std::env::args().any(|a| a == name);
    let start = Start { hidden: has("--background"), quiet: has("--no-focus"), separate: has("--separate") };
    if let Err(e) = run(start) {
        fatal(&e.to_string());
    }
}

#![windows_subsystem = "windows"]

fn main() {
    // For tests that must not take the focus from what the user is doing.
    let quiet = std::env::args().any(|a| a == "--no-focus");
    if let Err(e) = headroom::ui::host::run(quiet) {
        headroom::ui::host::fatal(&e.to_string());
    }
}

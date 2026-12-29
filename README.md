# mem-manager

A Windows 11 utility that groups RAM and GPU memory usage by app. It records low-memory events and flags sustained growth, unusually high RAM use, and workers that keep running after their parent exits.

Press **Ctrl + Alt + H** to open or hide the window. You can also use the tray icon or the button on Task Manager's title bar. Enable **Start with Windows** in Settings to start in the tray.

History and baselines stay in `%LOCALAPPDATA%\mem-manager`. **Clear activity** removes both.

## Build

Install stable Rust with the MSVC toolchain and Visual Studio C++ Build Tools.

```sh
cargo run --release
cargo test
```

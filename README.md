# Headroom

Shows what is using RAM and GPU memory on Windows 11, by app and in plain terms.

**Status:** the readings, the grouping into apps, the window, the shortcut and a plain tray icon work.
Closing apps, "Make room", memory levels in the tray icon and notifications are not built yet.

## Build

Needs stable Rust with the MSVC toolchain, and the Visual Studio C++ build tools.

```
cargo run --release                             # the window
cargo run --release --bin headroom-cli          # the same numbers as text; --help lists options
cargo test
cargo run --example shots -- FOLDER             # draws every screen to image files, opens no window
```

It needs no admin rights and makes no network connections. Settings and activity are text files in
`%LOCALAPPDATA%\Headroom`. Activity holds app names and sizes. Launch flags are never stored.

## Opening it

- **Shortcut:** Ctrl + Alt + H, from any program. Change or remove it in Settings.
- **Task Manager:** a button beside the window buttons. Task Manager takes no add-ons, so this is a small
  window of Headroom's own that follows the title bar. Nothing is put into Task Manager and no hooks are used.
  It is not shown when Task Manager is very narrow, and may be covered while Task Manager is set to
  "Always on top".
- **Tray icon:** click to open, right-click to quit.

All of these need Headroom to be running, so closing the window leaves it in the tray. Settings can change
that, and can start Headroom with Windows. That adds one value, `Headroom`, to
`HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Run`.

## How it is built

- `sampler` makes the Windows calls. All are read-only.
- `model` holds the rules: grouping, history, low-memory reports. It never calls Windows.
- `ui` draws the window with `egui`. It does not use `eframe`, because opening a graphics API costs 75 to
  170 MB before the first pixel, plus GPU memory. `ui/raster.rs` draws on the processor instead.

## Where each number comes from

| Number | Source |
| --- | --- |
| Memory total and free | `GlobalMemoryStatusEx`. Free includes the file cache, which Windows gives up on demand. |
| Commit used and limit | `GetPerformanceInfo` |
| Memory per process | Private working set from `NtQuerySystemInformation`. If that fails, ToolHelp and `GetProcessMemoryInfo`. |
| GPU name and capacity | DXGI |
| GPU memory in use | `\GPU Adapter Memory(*)\Dedicated Usage` |
| GPU memory per process | `\GPU Process Memory(*)\Dedicated Usage` |
| Extension names | Chrome's Task Manager window, matched by process ID, and the manifest in the extension's folder |
| Compressed memory | Private working set of Windows' "Memory Compression" process |
| Shared and system memory | A remainder: memory in use, minus everything that belongs to a process |

## What it cannot measure

- **Memory that an app owns but Windows counts as shared.** Some games hold gigabytes this way. It stays
  out of the app's figure and is shown as "may hold more", from working set and commit, when it reaches
  1 GB. For ordinary apps it is mostly shared libraries.
- **What is inside the remainder.** A full breakdown needs admin rights.
- **Some GPU readings.** Windows can report more than 1 TB for one process on an 8 GB card and mark it
  as valid. Anything above what the whole card has in use is shown as unknown. A smaller wrong value
  cannot be detected.
- **GPU sums per app** need not match the card's total, because memory shared between processes can be
  counted more than once.
- **Which tab** a browser process belongs to. Only the kind is known.
- **Extension names, on its own.** Windows and the launch flags do not hold them. Chrome shows them in its
  Task Manager, so Headroom reads that window while you have it open (Shift+Esc, then "All tasks"), and
  remembers each name until its process ends or Headroom closes. It only reads, keeps nothing about tabs,
  and saves no names. This works for Chrome in English. It uses UI Automation, as screen readers do.

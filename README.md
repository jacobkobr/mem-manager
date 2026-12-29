# Headroom

Shows what is using RAM and GPU memory on Windows 11, by app and in plain terms.

**Status:** step 1 of 5, a command-line sampler. There is no window yet, and grouping is basic.

## Build

Needs stable Rust with the MSVC toolchain, and the Visual Studio C++ build tools.

```
cargo test
cargo run --release              # largest apps
cargo run --release -- --help    # other options
```

It needs no admin rights and makes no network connections.

## Where each number comes from

| Number | Source |
| --- | --- |
| RAM total and available | `GlobalMemoryStatusEx`. Available includes the file cache. |
| Commit used and limit | `GetPerformanceInfo` |
| RAM per process | Private working set from `NtQuerySystemInformation`. If that fails, ToolHelp and `GetProcessMemoryInfo`. |
| GPU name and capacity | DXGI |
| GPU memory in use | `\GPU Adapter Memory(*)\Dedicated Usage` |
| GPU memory per process | `\GPU Process Memory(*)\Dedicated Usage` and `\Shared Usage` |
| Compressed memory | Private working set of Windows' "Memory Compression" process |
| Shared, kernel and drivers | A remainder: RAM in use, minus everything above that belongs to a process |

## What it cannot measure

- **RAM that an app owns but Windows counts as shared.** Some games hold gigabytes this way. It stays
  out of the app's figure and is reported as "may hold up to", from working set and commit, when it reaches 1 GB. For ordinary apps it
  is mostly shared libraries.
- **What is inside the remainder.** A full breakdown needs admin rights.
- **Some GPU readings.** Windows can report more than 1 TB for one process on an 8 GB card and mark it
  as valid. Anything above the card's capacity is shown as unknown. A wrong value below the capacity
  cannot be detected.
- **GPU sums per app** need not match the card's total, because memory shared between processes can be
  counted more than once.
- **File paths of some system services**, which Windows does not reveal without admin rights.

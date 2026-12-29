# Build Headroom

Build a small Windows 11 desktop app that shows what is using RAM and GPU memory, in terms anyone understands, and helps free it safely. Work in this directory.

## Why it exists

Task Manager shows 39 separate `steamwebhelper` rows and leaves you to work out that Steam is using 4.7 GB. It also barely connects RAM with GPU memory, although running out of either one can stall a game or a build. Headroom should answer three questions within a few seconds of opening:

1. How much room do I have left, in RAM and in GPU memory?
2. Which apps are using it, and what for?
3. What can I close to make room for the thing I want to run?

## Stack

- Rust (stable, MSVC toolchain), with `eframe`/`egui` for the UI and the `windows` crate for system calls. Do not use Electron, Tauri or any webview: a memory tool should not cost much memory.
- One portable `.exe`. No admin rights, driver, service or network access.
- Check whether `cargo` and the MSVC build tools are installed. If they are not, tell me what is missing and ask before installing anything.
- Check current crate versions and APIs in their docs. Do not write them from memory.

## Where the numbers come from

- **RAM totals:** `GlobalMemoryStatusEx` and `GetPerformanceInfo`. Track commit charge as well as physical memory, because running out of commit also makes programs fail.
- **RAM per process:** use private working set as the main figure. Summing plain working sets counts shared memory several times. `NtQuerySystemInformation` returns every process in one call; isolate it in one module with a documented fallback.
- **GPU memory per process:** the PDH counters `\GPU Process Memory(*)\Dedicated Usage` and `\Shared Usage`, added with `PdhAddEnglishCounterW` so they work in any Windows language. Parse the PID and adapter LUID from the instance name.
- **GPU totals:** `\GPU Adapter Memory(*)\Dedicated Usage` for use, DXGI for each adapter's name, capacity and LUID.
- **Bad readings are real:** on this PC those per-process counters have reported 487 GB for one process on an 8 GB card. Discard any value above the adapter's capacity and show it as unknown.
- **Several GPUs:** this PC has an 8 GB NVIDIA card and AMD integrated graphics. Keep adapters separate, and default to the one with the most dedicated memory.
- NVML is optional and only for a cross-check. It generally cannot report per-process memory for ordinary Windows desktop drivers.

If a value cannot be read, say so. Never show a guess as a measurement.

## Grouping processes into apps

This is the most important part of the product.

- Group by app, using the executable's path and product name, the package identity for Store apps, and the parent process. A parent only counts if it started before its child, because Windows reuses PIDs.
- Do not merge an app into whatever launched it. A game started from Steam is its own app; Steam's helpers belong to Steam.
- Credit a WebView2 process to the app that hosts it.
- Expanding an app explains its parts in plain words. For Chromium-based apps, read `--type=` and related flags from the command line: tabs, extensions, graphics, network. Do not claim to know which tab or extension it is unless that can really be determined.
- Collect Windows' own processes under "Windows", locked by default.
- Show memory that belongs to no app (kernel, drivers, compressed memory) as its own line, so the parts add up to the total. Windows' file cache is available memory: never present it as used.

## The interface

**Main window**, about 460 x 680, resizable:

- Two bars at the top, RAM and GPU memory. Each reads like "7.7 GB free of 31.1", with its largest apps as segments. Hovering a segment highlights the app in the list.
- Below, one list of apps: icon, name, RAM, GPU memory. Sort by whichever resource is tighter unless I choose a column.
- Selecting an app opens its breakdown and actions in place, with no separate dialog.
- A short trend per app for the last 10 minutes, and a clear mark on anything that keeps growing.

**Make room:** I pick a running or past app, or type an amount such as 10 GB of RAM and 6 GB of GPU memory. Headroom shows whether it fits. If it does not, it suggests the shortest list of apps to close, with an estimate of what each would free. I tick what I agree to. Afterwards, report what was actually freed, next to the estimate. Remember the peak use of apps I have run, so "will it fit?" gets better over time.

**Tray:** an icon showing the tighter of the two resources, and one notification when either gets low. Use hysteresis and a cooldown so it never nags. Do not steal focus from a full-screen game.

**Look:** quiet and native to Windows 11, light and dark, one accent colour, tabular figures that do not jitter. Keyboard and screen reader support. Never rely on colour alone. No fake "boost" buttons, health scores or gauges.

## Actions, and what must never happen

- **Close** asks an app to close normally, so it can prompt to save. This is the default.
- **Force close** is separate, appears only if the app did not close, and warns that unsaved work will be lost.
- **Lower priority** is reversible, and Headroom shows which apps it has changed.
- Check PID and start time together immediately before acting, so a reused PID never closes the wrong program.
- Never offer to close Windows components, security software, anti-cheat or Headroom itself.
- Never close anything automatically. Every close is one I chose.
- Do not trim working sets or purge the standby list. Those "RAM cleaner" tricks make the free number look better while slowing the PC down.
- GPU memory cannot be taken from another program from outside. Closing the app, or changing its own settings, is what frees it. Say that plainly in the interface.
- Games may run anti-cheat. Use only read-only queries with the lowest access that works (`PROCESS_QUERY_LIMITED_INFORMATION`), and never inject, hook, suspend or read another process's memory.
- Keep history on this PC only. Do not store command lines, which can contain private data.

## Performance targets

Measure these in a release build and report the real numbers:

- Under 80 MB private working set with the window open, less in the tray.
- Under 1% total CPU at one refresh a second with the window open. Sample every 5 seconds or slower in the tray.
- Sampling runs off the UI thread, and the window never freezes while Windows is slow to answer.

If a target cannot be met, tell me why instead of dropping it silently.

## How to build it

Keep the code in three parts: `sampler` (Windows calls), `model` (grouping, history, suggestions; no Windows calls, fully testable) and `ui`.

1. A command-line sampler that prints apps with RAM and GPU memory. Compare it with Task Manager and explain differences before going on.
2. Grouping, with tests built from recorded process lists: Steam with 39 helpers, Chrome with extensions, a game launched from Steam, WebView2 hosts, PID reuse, impossible GPU values. Remove personal paths and arguments from recordings.
3. The main window with live data.
4. Close and force close, tested only on small dummy programs you write for the purpose. Never test on my running apps.
5. Make room, then the tray and notifications.

Keep it runnable after every step. Look at screenshots of the real window at 100% and 150% scaling, in light and dark, before calling any UI step done.

Start a git repository, commit after each working step, and do not push anywhere. Keep a short `README.md` covering how to build it, where each number comes from and what it cannot measure.

Start with step 1. Make sensible decisions yourself, and ask me only when something needs installing or a choice would be hard to undo. At the end of each step, tell me what works, what you tested and what is still missing.

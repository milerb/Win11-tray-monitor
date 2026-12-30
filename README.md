# Win11 Tray Monitor

A lightweight, native Windows 11 system tray & taskbar performance monitor written(vibecoded) in Rust.

Win11 Tray Monitor polls hardware telemetry in the background and renders all enabled sensors inside a **single grouped desktop widget** that floats next to the Windows 11 system tray. A tabbed settings window (built with `eframe` / `egui`) lets you pick which sensors are shown, how they are visualized, and how often they refresh. Closing or minimizing the settings window hides it cleanly to the system tray.

Inspired by MSI Afterburner / RivaTuner Statistics Server (RTSS) overlays and the Windows 11 Task Manager Performance tab.

---

## Installation

Run `dist\Win11TrayMonitor-Setup.exe` and click **Install**. The one-click setup:

- installs **Win11 Tray Monitor** to `C:\Program Files\Win11 Tray Monitor` with Start Menu and optional desktop shortcuts,
- installs the PawnIO kernel driver silently (`PawnIO_setup.exe -install -silent`) when PawnIO is not already installed,
- offers to launch the app right away. Setup is elevated (to write to Program Files and install the driver), but **the installed app itself runs as a normal user** — no UAC prompt on launch and no elevated GUI.

**Administrator privileges are only needed for PawnIO CPU temperature and CPU power.** When you want those direct MSR/SMN readings, right-click `win11-tray-monitor.exe` (or its Start Menu shortcut) and choose **Run as administrator** (or start it from an elevated terminal). On a normal launch PawnIO is skipped and CPU temperature falls back to PDH thermal zones / `sysinfo`, while CPU power falls back to PDH power meter counters (often `N/A`).

To uninstall, use Windows Settings → Apps → Win11 Tray Monitor. PawnIO is left installed because other tools may use it; remove it separately via `C:\Program Files\PawnIO\uninstall.exe` if desired.

---

## Features

### Tracked sensors

| Sensor                 | Source                                                                                                                    | Notes                                                                                                                                                           |
| ---------------------- | ------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| CPU Utilization (%)    | PDH `\Processor Information(_Total)\% Processor Utility`                                                                  | Falls back to `sysinfo`; matches Task Manager's formula                                                                                                         |
| CPU Temperature (°C)   | PawnIO (`pawnio-rs`, Intel MSR / AMD SMN), then PDH `\Thermal Zone Information(*)\Temperature`, then `sysinfo` components | PawnIO is used when the optional driver is installed and the app runs as administrator; shown as whole °C (e.g. `62°C`), `N/A` when no source is available      |
| CPU Power (W)          | PawnIO RAPL package power (`pawnio-rs`), then PDH power meter counters                                                    | PawnIO requires the driver and administrator rights; `N/A` when blocked by hardware/BIOS                                                                        |
| Memory Utilization (%) | `sysinfo`                                                                                                                 | Used / total memory                                                                                                                                             |
| GPU Utilization (%)    | PDH `\GPU Engine(*)\Utilization Percentage`, NVML fallback                                                                | Aggregated across engines                                                                                                                                       |
| GPU Power (W)          | NVML (`nvml-wrapper`)                                                                                                     | NVIDIA GPUs; `N/A` otherwise                                                                                                                                    |
| Disk Usage — per disk  | Windows `GetDiskFreeSpaceExW`                                                                                             | Used / total capacity, e.g. `238 GB / 476 GB`, one toggle chip per detected drive (C:, D:, E:, …). Bar, ring and graph views plot the used percentage (0–100%). |
| Ethernet Speed (↓/↑)   | Windows interface octet counters                                                                                          | Wired adapters, decimal (SI) units                                                                                                                              |
| Wi-Fi Speed (↓/↑)      | Windows interface octet counters                                                                                          | Wireless adapters, decimal (SI) units                                                                                                                           |

Network speeds use decimal units: `1 KB/s = 1,000 B/s`, `1 MB/s = 1,000,000 B/s`.
Disk capacities use binary units: `1 KB = 1024 B`, `1 GB = 1024 MB`, matching Windows Explorer.

### Optional PawnIO sensor support

CPU package temperature and package power can be read directly from hardware MSRs/SMN
with the [`pawnio-rs`](https://github.com/latence-labs/pawnio-rs) crate and the PawnIO
kernel driver. The module binaries (`IntelMSR.bin`, `AMDFamily17.bin` from
PawnIO.Modules 0.2.12, LGPL-2.1) are embedded in the executable and verified by SHA-256
at load time; their license is in `redist\COPYING.PawnIO.Modules.txt`. The bundled
PawnIO driver installer is distributed unmodified under GPL-2.0-or-later with the
IOCTL exception; its license text is in `redist\COPYING.PawnIO.txt` and source is at
<https://github.com/namazso/PawnIO>.

- The PawnIO driver is not embedded in the app executable; it is bundled with the
  one-click installer (`dist\Win11TrayMonitor-Setup.exe`), which runs the official
  `redist\PawnIO_setup.exe -install -silent` when PawnIO is not already installed. The
  standalone `win11-tray-monitor.exe` does not install the driver; run
  `redist\PawnIO_setup.exe -install` manually if needed.
- The PawnIO device can only be opened by an elevated process. The packaged release
  executable embeds an `asInvoker` UAC manifest (applied by
  `scripts\build-installer.ps1`), so the app does **not** ask for administrator
  rights by default. Launch it **Run as administrator** only when you want CPU
  temperature / CPU power from PawnIO; otherwise the reader is skipped and the app
  falls back silently to PDH / `sysinfo`. AutoStart (`HKCU\...\Run`) starts the app
  non-elevated, so PawnIO readings are unavailable at sign-in unless you launch an
  elevated instance manually.
- On non-Windows builds or unsupported CPUs the reader is disabled automatically.

### Visualization modes (desktop widget & tray badges)

1. **Text** (default) — `Name: Value | Name: Value | …` in a single compact row. In this mode the settings window shows **Display Name Overrides** so every active sensor can be renamed (e.g. `CPU Utilization` → `CPU`). Tray badges render the compact colored value.
2. **Bar Chart** — vertical fill bars that grow upward, one column per sensor, with label and value readouts. Tray badges render a single vertical fill bar.
3. **Line Graph** — real-time sharp polyline sparklines from each sensor's rolling 60-sample history.
4. **Progress Ring** — circular gauge that fills clockwise with the current value.

The same four visualization styles are available per sensor for the **System Tray Badges** card. Legacy configs using `"RoundedLine"` (display type) or `"Value"` / `"Bar"` (tray badges) still load and are saved under the new names.

Only sensors whose toggles are ON appear in the widget; toggling a sensor off removes it immediately and the widget shrinks smoothly. The widget can be dragged anywhere on screen, and right-clicking it opens the same native **Open / Exit** menu as the tray icon.

### Desktop widget behaviour

- **Default position:** anchored just above the system tray, recomputed automatically when the display mode or active sensor set changes (so tall BarChart widgets always stay fully on screen, above the taskbar).
- **Drag to move:** dragging the widget pins it to a custom position. A plain click does **not** pin it. Custom positions are clamped to the monitor work area so the widget can never be lost off-screen.
- **Pinned coordinates** are saved as `overlay_pos` in the config; while the widget is tray-anchored, `overlay_pos` stays `null` so it keeps following the tray.
- **Reset Widget Position** (Tracked Devices tab) snaps the widget back to the tray and clears `overlay_pos`.
- **Right-click** the widget (or the tray icon) for **Open** and **Exit**.

### Main window

- **Tracked Devices** tab - clickable sensor chips grouped by category (CPU, Memory, GPU, Storage, Network), the combined **Desktop Widget** card below them (Display Type selector, overlay toggle, Reset Widget Position and saved-position status), the **System Tray Badges** card (master switch and per-sensor tray icon / visualization style), and (in Text mode) display-name override fields with a per-row reset button.
- **System Settings** tab — AutoStart with Windows, Start Minimized, tick timer (250–5000 ms slider, numeric input and presets; default 1000 ms), and the config file location.
- **About / Credits** tab - version, inspiration, clickable crate and installer credits (with licenses and maintainer donation links where available), telemetry sources and license details.
- Resizable window with a content-fitted minimum size, clamped to the desktop work area on small screens.
- Closing (`X`) or minimizing hides the window to the tray; the process keeps running with the widget and tray icon.

---

## Usage

Run `win11-tray-monitor.exe` from `dist\`.

- **Tray icon:** left-click toggles the settings window; right-click opens **Open** / **Exit**.
- **Widget:** drag to move, right-click for **Open** / **Exit**.
- **Start minimized:** launch with `--minimized` (or `-m`) to start directly in the tray with only the desktop widget visible. The **Start Minimized** toggle in System Settings does the same on every launch.

### Configuration

Settings are saved automatically (debounced while running, and immediately on hide/exit) to:

```
%APPDATA%\win11-tray-monitor\config.json
```

| Field                 | Description                                                                                                                                    |
| --------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------- |
| `display_type`        | `"Text"`, `"BarChart"`, `"LineGraph"` or `"ProgressRing"`                                                                                      |
| `tick_ms`             | Poll interval in milliseconds (250–5000, default 1000)                                                                                         |
| `enabled_sensors`     | Map of sensor id → on/off (`cpu_usage`, `cpu_temp`, `cpu_power`, `memory_usage`, `gpu_usage`, `gpu_power`, `disk:C`, …, `net_eth`, `net_wifi`) |
| `name_overrides`      | Map of sensor id → custom widget label (Text mode)                                                                                             |
| `window_size`         | Last settings window inner size `[w, h]`                                                                                                       |
| `overlay_pos`         | `null` while tray-anchored, or `[x, y]` after dragging the widget                                                                              |
| `autostart`           | Mirrors the AutoStart with Windows setting                                                                                                     |
| `start_minimized`     | Start hidden in the tray on launch                                                                                                             |
| `show_overlay_widget` | Show the floating taskbar overlay widget                                                                                                       |
| `show_tray_badges`    | Master switch for the notification-area tray badges                                                                                            |
| `tray_badges`         | Map of sensor id → badge visualization style (`"Text"`, `"BarChart"`, `"LineGraph"`, `"ProgressRing"`)                                         |

A corrupt config file is backed up to `config.json.bak` and defaults are used.

### AutoStart with Windows

Enabling **AutoStart with Windows** writes the current executable path to the per-user registry key:

```
HKCU\Software\Microsoft\Windows\CurrentVersion\Run
    win11-tray-monitor = "<path to win11-tray-monitor.exe>" --minimized
```

Disabling removes the value. No administrator rights are required.

---

## Building

Requirements: Windows 10/11 and a stable Rust toolchain (`x86_64-pc-windows-msvc` or `-gnu`).

```powershell
# Debug build (includes a console window for logs)
cargo build

# Release build (no console)
cargo build --release
```

The release executable is `target\release\win11-tray-monitor.exe`. `build.rs` embeds `assets\logo.ico` as the executable's icon resource (using `rc.exe` from the Windows SDK), so the standalone exe shows the icon in Explorer, the window title bar and the taskbar. A packaged non-elevated copy (with `asInvoker` manifest) and the one-click installer are produced in `dist\`.

### One-click installer

```powershell
powershell -ExecutionPolicy Bypass -File scripts\build-installer.ps1
```

This runs `cargo build --release`, copies the executable to `dist\win11-tray-monitor.exe`, embeds `app.manifest` (`asInvoker`) with `mt.exe`, and compiles `installer\Win11TrayMonitor.iss` with Inno Setup (`ISCC.exe`) into `dist\Win11TrayMonitor-Setup.exe`. `assets\logo.ico` is used as the setup executable's icon and installed to the app folder, where it is also assigned to the Start Menu and Desktop shortcuts and to the app's entry in **Apps & Features / Uninstall a program**. The script finds `mt.exe` / `rc.exe` from the Windows SDK / Visual Studio path and `ISCC.exe` from an installed Inno Setup 7 (or bootstraps a local copy into `.temp\inno` after verifying its SHA-256 and Authenticode signature). Options: `-SkipCargo`, `-Iscc <path>`, `-Mt <path>`.

At install time the Inno script checks the PawnIO uninstall registry key and `PawnIO\PawnIOLib.dll`; if missing it extracts the bundled `redist\PawnIO_setup.exe` and runs `-install -silent` before copying the app. When PawnIO is already present the driver step is skipped.

The app holds `Local\Win11TrayMonitorMutex` for its lifetime (single-instance guard and Inno Setup `AppMutex` detection). Closing the window (`X`) hides it to the tray; **Exit** from the tray/menu joins the telemetry worker (closing PawnIO handles), removes tray resources, and terminates the process. The uninstaller terminates any running app first with `taskkill /F`, then silently uninstalls the PawnIO driver (`uninstall.exe` / bundled `PawnIO_setup.exe`, with `sc stop`/`delete` fallback), deletes the `HKCU\...\Run\win11-tray-monitor` AutoStart value, and removes the installed files.

### Tests and checks

```powershell
cargo check --all-targets --message-format short
cargo test
cargo clippy --all-targets
```

`cargo test` covers configuration persistence/sanitising, AutoStart command formatting, PDH parsing, PawnIO telemetry sanitising (plus a live read when the driver is accessible to an elevated test runner), network classification and SI speed formatting, rolling history, telemetry worker behaviour, minimum-size computation, tray-badge rendering, card layout and widget layout/positioning logic. The registry round-trip test is `#[ignore]`d because it writes to `HKCU\...\Run`; run it explicitly with:

```powershell
cargo test autostart_registry_round_trip -- --ignored --nocapture
```

---

## Project structure

```
app.manifest               asInvoker UAC manifest (standard-user app)
assets/
  logo.ico                 App icon (embedded in exe, setup, shortcuts, Add/Remove Programs)
build.rs                   Embeds assets\logo.ico as the Win32 icon resource
installer/
  Win11TrayMonitor.iss     Inno Setup script: app + icon + silent PawnIO driver install
scripts/
  build-installer.ps1      Release build, manifest embed, installer compile
  generate-third-party-licenses.ps1
                           Regenerates THIRD_PARTY_LICENSES.txt from the crate graph
THIRD_PARTY_LICENSES.txt   Crate attributions and license texts for the Windows build
src/
  main.rs                  Entry point, --minimized/-m, tray icon + Open/Exit menu,
                           window reveal/hide helpers, DPI-aware work-area sizing
  config.rs                AppConfig / DisplayType, sensor metadata, JSON persistence,
                           HKCU Run AutoStart helpers
  tray_badge.rs            Notification-area badge rendering (32x32 RGBA) and refresh engine
  telemetry/
    mod.rs                 Background polling thread, tick timer, 60-sample VecDeque
                           history, crossbeam-channel snapshots + repaint scheduling
    pdh.rs                 Safe PDH wrappers (CPU %, temperature, power, GPU)
    pawnio_cpu.rs          Optional PawnIO MSR/SMN reader for CPU temperature/power
                           (embedded IntelMSR.bin / AMDFamily17.bin, SHA-256 verified)
    network.rs             Ethernet/Wi-Fi classification (GetIfTable2), SpeedTracker,
                           decimal SI formatting
  ui/
    mod.rs                 Main window state, min-size calc, tray lifecycle, tabs
    tab_devices.rs         Sensor chips, combined Desktop Widget card (Display
                           Type + overlay controls), tray badges, name overrides
    tab_settings.rs        AutoStart, Start Minimized, tick timer, config file
    tab_about.rs           About / credits / license
    overlay_widget.rs      Borderless transparent always-on-top widget viewport,
                           4 render modes, default positioning, drag/persist/reset,
                           right-click menu
```

---

## Credits

- Inspired by **MSI Afterburner / RivaTuner Statistics Server (RTSS)** and **Windows 11 Task Manager - Performance**.
- Built with: `eframe`, `egui`, `egui_plot`, `sysinfo`, `tray-icon`, `muda`, `windows`, `nvml-wrapper`, `pawnio-rs`, `crossbeam-channel`, `serde` / `serde_json`, `directories`. The About / Credits tab links each crate name to its repository, shows its license, and includes maintainer donation links where available.
- **Inno Setup** by Jordan Russell and Martijn Laan — compiles `Win11TrayMonitor-Setup.exe`. Donate at <https://jrsoftware.org/inno-setup/donate> or review commercial licenses at <https://jrsoftware.org/inno-setup/purchase>.
- **PawnIO** driver and PawnIO.Modules binaries by namazso (GPL-2.0-or-later with IOCTL exception / LGPL-2.1), <https://github.com/namazso/PawnIO>.

### Donation links (as listed by the maintainers)

- `sysinfo` — [GitHub Sponsors](https://github.com/sponsors/GuillaumeGomez) · [Patreon](https://www.patreon.com/GuillaumeGomez) · [PayPal](https://paypal.me/imperioland)
- `tray-icon` (Tauri) — [GitHub Sponsors](https://github.com/sponsors/tauri-apps) · [Open Collective](https://opencollective.com/tauri)
- `muda` — [GitHub Sponsors](https://github.com/sponsors/amrbashir)
- `serde` / `serde_json` — [GitHub Sponsors](https://github.com/sponsors/dtolnay)
- **Inno Setup** — [Donate](https://jrsoftware.org/inno-setup/donate) · [Commercial licenses](https://jrsoftware.org/inno-setup/purchase)

No maintainer donation page was found for `eframe`, `egui`, `egui_plot`, `windows`, `nvml-wrapper`, `pawnio-rs`, `crossbeam-channel`, `directories`, or PawnIO.

## License

MIT License. See `LICENSE` and `THIRD_PARTY_LICENSES.txt` (also installed under `licenses\`). Third-party crates remain under their respective licenses: all resolved Windows crates use permissive licenses (MIT, Apache-2.0, BSD, ISC, Zlib, BSL-1.0, MPL-2.0, CC0-1.0, Unicode-3.0, and OFL/UFL font licenses); none are copyleft at the application level. The bundled PawnIO installer and PawnIO.Modules binaries keep their own GPL/LGPL licenses (`redist\COPYING.PawnIO.txt`, `redist\COPYING.PawnIO.Modules.txt`).

# Notes

This is a vibecoded app. Use at your own risk. If you can, validate the code or use an LLM for vulnerability checks. I don't even know how to write rust code. It was just fun building an app that i can use and turning an idea into a working app feels good. Did I learn something? Maybe? Is it fun? A bit. I used Free models from OpenCode BTW!

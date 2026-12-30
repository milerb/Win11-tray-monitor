//! Application configuration, sensor metadata, JSON persistence and the
//! Windows AutoStart registry helper.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Directory name used under `%APPDATA%`.
pub const APP_DIR_NAME: &str = "win11-tray-monitor";
/// Name of the JSON configuration file.
pub const CONFIG_FILE_NAME: &str = "config.json";

/// Registry value name under `HKCU\...\Run`.
pub const AUTOSTART_VALUE_NAME: &str = "win11-tray-monitor";
/// Registry key that controls programs started with Windows.
pub const AUTOSTART_KEY_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// Minimum and maximum supported tick interval in milliseconds.
pub const MIN_TICK_MS: u64 = 250;
pub const MAX_TICK_MS: u64 = 5_000;
pub const DEFAULT_TICK_MS: u64 = 1_000;

/// Maximum number of characters allowed for a custom display name.
pub const MAX_NAME_OVERRIDE_CHARS: usize = 24;

// ---------------------------------------------------------------------------
// Sensor identifiers
// ---------------------------------------------------------------------------

pub const CPU_USAGE: &str = "cpu_usage";
pub const CPU_TEMP: &str = "cpu_temp";
pub const CPU_POWER: &str = "cpu_power";
pub const MEMORY_USAGE: &str = "memory_usage";
pub const GPU_USAGE: &str = "gpu_usage";
pub const GPU_POWER: &str = "gpu_power";
pub const DISK_PREFIX: &str = "disk:";
pub const NET_ETH: &str = "net_eth";
pub const NET_WIFI: &str = "net_wifi";

/// Build the sensor id for a drive letter, e.g. `'C'` -> `"disk:C"`.
pub fn disk_sensor_id(letter: char) -> String {
    format!("{DISK_PREFIX}{}", letter.to_ascii_uppercase())
}

/// Extract the drive letter from a disk sensor id (`"disk:C"` -> `Some("C")`).
pub fn disk_letter(id: &str) -> Option<&str> {
    let rest = id.strip_prefix(DISK_PREFIX)?;
    if rest.len() == 1 && rest.chars().all(|c| c.is_ascii_alphanumeric()) {
        Some(rest)
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// Sensor metadata
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SensorCategory {
    Cpu,
    Memory,
    Gpu,
    Storage,
    Network,
}

impl SensorCategory {
    pub const ALL: [SensorCategory; 5] = [
        SensorCategory::Cpu,
        SensorCategory::Memory,
        SensorCategory::Gpu,
        SensorCategory::Storage,
        SensorCategory::Network,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SensorCategory::Cpu => "CPU",
            SensorCategory::Memory => "Memory",
            SensorCategory::Gpu => "GPU",
            SensorCategory::Storage => "Storage",
            SensorCategory::Network => "Network",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SensorMeta {
    pub id: &'static str,
    /// Full name shown on the toggle chip.
    pub title: &'static str,
    /// Default label rendered inside the taskbar widget.
    pub short: &'static str,
    pub description: &'static str,
    pub category: SensorCategory,
    pub default_enabled: bool,
}

/// All static (non-disk) sensors in canonical display order.
pub const STATIC_SENSORS: &[SensorMeta] = &[
    SensorMeta {
        id: CPU_USAGE,
        title: "CPU Utilization",
        short: "CPU",
        description: "Processor utility percentage (Task Manager formula, PDH with sysinfo fallback).",
        category: SensorCategory::Cpu,
        default_enabled: true,
    },
    SensorMeta {
        id: CPU_TEMP,
        title: "CPU Temperature",
        short: "TEMP",
        description: "Package / thermal zone temperature in whole degrees Celsius (PawnIO MSR/SMN when running as administrator, then PDH thermal zones and sysinfo fallback).",
        category: SensorCategory::Cpu,
        default_enabled: true,
    },
    SensorMeta {
        id: CPU_POWER,
        title: "CPU Power",
        short: "CPU PWR",
        description: "Processor package power in Watts (PawnIO RAPL when running as administrator, then PDH Power Meter fallback).",
        category: SensorCategory::Cpu,
        default_enabled: false,
    },
    SensorMeta {
        id: MEMORY_USAGE,
        title: "Memory Utilization",
        short: "RAM",
        description: "Physical memory in use as a percentage of installed RAM (sysinfo).",
        category: SensorCategory::Memory,
        default_enabled: true,
    },
    SensorMeta {
        id: GPU_USAGE,
        title: "GPU Utilization",
        short: "GPU",
        description: "Busiest GPU engine utilization (PDH GPU Engine counters, NVML fallback).",
        category: SensorCategory::Gpu,
        default_enabled: true,
    },
    SensorMeta {
        id: GPU_POWER,
        title: "GPU Power",
        short: "GPU PWR",
        description: "NVIDIA board power draw in Watts (NVML power_usage).",
        category: SensorCategory::Gpu,
        default_enabled: false,
    },
    SensorMeta {
        id: NET_ETH,
        title: "Ethernet Speed",
        short: "ETH",
        description: "Wired Ethernet download / upload throughput (decimal SI units).",
        category: SensorCategory::Network,
        default_enabled: true,
    },
    SensorMeta {
        id: NET_WIFI,
        title: "Wi-Fi Speed",
        short: "WiFi",
        description: "Wireless adapter download / upload throughput (decimal SI units).",
        category: SensorCategory::Network,
        default_enabled: false,
    },
];

/// Look up the metadata of a static sensor.
pub fn static_meta(id: &str) -> Option<&'static SensorMeta> {
    STATIC_SENSORS.iter().find(|m| m.id == id)
}

/// Title for any sensor (including dynamic disks).
pub fn sensor_title(id: &str) -> String {
    if let Some(meta) = static_meta(id) {
        meta.title.to_string()
    } else if let Some(letter) = disk_letter(id) {
        format!("Disk {letter}:")
    } else {
        id.to_string()
    }
}

/// Default widget label for any sensor (including dynamic disks).
pub fn sensor_short_name(id: &str) -> String {
    if let Some(meta) = static_meta(id) {
        meta.short.to_string()
    } else if let Some(letter) = disk_letter(id) {
        format!("Disk {letter}")
    } else {
        id.to_string()
    }
}

/// Accent colour (RGB) used for a sensor in the overlay widget.
pub fn sensor_color(id: &str) -> [u8; 3] {
    match id {
        CPU_USAGE => [86, 156, 255],
        CPU_TEMP => [255, 138, 76],
        CPU_POWER => [255, 196, 64],
        MEMORY_USAGE => [170, 120, 255],
        GPU_USAGE => [74, 222, 128],
        GPU_POWER => [206, 228, 84],
        NET_ETH => [56, 189, 200],
        NET_WIFI => [96, 165, 250],
        other if other.starts_with(DISK_PREFIX) => [244, 114, 182],
        _ => [148, 163, 184],
    }
}

/// Canonical order of every sensor id: static sensors, then disks, with
/// network sensors last.
pub fn all_sensor_ids(disk_ids: &[String]) -> Vec<String> {
    let mut ids: Vec<String> = Vec::with_capacity(STATIC_SENSORS.len() + disk_ids.len());
    for meta in STATIC_SENSORS {
        if meta.category == SensorCategory::Network {
            continue;
        }
        ids.push(meta.id.to_string());
    }
    for disk in disk_ids {
        ids.push(disk.clone());
    }
    for meta in STATIC_SENSORS {
        if meta.category == SensorCategory::Network {
            ids.push(meta.id.to_string());
        }
    }
    ids
}

// ---------------------------------------------------------------------------
// Display type
// ---------------------------------------------------------------------------

/// Visualization style shared by the taskbar widget (`display_type`) and each
/// individual tray badge (`tray_badges` values).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum DisplayType {
    /// Compact readout. Tray badges render just the colored value.
    #[default]
    #[serde(alias = "Value")] // legacy tray badge style name
    Text,
    /// Overlay: vertical fill bars. Tray badge: a single vertical fill bar.
    #[serde(alias = "Bar")] // legacy tray badge style name
    BarChart,
    /// Sharp real-time sparkline from the rolling sample buffer.
    LineGraph,
    /// Circular gauge that fills clockwise with the value.
    #[serde(alias = "RoundedLine")] // legacy display type name
    ProgressRing,
}

impl DisplayType {
    pub const ALL: [DisplayType; 4] = [
        DisplayType::Text,
        DisplayType::BarChart,
        DisplayType::LineGraph,
        DisplayType::ProgressRing,
    ];

    pub fn label(self) -> &'static str {
        match self {
            DisplayType::Text => "Text",
            DisplayType::BarChart => "Bar Chart",
            DisplayType::LineGraph => "Line Graph",
            DisplayType::ProgressRing => "Progress Ring",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            DisplayType::Text => "Compact [Name]: [Value] readouts in a single row.",
            DisplayType::BarChart => {
                "Vertical fill bars (0-100%, 0-100°C) with label and value readouts."
            }
            DisplayType::LineGraph => "Real-time sharp sparklines from the rolling sample buffer.",
            DisplayType::ProgressRing => "Circular gauge that fills clockwise with the value.",
        }
    }
}

// ---------------------------------------------------------------------------
// Tray badges
// ---------------------------------------------------------------------------

/// Maximum number of tray badge icons shown in the notification area.
pub const MAX_TRAY_BADGES: usize = 8;

/// Default tray badges follow the default enabled sensors (network and power
/// sensors are opt-in because they are often unavailable or disabled).
pub fn default_tray_badges() -> BTreeMap<String, DisplayType> {
    let mut badges = BTreeMap::new();
    badges.insert(CPU_USAGE.to_string(), DisplayType::BarChart);
    badges.insert(CPU_TEMP.to_string(), DisplayType::Text);
    badges.insert(MEMORY_USAGE.to_string(), DisplayType::Text);
    badges.insert(GPU_USAGE.to_string(), DisplayType::BarChart);
    badges
}

// ---------------------------------------------------------------------------
// AppConfig
// ---------------------------------------------------------------------------

/// Default inner size of the main configuration window (logical points).
pub const DEFAULT_WINDOW_SIZE: [f32; 2] = [940.0, 800.0];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub display_type: DisplayType,
    pub tick_ms: u64,
    /// Explicit per-sensor toggle values keyed by sensor id. Sensors without
    /// an entry fall back to their metadata default (off for disks).
    pub enabled_sensors: BTreeMap<String, bool>,
    /// Custom widget labels keyed by sensor id. Empty string means "use default".
    pub name_overrides: BTreeMap<String, String>,
    /// Last inner size of the main window in logical points.
    pub window_size: [f32; 2],
    /// Saved top-left corner of the overlay widget in logical points.
    pub overlay_pos: Option<[f32; 2]>,
    pub autostart: bool,
    pub start_minimized: bool,
    /// Whether the floating borderless overlay widget is shown. Turn off to
    /// use only the system-tray badges.
    pub show_overlay_widget: bool,
    /// Master switch for the live readout icons in the taskbar notification
    /// area (system tray). The per-sensor selection lives in `tray_badges`.
    pub show_tray_badges: bool,
    /// Sensors rendered as tiny live readout icons in the system tray, each
    /// with its own visualization style (same options as `display_type`).
    pub tray_badges: BTreeMap<String, DisplayType>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            display_type: DisplayType::Text,
            tick_ms: DEFAULT_TICK_MS,
            enabled_sensors: BTreeMap::new(),
            name_overrides: BTreeMap::new(),
            window_size: DEFAULT_WINDOW_SIZE,
            overlay_pos: None,
            autostart: false,
            start_minimized: false,
            show_overlay_widget: true,
            show_tray_badges: true,
            tray_badges: default_tray_badges(),
        }
    }
}

impl AppConfig {
    /// Whether a sensor is currently toggled on.
    pub fn is_enabled(&self, id: &str) -> bool {
        if let Some(&on) = self.enabled_sensors.get(id) {
            return on;
        }
        static_meta(id).map(|m| m.default_enabled).unwrap_or(false)
    }

    /// Toggle a sensor on or off.
    pub fn set_enabled(&mut self, id: &str, on: bool) {
        self.enabled_sensors.insert(id.to_string(), on);
    }

    /// Label shown in the widget for a sensor (custom override or default).
    pub fn display_name(&self, id: &str) -> String {
        match self.name_overrides.get(id) {
            Some(name) if !name.trim().is_empty() => name.trim().to_string(),
            _ => sensor_short_name(id),
        }
    }

    /// Enabled sensor ids in canonical display order.
    pub fn active_sensor_ids(&self, disk_ids: &[String]) -> Vec<String> {
        all_sensor_ids(disk_ids)
            .into_iter()
            .filter(|id| self.is_enabled(id))
            .collect()
    }

    /// Clamp / clean values loaded from disk so a hand-edited or stale file
    /// can never break the application.
    pub fn sanitize(&mut self) {
        self.tick_ms = self.tick_ms.clamp(MIN_TICK_MS, MAX_TICK_MS);

        if !self.window_size[0].is_finite() || !self.window_size[1].is_finite() {
            self.window_size = DEFAULT_WINDOW_SIZE;
        }
        self.window_size[0] = self.window_size[0].clamp(360.0, 7680.0);
        self.window_size[1] = self.window_size[1].clamp(300.0, 4320.0);

        if let Some(pos) = self.overlay_pos {
            let valid = pos[0].is_finite()
                && pos[1].is_finite()
                && pos[0].abs() < 100_000.0
                && pos[1].abs() < 100_000.0;
            if !valid {
                self.overlay_pos = None;
            }
        }

        // Keep only toggles for known sensors.
        self.enabled_sensors
            .retain(|id, _| static_meta(id).is_some() || disk_letter(id).is_some());

        // Trim overrides, drop empty ones and bound their length.
        let overrides = std::mem::take(&mut self.name_overrides);
        for (id, name) in overrides {
            if static_meta(&id).is_none() && disk_letter(&id).is_none() {
                continue;
            }
            let cleaned: String = name
                .chars()
                .filter(|c| !c.is_control())
                .take(MAX_NAME_OVERRIDE_CHARS)
                .collect();
            if !cleaned.trim().is_empty() {
                self.name_overrides.insert(id, cleaned);
            }
        }

        // Tray badges: only known sensors, at most MAX_TRAY_BADGES icons.
        self.tray_badges
            .retain(|id, _| static_meta(id).is_some() || disk_letter(id).is_some());
        if self.tray_badges.len() > MAX_TRAY_BADGES {
            let keep: std::collections::BTreeSet<String> = self
                .tray_badges
                .keys()
                .take(MAX_TRAY_BADGES)
                .cloned()
                .collect();
            self.tray_badges.retain(|id, _| keep.contains(id));
        }
    }
}

// ---------------------------------------------------------------------------
// Persistence
// ---------------------------------------------------------------------------

/// Maximum size of `config.json` we are willing to read or back up.
pub const MAX_CONFIG_BYTES: u64 = 64 * 1024;

/// Resolve `%APPDATA%\win11-tray-monitor` via the Windows Known Folder API
/// rather than trusting the inherited `APPDATA` environment variable.
#[cfg(windows)]
fn roaming_appdata() -> Option<PathBuf> {
    use windows::core::GUID;
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{
        FOLDERID_RoamingAppData, SHGetKnownFolderPath, KNOWN_FOLDER_FLAG,
    };

    let path = unsafe {
        SHGetKnownFolderPath(
            &FOLDERID_RoamingAppData as *const GUID,
            KNOWN_FOLDER_FLAG(0),
            None,
        )
    }
    .ok()?;
    if path.0.is_null() {
        return None;
    }
    let text = unsafe { path.to_string() }.ok();
    unsafe { CoTaskMemFree(Some(path.0.cast())) };
    let text = text?;
    if text.is_empty() {
        None
    } else {
        Some(PathBuf::from(text))
    }
}

#[cfg(not(windows))]
fn roaming_appdata() -> Option<PathBuf> {
    None
}

/// `%APPDATA%\win11-tray-monitor` (with sensible fallbacks).
pub fn config_dir() -> PathBuf {
    if let Some(appdata) = roaming_appdata() {
        return appdata.join(APP_DIR_NAME);
    }
    if let Some(dirs) = directories::ProjectDirs::from("", "", APP_DIR_NAME) {
        return dirs.config_dir().to_path_buf();
    }
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Full path of `config.json`.
pub fn config_path() -> PathBuf {
    config_dir().join(CONFIG_FILE_NAME)
}

/// Reject symlinks, junctions and other reparse points in the config path so
/// an elevated process cannot be tricked into reading or writing through one.
fn is_reparse_point(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        std::fs::symlink_metadata(path)
            .map(|m| (m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0)
            .unwrap_or(false)
    }
    #[cfg(not(windows))]
    {
        std::fs::symlink_metadata(path)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false)
    }
}

/// Read a UTF-8 config file with a hard size cap.
fn read_bounded(path: &Path) -> std::io::Result<Option<String>> {
    use std::io::Read;

    let mut file = std::fs::File::open(path)?;
    let mut bytes = Vec::new();
    file.by_ref()
        .take(MAX_CONFIG_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_CONFIG_BYTES {
        return Ok(None);
    }
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

/// Load the configuration, falling back to defaults on any error.
pub fn load_from(path: &Path) -> AppConfig {
    if is_reparse_point(path) || path.parent().is_some_and(is_reparse_point) {
        return AppConfig::default();
    }
    let text = match read_bounded(path) {
        Ok(Some(text)) => text,
        _ => return AppConfig::default(),
    };
    match serde_json::from_str::<AppConfig>(&text) {
        Ok(mut cfg) => {
            cfg.sanitize();
            cfg
        }
        Err(_) => {
            // Keep a copy of the unreadable file so user data is not lost,
            // but never write through a reparse point.
            let backup = path.with_extension("json.bak");
            if !is_reparse_point(&backup) {
                let _ = std::fs::write(&backup, &text);
            }
            AppConfig::default()
        }
    }
}

/// Load the configuration from the default location.
pub fn load() -> AppConfig {
    load_from(&config_path())
}

/// Write the configuration atomically (temp file + rename) to `path`.
pub fn save_to(path: &Path, config: &AppConfig) -> Result<(), String> {
    let tmp = path.with_extension("json.tmp");
    if is_reparse_point(path) || is_reparse_point(&tmp) {
        return Err("refusing to write config through a symlink or junction".to_string());
    }
    if let Some(parent) = path.parent() {
        if is_reparse_point(parent) {
            return Err("refusing to use a symlinked config directory".to_string());
        }
        std::fs::create_dir_all(parent).map_err(|e| format!("create config dir: {e}"))?;
    }
    let json =
        serde_json::to_string_pretty(config).map_err(|e| format!("serialize config: {e}"))?;
    std::fs::write(&tmp, &json).map_err(|e| format!("write config: {e}"))?;
    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(e) => {
            // Rename can fail if another process holds the destination; fall back to a direct write.
            let _ = std::fs::remove_file(&tmp);
            std::fs::write(path, &json).map_err(|e2| format!("write config: {e} / {e2}"))
        }
    }
}

/// Save the configuration to the default location.
pub fn save(config: &AppConfig) -> Result<(), String> {
    save_to(&config_path(), config)
}

// ---------------------------------------------------------------------------
// AutoStart (HKCU\Software\Microsoft\Windows\CurrentVersion\Run)
// ---------------------------------------------------------------------------

/// Command line stored in the Run key.
pub fn autostart_command(exe: &Path, start_minimized: bool) -> String {
    let exe = exe.display();
    if start_minimized {
        format!("\"{exe}\" --minimized")
    } else {
        format!("\"{exe}\"")
    }
}

#[cfg(windows)]
mod registry {
    use super::{autostart_command, AUTOSTART_KEY_PATH, AUTOSTART_VALUE_NAME};
    use std::path::Path;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR};
    use windows::Win32::System::Registry::{
        RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
        HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn err_text(code: WIN32_ERROR) -> String {
        format!("Windows error {}", code.0)
    }

    /// Write (or update) the AutoStart value with the given command line.
    pub fn write_value(command: &str) -> Result<(), String> {
        let key_path = wide(AUTOSTART_KEY_PATH);
        let value_name = wide(AUTOSTART_VALUE_NAME);
        let mut hkey = HKEY::default();
        let rc = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(key_path.as_ptr()),
                0,
                KEY_SET_VALUE,
                &mut hkey,
            )
        };
        if rc != ERROR_SUCCESS {
            return Err(format!("RegOpenKeyExW failed: {}", err_text(rc)));
        }

        // REG_SZ data is a UTF-16 string including the terminating NUL.
        let bytes: Vec<u8> = wide(command)
            .iter()
            .flat_map(|unit| unit.to_le_bytes())
            .collect();
        let rc =
            unsafe { RegSetValueExW(hkey, PCWSTR(value_name.as_ptr()), 0, REG_SZ, Some(&bytes)) };
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        if rc != ERROR_SUCCESS {
            return Err(format!("RegSetValueExW failed: {}", err_text(rc)));
        }
        Ok(())
    }

    /// Remove the AutoStart value. Missing values count as success.
    pub fn delete_value() -> Result<(), String> {
        let key_path = wide(AUTOSTART_KEY_PATH);
        let value_name = wide(AUTOSTART_VALUE_NAME);
        let mut hkey = HKEY::default();
        let rc = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(key_path.as_ptr()),
                0,
                KEY_SET_VALUE,
                &mut hkey,
            )
        };
        if rc != ERROR_SUCCESS {
            return Err(format!("RegOpenKeyExW failed: {}", err_text(rc)));
        }
        let rc = unsafe { RegDeleteValueW(hkey, PCWSTR(value_name.as_ptr())) };
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        if rc == ERROR_SUCCESS || rc == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            Err(format!("RegDeleteValueW failed: {}", err_text(rc)))
        }
    }

    /// Whether the AutoStart value currently exists.
    pub fn value_exists() -> bool {
        let key_path = wide(AUTOSTART_KEY_PATH);
        let value_name = wide(AUTOSTART_VALUE_NAME);
        let mut hkey = HKEY::default();
        let rc = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(key_path.as_ptr()),
                0,
                KEY_QUERY_VALUE,
                &mut hkey,
            )
        };
        if rc != ERROR_SUCCESS {
            return false;
        }
        let mut size = 0u32;
        let rc = unsafe {
            RegQueryValueExW(
                hkey,
                PCWSTR(value_name.as_ptr()),
                None,
                None,
                None,
                Some(&mut size),
            )
        };
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        rc == ERROR_SUCCESS
    }

    /// Enable or disable AutoStart for `exe`. When `enabled` is true the Run
    /// value is (re)written so `--minimized` tracks the Start Minimized toggle.
    pub fn apply(enabled: bool, start_minimized: bool, exe: &Path) -> Result<(), String> {
        if enabled {
            write_value(&autostart_command(exe, start_minimized))
        } else {
            delete_value()
        }
    }
}

/// Whether the application is currently registered to start with Windows.
pub fn autostart_registered() -> bool {
    #[cfg(windows)]
    {
        registry::value_exists()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Enable / disable AutoStart for the given executable. When enabling while
/// already enabled, the stored command line is refreshed (e.g. to add or
/// remove `--minimized`).
pub fn apply_autostart(enabled: bool, start_minimized: bool, exe: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        registry::apply(enabled, start_minimized, exe)
    }
    #[cfg(not(windows))]
    {
        let _ = (enabled, start_minimized, exe);
        Err("AutoStart is only supported on Windows".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_spec() {
        let cfg = AppConfig::default();
        assert_eq!(cfg.display_type, DisplayType::Text);
        assert_eq!(cfg.tick_ms, 1000);
        assert!(cfg.is_enabled(CPU_USAGE));
        assert!(cfg.is_enabled(CPU_TEMP));
        assert!(cfg.is_enabled(MEMORY_USAGE));
        assert!(cfg.is_enabled(GPU_USAGE));
        assert!(cfg.is_enabled(NET_ETH));
        assert!(!cfg.is_enabled(CPU_POWER));
        assert!(!cfg.is_enabled(GPU_POWER));
        assert!(!cfg.is_enabled(NET_WIFI));
        assert!(!cfg.is_enabled("disk:C"));
        assert!(cfg.show_overlay_widget);
        assert!(cfg.show_tray_badges);
        assert_eq!(cfg.tray_badges.len(), 4);
        assert_eq!(cfg.tray_badges.get(CPU_USAGE), Some(&DisplayType::BarChart));
        assert_eq!(cfg.tray_badges.get(CPU_TEMP), Some(&DisplayType::Text));
        assert_eq!(cfg.tray_badges.get(MEMORY_USAGE), Some(&DisplayType::Text));
        assert_eq!(cfg.tray_badges.get(GPU_USAGE), Some(&DisplayType::BarChart));
        assert!(!cfg.tray_badges.contains_key(NET_ETH));
    }

    #[test]
    fn tray_badges_support_every_display_type() {
        let mut cfg = AppConfig::default();
        cfg.tray_badges.clear();
        for (id, style) in [
            (CPU_USAGE, DisplayType::Text),
            (CPU_TEMP, DisplayType::BarChart),
            (MEMORY_USAGE, DisplayType::LineGraph),
            (GPU_USAGE, DisplayType::ProgressRing),
        ] {
            cfg.tray_badges.insert(id.to_string(), style);
        }
        let json = serde_json::to_string(&cfg).unwrap();
        let back: AppConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(back.tray_badges, cfg.tray_badges);
    }

    #[test]
    fn legacy_tray_badge_styles_still_load() {
        // Config files written before the style picker was unified store
        // "Value" / "Bar" in `tray_badges`; they must map onto the shared
        // DisplayType options.
        let legacy = r#"{
            "tray_badges": {
                "cpu_usage": "Bar",
                "cpu_temp": "Value",
                "memory_usage": "Value",
                "gpu_usage": "Bar"
            }
        }"#;
        let cfg: AppConfig = serde_json::from_str(legacy).unwrap();
        assert_eq!(cfg.tray_badges.get(CPU_USAGE), Some(&DisplayType::BarChart));
        assert_eq!(cfg.tray_badges.get(CPU_TEMP), Some(&DisplayType::Text));
        assert_eq!(cfg.tray_badges.get(MEMORY_USAGE), Some(&DisplayType::Text));
        assert_eq!(cfg.tray_badges.get(GPU_USAGE), Some(&DisplayType::BarChart));
        // New files serialize the canonical shared names.
        let json = serde_json::to_string(&cfg).unwrap();
        assert!(json.contains("\"BarChart\""));
        assert!(json.contains("\"Text\""));
    }

    #[test]
    fn tray_badges_round_trip_and_sanitize() {
        let mut cfg = AppConfig {
            show_overlay_widget: false,
            show_tray_badges: false,
            ..Default::default()
        };
        cfg.tray_badges.clear();
        cfg.tray_badges
            .insert(CPU_USAGE.to_string(), DisplayType::Text);
        cfg.tray_badges
            .insert(NET_ETH.to_string(), DisplayType::BarChart);
        let json = serde_json::to_string(&cfg).unwrap();
        let back: AppConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(cfg, back);
        assert!(!back.show_overlay_widget);
        assert!(!back.show_tray_badges);
        assert_eq!(back.tray_badges.get(NET_ETH), Some(&DisplayType::BarChart));

        // Unknown ids are pruned and the icon count is capped.
        let mut dirty = AppConfig::default();
        dirty
            .tray_badges
            .insert("bogus".to_string(), DisplayType::Text);
        for i in 0..12 {
            dirty
                .tray_badges
                .insert(disk_sensor_id(char::from(b'A' + i)), DisplayType::BarChart);
        }
        dirty.sanitize();
        assert!(!dirty.tray_badges.contains_key("bogus"));
        assert!(dirty.tray_badges.len() <= MAX_TRAY_BADGES);
    }

    /// Exercises the real `HKCU\...\Run` helpers. Ignored by default because
    /// it writes to the user's registry; run explicitly with `--ignored`.
    /// Refuses to run if a `win11-tray-monitor` value already exists so it can
    /// never clobber a real AutoStart entry.
    #[cfg(windows)]
    #[test]
    #[ignore = "writes to HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run"]
    fn autostart_registry_round_trip() {
        if autostart_registered() {
            eprintln!("skipping: an AutoStart value already exists for {AUTOSTART_VALUE_NAME}");
            return;
        }
        let exe = Path::new(r"C:\Program Files\Win11 Tray Monitor\win11-tray-monitor.exe");
        apply_autostart(true, false, exe).unwrap();
        assert!(autostart_registered());
        let plain = std::process::Command::new("reg")
            .args([
                "query",
                &format!(r"HKCU\{AUTOSTART_KEY_PATH}"),
                "/v",
                AUTOSTART_VALUE_NAME,
            ])
            .output()
            .unwrap();
        let plain_text = String::from_utf8_lossy(&plain.stdout).to_string();

        // Toggling Start Minimized while AutoStart is on rewrites the command.
        apply_autostart(true, true, exe).unwrap();
        let minimized = std::process::Command::new("reg")
            .args([
                "query",
                &format!(r"HKCU\{AUTOSTART_KEY_PATH}"),
                "/v",
                AUTOSTART_VALUE_NAME,
            ])
            .output()
            .unwrap();
        let minimized_text = String::from_utf8_lossy(&minimized.stdout).to_string();
        // Always clean up before asserting on the registry content.
        apply_autostart(false, true, exe).unwrap();

        assert!(
            plain_text.contains(r"win11-tray-monitor.exe"),
            "{plain_text}"
        );
        assert!(!plain_text.contains("--minimized"), "{plain_text}");
        assert!(minimized_text.contains("--minimized"), "{minimized_text}");
        assert!(!autostart_registered());
        // Removing a value that is already gone is a no-op.
        apply_autostart(false, false, exe).unwrap();
        assert!(!autostart_registered());
    }

    #[test]
    fn json_round_trip_preserves_fields() {
        let mut cfg = AppConfig {
            display_type: DisplayType::ProgressRing,
            tick_ms: 750,
            window_size: [1000.0, 700.0],
            overlay_pos: Some([123.0, 456.0]),
            autostart: true,
            start_minimized: true,
            ..Default::default()
        };
        cfg.set_enabled(CPU_POWER, true);
        cfg.set_enabled("disk:D", true);
        cfg.name_overrides
            .insert(CPU_USAGE.to_string(), "Proc".to_string());

        let json = serde_json::to_string(&cfg).unwrap();
        let back: AppConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(cfg, back);
    }

    #[test]
    fn missing_fields_use_defaults() {
        // An empty object must deserialize to the default configuration.
        let cfg: AppConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(cfg, AppConfig::default());

        // Partial configs keep defaults for absent fields.
        let cfg: AppConfig = serde_json::from_str(r#"{"tick_ms": 500}"#).unwrap();
        assert_eq!(cfg.tick_ms, 500);
        assert_eq!(cfg.display_type, DisplayType::Text);
    }

    #[test]
    fn legacy_rounded_line_display_type_loads_as_progress_ring() {
        let cfg: AppConfig = serde_json::from_str(r#"{"display_type":"RoundedLine"}"#).unwrap();
        assert_eq!(cfg.display_type, DisplayType::ProgressRing);
        let json = serde_json::to_string(&cfg).unwrap();
        assert!(json.contains("\"ProgressRing\""));
    }

    #[test]
    fn sanitize_clamps_and_prunes() {
        let mut cfg = AppConfig {
            tick_ms: 5,
            window_size: [f32::NAN, 100.0],
            overlay_pos: Some([f32::INFINITY, 0.0]),
            ..Default::default()
        };
        cfg.enabled_sensors.insert("bogus".to_string(), true);
        cfg.enabled_sensors.insert(CPU_POWER.to_string(), true);
        cfg.name_overrides
            .insert("unknown".to_string(), "x".to_string());
        cfg.name_overrides
            .insert(CPU_USAGE.to_string(), "   ".to_string());
        cfg.name_overrides.insert(
            GPU_USAGE.to_string(),
            "A very long graphics processor label\n".to_string(),
        );
        cfg.sanitize();

        assert_eq!(cfg.tick_ms, MIN_TICK_MS);
        assert_eq!(cfg.window_size, DEFAULT_WINDOW_SIZE);
        assert_eq!(cfg.overlay_pos, None);
        assert!(!cfg.enabled_sensors.contains_key("bogus"));
        assert!(cfg.enabled_sensors.contains_key(CPU_POWER));
        assert!(!cfg.name_overrides.contains_key("unknown"));
        assert!(!cfg.name_overrides.contains_key(CPU_USAGE));
        let gpu = cfg.name_overrides.get(GPU_USAGE).unwrap();
        assert!(gpu.chars().count() <= MAX_NAME_OVERRIDE_CHARS);
        assert!(!gpu.contains('\n'));

        cfg.tick_ms = 99_999;
        cfg.sanitize();
        assert_eq!(cfg.tick_ms, MAX_TICK_MS);
    }

    #[test]
    fn display_name_override_and_fallback() {
        let mut cfg = AppConfig::default();
        assert_eq!(cfg.display_name(CPU_USAGE), "CPU");
        assert_eq!(cfg.display_name("disk:C"), "Disk C");
        assert_eq!(cfg.display_name(NET_ETH), "ETH");
        cfg.name_overrides
            .insert(CPU_USAGE.to_string(), "Proc".to_string());
        assert_eq!(cfg.display_name(CPU_USAGE), "Proc");
        cfg.name_overrides
            .insert(CPU_USAGE.to_string(), "  ".to_string());
        assert_eq!(cfg.display_name(CPU_USAGE), "CPU");
    }

    #[test]
    fn disk_ids_round_trip() {
        assert_eq!(disk_sensor_id('c'), "disk:C");
        assert_eq!(disk_letter("disk:C"), Some("C"));
        assert_eq!(disk_letter("disk:"), None);
        assert_eq!(disk_letter("disk:CD"), None);
        assert_eq!(disk_letter(CPU_USAGE), None);
        assert_eq!(sensor_title("disk:D"), "Disk D:");
        assert_eq!(sensor_short_name("disk:D"), "Disk D");
    }

    #[test]
    fn active_sensor_order() {
        let mut cfg = AppConfig::default();
        cfg.set_enabled("disk:C", true);
        cfg.set_enabled("disk:D", true);
        cfg.set_enabled(NET_WIFI, true);
        let disks = vec!["disk:C".to_string(), "disk:D".to_string()];
        let active = cfg.active_sensor_ids(&disks);
        assert_eq!(
            active,
            vec![
                CPU_USAGE,
                CPU_TEMP,
                MEMORY_USAGE,
                GPU_USAGE,
                "disk:C",
                "disk:D",
                NET_ETH,
                NET_WIFI
            ]
        );
    }

    #[test]
    fn autostart_command_format() {
        let exe = Path::new(r"C:\Program Files\Win11 Tray Monitor\win11-tray-monitor.exe");
        assert_eq!(
            autostart_command(exe, false),
            r#""C:\Program Files\Win11 Tray Monitor\win11-tray-monitor.exe""#
        );
        assert_eq!(
            autostart_command(exe, true),
            r#""C:\Program Files\Win11 Tray Monitor\win11-tray-monitor.exe" --minimized"#
        );
    }

    #[test]
    fn save_and_load_round_trip_on_disk() {
        let dir = std::env::temp_dir().join(format!("win11tm-test-{}", std::process::id()));
        let path = dir.join("config.json");
        let cfg = AppConfig {
            tick_ms: 2000,
            display_type: DisplayType::LineGraph,
            ..Default::default()
        };
        save_to(&path, &cfg).unwrap();
        let loaded = load_from(&path);
        assert_eq!(loaded, cfg);

        // Corrupt file falls back to defaults and leaves a backup copy.
        std::fs::write(&path, "{ not json").unwrap();
        let loaded = load_from(&path);
        assert_eq!(loaded, AppConfig::default());
        assert!(path.with_extension("json.bak").exists());

        // Oversized files are ignored without being copied to a backup.
        let _ = std::fs::remove_file(path.with_extension("json.bak"));
        std::fs::write(&path, vec![b'x'; (MAX_CONFIG_BYTES + 1) as usize]).unwrap();
        assert_eq!(load_from(&path), AppConfig::default());
        assert!(!path.with_extension("json.bak").exists());

        let _ = std::fs::remove_dir_all(&dir);
    }
}

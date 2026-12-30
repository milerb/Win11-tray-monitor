//! Background telemetry worker: polls every sensor on its own thread, keeps a
//! rolling history per sensor and publishes snapshots over a crossbeam channel.

pub mod network;
pub mod pawnio_cpu;
pub mod pdh;

use crate::config::{
    disk_sensor_id, CPU_POWER, CPU_TEMP, CPU_USAGE, GPU_POWER, GPU_USAGE, MAX_TICK_MS,
    MEMORY_USAGE, MIN_TICK_MS, NET_ETH, NET_WIFI,
};
use crossbeam_channel::{bounded, unbounded, Receiver, RecvTimeoutError, Sender, TrySendError};
use egui::ViewportId;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Number of samples kept per sensor for line graphs (one per tick).
pub const HISTORY_LEN: usize = 60;

/// Delay between priming PDH counters and the first real sample.
const PDH_PRIME_DELAY: Duration = Duration::from_millis(200);

// ---------------------------------------------------------------------------
// Snapshot types
// ---------------------------------------------------------------------------

/// One sensor's value at a single tick.
#[derive(Debug, Clone)]
pub struct SensorReading {
    pub id: String,
    /// Primary numeric value (percent, °C, W, or bytes/s for network download).
    /// Disks use the percentage of total capacity that is in use.
    /// `None` when the sensor is unavailable ("N/A").
    pub value: Option<f32>,
    /// Secondary numeric value (network upload in bytes/s).
    pub secondary: Option<f32>,
    /// Formatted value text, e.g. `"24%"`, `"62°C"`, `"↓12.4 ↑1.8 MB/s"`,
    /// `"238 GB / 476 GB"` for a disk, or `"N/A"`.
    pub text: String,
    /// Rolling history of `value` (oldest first, at most [`HISTORY_LEN`]).
    pub history: Vec<f32>,
    /// Rolling history of `secondary` (network upload).
    pub history2: Vec<f32>,
}

impl SensorReading {
    /// A placeholder used before the first telemetry snapshot arrives.
    pub fn pending(id: &str) -> Self {
        Self {
            id: id.to_string(),
            value: None,
            secondary: None,
            text: "…".to_string(),
            history: Vec::new(),
            history2: Vec::new(),
        }
    }
}

/// Everything the UI needs for one tick.
#[derive(Debug, Clone, Default)]
pub struct TelemetrySnapshot {
    pub seq: u64,
    /// Readings keyed by sensor id.
    pub readings: BTreeMap<String, SensorReading>,
    /// Dynamically detected disks, e.g. `["disk:C", "disk:D"]`.
    pub disks: Vec<String>,
}

impl TelemetrySnapshot {
    /// Reading for `id`, or a pending placeholder when it is not available.
    pub fn reading(&self, id: &str) -> SensorReading {
        self.readings
            .get(id)
            .cloned()
            .unwrap_or_else(|| SensorReading::pending(id))
    }
}

/// Messages from the UI to the telemetry worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkerCommand {
    SetTick(u64),
    Shutdown,
}

// ---------------------------------------------------------------------------
// Worker handle
// ---------------------------------------------------------------------------

/// Owner-side handle for the telemetry worker thread.
pub struct WorkerHandle {
    cmd_tx: Sender<WorkerCommand>,
    join: Mutex<Option<std::thread::JoinHandle<()>>>,
    latest: Arc<Mutex<Option<TelemetrySnapshot>>>,
    /// Set on shutdown so the loop exits between samples as well as on the
    /// command channel, guaranteeing PawnIO handles are dropped promptly.
    shutdown_flag: Arc<AtomicBool>,
}

impl WorkerHandle {
    /// Ask the worker to switch to a new tick interval (clamped to 250..=5000 ms).
    pub fn set_tick(&self, tick_ms: u64) {
        let _ = self.cmd_tx.send(WorkerCommand::SetTick(
            tick_ms.clamp(MIN_TICK_MS, MAX_TICK_MS),
        ));
    }

    /// Most recent snapshot, shared with the overlay viewport (which may
    /// repaint while the main window is hidden and not running `update`).
    pub fn latest(&self) -> Arc<Mutex<Option<TelemetrySnapshot>>> {
        self.latest.clone()
    }

    /// Stop the worker thread and wait for it to finish. Idempotent.
    ///
    /// Joining guarantees the `Collector` (and every PawnIO driver handle it
    /// owns) has been dropped before this returns.
    pub fn shutdown(&self) {
        self.shutdown_flag.store(true, Ordering::SeqCst);
        let _ = self.cmd_tx.send(WorkerCommand::Shutdown);
        if let Ok(mut guard) = self.join.lock() {
            if let Some(handle) = guard.take() {
                let _ = handle.join();
            }
        }
    }
}

/// Spawn the telemetry worker.
///
/// Returns a handle for controlling the thread and the receiver end of the
/// snapshot channel. The worker also stores every snapshot in `latest` and
/// requests a repaint of the main window and the overlay viewport after each
/// tick.
pub fn spawn(
    initial_tick_ms: u64,
    ctx: egui::Context,
    overlay_id: ViewportId,
) -> (WorkerHandle, Receiver<TelemetrySnapshot>) {
    let (cmd_tx, cmd_rx) = unbounded::<WorkerCommand>();
    let (snapshot_tx, snapshot_rx) = bounded::<TelemetrySnapshot>(16);
    let latest: Arc<Mutex<Option<TelemetrySnapshot>>> = Arc::new(Mutex::new(None));

    let shutdown_flag = Arc::new(AtomicBool::new(false));
    let thread_shutdown = shutdown_flag.clone();
    let thread_latest = latest.clone();
    let thread_rx = snapshot_rx.clone();
    let join = std::thread::Builder::new()
        .name("win11tm-telemetry".to_string())
        .spawn(move || {
            let ch = WorkerChannels {
                cmd_rx: &cmd_rx,
                snapshot_tx: &snapshot_tx,
                snapshot_rx: &thread_rx,
                latest: &thread_latest,
                shutdown: &thread_shutdown,
            };
            worker_loop(initial_tick_ms, &ch, &ctx, overlay_id);
        })
        .ok();

    (
        WorkerHandle {
            cmd_tx,
            join: Mutex::new(join),
            latest,
            shutdown_flag,
        },
        snapshot_rx,
    )
}

struct WorkerChannels<'a> {
    cmd_rx: &'a Receiver<WorkerCommand>,
    snapshot_tx: &'a Sender<TelemetrySnapshot>,
    snapshot_rx: &'a Receiver<TelemetrySnapshot>,
    latest: &'a Arc<Mutex<Option<TelemetrySnapshot>>>,
    shutdown: &'a AtomicBool,
}

fn worker_loop(
    initial_tick_ms: u64,
    ch: &WorkerChannels<'_>,
    ctx: &egui::Context,
    overlay_id: ViewportId,
) {
    let mut tick_ms = initial_tick_ms.clamp(MIN_TICK_MS, MAX_TICK_MS);
    let mut collector = Collector::new();
    collector.prime();

    let mut seq: u64 = 0;
    while !ch.shutdown.load(Ordering::SeqCst) {
        let mut snapshot = collector.collect();
        seq = seq.wrapping_add(1);
        snapshot.seq = seq;

        // Publish: shared cell first (overlay reads it), then the channel.
        if let Ok(mut guard) = ch.latest.lock() {
            *guard = Some(snapshot.clone());
        }
        match ch.snapshot_tx.try_send(snapshot) {
            Ok(()) => {}
            Err(TrySendError::Full(snapshot)) => {
                // UI is behind: drop the oldest queued snapshot and deliver the newest.
                let _ = ch.snapshot_rx.try_recv();
                let _ = ch.snapshot_tx.try_send(snapshot);
            }
            Err(TrySendError::Disconnected(_)) => break,
        }

        ctx.request_repaint();
        ctx.request_repaint_of(overlay_id);

        // Sleep until the next tick, waking early on commands.
        let deadline = Instant::now() + Duration::from_millis(tick_ms);
        let remaining = deadline.saturating_duration_since(Instant::now());
        if !remaining.is_zero() {
            match ch.cmd_rx.recv_timeout(remaining) {
                Ok(WorkerCommand::SetTick(new_tick)) => {
                    // Sample immediately so the new interval takes effect at once.
                    tick_ms = new_tick.clamp(MIN_TICK_MS, MAX_TICK_MS);
                }
                Ok(WorkerCommand::Shutdown) | Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    }
    // Drop the Collector (and its PawnIO device handles) before the thread ends.
    drop(collector);
}

// ---------------------------------------------------------------------------
// Rolling history
// ---------------------------------------------------------------------------

#[derive(Debug, Default)]
struct SensorBuffer {
    history: VecDeque<f32>,
    history2: VecDeque<f32>,
}

impl SensorBuffer {
    fn push(&mut self, value: Option<f32>, secondary: Option<f32>) {
        push_sample(&mut self.history, value);
        push_sample(&mut self.history2, secondary);
    }
}

fn push_sample(buffer: &mut VecDeque<f32>, sample: Option<f32>) {
    if let Some(v) = sample {
        if buffer.len() >= HISTORY_LEN {
            buffer.pop_front();
        }
        buffer.push_back(v);
    }
}

// ---------------------------------------------------------------------------
// Collector
// ---------------------------------------------------------------------------

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Absolute path to `nvml.dll` inside Windows' System32 directory, obtained
/// from `GetSystemDirectoryW` rather than the environment.
#[cfg(windows)]
fn system_nvml_path() -> Option<std::path::PathBuf> {
    use windows::Win32::System::SystemInformation::GetSystemDirectoryW;

    let mut buf = vec![0u16; 260];
    let mut len = unsafe { GetSystemDirectoryW(Some(&mut buf)) } as usize;
    if len == 0 {
        return None;
    }
    if len >= buf.len() {
        buf.resize(len + 1, 0);
        len = unsafe { GetSystemDirectoryW(Some(&mut buf)) } as usize;
        if len == 0 || len >= buf.len() {
            return None;
        }
    }
    let dir = String::from_utf16_lossy(&buf[..len]);
    if dir.is_empty() {
        return None;
    }
    let mut path = std::path::PathBuf::from(dir);
    path.push("nvml.dll");
    Some(path)
}

#[cfg(not(windows))]
fn system_nvml_path() -> Option<std::path::PathBuf> {
    None
}

/// Used and total bytes for the volume mounted at `root`, from
/// `GetDiskFreeSpaceExW` (the same source as Explorer's drive capacity bars).
#[cfg(windows)]
fn disk_space(root: &str) -> Option<(u64, u64)> {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let root_w = wide(root);
    let mut total = 0u64;
    let mut free = 0u64;
    unsafe {
        GetDiskFreeSpaceExW(
            PCWSTR(root_w.as_ptr()),
            None,
            Some(&mut total),
            Some(&mut free),
        )
    }
    .ok()?;
    if total == 0 || free > total {
        return None;
    }
    Some((total - free, total))
}

#[cfg(not(windows))]
fn disk_space(_root: &str) -> Option<(u64, u64)> {
    None
}

/// Format a byte count in binary units (`1 KB = 1024 B`), matching how Windows
/// Explorer labels drive capacities.
fn format_space(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 || value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// `used / total` capacity text for a disk sensor, e.g. `238 GB / 476 GB`.
fn disk_usage_text(used: u64, total: u64) -> String {
    format!("{} / {}", format_space(used), format_space(total))
}

/// Percentage of total capacity in use, clamped to `0..=100`.
fn disk_used_percent(used: u64, total: u64) -> Option<f32> {
    if total == 0 {
        return None;
    }
    Some(((used as f64 / total as f64) * 100.0).clamp(0.0, 100.0) as f32)
}

/// Enumerate available local drives as `(letter, root_path)`, sorted by letter.
/// Fixed disks and removable drives with media are included; optical, network
/// and unmounted drives are skipped.
#[cfg(windows)]
pub fn enumerate_drives() -> Vec<(char, String)> {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDriveStringsW};
    use windows::Win32::System::WindowsProgramming::{DRIVE_FIXED, DRIVE_REMOVABLE};

    let needed = unsafe { GetLogicalDriveStringsW(None) };
    if needed == 0 {
        return Vec::new();
    }
    let mut buf = vec![0u16; needed as usize + 2];
    let written = unsafe { GetLogicalDriveStringsW(Some(&mut buf)) };
    if written == 0 {
        return Vec::new();
    }

    let mut out = Vec::new();
    let mut start = 0usize;
    for i in 0..buf.len() {
        if buf[i] == 0 {
            if i > start {
                if let Some(letter) = char::from_u32(buf[start] as u32) {
                    let root = String::from_utf16_lossy(&buf[start..i]);
                    let root_w = wide(&root);
                    let drive_type = unsafe { GetDriveTypeW(PCWSTR(root_w.as_ptr())) };
                    if (drive_type == DRIVE_FIXED || drive_type == DRIVE_REMOVABLE)
                        && letter.is_ascii_alphabetic()
                    {
                        out.push((letter.to_ascii_uppercase(), root));
                    }
                }
            }
            start = i + 1;
            if start >= written as usize {
                break;
            }
        }
    }
    out.sort_by_key(|(letter, _)| *letter);
    out.dedup_by_key(|(letter, _)| *letter);
    out
}

#[cfg(not(windows))]
pub fn enumerate_drives() -> Vec<(char, String)> {
    Vec::new()
}

struct Collector {
    system: sysinfo::System,
    /// Created lazily: sysinfo's Windows component provider uses WMI, so it is
    /// only touched when PDH thermal zones are unavailable.
    components: Option<sysinfo::Components>,
    components_failed: bool,
    nvml: Option<nvml_wrapper::Nvml>,
    nvml_checked: bool,
    query: Option<pdh::PdhQuery>,
    cpu_util: Option<pdh::PdhCounter>,
    cpu_temp: Option<pdh::PdhCounter>,
    cpu_power: Option<pdh::PdhCounter>,
    gpu_engine: Option<pdh::PdhCounter>,
    /// PawnIO MSR/SMN reader for CPU package temperature and power; `None`
    /// when the driver or a supported CPU module is unavailable.
    pawnio_cpu: Option<pawnio_cpu::CpuReader>,
    net: network::SpeedTracker,
    buffers: HashMap<String, SensorBuffer>,
}

impl Collector {
    fn new() -> Self {
        use sysinfo::{CpuRefreshKind, MemoryRefreshKind, RefreshKind, System};

        let system = System::new_with_specifics(
            RefreshKind::nothing()
                .with_cpu(CpuRefreshKind::nothing().with_cpu_usage())
                .with_memory(MemoryRefreshKind::nothing().with_ram()),
        );

        let query = pdh::PdhQuery::new();
        let (cpu_util, cpu_temp, cpu_power, gpu_engine) = match &query {
            Some(q) => (
                q.add_counter(pdh::PATH_CPU_UTILITY),
                q.add_counter(pdh::PATH_CPU_TEMP),
                q.add_counter(pdh::PATH_CPU_POWER),
                q.add_counter(pdh::PATH_GPU_ENGINE),
            ),
            None => (None, None, None, None),
        };

        // PawnIO gives direct package temperature and RAPL power when the
        // optional kernel driver is installed; otherwise PDH/sysinfo are used.
        let cpu_name = system
            .cpus()
            .first()
            .map(|cpu| cpu.brand().to_string())
            .unwrap_or_default();
        let pawnio_cpu = pawnio_cpu::CpuReader::open(&cpu_name);

        Self {
            system,
            components: None,
            components_failed: false,
            nvml: None,
            nvml_checked: false,
            query,
            cpu_util,
            cpu_temp,
            cpu_power,
            gpu_engine,
            pawnio_cpu,
            net: network::SpeedTracker::new(),
            buffers: HashMap::new(),
        }
    }

    /// Prime the counters: rate-based PDH counters and sysinfo's CPU usage
    /// need two samples separated by a short interval.
    fn prime(&mut self) {
        self.system.refresh_cpu_usage();
        self.system.refresh_memory();
        self.collect_pdh();
        if let Some(nvml) = self.nvml() {
            if let Ok(device) = nvml.device_by_index(0) {
                let _ = device.utilization_rates();
            }
        }
        std::thread::sleep(PDH_PRIME_DELAY);
    }

    fn nvml(&mut self) -> Option<&nvml_wrapper::Nvml> {
        if !self.nvml_checked {
            self.nvml_checked = true;
            // Load NVML only from the absolute System32 path; an unqualified
            // "nvml.dll" would search the application directory first.
            self.nvml = system_nvml_path().and_then(|path| {
                nvml_wrapper::Nvml::builder()
                    .lib_path(path.as_os_str())
                    .init()
                    .ok()
            });
        }
        self.nvml.as_ref()
    }

    fn nvml_device(&mut self) -> Option<nvml_wrapper::Device<'_>> {
        let nvml = self.nvml()?;
        nvml.device_by_index(0).ok()
    }

    fn collect_pdh(&self) {
        if let Some(query) = &self.query {
            query.collect();
        }
    }

    fn sysinfo_temperature(&mut self) -> Option<f32> {
        if self.components_failed {
            return None;
        }
        let components = self.components.get_or_insert_with(|| {
            let mut c = sysinfo::Components::new_with_refreshed_list();
            c.refresh(true);
            c
        });
        components.refresh(true);
        components
            .list()
            .iter()
            .filter_map(|c| c.temperature())
            .filter(|t| t.is_finite() && (0.0..=150.0).contains(t))
            .fold(None, |acc: Option<f32>, t| {
                Some(acc.map_or(t, |a| a.max(t)))
            })
    }

    fn record(
        &mut self,
        readings: &mut BTreeMap<String, SensorReading>,
        id: &str,
        value: Option<f32>,
        secondary: Option<f32>,
        text: String,
    ) {
        let buffer = self.buffers.entry(id.to_string()).or_default();
        buffer.push(value, secondary);
        readings.insert(
            id.to_string(),
            SensorReading {
                id: id.to_string(),
                value,
                secondary,
                text,
                history: buffer.history.iter().copied().collect(),
                history2: buffer.history2.iter().copied().collect(),
            },
        );
    }

    /// Sample every sensor once and return a complete snapshot.
    fn collect(&mut self) -> TelemetrySnapshot {
        // ---- sysinfo CPU + memory ----------------------------------------
        self.system.refresh_cpu_usage();
        self.system.refresh_memory();

        // ---- PDH sample ---------------------------------------------------
        let drives = enumerate_drives();
        self.collect_pdh();

        let mut readings: BTreeMap<String, SensorReading> = BTreeMap::new();

        // 1. CPU utilization: PDH % Processor Utility, sysinfo fallback.
        let cpu_pct = self
            .cpu_util
            .and_then(|c| c.value())
            .map(|v| v.clamp(0.0, 100.0) as f32)
            .unwrap_or_else(|| self.system.global_cpu_usage().clamp(0.0, 100.0));

        // 2 + 3. PawnIO package temperature / RAPL power when available.
        let pawnio = self
            .pawnio_cpu
            .as_mut()
            .map(|reader| reader.read())
            .unwrap_or_default();

        // 2. CPU temperature: PawnIO package sensor, PDH thermal zones,
        //    sysinfo components fallback.
        let mut cpu_temp = pawnio.temp_c.or_else(|| {
            self.cpu_temp
                .and_then(|c| pdh::aggregate_thermal_zones(&c.values()))
        });
        if cpu_temp.is_none() {
            cpu_temp = self.sysinfo_temperature();
        }

        // 3. CPU power: PawnIO RAPL package power, PDH Power Meter fallback
        //    (usually N/A without firmware support).
        let cpu_power = pawnio.power_w.or_else(|| {
            self.cpu_power
                .and_then(|c| pdh::aggregate_power_meter(&c.values()))
        });

        // 4. Memory utilization.
        let total_mem = self.system.total_memory();
        let used_mem = self.system.used_memory();
        let mem_pct = if total_mem > 0 {
            ((used_mem as f64 / total_mem as f64) * 100.0).clamp(0.0, 100.0) as f32
        } else {
            0.0
        };

        // 5. GPU utilization: PDH GPU Engine aggregation, NVML fallback.
        let gpu_usage = self
            .gpu_engine
            .and_then(|c| pdh::aggregate_gpu_engines(&c.values()))
            .or_else(|| {
                let device = self.nvml_device()?;
                let rates = device.utilization_rates().ok()?;
                Some(rates.gpu.min(100) as f32)
            });

        // 6. GPU power: NVML power_usage (milliwatts).
        let gpu_power = self.nvml_device().and_then(|device| {
            let mw = device.power_usage().ok()?;
            let watts = mw as f32 / 1000.0;
            (watts.is_finite() && watts > 0.0).then_some(watts.clamp(0.0, 2000.0))
        });

        self.record(
            &mut readings,
            CPU_USAGE,
            Some(cpu_pct),
            None,
            format!("{cpu_pct:.0}%"),
        );
        self.record(
            &mut readings,
            CPU_TEMP,
            cpu_temp,
            None,
            match cpu_temp {
                Some(t) => format!("{t:.0}°C"),
                None => "N/A".to_string(),
            },
        );
        self.record(
            &mut readings,
            CPU_POWER,
            cpu_power,
            None,
            match cpu_power {
                Some(w) => format!("{w:.0}W"),
                None => "N/A".to_string(),
            },
        );
        self.record(
            &mut readings,
            MEMORY_USAGE,
            Some(mem_pct),
            None,
            format!("{mem_pct:.0}%"),
        );
        self.record(
            &mut readings,
            GPU_USAGE,
            gpu_usage,
            None,
            match gpu_usage {
                Some(v) => format!("{v:.0}%"),
                None => "N/A".to_string(),
            },
        );
        self.record(
            &mut readings,
            GPU_POWER,
            gpu_power,
            None,
            match gpu_power {
                Some(w) => format!("{w:.0}W"),
                None => "N/A".to_string(),
            },
        );

        // 7. Per-disk used space / total capacity. The numeric value is the
        //    used percentage so bars, rings and graphs keep a 0-100 scale,
        //    while the text readout shows the used / total byte sizes.
        let mut disk_ids = Vec::with_capacity(drives.len());
        for (letter, root) in &drives {
            let id = disk_sensor_id(*letter);
            let usage = disk_space(root);
            let value = usage.and_then(|(used, total)| disk_used_percent(used, total));
            let text = match usage {
                Some((used, total)) => disk_usage_text(used, total),
                None => "N/A".to_string(),
            };
            self.record(&mut readings, &id, value, None, text);
            disk_ids.push(id);
        }

        // Drop history of disks that disappeared.
        let active_disks: BTreeSet<&String> = disk_ids.iter().collect();
        self.buffers.retain(|id, _| {
            !id.starts_with(crate::config::DISK_PREFIX) || active_disks.contains(id)
        });

        // 8 + 9. Ethernet / Wi-Fi throughput.
        let adapters = network::enumerate_adapters();
        let speeds = self.net.update(&adapters, Instant::now());

        for (id, speed) in [(NET_ETH, speeds.ethernet), (NET_WIFI, speeds.wifi)] {
            match speed {
                Some(s) => self.record(
                    &mut readings,
                    id,
                    Some(s.down_bps as f32),
                    Some(s.up_bps as f32),
                    network::format_network_speeds(s.down_bps, s.up_bps),
                ),
                None => self.record(&mut readings, id, None, None, "N/A".to_string()),
            }
        }

        TelemetrySnapshot {
            seq: 0,
            readings,
            disks: disk_ids,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_is_capped_at_history_len() {
        let mut buffer = SensorBuffer::default();
        for i in 0..(HISTORY_LEN + 25) {
            buffer.push(Some(i as f32), Some((i * 2) as f32));
        }
        assert_eq!(buffer.history.len(), HISTORY_LEN);
        assert_eq!(buffer.history2.len(), HISTORY_LEN);
        // Oldest samples were evicted; newest is last.
        assert_eq!(*buffer.history.front().unwrap(), 25.0);
        assert_eq!(*buffer.history.back().unwrap(), (HISTORY_LEN + 24) as f32);
        assert_eq!(
            *buffer.history2.back().unwrap(),
            ((HISTORY_LEN + 24) * 2) as f32
        );
    }

    #[test]
    fn missing_values_do_not_grow_history() {
        let mut buffer = SensorBuffer::default();
        buffer.push(Some(10.0), None);
        buffer.push(None, None);
        buffer.push(Some(20.0), Some(5.0));
        let h: Vec<f32> = buffer.history.iter().copied().collect();
        assert_eq!(h, vec![10.0, 20.0]);
        let h2: Vec<f32> = buffer.history2.iter().copied().collect();
        assert_eq!(h2, vec![5.0]);
    }

    #[test]
    fn disk_space_formatting_and_percent() {
        assert_eq!(format_space(0), "0 B");
        assert_eq!(format_space(512), "512 B");
        assert_eq!(format_space(1536), "1.5 KB");
        assert_eq!(format_space(100 * 1024 * 1024), "100 MB");
        assert_eq!(
            disk_usage_text(238 * 1024 * 1024 * 1024, 476 * 1024 * 1024 * 1024),
            "238 GB / 476 GB"
        );
        assert_eq!(
            disk_usage_text(2 * 1024 * 1024 * 1024 * 1024, 4 * 1024 * 1024 * 1024 * 1024),
            "2.0 TB / 4.0 TB"
        );
        assert_eq!(disk_used_percent(50, 200), Some(25.0));
        assert_eq!(disk_used_percent(10, 5), Some(100.0));
        assert_eq!(disk_used_percent(0, 0), None);
    }

    #[cfg(windows)]
    #[test]
    fn nvml_path_is_absolute_under_system_directory() {
        let path = system_nvml_path().expect("GetSystemDirectoryW should succeed on Windows");
        assert!(path.is_absolute());
        assert_eq!(path.file_name().and_then(|n| n.to_str()), Some("nvml.dll"));
    }

    #[test]
    fn pending_reading_is_na_like() {
        let snap = TelemetrySnapshot::default();
        let r = snap.reading(CPU_USAGE);
        assert_eq!(r.id, CPU_USAGE);
        assert_eq!(r.value, None);
        assert!(r.history.is_empty());
    }

    #[test]
    fn worker_publishes_snapshots_and_reacts_to_tick_changes() {
        let ctx = egui::Context::default();
        let (handle, rx) = spawn(250, ctx, ViewportId::from_hash_of("test-overlay"));

        // First snapshot (after PDH priming).
        let first = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("worker should publish a snapshot");
        assert!(first.seq >= 1);
        assert!(first.readings.contains_key(CPU_USAGE));

        // A second snapshot arrives on schedule.
        let second = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("worker should keep ticking");
        assert!(second.seq > first.seq);

        // Changing the tick interval wakes the worker immediately.
        handle.set_tick(250);
        let t0 = Instant::now();
        let _third = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("worker should publish after SetTick");
        assert!(t0.elapsed() < Duration::from_secs(2));

        // Latest snapshot is shared for the overlay.
        assert!(handle.latest().lock().unwrap().is_some());

        // Shutdown stops the thread promptly and sets the shutdown flag.
        let t0 = Instant::now();
        handle.shutdown();
        assert!(handle.shutdown_flag.load(Ordering::SeqCst));
        assert!(t0.elapsed() < Duration::from_secs(2));
        handle.shutdown(); // idempotent
    }

    #[cfg(windows)]
    #[test]
    fn collector_reads_core_sensors() {
        let mut collector = Collector::new();
        collector.prime();
        let snap = collector.collect();

        // CPU and memory must always produce finite values.
        let cpu = snap.readings.get(CPU_USAGE).unwrap();
        assert!(cpu.value.unwrap().is_finite());
        assert!(cpu.text.ends_with('%'));
        let mem = snap.readings.get(MEMORY_USAGE).unwrap();
        let mem_v = mem.value.unwrap();
        assert!((0.0..=100.0).contains(&mem_v));

        // The system drive is present and each disk reading is either a
        // used percentage with a "used / total" text readout or N/A.
        assert!(!snap.disks.is_empty());
        for id in &snap.disks {
            let r = snap.readings.get(id).unwrap();
            if let Some(v) = r.value {
                assert!((0.0..=100.0).contains(&v));
                assert!(r.text.contains(" / "), "{id}: {}", r.text);
            } else {
                assert_eq!(r.text, "N/A");
            }
        }

        // Every sensor type has a reading entry.
        for id in [CPU_TEMP, CPU_POWER, GPU_USAGE, GPU_POWER, NET_ETH, NET_WIFI] {
            let r = snap.readings.get(id).unwrap();
            assert!(
                r.value.is_some() == (r.text != "N/A"),
                "id={id} text={}",
                r.text
            );
        }

        // History grows with each tick and stays bounded.
        let second = collector.collect();
        let cpu_hist = &second.readings.get(CPU_USAGE).unwrap().history;
        assert_eq!(cpu_hist.len(), 2);
    }
}

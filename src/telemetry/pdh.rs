//! Safe wrappers around the Windows Performance Data Helper (PDH) API plus
//! pure aggregation helpers used by the telemetry collector.

use std::collections::HashMap;
use windows::core::PCWSTR;
use windows::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhGetFormattedCounterValue, PdhOpenQueryW, PDH_FMT_COUNTERVALUE, PDH_FMT_COUNTERVALUE_ITEM_W,
    PDH_FMT_DOUBLE, PDH_MORE_DATA,
};

// PDH counter paths (English names so they work on localized Windows).
pub const PATH_CPU_UTILITY: &str = r"\Processor Information(_Total)\% Processor Utility";
pub const PATH_CPU_TEMP: &str = r"\Thermal Zone Information(*)\Temperature";
pub const PATH_CPU_POWER: &str = r"\Power Meter(*)\Power";
pub const PATH_GPU_ENGINE: &str = r"\GPU Engine(*)\Utilization Percentage";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn cstatus_ok(status: u32) -> bool {
    // PDH_CSTATUS_VALID_DATA (0) or PDH_CSTATUS_NEW_DATA (1)
    status <= 1
}

/// An open PDH query. Closing is handled by `Drop`.
pub struct PdhQuery {
    handle: isize,
}

impl PdhQuery {
    /// Open a new query. Returns `None` when PDH is unavailable.
    pub fn new() -> Option<Self> {
        let mut handle: isize = 0;
        let status = unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut handle) };
        if status == 0 && handle != 0 {
            Some(Self { handle })
        } else {
            None
        }
    }

    /// Add a counter by its English path. Returns `None` if the counter does
    /// not exist on this machine.
    pub fn add_counter(&self, path: &str) -> Option<PdhCounter> {
        let path_w = wide(path);
        let mut counter: isize = 0;
        let status =
            unsafe { PdhAddEnglishCounterW(self.handle, PCWSTR(path_w.as_ptr()), 0, &mut counter) };
        if status == 0 && counter != 0 {
            Some(PdhCounter { handle: counter })
        } else {
            None
        }
    }

    /// Take a new sample for every counter in this query.
    pub fn collect(&self) -> bool {
        unsafe { PdhCollectQueryData(self.handle) == 0 }
    }
}

impl Drop for PdhQuery {
    fn drop(&mut self) {
        unsafe {
            let _ = PdhCloseQuery(self.handle);
        }
    }
}

/// A counter that belongs to a [`PdhQuery`].
#[derive(Debug, Clone, Copy)]
pub struct PdhCounter {
    handle: isize,
}

impl PdhCounter {
    /// Formatted single (`_Total` or single-instance) value.
    pub fn value(&self) -> Option<f64> {
        let mut value = PDH_FMT_COUNTERVALUE::default();
        let status =
            unsafe { PdhGetFormattedCounterValue(self.handle, PDH_FMT_DOUBLE, None, &mut value) };
        if status != 0 || !cstatus_ok(value.CStatus) {
            return None;
        }
        let v = unsafe { value.Anonymous.doubleValue };
        v.is_finite().then_some(v)
    }

    /// Formatted values for every instance matched by a wildcard counter.
    /// Returns `(instance_name, value)` pairs; invalid samples are skipped.
    pub fn values(&self) -> Vec<(String, f64)> {
        let mut buf_size: u32 = 0;
        let mut item_count: u32 = 0;

        // First call sizes the buffer.
        let mut status = unsafe {
            PdhGetFormattedCounterArrayW(
                self.handle,
                PDH_FMT_DOUBLE,
                &mut buf_size,
                &mut item_count,
                None,
            )
        };
        if status != PDH_MORE_DATA && status != 0 {
            return Vec::new();
        }
        if buf_size == 0 || item_count == 0 {
            return Vec::new();
        }

        // Bound the allocation and item count reported by the OS API before
        // constructing a slice from the raw buffer.
        const MAX_ARRAY_BYTES: u32 = 16 * 1024 * 1024;
        let item_size = std::mem::size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>() as u32;
        if buf_size > MAX_ARRAY_BYTES || item_count > MAX_ARRAY_BYTES / item_size {
            return Vec::new();
        }

        // Retry a few times: instance counts can change between the sizing
        // call and the data call, in which case PDH asks for a larger buffer.
        for _ in 0..4 {
            // u64 elements keep the buffer 8-byte aligned for the item struct.
            let words = (buf_size as usize)
                .div_ceil(std::mem::size_of::<u64>())
                .max(1);
            let mut buf: Vec<u64> = vec![0; words];
            let mut size = (buf.len() * std::mem::size_of::<u64>()) as u32;
            let mut count = item_count;
            status = unsafe {
                PdhGetFormattedCounterArrayW(
                    self.handle,
                    PDH_FMT_DOUBLE,
                    &mut size,
                    &mut count,
                    Some(buf.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>()),
                )
            };
            if status == PDH_MORE_DATA {
                if size > MAX_ARRAY_BYTES || count > MAX_ARRAY_BYTES / item_size {
                    return Vec::new();
                }
                buf_size = size;
                item_count = count;
                continue;
            }
            if status != 0 {
                return Vec::new();
            }

            let allocated = buf.len() * std::mem::size_of::<u64>();
            if (size as usize) > allocated || (count as usize) > (allocated / item_size as usize) {
                return Vec::new();
            }
            let items = unsafe {
                std::slice::from_raw_parts(
                    buf.as_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>(),
                    count as usize,
                )
            };
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                if item.szName.0.is_null() || !cstatus_ok(item.FmtValue.CStatus) {
                    continue;
                }
                let v = unsafe { item.FmtValue.Anonymous.doubleValue };
                if !v.is_finite() {
                    continue;
                }
                let name = unsafe { item.szName.to_string() }.unwrap_or_default();
                out.push((name, v));
            }
            return out;
        }
        Vec::new()
    }
}

// ---------------------------------------------------------------------------
// Pure aggregation helpers
// ---------------------------------------------------------------------------

/// Thermal Zone Information reports temperature in tenths of Kelvin.
pub fn kelvin_tenths_to_celsius(raw: f64) -> f64 {
    raw / 10.0 - 273.15
}

/// Highest plausible CPU temperature from all thermal zones.
/// Values outside 0..=150 °C are treated as sensor noise / unpopulated zones.
pub fn aggregate_thermal_zones(items: &[(String, f64)]) -> Option<f32> {
    let mut best: Option<f32> = None;
    for (_, raw) in items {
        if !raw.is_finite() || *raw <= 0.0 {
            continue;
        }
        let c = kelvin_tenths_to_celsius(*raw) as f32;
        if c.is_finite() && (0.0..=150.0).contains(&c) {
            best = Some(best.map_or(c, |b: f32| b.max(c)));
        }
    }
    best
}

/// Key identifying a single GPU engine across processes.
///
/// Instance names look like
/// `pid_1234_luid_0x00000000_0x0000ABCD_phys_0_eng_0_engtype_3D`. Dropping the
/// leading `pid_<digits>_` leaves the adapter + engine identity, so values from
/// several processes using the same engine are summed (as Task Manager does).
pub fn gpu_engine_key(instance: &str) -> String {
    if let Some(rest) = instance.strip_prefix("pid_") {
        if let Some(idx) = rest.find('_') {
            let (pid, tail) = rest.split_at(idx);
            if !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit()) {
                return tail.trim_start_matches('_').to_ascii_lowercase();
            }
        }
    }
    instance.to_ascii_lowercase()
}

/// GPU utilization matching Task Manager: sum each engine's processes, then
/// report the busiest engine (clamped to 0..=100).
pub fn aggregate_gpu_engines(items: &[(String, f64)]) -> Option<f32> {
    if items.is_empty() {
        return None;
    }
    let mut per_engine: HashMap<String, f64> = HashMap::new();
    for (name, value) in items {
        if !value.is_finite() {
            continue;
        }
        *per_engine.entry(gpu_engine_key(name)).or_insert(0.0) += value.max(0.0);
    }
    let busiest = per_engine.values().copied().fold(f64::MIN, f64::max);
    if !busiest.is_finite() {
        return None;
    }
    Some(busiest.clamp(0.0, 100.0) as f32)
}

/// Convert a raw `\Power Meter(*)\Power` reading to Watts.
///
/// The counter is documented in milliwatts, but some firmware exposes whole
/// Watts. Values above 1000 are treated as milliwatts.
pub fn power_meter_to_watts(raw: f64) -> f64 {
    if raw > 1000.0 {
        raw / 1000.0
    } else {
        raw
    }
}

/// CPU power in Watts from Power Meter instances. Prefers an explicitly named
/// processor package instance, then `_Total`, then the sum of all instances.
/// Returns `None` when firmware reports no usable value (common on AC power).
pub fn aggregate_power_meter(items: &[(String, f64)]) -> Option<f32> {
    let usable: Vec<&(String, f64)> = items
        .iter()
        .filter(|(_, v)| v.is_finite() && *v > 0.0)
        .collect();
    if usable.is_empty() {
        return None;
    }

    let is_package = |name: &str| {
        let n = name.to_ascii_lowercase();
        n.contains("processor") || n.contains("package") || n.contains("cpu")
    };
    let is_total = |name: &str| name.eq_ignore_ascii_case("_total");

    let raw = if let Some((_, v)) = usable.iter().find(|(n, _)| is_package(n)) {
        *v
    } else if let Some((_, v)) = usable.iter().find(|(n, _)| is_total(n)) {
        *v
    } else {
        usable.iter().map(|(_, v)| *v).sum()
    };

    let watts = power_meter_to_watts(raw) as f32;
    if watts.is_finite() && watts > 0.0 {
        Some(watts.clamp(0.0, 1000.0))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(pairs: &[(&str, f64)]) -> Vec<(String, f64)> {
        pairs.iter().map(|(n, v)| (n.to_string(), *v)).collect()
    }

    #[test]
    fn kelvin_conversion() {
        // 300.0 K = 26.85 °C, 335.15 K = 62 °C
        assert!((kelvin_tenths_to_celsius(3000.0) - 26.85).abs() < 1e-6);
        assert!((kelvin_tenths_to_celsius(3351.5) - 62.0).abs() < 1e-3);
    }

    #[test]
    fn thermal_zone_aggregation() {
        let zones = items(&[
            ("\\_TZ.TZ00", 3000.0),
            ("\\_TZ.TZ01", 3351.5),
            ("\\_TZ.TZ02", 0.0),      // unpopulated
            ("\\_TZ.TZ03", 999999.0), // bogus (way above 150 °C)
            ("\\_TZ.TZ04", 2600.0),   // ~ -13 °C, discarded
        ]);
        let t = aggregate_thermal_zones(&zones).unwrap();
        assert!((t - 62.0).abs() < 0.05);
        assert_eq!(aggregate_thermal_zones(&[]), None);
        assert_eq!(aggregate_thermal_zones(&items(&[("z", 0.0)])), None);
    }

    #[test]
    fn gpu_engine_key_strips_pid() {
        assert_eq!(
            gpu_engine_key("pid_4242_luid_0x00000000_0x00012345_phys_0_eng_0_engtype_3D"),
            "luid_0x00000000_0x00012345_phys_0_eng_0_engtype_3d"
        );
        assert_eq!(gpu_engine_key("weird_instance"), "weird_instance");
        assert_eq!(gpu_engine_key("pid_abc_luid_x"), "pid_abc_luid_x");
    }

    #[test]
    fn gpu_engine_aggregation_sums_processes_then_takes_busiest() {
        let samples = items(&[
            // 3D engine used by two processes: 20 + 25 = 45
            ("pid_100_luid_1_phys_0_eng_0_engtype_3D", 20.0),
            ("pid_200_luid_1_phys_0_eng_0_engtype_3D", 25.0),
            // Copy engine: 10 + 5 = 15
            ("pid_100_luid_1_phys_0_eng_1_engtype_Copy", 10.0),
            ("pid_300_luid_1_phys_0_eng_1_engtype_Copy", 5.0),
            // Video decode on a second adapter: 70 (busiest)
            ("pid_100_luid_2_phys_0_eng_0_engtype_VideoDecode", 30.0),
            ("pid_200_luid_2_phys_0_eng_0_engtype_VideoDecode", 40.0),
            // Invalid sample ignored
            ("pid_100_luid_2_phys_0_eng_1_engtype_3D", f64::NAN),
        ]);
        let gpu = aggregate_gpu_engines(&samples).unwrap();
        assert!((gpu - 70.0).abs() < 1e-3);
    }

    #[test]
    fn gpu_engine_clamps_to_100() {
        let samples = items(&[
            ("pid_1_luid_1_phys_0_eng_0_engtype_3D", 80.0),
            ("pid_2_luid_1_phys_0_eng_0_engtype_3D", 50.0),
        ]);
        assert_eq!(aggregate_gpu_engines(&samples), Some(100.0));
        assert_eq!(aggregate_gpu_engines(&[]), None);
    }

    #[test]
    fn power_meter_units_and_selection() {
        // Milliwatts -> Watts
        assert!((power_meter_to_watts(45_000.0) - 45.0).abs() < 1e-9);
        // Already Watts
        assert!((power_meter_to_watts(45.0) - 45.0).abs() < 1e-9);

        // Prefer explicit package instance over total.
        let pkg = aggregate_power_meter(&items(&[
            ("_Total", 90_000.0),
            ("CPU Package", 42_500.0),
            ("Power Meter (0)", 90_000.0),
        ]))
        .unwrap();
        assert!((pkg - 42.5).abs() < 0.01);

        // Fall back to _Total.
        let total =
            aggregate_power_meter(&items(&[("_Total", 65.0), ("Power Meter (0)", 65.0)])).unwrap();
        assert!((total - 65.0).abs() < 0.01);

        // Fall back to summing instances when no _Total exists.
        let sum = aggregate_power_meter(&items(&[
            ("Power Meter (0)", 12.0),
            ("Power Meter (1)", 8.0),
        ]))
        .unwrap();
        assert!((sum - 20.0).abs() < 0.01);

        // Zero readings (AC power / unsupported) -> N/A.
        assert_eq!(
            aggregate_power_meter(&items(&[("Power Meter (0)", 0.0)])),
            None
        );
        assert_eq!(aggregate_power_meter(&[]), None);
    }
}

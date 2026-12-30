//! Optional high-fidelity CPU temperature and package power from the PawnIO
//! kernel driver via the `pawnio-rs` crate.
//!
//! PawnIO is not required: when the driver is not installed, the CPU vendor is
//! unsupported, or a module fails to load, [`CpuReader::open`] returns `None`
//! and the collector keeps using its PDH / sysinfo fallbacks.
//!
//! The module binaries come from the official `PawnIO.Modules` release
//! (LGPL-2.1, see `redist/COPYING.PawnIO.Modules.txt`) and are embedded
//! in the executable so a driver-only install works without loose files.

/// `IntelMSR.bin` from PawnIO.Modules 0.2.12 (supplied in `redist/`).
const INTEL_MSR_MODULE: &[u8] = include_bytes!("../../redist/IntelMSR.bin");
const INTEL_MSR_SHA256: &str = "30a5a302283de1e080dfee99e686eca91d7e53e911095cb91a320fb961f1ce12";

/// `AMDFamily17.bin` from PawnIO.Modules 0.2.12 (supplied in `redist/`).
const AMD_MODULE: &[u8] = include_bytes!("../../redist/AMDFamily17.bin");
const AMD_MODULE_SHA256: &str = "dae74615761b78bdf064dfb3e136252ddcc6fc727d88f14738d0e5800d427a91";

/// Plausible CPU temperature window in degrees Celsius.
const TEMP_RANGE_C: std::ops::RangeInclusive<f64> = 0.0..=150.0;
/// Plausible CPU package power window in Watts.
const POWER_RANGE_W: std::ops::RangeInclusive<f64> = 0.0..=1000.0;

/// CPU temperature and package power read directly from MSRs / SMN.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CpuReadings {
    /// Package (or hottest core) temperature in °C.
    pub temp_c: Option<f32>,
    /// Processor package power in Watts.
    pub power_w: Option<f32>,
}

/// Converts a raw [`pawnio::CpuTelemetry`] reading into validated UI readings.
///
/// Prefers the package temperature and falls back to the hottest core when the
/// package sensor is not exposed (some AMD parts only report per-CCD values).
pub fn sanitize_telemetry(
    package_temp_c: Option<f64>,
    max_core_temp_c: Option<f64>,
    package_power_w: Option<f64>,
) -> CpuReadings {
    let temp = package_temp_c
        .into_iter()
        .chain(max_core_temp_c)
        .find(|t| t.is_finite() && TEMP_RANGE_C.contains(t))
        .map(|t| t as f32);
    let power = package_power_w
        .filter(|w| w.is_finite() && POWER_RANGE_W.contains(w))
        .map(|w| w as f32);
    CpuReadings {
        temp_c: temp,
        power_w: power,
    }
}

enum Backend {
    Intel(pawnio::IntelMsrReader),
    Amd(pawnio::AmdSmnReader),
}

/// Stateful PawnIO-backed reader for CPU temperature and package power.
pub struct CpuReader {
    backend: Backend,
    cpu_name: String,
}

impl CpuReader {
    /// Opens the PawnIO device and loads the CPU-specific telemetry module.
    ///
    /// Returns `None` when PawnIO is unavailable, the CPU vendor is unsupported
    /// (anything other than Intel or AMD), or the module cannot be loaded.
    pub fn open(cpu_name: &str) -> Option<Self> {
        let backend = match pawnio::detect_cpu_vendor() {
            pawnio::CpuVendor::Intel => Backend::Intel(
                pawnio::IntelMsrReader::from_bytes_verified(INTEL_MSR_MODULE, INTEL_MSR_SHA256)
                    .ok()?,
            ),
            pawnio::CpuVendor::Amd => Backend::Amd(
                pawnio::AmdSmnReader::from_bytes_verified(AMD_MODULE, AMD_MODULE_SHA256).ok()?,
            ),
            pawnio::CpuVendor::Other => return None,
        };
        Some(Self {
            backend,
            cpu_name: cpu_name.to_string(),
        })
    }

    /// Reads current CPU temperature and package power. Errors yield `None`
    /// fields so the collector falls back to its other sources.
    pub fn read(&mut self) -> CpuReadings {
        let telemetry = match &mut self.backend {
            Backend::Intel(reader) => reader.read(),
            Backend::Amd(reader) => reader.read(&self.cpu_name),
        };
        match telemetry {
            Ok(t) => sanitize_telemetry(t.package_temp_c, t.max_core_temp_c, t.package_power_w),
            Err(_) => CpuReadings::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_plausible_values_and_rejects_noise() {
        let r = sanitize_telemetry(Some(62.5), Some(70.0), Some(48.25));
        assert_eq!(r.temp_c, Some(62.5));
        assert_eq!(r.power_w, Some(48.25));
        assert_ne!(r, CpuReadings::default());

        // Package sensor missing: fall back to the hottest core.
        let r = sanitize_telemetry(None, Some(71.0), None);
        assert_eq!(r.temp_c, Some(71.0));
        assert_eq!(r.power_w, None);

        // Out-of-range and non-finite values are dropped.
        let r = sanitize_telemetry(Some(-5.0), Some(f64::NAN), Some(f64::INFINITY));
        assert_eq!(r, CpuReadings::default());

        let r = sanitize_telemetry(Some(999.0), Some(200.0), Some(5000.0));
        assert_eq!(r, CpuReadings::default());
    }

    #[cfg(windows)]
    #[test]
    fn reads_cpu_telemetry_when_pawnio_is_available() {
        // The driver device requires an elevated process; skip the live check
        // when PawnIO is not installed or the test runner is not elevated.
        if !pawnio::is_device_available() {
            return;
        }
        let mut system = sysinfo::System::new();
        system.refresh_cpu_list(sysinfo::CpuRefreshKind::nothing());
        let cpu_name = system
            .cpus()
            .first()
            .map(|cpu| cpu.brand().to_string())
            .unwrap_or_default();

        let Some(mut reader) = CpuReader::open(&cpu_name) else {
            return;
        };
        // RAPL power needs >= 50 ms between energy samples.
        std::thread::sleep(std::time::Duration::from_millis(60));
        let readings = reader.read();
        assert_ne!(
            readings,
            CpuReadings::default(),
            "PawnIO opened but returned no CPU temperature or power"
        );
        if let Some(t) = readings.temp_c {
            assert!(TEMP_RANGE_C.contains(&(t as f64)), "temp={t}");
        }
        if let Some(w) = readings.power_w {
            assert!(POWER_RANGE_W.contains(&(w as f64)), "power={w}");
        }
    }
}

//! Ethernet / Wi-Fi adapter discovery, throughput calculation and decimal
//! (SI) speed formatting.

use std::collections::HashMap;
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NetKind {
    Ethernet,
    Wifi,
}

/// Raw adapter snapshot taken from `GetIfTable2`.
#[derive(Debug, Clone)]
pub struct AdapterInfo {
    pub luid: u64,
    pub name: String,
    pub description: String,
    pub if_type: u32,
    pub is_up: bool,
    pub hardware: bool,
    pub in_octets: u64,
    pub out_octets: u64,
}

/// Download / upload throughput in bytes per second.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NetSpeed {
    pub down_bps: f64,
    pub up_bps: f64,
}

/// Aggregated throughput per adapter class for one tick. `None` means no
/// matching adapter exists on this machine.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NetworkSpeeds {
    pub ethernet: Option<NetSpeed>,
    pub wifi: Option<NetSpeed>,
}

// `IF_TYPE_*` values from ipifcons.h (the windows crate exposes them, but
// keeping them local lets classification be unit-tested on any platform).
pub const IF_TYPE_ETHERNET_CSMACD: u32 = 6;
pub const IF_TYPE_IEEE80211: u32 = 71;

/// Name fragments that identify software / virtual adapters which should not
/// be counted as physical Ethernet or Wi-Fi links.
const VIRTUAL_NAME_HINTS: &[&str] = &[
    "hyper-v",
    "virtual",
    "vmware",
    "vmnet",
    "virtualbox",
    "vbox",
    "loopback",
    "tap-windows",
    "tap adapter",
    "tun ",
    "wintun",
    "wireguard",
    "openvpn",
    "vpn",
    "wan miniport",
    "bluetooth",
    "pseudo",
    "npcap",
    "kernel debug",
    "teredo",
    "isatap",
    "6to4",
    "wi-fi direct",
    "wifi direct",
    "vethernet",
    "docker",
    "tailscale",
    "zerotier",
    "hamachi",
    "radmin",
    "softether",
    "sangfor",
    "anyconnect",
    "juniper",
    "fortinet",
    "sstp",
    "l2tp",
    "pptp",
    "pppoe",
    "ras async",
    "ndis",
    "kernel debugger",
    "host-only",
    "bridge",
];

/// Returns `true` when the name looks like a software/virtual adapter.
pub fn is_virtual_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    VIRTUAL_NAME_HINTS.iter().any(|hint| lower.contains(hint))
}

/// Decide whether an adapter counts as wired Ethernet or Wi-Fi.
///
/// Only operational, hardware-backed interfaces with a physical media type
/// qualify; virtual adapters (Hyper-V, VPNs, loopback, Wi-Fi Direct, ...) are
/// ignored.
pub fn classify_adapter(
    if_type: u32,
    is_up: bool,
    hardware: bool,
    alias: &str,
    description: &str,
) -> Option<NetKind> {
    if !is_up || !hardware {
        return None;
    }
    if is_virtual_name(alias) || is_virtual_name(description) {
        return None;
    }
    match if_type {
        IF_TYPE_ETHERNET_CSMACD => Some(NetKind::Ethernet),
        IF_TYPE_IEEE80211 => Some(NetKind::Wifi),
        _ => None,
    }
}

#[cfg(windows)]
fn wide_to_string(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

/// Enumerate every network interface currently known to Windows.
#[cfg(windows)]
pub fn enumerate_adapters() -> Vec<AdapterInfo> {
    use std::ffi::c_void;
    use windows::Win32::NetworkManagement::IpHelper::{
        FreeMibTable, GetIfTable2, MIB_IF_ROW2, MIB_IF_TABLE2,
    };
    use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;

    let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    let rc = unsafe { GetIfTable2(&mut table) };
    if rc.0 != 0 || table.is_null() {
        return Vec::new();
    }

    let mut out = Vec::new();
    unsafe {
        let count = (*table).NumEntries as usize;
        let rows = std::ptr::addr_of!((*table).Table).cast::<MIB_IF_ROW2>();
        for i in 0..count {
            let row = &*rows.add(i);
            out.push(AdapterInfo {
                luid: row.InterfaceLuid.Value,
                name: wide_to_string(&row.Alias),
                description: wide_to_string(&row.Description),
                if_type: row.Type,
                is_up: row.OperStatus == IfOperStatusUp,
                hardware: (row.InterfaceAndOperStatusFlags._bitfield & 1) != 0,
                in_octets: row.InOctets,
                out_octets: row.OutOctets,
            });
        }
        FreeMibTable(table.cast::<c_void>());
    }
    out
}

#[cfg(not(windows))]
pub fn enumerate_adapters() -> Vec<AdapterInfo> {
    Vec::new()
}

/// Converts cumulative adapter byte counters into per-second throughput.
#[derive(Debug, Default)]
pub struct SpeedTracker {
    /// luid -> (in_octets, out_octets, timestamp)
    previous: HashMap<u64, (u64, u64, Instant)>,
}

impl SpeedTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed a fresh adapter snapshot and get per-class throughput.
    /// The first sample for an adapter reports 0 B/s (no delta yet).
    pub fn update(&mut self, adapters: &[AdapterInfo], now: Instant) -> NetworkSpeeds {
        let mut eth: Option<NetSpeed> = None;
        let mut wifi: Option<NetSpeed> = None;
        let mut seen: Vec<u64> = Vec::new();

        for adapter in adapters {
            let Some(kind) = classify_adapter(
                adapter.if_type,
                adapter.is_up,
                adapter.hardware,
                &adapter.name,
                &adapter.description,
            ) else {
                continue;
            };
            seen.push(adapter.luid);

            let speed = match self.previous.get(&adapter.luid) {
                Some(&(prev_in, prev_out, prev_time)) => {
                    let dt = now.saturating_duration_since(prev_time).as_secs_f64();
                    if dt > 0.0005 {
                        let down = adapter.in_octets.saturating_sub(prev_in) as f64 / dt;
                        let up = adapter.out_octets.saturating_sub(prev_out) as f64 / dt;
                        NetSpeed {
                            down_bps: down,
                            up_bps: up,
                        }
                    } else {
                        NetSpeed::default()
                    }
                }
                None => NetSpeed::default(),
            };
            self.previous
                .insert(adapter.luid, (adapter.in_octets, adapter.out_octets, now));

            let bucket = match kind {
                NetKind::Ethernet => &mut eth,
                NetKind::Wifi => &mut wifi,
            };
            let total = bucket.get_or_insert_with(NetSpeed::default);
            total.down_bps += speed.down_bps;
            total.up_bps += speed.up_bps;
        }

        // Drop state for adapters that vanished so a re-plug starts cleanly.
        self.previous.retain(|luid, _| seen.contains(luid));

        NetworkSpeeds {
            ethernet: eth,
            wifi,
        }
    }
}

// ---------------------------------------------------------------------------
// Formatting
// ---------------------------------------------------------------------------

const SI_UNITS: [&str; 5] = ["B/s", "KB/s", "MB/s", "GB/s", "TB/s"];

/// Split a byte-per-second rate into a mantissa and decimal SI unit
/// (1 KB/s = 1,000 B/s).
pub fn split_si(bytes_per_sec: f64) -> (f64, &'static str) {
    let mut value = if bytes_per_sec.is_finite() {
        bytes_per_sec.max(0.0)
    } else {
        0.0
    };
    let mut index = 0;
    while value >= 999.5 && index < SI_UNITS.len() - 1 {
        value /= 1000.0;
        index += 1;
    }
    (value, SI_UNITS[index])
}

fn format_mantissa(value: f64, unit: &str) -> String {
    if unit == "B/s" {
        format!("{value:.0}")
    } else if value < 99.95 {
        format!("{value:.1}")
    } else {
        format!("{value:.0}")
    }
}

/// Format a single rate, e.g. `850 B/s`, `2.1 KB/s`, `12.4 MB/s`.
pub fn format_rate(bytes_per_sec: f64) -> String {
    let (value, unit) = split_si(bytes_per_sec);
    format!("{} {unit}", format_mantissa(value, unit))
}

/// Format download and upload rates together, e.g. `↓12.4 ↑1.8 MB/s` when
/// both share a unit, or `↓850 B/s ↑2.1 KB/s` when they differ.
pub fn format_network_speeds(down_bps: f64, up_bps: f64) -> String {
    let (down_val, down_unit) = split_si(down_bps);
    let (up_val, up_unit) = split_si(up_bps);
    if down_unit == up_unit {
        format!(
            "↓{} ↑{} {down_unit}",
            format_mantissa(down_val, down_unit),
            format_mantissa(up_val, up_unit)
        )
    } else {
        format!("↓{} ↑{}", format_rate(down_bps), format_rate(up_bps))
    }
}

/// Short unit suffix used in space-constrained graph tiles.
fn compact_unit(unit: &str) -> &'static str {
    match unit {
        "B/s" => "B",
        "KB/s" => "K",
        "MB/s" => "M",
        "GB/s" => "G",
        _ => "T",
    }
}

/// Compact form of a single rate, e.g. `12.4M` or `850B`.
pub fn format_rate_compact(bytes_per_sec: f64) -> String {
    let (value, unit) = split_si(bytes_per_sec);
    format!("{}{}", format_mantissa(value, unit), compact_unit(unit))
}

/// Compact form of both rates, e.g. `↓12.4M ↑1.8M`.
pub fn format_network_speeds_compact(down_bps: f64, up_bps: f64) -> String {
    format!(
        "↓{} ↑{}",
        format_rate_compact(down_bps),
        format_rate_compact(up_bps)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn adapter(
        luid: u64,
        if_type: u32,
        name: &str,
        desc: &str,
        in_o: u64,
        out_o: u64,
    ) -> AdapterInfo {
        AdapterInfo {
            luid,
            name: name.to_string(),
            description: desc.to_string(),
            if_type,
            is_up: true,
            hardware: true,
            in_octets: in_o,
            out_octets: out_o,
        }
    }

    #[test]
    fn si_units_are_decimal() {
        assert_eq!(format_rate(0.0), "0 B/s");
        assert_eq!(format_rate(850.0), "850 B/s");
        assert_eq!(format_rate(999.0), "999 B/s");
        assert_eq!(format_rate(1000.0), "1.0 KB/s");
        assert_eq!(format_rate(2100.0), "2.1 KB/s");
        assert_eq!(format_rate(12_400_000.0), "12.4 MB/s");
        assert_eq!(format_rate(150_000_000.0), "150 MB/s");
        assert_eq!(format_rate(2_500_000_000.0), "2.5 GB/s");
        assert_eq!(format_rate(999_600.0), "1.0 MB/s");
    }

    #[test]
    fn combined_speed_formatting() {
        assert_eq!(
            format_network_speeds(12_400_000.0, 1_800_000.0),
            "↓12.4 ↑1.8 MB/s"
        );
        assert_eq!(format_network_speeds(850.0, 2100.0), "↓850 B/s ↑2.1 KB/s");
        // Same unit on both sides: the unit is printed once.
        assert_eq!(
            format_network_speeds(125_000_000.0, 3_200_000.0),
            "↓125 ↑3.2 MB/s"
        );
        // Different units: each side carries its own unit.
        assert_eq!(
            format_network_speeds(150_000_000.0, 950.0),
            "↓150 MB/s ↑950 B/s"
        );
        assert_eq!(format_network_speeds(0.0, 0.0), "↓0 ↑0 B/s");

        // Compact graph-tile variants.
        assert_eq!(
            format_network_speeds_compact(12_400_000.0, 1_800_000.0),
            "↓12.4M ↑1.8M"
        );
        assert_eq!(format_network_speeds_compact(850.0, 2100.0), "↓850B ↑2.1K");
        assert_eq!(format_rate_compact(2_500_000_000.0), "2.5G");
    }

    #[test]
    fn adapter_classification() {
        // Real wired + wireless NICs
        assert_eq!(
            classify_adapter(
                6,
                true,
                true,
                "Ethernet",
                "Realtek PCIe GbE Family Controller"
            ),
            Some(NetKind::Ethernet)
        );
        assert_eq!(
            classify_adapter(71, true, true, "Wi-Fi", "Intel(R) Wi-Fi 6 AX201 160MHz"),
            Some(NetKind::Wifi)
        );

        // Down or non-hardware interfaces are ignored.
        assert_eq!(
            classify_adapter(6, false, true, "Ethernet", "Intel I225-V"),
            None
        );
        assert_eq!(
            classify_adapter(6, true, false, "Ethernet", "Intel I225-V"),
            None
        );

        // Loopback and other if_types are ignored.
        assert_eq!(
            classify_adapter(24, true, true, "Loopback", "Loopback"),
            None
        );

        // Virtual adapters are ignored even when reported as hardware Ethernet.
        assert_eq!(
            classify_adapter(
                6,
                true,
                true,
                "vEthernet (Default Switch)",
                "Hyper-V Virtual Ethernet Adapter"
            ),
            None
        );
        assert_eq!(
            classify_adapter(6, true, true, "Ethernet 2", "TAP-Windows Adapter V9"),
            None
        );
        assert_eq!(
            classify_adapter(
                71,
                true,
                true,
                "Local Area Connection* 2",
                "Microsoft Wi-Fi Direct Virtual Adapter"
            ),
            None
        );
        assert_eq!(
            classify_adapter(
                6,
                true,
                true,
                "Ethernet 3",
                "VMware Virtual Ethernet Adapter for VMnet8"
            ),
            None
        );
        assert_eq!(
            classify_adapter(
                6,
                true,
                true,
                "Bluetooth Network Connection",
                "Bluetooth Device (Personal Area Network)"
            ),
            None
        );
        // A USB Wi-Fi dongle with "802.11ac" in its name stays Wi-Fi.
        assert_eq!(
            classify_adapter(
                71,
                true,
                true,
                "Wi-Fi 2",
                "Realtek 8812AU Wireless LAN 802.11ac USB NIC"
            ),
            Some(NetKind::Wifi)
        );
    }

    #[test]
    fn speed_tracker_computes_deltas_per_kind() {
        let t0 = Instant::now();
        let mut tracker = SpeedTracker::new();
        let mut adapters = vec![
            adapter(1, 6, "Ethernet", "Intel Ethernet", 1_000, 500),
            adapter(2, 71, "Wi-Fi", "Intel Wi-Fi 6", 10_000, 2_000),
            adapter(
                3,
                6,
                "vEthernet (WSL)",
                "Hyper-V Virtual Ethernet Adapter",
                9_999_999,
                9_999_999,
            ),
        ];

        // First sample only primes the counters.
        let first = tracker.update(&adapters, t0);
        assert_eq!(first.ethernet, Some(NetSpeed::default()));
        assert_eq!(first.wifi, Some(NetSpeed::default()));

        // After one second: Ethernet +1000 in / +200 out, Wi-Fi +5000 in / +1000 out.
        adapters[0].in_octets += 1_000;
        adapters[0].out_octets += 200;
        adapters[1].in_octets += 5_000;
        adapters[1].out_octets += 1_000;
        adapters[2].in_octets += 500_000; // virtual adapter must not contribute
        let second = tracker.update(&adapters, t0 + Duration::from_secs(1));
        let eth = second.ethernet.unwrap();
        assert!((eth.down_bps - 1000.0).abs() < 1e-6);
        assert!((eth.up_bps - 200.0).abs() < 1e-6);
        let wifi = second.wifi.unwrap();
        assert!((wifi.down_bps - 5000.0).abs() < 1e-6);
        assert!((wifi.up_bps - 1000.0).abs() < 1e-6);

        // After half a second, rates scale with elapsed time.
        adapters[0].in_octets += 500;
        let third = tracker.update(&adapters, t0 + Duration::from_millis(1500));
        assert!((third.ethernet.unwrap().down_bps - 1000.0).abs() < 1e-6);
        assert!((third.ethernet.unwrap().up_bps - 0.0).abs() < 1e-6);

        // Removing every wireless adapter reports None for Wi-Fi.
        adapters.retain(|a| a.if_type != 71);
        let fourth = tracker.update(&adapters, t0 + Duration::from_millis(2500));
        assert_eq!(fourth.wifi, None);
        assert!(fourth.ethernet.is_some());
    }

    #[test]
    fn counter_reset_does_not_produce_huge_spikes() {
        let t0 = Instant::now();
        let mut tracker = SpeedTracker::new();
        let mut adapters = vec![adapter(1, 6, "Ethernet", "Intel Ethernet", 10_000, 10_000)];
        tracker.update(&adapters, t0);
        // Counter went backwards (adapter reset): delta is treated as 0.
        adapters[0].in_octets = 10;
        adapters[0].out_octets = 10;
        let s = tracker.update(&adapters, t0 + Duration::from_secs(1));
        assert_eq!(s.ethernet.unwrap().down_bps, 0.0);
        assert_eq!(s.ethernet.unwrap().up_bps, 0.0);
    }
}

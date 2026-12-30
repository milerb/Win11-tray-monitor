//! Tab 3 — About / Credits.

use super::{card, paint_logo, MonitorApp, ACCENT, CARD_SOFT, MUTED, STROKE, TEXT};
use crate::config;
use egui::{
    vec2, Align, Frame, Layout, Margin, RichText, Rounding, Sense, Stroke as EguiStroke, Ui,
};

const VERSION: &str = env!("CARGO_PKG_VERSION");

struct CreditLink {
    label: &'static str,
    url: &'static str,
}

struct CrateCredit {
    name: &'static str,
    role: &'static str,
    license: &'static str,
    url: &'static str,
    donate: &'static [CreditLink],
}

const CREDITS: &[CrateCredit] = &[
    CrateCredit {
        name: "eframe",
        role: "Native windowing, event loop and viewport management",
        license: "MIT OR Apache-2.0",
        url: "https://github.com/emilk/egui",
        donate: &[],
    },
    CrateCredit {
        name: "egui",
        role: "Immediate-mode GUI for the settings window and desktop widget",
        license: "MIT OR Apache-2.0",
        url: "https://github.com/emilk/egui",
        donate: &[],
    },
    CrateCredit {
        name: "egui_plot",
        role: "Plotting utilities for real-time telemetry charts",
        license: "MIT OR Apache-2.0",
        url: "https://github.com/emilk/egui_plot",
        donate: &[],
    },
    CrateCredit {
        name: "sysinfo",
        role: "CPU, memory and component temperature fallbacks",
        license: "MIT",
        url: "https://github.com/GuillaumeGomez/sysinfo",
        donate: &[
            CreditLink {
                label: "GitHub Sponsors",
                url: "https://github.com/sponsors/GuillaumeGomez",
            },
            CreditLink {
                label: "Patreon",
                url: "https://www.patreon.com/GuillaumeGomez",
            },
            CreditLink {
                label: "PayPal",
                url: "https://paypal.me/imperioland",
            },
        ],
    },
    CrateCredit {
        name: "tray-icon",
        role: "System tray icon and click events",
        license: "MIT OR Apache-2.0",
        url: "https://github.com/tauri-apps/tray-icon",
        donate: &[
            CreditLink {
                label: "GitHub Sponsors",
                url: "https://github.com/sponsors/tauri-apps",
            },
            CreditLink {
                label: "Open Collective",
                url: "https://opencollective.com/tauri",
            },
        ],
    },
    CrateCredit {
        name: "muda",
        role: "Native Open / Exit context menus",
        license: "Apache-2.0 OR MIT",
        url: "https://github.com/amrbashir/muda",
        donate: &[CreditLink {
            label: "GitHub Sponsors",
            url: "https://github.com/sponsors/amrbashir",
        }],
    },
    CrateCredit {
        name: "windows",
        role: "PDH performance counters, registry, Win32 network and window APIs",
        license: "MIT OR Apache-2.0",
        url: "https://github.com/microsoft/windows-rs",
        donate: &[],
    },
    CrateCredit {
        name: "nvml-wrapper",
        role: "NVIDIA GPU utilization and power draw (NVML)",
        license: "MIT OR Apache-2.0",
        url: "https://github.com/Cldfire/nvml-wrapper",
        donate: &[],
    },
    CrateCredit {
        name: "pawnio-rs",
        role: "Optional CPU package temperature and RAPL power via the PawnIO driver",
        license: "MIT OR Apache-2.0",
        url: "https://github.com/latence-labs/pawnio-rs",
        donate: &[],
    },
    CrateCredit {
        name: "crossbeam-channel",
        role: "Lock-free snapshot channel from the telemetry worker",
        license: "MIT OR Apache-2.0",
        url: "https://github.com/crossbeam-rs/crossbeam",
        donate: &[],
    },
    CrateCredit {
        name: "serde / serde_json",
        role: "Configuration persistence",
        license: "MIT OR Apache-2.0",
        url: "https://github.com/serde-rs/serde",
        donate: &[CreditLink {
            label: "GitHub Sponsors",
            url: "https://github.com/sponsors/dtolnay",
        }],
    },
    CrateCredit {
        name: "directories",
        role: "Locating the per-user configuration directory",
        license: "MIT OR Apache-2.0",
        url: "https://github.com/soc/directories-rs",
        donate: &[],
    },
];

/// Non-crate open-source components used to package and support the app.
const COMPONENT_CREDITS: &[CrateCredit] = &[
    CrateCredit {
        name: "Inno Setup",
        role: "Compiles and packages Win11TrayMonitor-Setup.exe (Inno Setup 7)",
        license: "Inno Setup License",
        url: "https://jrsoftware.org/inno-setup/",
        donate: &[
            CreditLink {
                label: "Donate",
                url: "https://jrsoftware.org/inno-setup/donate",
            },
            CreditLink {
                label: "Commercial licenses",
                url: "https://jrsoftware.org/inno-setup/purchase",
            },
        ],
    },
    CrateCredit {
        name: "PawnIO",
        role: "Optional kernel driver for CPU temperature and package power",
        license: "GPL-2.0-or-later (IOCTL exception)",
        url: "https://github.com/namazso/PawnIO",
        donate: &[],
    },
];

fn bullet(ui: &mut Ui, heading: &str, body: &str) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(10.0, 20.0), Sense::hover());
        ui.painter().circle_filled(rect.center(), 3.0, ACCENT);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.label(RichText::new(heading).size(13.0).strong().color(TEXT));
            ui.label(RichText::new(body).size(12.0).color(MUTED));
        });
    });
}

fn credit_row(ui: &mut Ui, credit: &CrateCredit) {
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(
            vec2(150.0, 18.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.set_min_width(150.0);
                ui.hyperlink_to(
                    RichText::new(credit.name)
                        .monospace()
                        .size(12.5)
                        .color(ACCENT),
                    credit.url,
                )
                .on_hover_text(format!("{} — {}", credit.url, credit.role));
            },
        );
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.label(RichText::new(credit.role).size(12.0).color(TEXT));
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 2.0);
                ui.label(RichText::new(credit.license).size(11.0).color(MUTED));
                if !credit.donate.is_empty() {
                    ui.label(RichText::new("·  Donate:").size(11.0).color(MUTED));
                    for link in credit.donate {
                        ui.hyperlink_to(RichText::new(link.label).size(11.0), link.url)
                            .on_hover_text(link.url);
                    }
                }
            });
        });
    });
}

impl MonitorApp {
    pub(crate) fn ui_tab_about(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing = vec2(8.0, 10.0);

        // ---- Hero card -------------------------------------------------------
        card(ui, None, |ui| {
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(56.0, 56.0), Sense::hover());
                paint_logo(ui.painter(), rect, 14.0);
                ui.add_space(6.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(
                        RichText::new("Win11 Tray Monitor")
                            .size(22.0)
                            .strong()
                            .color(TEXT),
                    );
                    ui.label(
                        RichText::new(format!("Version {VERSION}  ·  Native Windows 11 system tray & taskbar performance monitor"))
                            .size(12.5)
                            .color(MUTED),
                    );
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new(
                            "A lightweight, pure-Rust hardware monitor that puts a single grouped telemetry widget right on your taskbar, with a tabbed settings window that lives quietly in the system tray.",
                        )
                        .size(12.5)
                        .color(TEXT),
                    );
                });
            });
        });

        // ---- Inspiration -----------------------------------------------------
        card(ui, Some("Inspiration"), |ui| {
            bullet(
                ui,
                "MSI Afterburner / RivaTuner Statistics Server (RTSS)",
                "The classic on-screen hardware monitoring overlay: compact, glanceable readings with line graphs and customizable labels.",
            );
            bullet(
                ui,
                "Windows 11 Task Manager — Performance",
                "Task Manager-parity metrics such as % Processor Utility, GPU engine aggregation and per-drive storage usage.",
            );
        });

        // ---- Crates ----------------------------------------------------------
        card(ui, Some("Built with Open Source"), |ui| {
            ui.label(
                RichText::new(
                    "Win11 Tray Monitor is written in Rust and built on these open-source crates. Click a name to open its repository; donation links go directly to the maintainers.",
                )
                .size(12.0)
                .color(MUTED),
            );
            ui.add_space(2.0);
            for credit in CREDITS {
                credit_row(ui, credit);
            }
            ui.add_space(2.0);
            ui.separator();
            ui.add_space(2.0);
            ui.separator();
            ui.label(
                RichText::new("INSTALLER & DRIVER COMPONENTS")
                    .size(11.0)
                    .strong()
                    .color(MUTED),
            );
            for credit in COMPONENT_CREDITS {
                credit_row(ui, credit);
            }
        });

        // ---- Sensor sources & license ---------------------------------------
        card(ui, Some("Telemetry Sources & License"), |ui| {
            bullet(
                ui,
                "CPU temperature and power (PawnIO)",
                "When the optional PawnIO kernel driver is installed and the app runs as administrator, CPU package temperature and RAPL package power are read directly from Intel MSRs or AMD SMN registers on Intel and AMD Ryzen systems. Without it the app falls back to PDH counters and sysinfo; no administrator rights are needed for that fallback.",
            );
            bullet(
                ui,
                "Performance counters",
                "CPU utilization, thermal zones, power meters and GPU engines are read from Windows PDH counters; drive used / total capacity is read from GetDiskFreeSpaceExW. Sensor availability depends on motherboard, firmware and drivers. Unsupported readings show N/A.",
            );
            bullet(
                ui,
                "Disk space",
                "Each detected drive reports used space / total capacity in binary units (1 KB = 1024 B, 1 GB = 1024 MB), matching Windows Explorer. The bar, ring and graph views plot the used percentage from 0 to 100%.",
            );
            bullet(
                ui,
                "Network throughput",
                "Wired Ethernet and Wi-Fi speeds are measured from Windows interface octet counters and shown in decimal (SI) units: 1 KB/s = 1,000 B/s, 1 MB/s = 1,000,000 B/s.",
            );
            bullet(
                ui,
                "License",
                "Released under the MIT License. Third-party crates remain under their respective licenses (all permissive: MIT, Apache-2.0, BSD, ISC, Zlib, BSL-1.0, MPL-2.0, CC0-1.0, Unicode-3.0 and font licenses). Full license texts ship with the installer as licenses\\THIRD_PARTY_LICENSES.txt; PawnIO has its own GPL/LGPL licenses in licenses\\COPYING.PawnIO.txt and licenses\\COPYING.PawnIO.Modules.txt.",
            );
            ui.add_space(2.0);
            Frame::none()
                .fill(CARD_SOFT)
                .stroke(EguiStroke::new(1.0_f32, STROKE))
                .rounding(Rounding::same(8.0))
                .inner_margin(Margin::symmetric(10.0, 8.0))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(format!("Config: {}", config::config_path().display()))
                            .size(11.5)
                            .monospace()
                            .color(MUTED),
                    );
                });
        });

        // ---- Credit text (last section read) ----
        Frame::none()
            .fill(CARD_SOFT)
            .stroke(EguiStroke::new(1.0_f32, STROKE))
            .rounding(Rounding::same(8.0))
            .inner_margin(Margin::symmetric(10.0, 8.0))
            .show(ui, |ui| {
                ui.label(
                    RichText::new("Built with OpenCode. \nModels: \n - DeepseekV4.1 Flash 1214(Free) - Main Builder, \n - Nemotron 3.5 Lightning(Free) - Minor Edits and Finishing Touches. \n - Hy4.1 Flash(Free) - Vulnerability Checks and Fixes.")
                        .size(12.0)
                        .color(MUTED),
                );
            });
        ui.add_space(4.0);
    }
}

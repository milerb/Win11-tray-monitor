//! Tab 2 — System Settings: AutoStart, Start Minimized, Tick Timer and the
//! configuration file location.

use super::{card, MonitorApp, ACCENT, MUTED, SUCCESS, TEXT};
use crate::config::{self, AppConfig, MAX_TICK_MS, MIN_TICK_MS};
use egui::{vec2, Align, DragValue, Label, Layout, RichText, Slider, Ui};

const CONTROL_COL_W: f32 = 200.0;

/// Width of the tick-timer slider. Kept deliberately compact so the value,
/// presets and frequency readout all share one row without pushing the card
/// past the window edge.
const TICK_SLIDER_W: f32 = 300.0;

/// Maximum width of the single-column Settings page. In a wider (e.g.
/// maximized) window the cards stay at this comfortable width, centered, so
/// rows do not stretch into large empty gaps between text and controls.
const SETTINGS_MAX_W: f32 = 904.0;

/// A settings row: bold title + muted description on the left, a control on
/// the right. The left column is sized so the control always has room.
fn setting_row(ui: &mut Ui, title: &str, description: &str, control: impl FnOnce(&mut Ui)) {
    let avail = ui.available_width();
    let left_w = (avail - CONTROL_COL_W - 10.0).max(200.0);
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(vec2(left_w, 0.0), Layout::top_down(Align::LEFT), |ui| {
            ui.set_min_width(left_w);
            ui.set_max_width(left_w);
            ui.label(RichText::new(title).size(13.5).strong().color(TEXT));
            ui.add_space(2.0);
            ui.label(RichText::new(description).size(12.0).color(MUTED));
        });
        ui.allocate_ui_with_layout(
            vec2(ui.available_width().max(CONTROL_COL_W), 26.0),
            Layout::right_to_left(Align::Center),
            |ui| control(ui),
        );
    });
}

impl MonitorApp {
    pub(crate) fn ui_tab_settings(&mut self, ui: &mut Ui) {
        // Keep the card column at a comfortable width and center it when the
        // window is wider than SETTINGS_MAX_W.
        let avail = ui.available_width();
        if avail > SETTINGS_MAX_W + 0.5 {
            ui.with_layout(Layout::top_down(Align::Center), |ui| {
                ui.allocate_ui_with_layout(
                    vec2(SETTINGS_MAX_W, 0.0),
                    Layout::top_down(Align::LEFT),
                    |ui| {
                        ui.set_min_width(SETTINGS_MAX_W);
                        ui.set_max_width(SETTINGS_MAX_W);
                        self.ui_tab_settings_cards(ui);
                    },
                );
            });
        } else {
            self.ui_tab_settings_cards(ui);
        }
    }

    fn ui_tab_settings_cards(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing = vec2(8.0, 10.0);
        let mut changed = false;

        // ---- Startup ---------------------------------------------------------
        card(ui, Some("Startup"), |ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);

            // AutoStart with Windows.
            setting_row(
                ui,
                "AutoStart with Windows",
                "Registers this executable under HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run so it launches when you sign in.",
                |ui| {
                    let mut enabled = self.config.autostart;
                    if ui
                        .checkbox(&mut enabled, RichText::new("Launch at sign-in").size(13.0))
                        .changed()
                    {
                        let result = std::env::current_exe()
                            .map_err(|e| format!("cannot resolve executable path: {e}"))
                            .and_then(|exe| {
                                config::apply_autostart(enabled, self.config.start_minimized, &exe)
                            });
                        match result {
                            Ok(()) => {
                                self.config.autostart = enabled;
                                changed = true;
                                if enabled {
                                    self.set_status("AutoStart enabled in the registry.", false);
                                } else {
                                    self.set_status("AutoStart removed from the registry.", false);
                                }
                            }
                            Err(err) => {
                                self.set_status(format!("AutoStart failed: {err}"), true);
                            }
                        }
                    }
                },
            );

            ui.separator();

            // Start minimized.
            setting_row(
                ui,
                "Start Minimized",
                "Launch straight into the system tray + desktop widget without opening this window. Pass --minimized on the command line to do the same for a single launch.",
                |ui| {
                    let mut enabled = self.config.start_minimized;
                    if ui
                        .checkbox(&mut enabled, RichText::new("Start in tray").size(13.0))
                        .changed()
                    {
                        self.config.start_minimized = enabled;
                        changed = true;
                        // Keep the AutoStart command line in sync (--minimized).
                        if self.config.autostart {
                            let result = std::env::current_exe()
                                .map_err(|e| format!("cannot resolve executable path: {e}"))
                                .and_then(|exe| config::apply_autostart(true, enabled, &exe));
                            match result {
                                Ok(()) => self.set_status(
                                    if enabled {
                                        "AutoStart updated to use --minimized."
                                    } else {
                                        "AutoStart updated to open the window at sign-in."
                                    },
                                    false,
                                ),
                                Err(err) => self.set_status(
                                    format!("Start Minimized saved, but updating AutoStart failed: {err}"),
                                    true,
                                ),
                            }
                        } else {
                            self.set_status(
                                if enabled {
                                    "Start Minimized enabled."
                                } else {
                                    "Start Minimized disabled."
                                },
                                false,
                            );
                        }
                    }
                },
            );
        });

        // ---- Telemetry refresh ----------------------------------------------
        if telemetry_refresh_card(ui, &mut self.config) {
            self.worker_tick_ms = self.config.tick_ms;
            self.worker.set_tick(self.config.tick_ms);
            self.set_status(
                format!("Tick timer set to {} ms.", self.config.tick_ms),
                false,
            );
            changed = true;
        }

        // ---- Configuration file ---------------------------------------------
        configuration_file_card(ui, self.config_dirty);

        if changed {
            self.config_changed(ui.ctx());
        }
    }
}

/// "Telemetry Refresh" settings card: tick timer row (title/description on the
/// left, numeric value + frequency on the right) followed by a compact slider
/// and the quick presets. Returns `true` when the tick interval changed.
fn telemetry_refresh_card(ui: &mut Ui, config: &mut AppConfig) -> bool {
    let original = config.tick_ms;
    card(ui, Some("Telemetry Refresh"), |ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
        let mut tick = config.tick_ms;

        setting_row(
            ui,
            "Tick Timer (Update Interval)",
            "How often every sensor is polled and the widget refreshes. Lower values react faster but use more CPU.",
            |ui| {
                ui.label(
                    RichText::new(format!("({:.1} Hz)", 1000.0 / tick.max(1) as f32))
                        .size(12.0)
                        .color(MUTED),
                );
                ui.add(
                    DragValue::new(&mut tick)
                        .range(MIN_TICK_MS..=MAX_TICK_MS)
                        .speed(10.0)
                        .suffix(" ms")
                        .fixed_decimals(0),
                );
            },
        );

        ui.horizontal(|ui| {
            ui.spacing_mut().slider_width = TICK_SLIDER_W;
            ui.add(
                Slider::new(&mut tick, MIN_TICK_MS..=MAX_TICK_MS)
                    .integer()
                    .show_value(false),
            );
            ui.label(RichText::new("Quick presets").size(11.5).color(MUTED));
            for (label, ms) in [
                ("250 ms", 250u64),
                ("500 ms", 500),
                ("1 s", 1000),
                ("2 s", 2000),
                ("5 s", 5000),
            ] {
                let selected = tick == ms;
                if ui
                    .selectable_label(selected, RichText::new(label).size(12.0))
                    .clicked()
                {
                    tick = ms;
                }
            }
        });

        config.tick_ms = tick.clamp(MIN_TICK_MS, MAX_TICK_MS);
    });
    config.tick_ms != original
}

/// "Configuration File" settings card: auto-save description, status on the
/// right and the config path underneath.
fn configuration_file_card(ui: &mut Ui, config_dirty: bool) {
    card(ui, Some("Configuration File"), |ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);

        setting_row(
            ui,
            "Auto-Saved Configuration",
            "All toggles, tray badges, label overrides, display type, tick interval, window size and widget position are saved automatically to:",
            |ui| {
                if config_dirty {
                    ui.label(RichText::new("Saving changes…").size(12.0).color(MUTED));
                } else {
                    ui.label(RichText::new("✓ Up to date").size(12.0).color(SUCCESS));
                }
            },
        );

        let path = config::config_path();
        ui.add(
            Label::new(
                RichText::new(path.display().to_string())
                    .size(12.0)
                    .monospace()
                    .color(ACCENT),
            )
            .selectable(true)
            .truncate(),
        );
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Paint a single settings card inside the real main-window frame
    /// (left page margin, scroll bar gutter near the right window edge,
    /// vertical scroll area) and return the right-most painted x coordinate.
    fn painted_max_x(width: f32, run: impl FnOnce(&mut Ui) -> bool) -> f32 {
        let ctx = egui::Context::default();
        super::super::apply_style(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(width, 800.0),
            )),
            ..Default::default()
        };
        let mut run = Some(run);
        let output = ctx.run(input, |ctx| {
            egui::CentralPanel::default()
                .frame(egui::Frame::none().inner_margin(egui::Margin {
                    left: super::super::PAGE_MARGIN_X,
                    right: super::super::WINDOW_EDGE_MARGIN,
                    top: super::super::PAGE_MARGIN_Y,
                    bottom: super::super::PAGE_MARGIN_Y,
                }))
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            let content_w =
                                (ui.available_width() - super::super::SCROLLBAR_GUTTER).max(0.0);
                            ui.allocate_ui_with_layout(
                                vec2(content_w, 0.0),
                                Layout::top_down(Align::LEFT),
                                |ui| {
                                    ui.set_min_width(content_w);
                                    ui.set_max_width(content_w);
                                    if let Some(run) = run.take() {
                                        run(ui);
                                    }
                                },
                            );
                        });
                });
        });
        output
            .shapes
            .iter()
            .map(|clipped| clipped.shape.visual_bounding_rect().max.x)
            .fold(0.0f32, f32::max)
    }

    /// No settings card may widen the page past the window: content inside the
    /// 18 px page margins must end before x = width - 18 (+ half-pixel stroke).
    #[test]
    fn settings_cards_fit_window_width() {
        for width in [940.0f32, 802.0] {
            let right_limit = width - 18.0 + 1.0;

            let mut cfg = AppConfig::default();
            let w = painted_max_x(width, |ui| telemetry_refresh_card(ui, &mut cfg));
            assert!(
                w <= right_limit,
                "Telemetry Refresh overflows at width {width}: {w}"
            );

            let w = painted_max_x(width, |ui| {
                configuration_file_card(ui, false);
                false
            });
            assert!(
                w <= right_limit,
                "Configuration File overflows at width {width}: {w}"
            );
        }
    }
}

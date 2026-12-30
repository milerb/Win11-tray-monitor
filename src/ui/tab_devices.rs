//! Tab 1 — Tracked Devices: category chip toggles, combined Display Type +
//! Desktop Widget controls, system-tray badge controls and (in Text mode)
//! display-name override text fields.

use super::{card, sensor_chip, MonitorApp, CHIP_DOT, COLUMN_GAP, MUTED, OVERRIDE_TITLE_COL, TEXT};
use crate::config::{
    self, all_sensor_ids, sensor_color, sensor_short_name, sensor_title, AppConfig, DisplayType,
    SensorCategory, MAX_NAME_OVERRIDE_CHARS, MAX_TRAY_BADGES,
};
use egui::{vec2, Align, Button, Color32, ComboBox, Label, Layout, RichText, Sense, TextEdit, Ui};

/// Width reserved for the "Tray icon" checkbox column of a badge row.
const BADGE_CHECK_COL_W: f32 = 92.0;

/// Horizontal margin (left + right) of the override text fields' frame.
const OVERRIDE_EDIT_MARGIN_X: f32 = 8.0;

fn category_of(id: &str) -> SensorCategory {
    if let Some(meta) = config::static_meta(id) {
        meta.category
    } else {
        SensorCategory::Storage
    }
}

fn sensor_rgb(id: &str) -> Color32 {
    let [r, g, b] = sensor_color(id);
    Color32::from_rgb(r, g, b)
}

impl MonitorApp {
    pub(crate) fn ui_tab_devices(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.x = COLUMN_GAP;
        let mut changed = false;
        let saved_pos = self.overlay.pos.lock().ok().and_then(|p| p.saved);
        let mut tray_changed = false;
        let mut widget_reset = false;

        ui.columns(2, |cols| {
            // ---- Left column: sensor categories, then the Display Type +
            //      Desktop Widget group below them ----------------------------
            let left = &mut cols[0];
            left.spacing_mut().item_spacing = vec2(8.0, 10.0);
            for category in SensorCategory::ALL {
                changed |= self.ui_category_card(left, category);
            }
            let widget = desktop_widget_card(left, &mut self.config, saved_pos);
            changed |= widget.changed;
            widget_reset = widget.reset;

            // ---- Right column: tray badges + label overrides -----------------
            let right = &mut cols[1];
            right.spacing_mut().item_spacing = vec2(8.0, 10.0);
            tray_changed = tray_badges_card(right, &mut self.config, &self.known_disks);
            if self.config.display_type == DisplayType::Text {
                changed |= self.ui_overrides_card(right);
            }
        });

        if tray_changed {
            self.control.ctx.request_repaint();
            self.config_changed(ui.ctx());
        }
        if widget_reset {
            self.overlay.request_reset();
            self.control.ctx.request_repaint_of(self.control.overlay_id);
            self.set_status("Widget position reset to the system tray area.", false);
        }
        if changed {
            self.config_changed(ui.ctx());
        }
    }

    fn ui_category_card(&mut self, ui: &mut Ui, category: SensorCategory) -> bool {
        let ids: Vec<String> = all_sensor_ids(&self.known_disks)
            .into_iter()
            .filter(|id| category_of(id) == category)
            .collect();
        if ids.is_empty() {
            return false;
        }

        let mut changed = false;
        card(ui, Some(category.label()), |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(super::CHIP_GAP, super::CHIP_GAP);
                for id in &ids {
                    let enabled = self.config.is_enabled(id);
                    let title = sensor_title(id);
                    let hint = match config::static_meta(id) {
                        Some(meta) => meta.description.to_string(),
                        None => format!(
                            "Disk utilization for drive {} (PDH LogicalDisk % Disk Time).",
                            title.trim_start_matches("Disk ")
                        ),
                    };
                    let response =
                        sensor_chip(ui, &title, sensor_rgb(id), enabled).on_hover_text(hint);
                    if response.clicked() {
                        self.config.set_enabled(id, !enabled);
                        changed = true;
                    }
                }
            });
        });
        changed
    }

    fn ui_overrides_card(&mut self, ui: &mut Ui) -> bool {
        let rows = self.config.active_sensor_ids(&self.known_disks);
        let mut changed = false;

        card(ui, Some("Display Name Overrides"), |ui| {
            if rows.is_empty() {
                ui.label(
                    RichText::new(
                        "No sensors are active. Toggle a sensor on to customize its widget label.",
                    )
                    .size(12.0)
                    .color(MUTED),
                );
                return;
            }
            ui.label(
                RichText::new(
                    "Rename the labels shown in Text mode (leave empty for the default).",
                )
                .size(12.0)
                .color(MUTED),
            );
            ui.add_space(2.0);

            for id in &rows {
                let color = sensor_rgb(id);
                let default_label = sensor_short_name(id);
                let title = sensor_title(id);
                let id_for_widget = id.clone();

                ui.push_id(id, |ui| {
                    ui.horizontal(|ui| {
                        // Coloured dot + sensor title (fixed-width column when space allows).
                        let (dot_rect, _) =
                            ui.allocate_exact_size(vec2(CHIP_DOT, 20.0), Sense::hover());
                        ui.painter()
                            .circle_filled(dot_rect.center(), CHIP_DOT * 0.5, color);

                        let title_w = (OVERRIDE_TITLE_COL - CHIP_DOT - 6.0).max(60.0);
                        ui.allocate_ui_with_layout(
                            vec2(title_w, 22.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                // Occupy the full title column even when the
                                // label is shorter, so every row's field and
                                // reset button align in the same column.
                                ui.set_min_width(title_w);
                                ui.add(
                                    Label::new(RichText::new(title).size(12.5).color(TEXT))
                                        .truncate(),
                                )
                                .on_hover_text(format!("Default widget label: {default_label}"));
                            },
                        );

                        // Leave room for the text field's frame margin and the
                        // reset button so the button never gets pushed past
                        // the card edge (and rows never accumulate extra width).
                        let spacing = ui.spacing().item_spacing.x;
                        let edit_outer_w =
                            (ui.available_width() - super::OVERRIDE_RESET_W - spacing).max(80.0);
                        let edit_w = (edit_outer_w - OVERRIDE_EDIT_MARGIN_X).max(40.0);
                        let entry = self
                            .config
                            .name_overrides
                            .entry(id_for_widget.clone())
                            .or_default();
                        let edit = ui.add(
                            TextEdit::singleline(entry)
                                .margin(egui::Margin::symmetric(OVERRIDE_EDIT_MARGIN_X * 0.5, 2.0))
                                .desired_width(edit_w)
                                .char_limit(MAX_NAME_OVERRIDE_CHARS)
                                .hint_text(default_label),
                        );
                        if edit.changed() {
                            changed = true;
                        }

                        let has_custom = self
                            .config
                            .name_overrides
                            .get(&id_for_widget)
                            .map(|name| !name.trim().is_empty())
                            .unwrap_or(false);
                        let reset = ui
                            .add_enabled(
                                has_custom,
                                Button::new("↺").min_size(vec2(super::OVERRIDE_RESET_W, 24.0)),
                            )
                            .on_hover_text("Reset to the default label")
                            .on_disabled_hover_text("Already using the default label");
                        if reset.clicked() {
                            self.config.name_overrides.remove(&id_for_widget);
                            changed = true;
                        }
                    });
                });
            }
        });

        changed
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct DesktopWidgetOutcome {
    changed: bool,
    reset: bool,
}

/// "System Tray Badges" card: master switch for the notification-area icons
/// plus one compact two-line row per active sensor (title + tray toggle, then
/// its visualization style picker). Reflowed for the narrow Tracked Devices
/// column. Returns `true` when the configuration was mutated.
fn tray_badges_card(ui: &mut Ui, config: &mut AppConfig, known_disks: &[String]) -> bool {
    let mut changed = false;

    card(ui, Some("System Tray Badges"), |ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 6.0);

        if ui
            .checkbox(
                &mut config.show_tray_badges,
                RichText::new("Show tray badges").size(13.0),
            )
            .changed()
        {
            changed = true;
        }
        ui.label(
            RichText::new(
                "Display in the taskbar tray: live telemetry icons in the Windows 11 notification area beside the clock. New icons may appear in the hidden-icons flyout (^) first — drag them onto the taskbar once to pin them.",
            )
            .size(12.0)
            .color(MUTED),
        );

        ui.separator();
        let show_badges = config.show_tray_badges;
        ui.label(
            RichText::new(format!(
                "TRAY BADGE SENSORS  ·  {} of {MAX_TRAY_BADGES}",
                config.tray_badges.len()
            ))
            .size(11.0)
            .strong()
            .color(MUTED),
        );
        ui.label(
            RichText::new(
                "Each active sensor can get its own tray icon, using the same visualization styles as Display Type.",
            )
            .size(12.0)
            .color(MUTED),
        );
        ui.add_space(2.0);

        let active = config.active_sensor_ids(known_disks);
        if active.is_empty() {
            ui.label(
                RichText::new(
                    "No sensors are active. Toggle a sensor on above to use it as a tray badge.",
                )
                .size(12.0)
                .color(MUTED),
            );
            return;
        }

        let spacing = ui.spacing().item_spacing.x;
        for id in &active {
            let [r, g, b] = config::sensor_color(id);
            let color = Color32::from_rgb(r, g, b);
            let title = sensor_title(id);
            let mut checked = config.tray_badges.contains_key(id);
            let mut style = config.tray_badges.get(id).copied().unwrap_or_default();
            let at_limit = !checked && config.tray_badges.len() >= MAX_TRAY_BADGES;
            let row_enabled = show_badges && !at_limit;

            ui.push_id(("tray_badge_row", id), |ui| {
                // Line 1: colour dot + sensor title, "Tray icon" checkbox right.
                let label_w =
                    (ui.available_width() - CHIP_DOT - spacing * 2.0 - BADGE_CHECK_COL_W).max(60.0);
                ui.horizontal(|ui| {
                    let (dot_rect, _) =
                        ui.allocate_exact_size(vec2(CHIP_DOT, 20.0), Sense::hover());
                    ui.painter().circle_filled(
                        dot_rect.center(),
                        CHIP_DOT * 0.5,
                        if show_badges {
                            color
                        } else {
                            color.gamma_multiply(0.45)
                        },
                    );
                    ui.allocate_ui_with_layout(
                        vec2(label_w, 22.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.set_min_width(label_w);
                            ui.set_max_width(label_w);
                            ui.add(
                                Label::new(
                                    RichText::new(&title).size(12.5).color(if show_badges {
                                        TEXT
                                    } else {
                                        MUTED
                                    }),
                                )
                                .truncate(),
                            );
                        },
                    );
                    ui.allocate_ui_with_layout(
                        vec2(BADGE_CHECK_COL_W, 24.0),
                        Layout::right_to_left(Align::Center),
                        |ui| {
                            ui.add_enabled(
                                row_enabled,
                                egui::Checkbox::new(
                                    &mut checked,
                                    RichText::new("Tray icon").size(12.5),
                                ),
                            )
                            .on_hover_text(if !show_badges {
                                "Turn on \"Show tray badges\" first".to_string()
                            } else if at_limit {
                                format!("At most {MAX_TRAY_BADGES} tray badges are supported")
                            } else {
                                "Show this sensor as a live system-tray icon".to_string()
                            });
                        },
                    );
                });

                // Line 2: per-sensor visualization style (same options as
                // the Display Type selector).
                ui.horizontal(|ui| {
                    ui.add_space(CHIP_DOT + 4.0);
                    ui.add_enabled_ui(checked && show_badges, |ui| {
                        ui.label(RichText::new("Style").size(11.5).color(MUTED));
                        ComboBox::from_id_salt("tray_badge_style")
                            .width(150.0)
                            .selected_text(
                                RichText::new(style.label()).size(12.5).color(if checked {
                                    TEXT
                                } else {
                                    MUTED
                                }),
                            )
                            .show_ui(ui, |ui| {
                                for option in DisplayType::ALL {
                                    ui.selectable_value(&mut style, option, option.label());
                                }
                            });
                    });
                });
            });

            let was = config.tray_badges.get(id).copied();
            if checked {
                if was != Some(style) {
                    config.tray_badges.insert(id.clone(), style);
                    changed = true;
                }
            } else if was.is_some() {
                config.tray_badges.remove(id);
                changed = true;
            }
        }
    });

    changed
}

/// Combined "Desktop Widget" card: Display Type selector, floating overlay
/// toggle, reset button and the saved position status. Display Type and the
/// widget controls form one group, rendered below the sensor category cards.
fn desktop_widget_card(
    ui: &mut Ui,
    config: &mut AppConfig,
    saved_pos: Option<[f32; 2]>,
) -> DesktopWidgetOutcome {
    let mut outcome = DesktopWidgetOutcome::default();
    card(ui, Some("Desktop Widget"), |ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 6.0);

        // ---- Display Type ------------------------------------------------
        ui.horizontal(|ui| {
            ui.label(RichText::new("Display Type").size(13.0).color(TEXT));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let before = config.display_type;
                ComboBox::from_id_salt("display_type_combo")
                    .width(170.0)
                    .selected_text(RichText::new(before.label()).size(13.5).color(TEXT))
                    .show_ui(ui, |ui| {
                        for option in DisplayType::ALL {
                            let resp = ui.selectable_value(
                                &mut config.display_type,
                                option,
                                option.label(),
                            );
                            if resp.changed() {
                                outcome.changed = true;
                            }
                        }
                    });
            });
        });
        ui.label(
            RichText::new(config.display_type.description())
                .size(12.0)
                .color(MUTED),
        );

        ui.separator();

        // ---- Overlay toggle ----------------------------------------------
        if ui
            .checkbox(
                &mut config.show_overlay_widget,
                RichText::new("Show overlay widget").size(13.0),
            )
            .changed()
        {
            outcome.changed = true;
        }
        ui.label(
            RichText::new(
                "Borderless overlay strip that groups all active sensors above the taskbar. Turn it off to show telemetry only as tray badges.",
            )
            .size(12.0)
            .color(MUTED),
        );

        ui.separator();

        // ---- Reset position ----------------------------------------------
        let button = ui.add(
            Button::new(RichText::new("Reset Widget Position").size(13.0).strong())
                .min_size(vec2(ui.available_width(), 26.0)),
        );
        if button
            .on_hover_text("Move the widget back next to the system tray")
            .clicked()
        {
            config.overlay_pos = None;
            outcome.changed = true;
            outcome.reset = true;
        }
        ui.label(
            RichText::new(
                "Snaps the widget back next to the Windows 11 system tray. You can also drag the widget anywhere on screen; its position is saved automatically.",
            )
            .size(12.0)
            .color(MUTED),
        );

        let pos_text = match saved_pos {
            Some([x, y]) => format!("Saved position: x {x:.0}, y {y:.0}"),
            None => "Saved position: default (next to the system tray)".to_string(),
        };
        ui.label(RichText::new(pos_text).size(12.0).color(MUTED));
    });
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Paint a card in one column of the real Tracked Devices layout (page
    /// margins, scroll-bar gutter, two equal columns) and return the right-most
    /// painted x coordinate.
    fn painted_max_x_in_column(width: f32, column: usize, run: impl FnOnce(&mut Ui)) -> f32 {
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
                                    ui.spacing_mut().item_spacing.x = COLUMN_GAP;
                                    ui.columns(2, |cols| {
                                        if let Some(run) = run.take() {
                                            run(&mut cols[column]);
                                        }
                                    });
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

    #[test]
    fn tracked_devices_cards_fit_columns() {
        for width in [940.0f32, 802.0] {
            let content_w = width
                - super::super::PAGE_MARGIN_X
                - super::super::WINDOW_EDGE_MARGIN
                - super::super::SCROLLBAR_GUTTER;
            let column_w = (content_w - COLUMN_GAP) * 0.5;
            let left_limit = super::super::PAGE_MARGIN_X + column_w + 1.0;
            let right_limit = width - 18.0 + 1.0;
            let disks: Vec<String> = ["C:", "D:", "E:"]
                .iter()
                .map(|letter| format!("disk:{}", letter.trim_end_matches(':')))
                .collect();

            let mut cfg = AppConfig::default();
            let w = painted_max_x_in_column(width, 0, |ui| {
                desktop_widget_card(ui, &mut cfg, Some([1234.0, 567.0]));
            });
            assert!(w > 0.0);
            assert!(
                w <= left_limit,
                "Desktop Widget (left column) overflows at width {width}: {w}"
            );

            let mut cfg = AppConfig::default();
            let w = painted_max_x_in_column(width, 1, |ui| {
                tray_badges_card(ui, &mut cfg, &disks);
            });
            assert!(w > 0.0);
            assert!(
                w <= right_limit,
                "System Tray Badges overflows at width {width}: {w}"
            );

            // All sensors enabled and the maximum number of badges selected.
            let mut cfg = AppConfig::default();
            for id in config::all_sensor_ids(&disks) {
                cfg.set_enabled(&id, true);
            }
            for id in config::all_sensor_ids(&disks)
                .into_iter()
                .take(MAX_TRAY_BADGES)
            {
                cfg.tray_badges.entry(id).or_default();
            }
            let w = painted_max_x_in_column(width, 1, |ui| {
                tray_badges_card(ui, &mut cfg, &disks);
            });
            assert!(
                w <= right_limit,
                "System Tray Badges (full) overflows at width {width}: {w}"
            );
        }
    }
}

//! Main configuration window: window state, content-fitted minimum size,
//! minimize/close-to-tray interception and the top tab bar.

pub mod overlay_widget;
pub mod tab_about;
pub mod tab_devices;
pub mod tab_settings;

use crate::config::{self, all_sensor_ids, sensor_title, AppConfig, DisplayType, SensorCategory};
use crate::telemetry::{TelemetrySnapshot, WorkerHandle};
use crate::AppControl;
use egui::{
    pos2, vec2, Align, Color32, CursorIcon, FontId, Frame, Layout, Margin, Rect, Response,
    RichText, Rounding, Sense, Stroke, Ui, Vec2, ViewportCommand,
};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// Palette
// ---------------------------------------------------------------------------

pub const BG: Color32 = Color32::from_rgb(17, 19, 25);
pub const PANEL: Color32 = Color32::from_rgb(24, 27, 35);
pub const CARD: Color32 = Color32::from_rgb(30, 34, 44);
pub const CARD_SOFT: Color32 = Color32::from_rgb(38, 43, 56);
pub const STROKE: Color32 = Color32::from_rgb(48, 54, 70);
pub const ACCENT: Color32 = Color32::from_rgb(92, 152, 255);
pub const ACCENT_SOFT: Color32 = Color32::from_rgb(34, 50, 84);
pub const TEXT: Color32 = Color32::from_rgb(232, 236, 244);
pub const MUTED: Color32 = Color32::from_rgb(142, 151, 170);
pub const SUCCESS: Color32 = Color32::from_rgb(74, 222, 128);
pub const DANGER: Color32 = Color32::from_rgb(248, 113, 113);

pub const TAB_BUTTON_FONT: f32 = 13.5;
const TAB_BUTTON_HEIGHT: f32 = 34.0;
const TAB_BUTTON_PAD_X: f32 = 14.0;
const TAB_GAP: f32 = 6.0;

const PAGE_MARGIN_X: f32 = 18.0;
const PAGE_MARGIN_Y: f32 = 16.0;
/// Gap between the floating scroll bar and the window edge.
const WINDOW_EDGE_MARGIN: f32 = 4.0;
/// Space kept between the cards and the scroll bar so the bar sits in the
/// page gutter near the window edge instead of on top of the card borders.
const SCROLLBAR_GUTTER: f32 = PAGE_MARGIN_X - WINDOW_EDGE_MARGIN;
const COLUMN_GAP: f32 = 14.0;
const CARD_MARGIN: f32 = 14.0;
const CARD_GAP: f32 = 10.0;
const CHIP_HEIGHT: f32 = 30.0;
const CHIP_GAP: f32 = 8.0;
const CHIP_PAD_X: f32 = 12.0;
const CHIP_DOT: f32 = 8.0;
const CHIP_DOT_GAP: f32 = 7.0;

/// Width assumed for the label column of override rows (title + dot).
pub const OVERRIDE_TITLE_COL: f32 = 136.0;
/// Minimum width of an override text field.
pub const OVERRIDE_EDIT_MIN: f32 = 140.0;
/// Width reserved for the small reset button of an override row.
pub const OVERRIDE_RESET_W: f32 = 34.0;

// ---------------------------------------------------------------------------
// Small reusable widgets
// ---------------------------------------------------------------------------

/// A rounded card with an optional small uppercase heading.
pub fn card<R>(ui: &mut Ui, title: Option<&str>, add: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::none()
        .fill(CARD)
        .stroke(Stroke::new(1.0_f32, STROKE))
        .rounding(Rounding::same(10.0))
        .inner_margin(Margin::same(CARD_MARGIN))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
            if let Some(title) = title {
                ui.label(
                    RichText::new(title.to_uppercase())
                        .size(11.0)
                        .strong()
                        .color(MUTED),
                );
                ui.add_space(2.0);
            }
            add(ui)
        })
        .inner
}

/// Clickable rounded tag/pill used for sensor toggles.
pub fn sensor_chip(ui: &mut Ui, title: &str, color: Color32, selected: bool) -> Response {
    let font = FontId::proportional(13.0);
    let text_w = ui.fonts(|f| {
        f.layout_no_wrap(title.to_owned(), font.clone(), Color32::WHITE)
            .size()
            .x
    });
    let width = CHIP_PAD_X * 2.0 + CHIP_DOT + CHIP_DOT_GAP + text_w + 2.0;
    let (rect, response) = ui.allocate_exact_size(vec2(width, CHIP_HEIGHT), Sense::click());
    let hovered = response.hovered();

    let (fill, stroke) = if selected {
        (
            Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 42),
            Stroke::new(1.2_f32, color),
        )
    } else if hovered {
        (
            Color32::from_rgb(42, 47, 61),
            Stroke::new(1.0_f32, Color32::from_rgb(88, 97, 120)),
        )
    } else {
        (CARD, Stroke::new(1.0_f32, STROKE))
    };

    let painter = ui.painter();
    painter.rect(rect, Rounding::same(CHIP_HEIGHT * 0.5), fill, stroke);

    let cy = rect.center().y;
    let dot_center = pos2(rect.left() + CHIP_PAD_X + CHIP_DOT * 0.5, cy);
    if selected {
        painter.circle_filled(dot_center, CHIP_DOT * 0.5, color);
    } else {
        painter.circle_stroke(
            dot_center,
            CHIP_DOT * 0.5 - 0.6,
            Stroke::new(1.3_f32, color.gamma_multiply(0.85)),
        );
    }

    let text_color = if selected {
        Color32::from_rgb(244, 247, 252)
    } else {
        Color32::from_rgb(198, 204, 218)
    };
    let galley = painter.layout_no_wrap(title.to_owned(), font, text_color);
    painter.galley(
        pos2(
            rect.left() + CHIP_PAD_X + CHIP_DOT + CHIP_DOT_GAP,
            cy - galley.size().y * 0.5,
        ),
        galley,
        text_color,
    );
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// Top tab bar button.
fn tab_button(ui: &mut Ui, label: &str, selected: bool) -> Response {
    let font = FontId::proportional(TAB_BUTTON_FONT);
    let text_w = ui.fonts(|f| {
        f.layout_no_wrap(label.to_owned(), font.clone(), Color32::WHITE)
            .size()
            .x
    });
    let width = text_w + TAB_BUTTON_PAD_X * 2.0;
    let (rect, response) = ui.allocate_exact_size(vec2(width, TAB_BUTTON_HEIGHT), Sense::click());
    let painter = ui.painter();
    let rounding = Rounding {
        nw: 8.0,
        ne: 8.0,
        sw: 8.0,
        se: 8.0,
    };
    if selected {
        painter.rect_filled(rect, rounding, ACCENT_SOFT);
    } else if response.hovered() {
        painter.rect_filled(rect, rounding, Color32::from_rgb(34, 38, 50));
    }
    let color = if selected {
        Color32::from_rgb(150, 190, 255)
    } else if response.hovered() {
        TEXT
    } else {
        Color32::from_rgb(170, 178, 196)
    };
    let galley = painter.layout_no_wrap(label.to_owned(), font, color);
    painter.galley(
        pos2(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        color,
    );
    if selected {
        let bar = Rect::from_min_size(
            pos2(rect.left() + 12.0, rect.bottom() - 2.0),
            vec2(rect.width() - 24.0, 2.0),
        );
        painter.rect_filled(bar, Rounding::same(1.0), ACCENT);
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// Paint the app "logo" (four equalizer bars in a rounded tile).
pub fn paint_logo(painter: &egui::Painter, rect: Rect, radius: f32) {
    painter.rect_filled(rect, Rounding::same(radius), Color32::from_rgb(28, 38, 62));
    painter.rect_stroke(
        rect,
        Rounding::same(radius),
        Stroke::new(1.0_f32, Color32::from_rgb(66, 96, 158)),
    );
    let bars = [
        (0.38, Color32::from_rgb(92, 152, 255)),
        (0.80, Color32::from_rgb(74, 222, 128)),
        (0.56, Color32::from_rgb(255, 196, 64)),
        (0.94, Color32::from_rgb(244, 114, 182)),
    ];
    let pad = rect.width() * 0.22;
    let inner_w = rect.width() - pad * 2.0;
    let bar_w = (inner_w - 3.0 * (inner_w * 0.12)) / 4.0;
    let gap = (inner_w - bar_w * 4.0) / 3.0;
    let max_h = rect.height() - pad * 2.0;
    for (i, (h, color)) in bars.iter().enumerate() {
        let x = rect.left() + pad + i as f32 * (bar_w + gap);
        let bh = (max_h * h).max(2.0);
        let bar = Rect::from_min_size(pos2(x, rect.bottom() - pad - bh), vec2(bar_w, bh));
        painter.rect_filled(bar, Rounding::same((bar_w * 0.35).min(2.0)), *color);
    }
}

// ---------------------------------------------------------------------------
// Tabs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Devices,
    Settings,
    About,
}

impl Tab {
    pub const ALL: [Tab; 3] = [Tab::Devices, Tab::Settings, Tab::About];

    pub fn title(self) -> &'static str {
        match self {
            Tab::Devices => "Tracked Devices",
            Tab::Settings => "System Settings",
            Tab::About => "About / Credits",
        }
    }
}

// ---------------------------------------------------------------------------
// Content-fitted minimum size
// ---------------------------------------------------------------------------

const MIN_TAB_BAR_H: f32 = 10.0 + TAB_BUTTON_HEIGHT + 10.0;
const HEADER_MARGIN_Y: f32 = 12.0;
const HEADER_HEIGHT: f32 = 36.0;
const FOOTER_HEIGHT: f32 = 8.0 + 20.0 + 8.0;

fn ui_text_width(ctx: &egui::Context, text: &str, size: f32) -> f32 {
    ctx.fonts(|fonts| {
        fonts
            .layout_no_wrap(text.to_owned(), FontId::proportional(size), Color32::WHITE)
            .size()
            .x
    })
}

fn chip_width(ctx: &egui::Context, title: &str) -> f32 {
    CHIP_PAD_X * 2.0 + CHIP_DOT + CHIP_DOT_GAP + ui_text_width(ctx, title, 13.0) + 2.0
}

fn wrapped_chip_rows(widths: &[f32], avail: f32) -> usize {
    if widths.is_empty() {
        return 0;
    }
    let mut rows = 1;
    let mut x = 0.0f32;
    for &w in widths {
        if x > 0.0 && x + w > avail {
            rows += 1;
            x = w + CHIP_GAP;
        } else {
            x += w + CHIP_GAP;
        }
    }
    rows
}

/// Category card height for a given number of chip rows.
fn category_card_height(rows: usize) -> f32 {
    let rows = rows.max(1);
    CARD_MARGIN * 2.0
        + 16.0
        + 8.0
        + rows as f32 * CHIP_HEIGHT
        + (rows.saturating_sub(1)) as f32 * CHIP_GAP
}

fn category_of(id: &str) -> SensorCategory {
    if let Some(meta) = config::static_meta(id) {
        meta.category
    } else {
        SensorCategory::Storage
    }
}

/// Approximate heights of the tracker cards on the Tracked Devices tab (used
/// only for the content-fitted minimum window height; the page still scrolls
/// when the content is taller than the window).
const TRAY_BADGES_CARD_BASE_H: f32 = 150.0;
const TRAY_BADGE_ROW_H: f32 = 40.0;
/// Combined "Desktop Widget" card (Display Type + overlay toggle + reset +
/// saved position) below the sensor category cards in the left column.
const DESKTOP_WIDGET_CARD_H: f32 = 290.0;

fn tray_badges_card_height(rows: usize) -> f32 {
    TRAY_BADGES_CARD_BASE_H + rows as f32 * TRAY_BADGE_ROW_H
}

fn override_rows(config: &AppConfig, disk_ids: &[String]) -> Vec<String> {
    config.active_sensor_ids(disk_ids)
}

fn override_card_height(rows: usize) -> f32 {
    if rows == 0 {
        return CARD_MARGIN * 2.0 + 16.0 + 8.0 + 22.0;
    }
    CARD_MARGIN * 2.0 + 16.0 + 8.0 + rows as f32 * 30.0 + (rows.saturating_sub(1)) as f32 * 8.0
}

/// Compute the minimum inner size of the main window from its contents so no
/// control ever clips or overlaps at the minimum size.
///
/// `disk_ids` are the currently known disks (a placeholder disk is assumed
/// before the first telemetry snapshot arrives so the layout has room for it).
pub fn compute_min_size(ctx: &egui::Context, config: &AppConfig, disk_ids: &[String]) -> Vec2 {
    // ---- Width -------------------------------------------------------------
    let tab_inner: f32 = Tab::ALL
        .iter()
        .map(|t| ui_text_width(ctx, t.title(), TAB_BUTTON_FONT) + TAB_BUTTON_PAD_X * 2.0)
        .sum::<f32>()
        + TAB_GAP * (Tab::ALL.len() - 1) as f32;
    let tabs_w = tab_inner + 14.0 * 2.0 + 20.0;

    let title_w = ui_text_width(ctx, "Win11 Tray Monitor", 18.0).max(ui_text_width(
        ctx,
        "Real-time hardware telemetry on your taskbar",
        11.5,
    ));
    let header_w = PAGE_MARGIN_X * 2.0
        + 34.0
        + 12.0
        + title_w
        + 24.0
        + ui_text_width(ctx, "● 99 active sensors", 12.0)
        + 20.0;

    // Right column minimum width: override rows and the tracker cards.
    let override_row_w = CHIP_DOT
        + 6.0
        + OVERRIDE_TITLE_COL
        + OVERRIDE_EDIT_MIN
        + OVERRIDE_RESET_W
        + 16.0
        + CARD_MARGIN * 2.0;
    let display_row_w = ui_text_width(ctx, "Display Type", 13.0)
        + 20.0
        + ui_text_width(ctx, "Progress Ring", 13.5)
        + 56.0
        + CARD_MARGIN * 2.0;
    let max_chip_w = all_sensor_ids(disk_ids)
        .iter()
        .map(|id| chip_width(ctx, &sensor_title(id)))
        .fold(chip_width(ctx, "Disk C:"), f32::max);
    let column_w = 360.0f32
        .max(override_row_w)
        .max(display_row_w)
        .max(max_chip_w + CARD_MARGIN * 2.0 + 2.0);
    let columns_w = column_w * 2.0 + COLUMN_GAP + PAGE_MARGIN_X * 2.0 + 16.0;

    let min_w = tabs_w.max(header_w).max(columns_w).ceil();

    // ---- Height ------------------------------------------------------------
    // Left column: one card per sensor category, then the combined Desktop
    // Widget card (Display Type + overlay controls) below them.
    let col_inner_w = (min_w - PAGE_MARGIN_X * 2.0 - COLUMN_GAP) * 0.5 - CARD_MARGIN * 2.0;
    let mut left_h = 0.0f32;
    let ids = all_sensor_ids(disk_ids);
    for cat in SensorCategory::ALL {
        let widths: Vec<f32> = ids
            .iter()
            .filter(|id| category_of(id) == cat)
            .map(|id| chip_width(ctx, &sensor_title(id)))
            .collect();
        if widths.is_empty() {
            continue;
        }
        let rows = wrapped_chip_rows(&widths, col_inner_w);
        if left_h > 0.0 {
            left_h += CARD_GAP;
        }
        left_h += category_card_height(rows);
    }
    if left_h > 0.0 {
        left_h += CARD_GAP;
    }
    left_h += DESKTOP_WIDGET_CARD_H;

    // Right column: tray badges (+ override card in Text mode).
    let rows = override_rows(config, disk_ids).len();
    let mut right_h = tray_badges_card_height(rows);
    if config.display_type == DisplayType::Text {
        right_h += CARD_GAP + override_card_height(rows);
    }
    let cols_h = left_h.max(right_h);

    let chrome_h =
        HEADER_HEIGHT + HEADER_MARGIN_Y * 2.0 + MIN_TAB_BAR_H + FOOTER_HEIGHT + PAGE_MARGIN_Y * 2.0;
    let min_h = (chrome_h + cols_h + 10.0).ceil().max(560.0);
    vec2(min_w, min_h)
}

// ---------------------------------------------------------------------------
// MonitorApp
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct StatusMessage {
    pub text: String,
    pub is_error: bool,
    pub at: Instant,
}

pub struct MonitorApp {
    pub(crate) config: AppConfig,
    pub(crate) control: Arc<AppControl>,
    pub(crate) overlay: Arc<overlay_widget::OverlayShared>,
    pub(crate) worker: Arc<WorkerHandle>,
    pub(crate) snapshot_rx: crossbeam_channel::Receiver<TelemetrySnapshot>,
    pub(crate) snapshot: Option<TelemetrySnapshot>,
    pub(crate) known_disks: Vec<String>,
    pub(crate) active_tab: Tab,
    /// Tray resources kept alive for the lifetime of the app.
    pub(crate) tray: Option<tray_icon::TrayIcon>,
    pub(crate) tray_menu: Option<muda::Menu>,
    pub(crate) start_minimized: bool,
    pub(crate) first_frame: bool,
    pub(crate) config_dirty: bool,
    pub(crate) last_config_change: Instant,
    pub(crate) worker_tick_ms: u64,
    pub(crate) min_size: Vec2,
    /// Upper bound for the content-fitted minimum size: the desktop work area
    /// (minus the window frame) so tiny screens get a scrollable window instead
    /// of one that grows past the bottom of the display.
    pub(crate) max_window_size: Vec2,
    pub(crate) sent_min_size: Vec2,
    pub(crate) sent_initial_size: bool,
    pub(crate) status: Option<StatusMessage>,
}

impl MonitorApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        config: AppConfig,
        start_minimized: bool,
        max_window_size: Vec2,
    ) -> Self {
        let ctx = cc.egui_ctx.clone();
        apply_style(&ctx);

        let overlay_id = overlay_widget::overlay_viewport_id();

        // Background telemetry worker.
        let (worker, snapshot_rx) =
            crate::telemetry::spawn(config.tick_ms, ctx.clone(), overlay_id);
        let worker = Arc::new(worker);

        // Shared overlay state (read by the overlay viewport closure).
        let overlay = Arc::new(overlay_widget::OverlayShared::new(
            config.clone(),
            worker.latest(),
        ));

        let control = Arc::new(AppControl::new(ctx.clone(), overlay_id, worker.clone()));

        // Native context menu for the overlay widget (kept in a thread-local).
        overlay_widget::init_context_menu();

        // System tray icon with Open / Exit menu.
        let tray_menu = crate::build_context_menu();
        let icon = {
            let rgba = crate::make_icon_rgba(32);
            tray_icon::Icon::from_rgba(rgba, 32, 32).ok()
        };
        let mut builder = tray_icon::TrayIconBuilder::new()
            .with_id("win11-tray-monitor")
            .with_menu(Box::new(crate::build_context_menu()))
            .with_tooltip("Win11 Tray Monitor")
            .with_menu_on_left_click(false);
        if let Some(icon) = icon {
            builder = builder.with_icon(icon);
        }
        let tray = builder.build().ok();

        // Live readout icons in the notification area (independent of the
        // optional floating overlay widget).
        crate::tray_badge::install(config.clone(), worker.latest());

        // Event handlers run on the main thread but outside of `App::update`,
        // which is essential while the main window is hidden.
        {
            let control = control.clone();
            tray_icon::TrayIconEvent::set_event_handler(Some(
                move |event: tray_icon::TrayIconEvent| {
                    use tray_icon::{MouseButton, MouseButtonState, TrayIconEvent};
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        control.toggle_main();
                    }
                },
            ));
        }
        {
            let control = control.clone();
            muda::MenuEvent::set_event_handler(Some(move |event: muda::MenuEvent| {
                match event.id().as_ref() {
                    crate::MENU_OPEN => control.open_main(),
                    crate::MENU_EXIT => control.request_exit(),
                    _ => {}
                }
            }));
        }

        // NOTE: the content-fitted minimum size needs egui's fonts, which are
        // only available once `Context::run` has started — it is computed in
        // the first `update` call instead.
        let min_size = Vec2::ZERO;

        Self {
            config,
            control,
            overlay,
            worker,
            snapshot_rx,
            snapshot: None,
            known_disks: Vec::new(),
            active_tab: Tab::Devices,
            tray,
            tray_menu: Some(tray_menu),
            start_minimized,
            first_frame: true,
            config_dirty: false,
            last_config_change: Instant::now(),
            worker_tick_ms: 0, // initialised from config on the first frame
            min_size,
            max_window_size,
            sent_min_size: Vec2::ZERO,
            sent_initial_size: false,
            status: None,
        }
    }

    /// Number of sensors currently toggled on.
    pub(crate) fn active_count(&self) -> usize {
        self.config.active_sensor_ids(&self.known_disks).len()
    }

    /// Recompute the content-fitted minimum window size, bounded by the
    /// available work area (egui fonts must already be initialised).
    pub(crate) fn refresh_min_size(&mut self, ctx: &egui::Context) {
        let content = compute_min_size(ctx, &self.config, &self.known_disks);
        self.min_size = vec2(
            content.x.min(self.max_window_size.x),
            content.y.min(self.max_window_size.y),
        );
    }

    /// Record a change to the configuration: pushes it to the overlay and
    /// schedules a debounced save.
    pub(crate) fn config_changed(&mut self, ctx: &egui::Context) {
        self.config.sanitize();
        self.config_dirty = true;
        self.last_config_change = Instant::now();
        self.overlay.update_config(&self.config);
        crate::tray_badge::update_config(self.config.clone());
        // Toggling sensors changes the override list length (Text mode), so
        // the content-fitted minimum size may change as well.
        if self.min_size.x > 0.0 {
            self.refresh_min_size(ctx);
        }
        ctx.request_repaint_of(self.control.overlay_id);
        ctx.request_repaint_after(Duration::from_millis(400));
    }

    /// Persist the configuration immediately (used on hide and exit).
    pub(crate) fn save_config_now(&mut self) {
        if let Ok(pos) = self.overlay.pos.lock() {
            if let Some(saved) = pos.saved {
                self.config.overlay_pos = Some(saved);
            } else if pos.default_anchored {
                // Tray-anchored widget: no explicit position is stored so the
                // widget can follow the tray on future launches.
                self.config.overlay_pos = None;
            }
        }
        if let Err(err) = config::save(&self.config) {
            self.status = Some(StatusMessage {
                text: format!("Could not save config: {err}"),
                is_error: true,
                at: Instant::now(),
            });
        }
        self.config_dirty = false;
    }

    /// Show a transient status line in the footer (expires automatically).
    pub(crate) fn set_status(&mut self, text: impl Into<String>, is_error: bool) {
        self.status = Some(StatusMessage {
            text: text.into(),
            is_error,
            at: Instant::now(),
        });
    }

    fn hide_main_from_ui(&mut self, ctx: &egui::Context) {
        self.control.main_visible.store(false, Ordering::SeqCst);
        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        self.save_config_now();
    }

    fn ui_header(&self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::hover());
            paint_logo(ui.painter(), rect, 9.0);
            ui.add_space(4.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(
                    RichText::new("Win11 Tray Monitor")
                        .size(18.0)
                        .strong()
                        .color(TEXT),
                );
                ui.label(
                    RichText::new("Real-time hardware telemetry on your taskbar")
                        .size(11.5)
                        .color(MUTED),
                );
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let count = self.active_count();
                let (dot, text) = if count > 0 {
                    (SUCCESS, format!("● Widget: {count} active"))
                } else {
                    (MUTED, "○ Widget: no sensors".to_string())
                };
                Frame::none()
                    .fill(Color32::from_rgb(30, 35, 46))
                    .stroke(Stroke::new(1.0_f32, STROKE))
                    .rounding(Rounding::same(13.0))
                    .inner_margin(Margin::symmetric(12.0, 5.0))
                    .show(ui, |ui| {
                        ui.label(RichText::new(text).size(12.0).color(dot));
                    });
            });
        });
    }

    fn ui_tab_bar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = TAB_GAP;
            for tab in Tab::ALL {
                if tab_button(ui, tab.title(), self.active_tab == tab).clicked() {
                    self.active_tab = tab;
                }
            }
        });
    }

    fn ui_footer(&self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!(
                    "● Polling every {} ms  ·  tick {}",
                    self.config.tick_ms,
                    self.snapshot.as_ref().map(|s| s.seq).unwrap_or(0)
                ))
                .size(11.5)
                .color(MUTED),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let status = self
                    .status
                    .as_ref()
                    .filter(|s| s.at.elapsed() < Duration::from_secs(6));
                if let Some(status) = status {
                    let color = if status.is_error { DANGER } else { SUCCESS };
                    ui.label(RichText::new(&status.text).size(11.5).color(color));
                } else {
                    ui.label(
                        RichText::new(
                            "Drag the desktop widget to move it  ·  right-click for Open / Exit",
                        )
                        .size(11.5)
                        .color(MUTED),
                    );
                }
            });
        });
    }
}

fn apply_style(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG;
    visuals.window_fill = PANEL;
    visuals.extreme_bg_color = Color32::from_rgb(14, 16, 21);
    visuals.faint_bg_color = Color32::from_rgb(33, 37, 48);
    visuals.window_stroke = Stroke::new(1.0_f32, STROKE);
    visuals.widgets.noninteractive.bg_fill = CARD;
    visuals.widgets.noninteractive.weak_bg_fill = CARD;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, STROKE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT);

    visuals.widgets.inactive.bg_fill = CARD_SOFT;
    visuals.widgets.inactive.weak_bg_fill = CARD_SOFT;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, STROKE);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT);

    visuals.widgets.hovered.bg_fill = Color32::from_rgb(48, 55, 72);
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(48, 55, 72);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(96, 118, 166));
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);

    visuals.widgets.active.bg_fill = Color32::from_rgb(54, 84, 140);
    visuals.widgets.active.weak_bg_fill = Color32::from_rgb(54, 84, 140);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);

    visuals.widgets.open.bg_fill = CARD_SOFT;
    visuals.widgets.open.weak_bg_fill = CARD_SOFT;

    visuals.selection.bg_fill = Color32::from_rgb(42, 76, 140);
    visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.hyperlink_color = ACCENT;

    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = vec2(8.0, 8.0);
    style.spacing.button_padding = vec2(10.0, 5.0);
    style.spacing.interact_size.y = 24.0;
    style.spacing.combo_width = 170.0;
    style.text_styles.insert(
        egui::TextStyle::Body,
        FontId::new(13.0, egui::FontFamily::Proportional),
    );
    style.text_styles.insert(
        egui::TextStyle::Button,
        FontId::new(13.0, egui::FontFamily::Proportional),
    );
    style.text_styles.insert(
        egui::TextStyle::Small,
        FontId::new(11.5, egui::FontFamily::Proportional),
    );
    style.text_styles.insert(
        egui::TextStyle::Heading,
        FontId::new(20.0, egui::FontFamily::Proportional),
    );
    ctx.set_style(style);
}

impl eframe::App for MonitorApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // ---- Exit path -------------------------------------------------------
        if self.control.exiting.load(Ordering::SeqCst) {
            self.save_config_now();
            self.worker.shutdown();
            crate::tray_badge::shutdown();
            self.tray.take();
            self.tray_menu.take();
            // Do NOT cancel the close request; eframe closes the root viewport
            // and with it the whole event loop (including the overlay).
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }

        // ---- First frame / start minimized ------------------------------------
        if self.first_frame {
            self.first_frame = false;
            self.worker_tick_ms = self.config.tick_ms;
            if self.start_minimized {
                self.control.main_visible.store(false, Ordering::SeqCst);
                ctx.send_viewport_cmd(ViewportCommand::Visible(false));
                // Make sure the overlay still gets its first frame even though
                // the root window goes straight into hiding.
                ctx.request_repaint_of(self.control.overlay_id);
            } else {
                self.control.main_visible.store(true, Ordering::SeqCst);
            }
        }
        // Sync winit's visibility flag after the tray restored a hidden window
        // directly through Win32 `ShowWindow`.
        if self
            .control
            .pending_sync_visible
            .swap(false, Ordering::SeqCst)
        {
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            self.control.main_visible.store(true, Ordering::SeqCst);
        }

        // ---- Close / minimize -> hide into the system tray ---------------------
        let close_requested = ctx.input(|i| i.viewport().close_requested());
        let minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        if close_requested {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.hide_main_from_ui(ctx);
        } else if minimized && self.control.main_visible.load(Ordering::SeqCst) {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            self.hide_main_from_ui(ctx);
        }

        // ---- Drain telemetry snapshots ----------------------------------------
        while let Ok(snapshot) = self.snapshot_rx.try_recv() {
            self.snapshot = Some(snapshot);
        }
        let disks_now: Vec<String> = self
            .snapshot
            .as_ref()
            .map(|s| s.disks.clone())
            .unwrap_or_default();
        if disks_now != self.known_disks {
            self.known_disks = disks_now;
            self.refresh_min_size(ctx);
        }
        if self.min_size.x <= 0.0 {
            // First frame: egui's fonts are available now.
            self.refresh_min_size(ctx);
        }

        // ---- Remember the main window size -------------------------------------
        // Only record the restored ("normal") size: a maximized window reports
        // the full monitor size, which must not overwrite the saved size.
        let (inner_rect, maximized, minimized_now) = ctx.input(|i| {
            let vp = i.viewport();
            (
                vp.inner_rect,
                vp.maximized.unwrap_or(false),
                vp.minimized.unwrap_or(false),
            )
        });
        if let Some(rect) = inner_rect {
            let size = [rect.width(), rect.height()];
            if !maximized
                && !minimized_now
                && self.control.main_visible.load(Ordering::SeqCst)
                && size[0] > 200.0
                && size[1] > 150.0
                && ((self.config.window_size[0] - size[0]).abs() > 0.5
                    || (self.config.window_size[1] - size[1]).abs() > 0.5)
            {
                self.config.window_size = size;
                self.config_dirty = true;
                self.last_config_change = Instant::now();
            }
        }

        // ---- Pick up widget position saved by the overlay ----------------------
        if let Ok(pos) = self.overlay.pos.lock() {
            match pos.saved {
                Some(saved) => {
                    if self.config.overlay_pos != Some(saved) {
                        self.config.overlay_pos = Some(saved);
                        self.config_dirty = true;
                        self.last_config_change = Instant::now();
                    }
                }
                None if pos.default_anchored && self.config.overlay_pos.is_some() => {
                    // Reset to the tray-anchored default: drop the pinned position.
                    self.config.overlay_pos = None;
                    self.config_dirty = true;
                    self.last_config_change = Instant::now();
                }
                None => {}
            }
        }

        // ---- Main window UI -----------------------------------------------------
        egui::TopBottomPanel::top("header")
            .frame(
                Frame::none()
                    .fill(PANEL)
                    .inner_margin(Margin::symmetric(PAGE_MARGIN_X, HEADER_MARGIN_Y)),
            )
            .show(ctx, |ui| self.ui_header(ui));

        egui::TopBottomPanel::top("tab_bar")
            .frame(
                Frame::none()
                    .fill(PANEL)
                    .inner_margin(Margin::symmetric(14.0, 10.0)),
            )
            .show(ctx, |ui| self.ui_tab_bar(ui));

        egui::TopBottomPanel::bottom("footer")
            .frame(
                Frame::none()
                    .fill(PANEL)
                    .inner_margin(Margin::symmetric(PAGE_MARGIN_X, 8.0)),
            )
            .show(ctx, |ui| self.ui_footer(ui));

        egui::CentralPanel::default()
            .frame(Frame::none().fill(BG).inner_margin(Margin {
                left: PAGE_MARGIN_X,
                right: WINDOW_EDGE_MARGIN,
                top: PAGE_MARGIN_Y,
                bottom: PAGE_MARGIN_Y,
            }))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        // The scroll area reaches into the right page margin
                        // so its floating scroll bar hugs the window edge; the
                        // content column stops at the normal PAGE_MARGIN_X.
                        let content_w = (ui.available_width() - SCROLLBAR_GUTTER).max(0.0);
                        ui.allocate_ui_with_layout(
                            vec2(content_w, 0.0),
                            Layout::top_down(Align::LEFT),
                            |ui| {
                                ui.set_min_width(content_w);
                                ui.set_max_width(content_w);
                                match self.active_tab {
                                    Tab::Devices => self.ui_tab_devices(ui),
                                    Tab::Settings => self.ui_tab_settings(ui),
                                    Tab::About => self.ui_tab_about(ui),
                                }
                            },
                        );
                    });
            });

        // ---- Content-fitted minimum window size ---------------------------------
        if (self.min_size - self.sent_min_size).abs().max_elem() > 0.5 {
            ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(self.min_size));
            self.sent_min_size = self.min_size;
            // Make sure the window is at least as large as the new minimum.
            if !self.sent_initial_size {
                let wanted = vec2(
                    self.config.window_size[0].max(self.min_size.x),
                    self.config.window_size[1].max(self.min_size.y),
                );
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(wanted));
                self.sent_initial_size = true;
            } else if let Some(rect) = ctx.input(|i| i.viewport().inner_rect) {
                let cur = rect.size();
                if cur.x + 0.5 < self.min_size.x || cur.y + 0.5 < self.min_size.y {
                    ctx.send_viewport_cmd(ViewportCommand::InnerSize(vec2(
                        cur.x.max(self.min_size.x),
                        cur.y.max(self.min_size.y),
                    )));
                }
            }
        }

        // ---- Taskbar overlay (deferred viewport) --------------------------------
        // Skipping `show_viewport_deferred` closes the overlay window while it
        // is disabled; re-enabling it recreates the viewport at the saved spot.
        if self.config.show_overlay_widget && !self.control.exiting.load(Ordering::SeqCst) {
            let shared = self.overlay.clone();
            let builder = overlay_widget::viewport_builder(&shared);
            ctx.show_viewport_deferred(self.control.overlay_id, builder, move |ctx, _class| {
                overlay_widget::overlay_ui(ctx, &shared)
            });
        }

        // ---- Debounced configuration save ---------------------------------------
        if self.config_dirty {
            if self.last_config_change.elapsed() >= Duration::from_millis(350) {
                self.save_config_now();
            } else {
                ctx.request_repaint_after(Duration::from_millis(380));
            }
        }
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        // Transparent so the overlay viewport can draw rounded translucent
        // corners; the main window paints its own opaque background.
        [0.0, 0.0, 0.0, 0.0]
    }

    fn auto_save_interval(&self) -> Duration {
        Duration::from_secs(600)
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_config_now();
        // Join the telemetry worker so every PawnIO handle is closed before the
        // process (and driver) can be removed.
        self.worker.shutdown();
        // Remove the tray badge icons and timer first, then the main tray icon
        // and native menus.
        crate::tray_badge::shutdown();
        self.tray.take();
        self.tray_menu.take();
        // Do not let detached tray/winit threads keep the process alive.
        std::process::exit(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_min_size_fits_real_layouts() {
        let ctx = egui::Context::default();
        let mut measured = None;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            let disks: Vec<String> = ["C:", "D:", "E:", "F:", "G:"]
                .iter()
                .map(|s| s.to_string())
                .collect();
            let cfg = AppConfig::default();
            measured = Some(compute_min_size(ctx, &cfg, &disks));
        });
        let size = measured.expect("measured inside Context::run");
        eprintln!("compute_min_size (5 disks, Text mode) = {size:?}");
        // Wide enough for the two columns, bounded so it fits a 1080p desktop.
        assert!(
            size.x >= 760.0 && size.x <= 1366.0,
            "unexpected width {size:?}"
        );
        assert!(
            size.y >= 560.0 && size.y <= 1000.0,
            "unexpected height {size:?}"
        );

        // Bar Chart mode hides the override card, so the minimum cannot grow.
        let cfg_bar = AppConfig {
            display_type: DisplayType::BarChart,
            ..Default::default()
        };
        let mut measured_bar = None;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            measured_bar = Some(compute_min_size(ctx, &cfg_bar, &[]));
        });
        let bar = measured_bar.unwrap();
        eprintln!("compute_min_size (no disks, BarChart) = {bar:?}");
        assert!(bar.x >= 760.0 && bar.y >= 560.0, "too small {bar:?}");
    }
}

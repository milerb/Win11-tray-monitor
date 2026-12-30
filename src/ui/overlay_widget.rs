//! Borderless, transparent, always-on-top taskbar overlay viewport that
//! renders the single grouped widget for all enabled sensors.

use crate::config::{
    self, sensor_color, AppConfig, DisplayType, CPU_POWER, CPU_TEMP, CPU_USAGE, DISK_PREFIX,
    GPU_POWER, GPU_USAGE, MEMORY_USAGE, NET_ETH, NET_WIFI,
};
use crate::telemetry::network::format_network_speeds_compact;
use crate::telemetry::{SensorReading, TelemetrySnapshot};
use egui::{
    pos2, vec2, Color32, CursorIcon, FontId, Pos2, Rect, Rounding, Sense, Shape, Stroke, Vec2,
    ViewportBuilder, ViewportCommand, ViewportId,
};
use std::cell::RefCell;
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Window title of the overlay viewport (also used to find its HWND for the
/// native right-click menu).
pub const OVERLAY_TITLE: &str = "win11-tray-monitor-overlay";

/// Size the overlay window is created with. The overlay immediately measures
/// its real content and resizes itself on the first frame.
pub const INITIAL_OVERLAY_SIZE: Vec2 = Vec2::new(60.0, 32.0);

/// Stable id of the overlay viewport.
pub fn overlay_viewport_id() -> ViewportId {
    ViewportId::from_hash_of(OVERLAY_TITLE)
}

// ---------------------------------------------------------------------------
// Shared state between the main window, the telemetry worker and the overlay
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub struct OverlayState {
    /// Snapshot of the configuration relevant to the overlay.
    pub config: AppConfig,
    /// Current animated widget size in logical points.
    pub anim_size: Vec2,
    pub anim_initialized: bool,
    pub anim_last: Instant,
    /// Top-left position handed to the viewport builder (only changes on reset).
    pub builder_pos: Pos2,
    /// Set by "Reset Widget Position"; handled by the overlay on its next frame.
    pub pending_reset: bool,
}

#[derive(Debug)]
pub struct PosState {
    /// Last observed top-left corner of the overlay window (logical points).
    pub last: Pos2,
    /// Last position persisted to `config.json`. `None` while the widget
    /// follows the tray-anchored default position (never dragged / reset).
    pub saved: Option<[f32; 2]>,
    /// True while the widget tracks the default position next to the tray.
    pub default_anchored: bool,
    /// Layout signature used for the last default-position / clamp update.
    pub layout_key: Option<String>,
    /// True between a drag start and the matching pointer release.
    pub drag_active: bool,
    /// Top-left position observed when the current drag began.
    pub drag_origin: Pos2,
    /// Whether the widget was following the tray before the drag began.
    pub drag_was_default: bool,
}

pub struct OverlayShared {
    pub state: Mutex<OverlayState>,
    pub latest: Arc<Mutex<Option<TelemetrySnapshot>>>,
    pub pos: Mutex<PosState>,
}

impl OverlayShared {
    pub fn new(config: AppConfig, latest: Arc<Mutex<Option<TelemetrySnapshot>>>) -> Self {
        let saved_pos = config
            .overlay_pos
            .filter(|p| p[0].is_finite() && p[1].is_finite());
        let default_anchored = saved_pos.is_none();
        // Without a saved position the placeholder is replaced by the real
        // tray-anchored default position on the overlay's first frame.
        let builder_pos = match saved_pos {
            Some([x, y]) => pos2(x, y),
            None => pos2(120.0, 120.0),
        };
        Self {
            state: Mutex::new(OverlayState {
                config,
                anim_size: INITIAL_OVERLAY_SIZE,
                anim_initialized: false,
                anim_last: Instant::now(),
                builder_pos,
                pending_reset: false,
            }),
            latest,
            pos: Mutex::new(PosState {
                last: builder_pos,
                saved: saved_pos,
                default_anchored,
                layout_key: None,
                drag_active: false,
                drag_origin: builder_pos,
                drag_was_default: default_anchored,
            }),
        }
    }

    /// Push a new configuration snapshot (called by the main window whenever
    /// its settings change).
    pub fn update_config(&self, config: &AppConfig) {
        if let Ok(mut st) = self.state.lock() {
            st.config = config.clone();
        }
    }

    /// Request a snap-back of the widget next to the system tray.
    pub fn request_reset(&self) {
        if let Ok(mut st) = self.state.lock() {
            st.pending_reset = true;
        }
        if let Ok(mut pos) = self.pos.lock() {
            pos.saved = None;
            pos.default_anchored = true;
            pos.layout_key = None;
            pos.drag_active = false;
        }
    }
}

/// Viewport builder for the overlay. Only fields that never change during
/// normal operation are set here so egui does not re-issue window commands.
pub fn viewport_builder(shared: &Arc<OverlayShared>) -> ViewportBuilder {
    // Prefer a pinned position saved by the overlay (e.g. after a drag) so a
    // recreated overlay (toggled off and on again) reopens where it was.
    let saved = shared.pos.lock().ok().and_then(|p| p.saved);
    let pos = match saved {
        Some([x, y]) if x.is_finite() && y.is_finite() => pos2(x, y),
        _ => shared
            .state
            .lock()
            .map(|s| s.builder_pos)
            .unwrap_or(pos2(120.0, 120.0)),
    };
    ViewportBuilder::default()
        .with_title(OVERLAY_TITLE)
        .with_decorations(false)
        .with_transparent(true)
        .with_always_on_top()
        .with_taskbar(false)
        .with_resizable(false)
        .with_visible(true)
        .with_inner_size(INITIAL_OVERLAY_SIZE)
        .with_position(pos)
        .with_app_id("win11-tray-monitor-overlay")
}

// ---------------------------------------------------------------------------
// Layout constants & colours
// ---------------------------------------------------------------------------

const FONT_TEXT: f32 = 12.5;
const FONT_BAR: f32 = 12.0;
const FONT_GRAPH_LABEL: f32 = 10.5;

const PAD_X: f32 = 11.0;
const PAD_Y: f32 = 5.0;
const TEXT_HEIGHT: f32 = 30.0;
const TEXT_GAP: f32 = 13.0;
/// Vertical bar chart geometry: value on top, a track growing upward, label
/// below. One column per active sensor; the widget height is constant.
const BAR_COL_MIN_W: f32 = 36.0;
const BAR_TRACK_W: f32 = 12.0;
const BAR_TRACK_H: f32 = 54.0;
const BAR_VALUE_H: f32 = 15.0;
const BAR_LABEL_H: f32 = 15.0;
const BAR_INNER_GAP: f32 = 4.0;
const BAR_COL_GAP: f32 = 14.0;
/// Line-graph sparkline tiles and rounded ring-gauge tiles.
const TILE_W: f32 = 92.0;
const TILE_H: f32 = 44.0;
const RING_TILE_H: f32 = 56.0;
const RING_HEADER_H: f32 = 17.0;
const RING_RADIUS: f32 = 14.0;
const RING_STROKE: f32 = 5.0;
const TILE_GAP: f32 = 6.0;

const EMPTY_TEXT: &str = "No sensors tracked";
const PANEL_RADIUS: f32 = 10.0;

fn accent(id: &str) -> Color32 {
    let [r, g, b] = sensor_color(id);
    Color32::from_rgb(r, g, b)
}

fn muted() -> Color32 {
    Color32::from_rgb(150, 158, 176)
}

fn bright() -> Color32 {
    Color32::from_rgb(240, 243, 248)
}

fn dim() -> Color32 {
    Color32::from_rgb(118, 126, 144)
}

fn value_color(item: &OverlayItem) -> Color32 {
    if item.reading.value.is_some() {
        bright()
    } else {
        dim()
    }
}

fn panel_bg() -> Color32 {
    Color32::from_rgba_unmultiplied(17, 19, 25, 234)
}

fn panel_stroke() -> Stroke {
    Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 26))
}

// ---------------------------------------------------------------------------
// Widget items & sizing
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct OverlayItem {
    pub id: String,
    pub label: String,
    pub reading: SensorReading,
}

/// Build the list of items rendered by the widget, in canonical order.
pub fn build_items(config: &AppConfig, snapshot: Option<&TelemetrySnapshot>) -> Vec<OverlayItem> {
    let disk_ids: Vec<String> = snapshot.map(|s| s.disks.clone()).unwrap_or_default();
    config
        .active_sensor_ids(&disk_ids)
        .into_iter()
        .map(|id| {
            let reading = snapshot
                .map(|s| s.reading(&id))
                .unwrap_or_else(|| SensorReading::pending(&id));
            OverlayItem {
                label: config.display_name(&id),
                id,
                reading,
            }
        })
        .collect()
}

fn text_size(ctx: &egui::Context, text: &str, size: f32) -> Vec2 {
    ctx.fonts(|fonts| {
        fonts
            .layout_no_wrap(text.to_owned(), FontId::proportional(size), Color32::WHITE)
            .size()
    })
}

/// Width of the value readout shown above a bar-chart column. Network rates
/// use the compact form so a single column does not become overly wide.
fn bar_value_text(item: &OverlayItem) -> String {
    graph_value_text(item)
}

/// Column width for each item of the vertical bar chart: wide enough for the
/// label, the value readout and the bar track, with a sensible minimum.
fn bar_column_widths(items: &[OverlayItem], text_width: impl Fn(&str) -> f32) -> Vec<f32> {
    items
        .iter()
        .map(|it| {
            let label_w = text_width(&it.label);
            let value_w = text_width(&bar_value_text(it));
            label_w.max(value_w).max(BAR_TRACK_W).max(BAR_COL_MIN_W)
        })
        .collect()
}

/// Natural height of the vertical bar chart widget (constant for any count).
pub(crate) fn bar_chart_height() -> f32 {
    PAD_Y * 2.0 + BAR_VALUE_H + BAR_INNER_GAP + BAR_TRACK_H + BAR_INNER_GAP + BAR_LABEL_H
}

/// Target widget size for the given items and display type.
pub fn measure_target(
    ctx: &egui::Context,
    items: &[OverlayItem],
    display_type: DisplayType,
) -> Vec2 {
    if items.is_empty() {
        let w = text_size(ctx, EMPTY_TEXT, FONT_TEXT).x;
        return vec2((w + PAD_X * 2.0).ceil() + 1.0, TEXT_HEIGHT);
    }
    match display_type {
        DisplayType::Text => {
            let mut w = PAD_X * 2.0 + TEXT_GAP * (items.len() - 1) as f32;
            for it in items {
                w += text_size(ctx, &it.label, FONT_TEXT).x;
                w += text_size(ctx, &format!(": {}", it.reading.text), FONT_TEXT).x;
            }
            vec2(w.ceil() + 1.0, TEXT_HEIGHT)
        }
        DisplayType::BarChart => {
            let widths = bar_column_widths(items, |t| text_size(ctx, t, FONT_BAR).x);
            let w =
                PAD_X * 2.0 + widths.iter().sum::<f32>() + BAR_COL_GAP * (items.len() - 1) as f32;
            vec2(w.ceil() + 1.0, bar_chart_height().ceil())
        }
        DisplayType::LineGraph => {
            let w = PAD_X * 2.0 + items.len() as f32 * TILE_W + (items.len() - 1) as f32 * TILE_GAP;
            let h = PAD_Y * 2.0 + TILE_H;
            vec2(w.ceil() + 1.0, h.ceil())
        }
        DisplayType::ProgressRing => {
            let w = PAD_X * 2.0 + items.len() as f32 * TILE_W + (items.len() - 1) as f32 * TILE_GAP;
            let h = PAD_Y * 2.0 + RING_TILE_H;
            vec2(w.ceil() + 1.0, h.ceil())
        }
    }
}

/// Signature of everything that affects the widget's layout (not its values):
/// display type, sensor ids and labels. Used to decide when a tray-anchored
/// widget has to be re-placed or a user-positioned one re-clamped.
fn layout_key(config: &AppConfig, items: &[OverlayItem]) -> String {
    let mut key = config.display_type.label().to_string();
    for item in items {
        key.push('|');
        key.push_str(&item.id);
        key.push('=');
        key.push_str(&item.label);
    }
    key
}

// ---------------------------------------------------------------------------
// Value scaling helpers (pure, unit-tested)
// ---------------------------------------------------------------------------

/// Normalised 0..=1 fill/height for a sensor value.
pub fn bar_fraction(id: &str, value: f32, history: &[f32], history2: &[f32]) -> f32 {
    if !value.is_finite() {
        return 0.0;
    }
    let scale = match id {
        CPU_USAGE | MEMORY_USAGE | GPU_USAGE | CPU_TEMP => 100.0,
        CPU_POWER => 150.0,
        GPU_POWER => 450.0,
        NET_ETH | NET_WIFI => dynamic_peak(history, history2, 1.0),
        other if other.starts_with(DISK_PREFIX) => 100.0,
        _ => 100.0,
    };
    (value / scale).clamp(0.0, 1.0)
}

fn dynamic_peak(history: &[f32], history2: &[f32], floor: f32) -> f32 {
    history
        .iter()
        .chain(history2.iter())
        .copied()
        .filter(|v| v.is_finite())
        .fold(floor, f32::max)
}

/// Upper bound of the vertical graph axis for a sensor.
pub fn graph_scale_max(id: &str, history: &[f32], history2: &[f32]) -> f32 {
    let peak = dynamic_peak(history, history2, 0.0);
    match id {
        CPU_USAGE | MEMORY_USAGE | GPU_USAGE | CPU_TEMP => 100.0,
        CPU_POWER => 150.0f32.max(peak),
        GPU_POWER => 450.0f32.max(peak),
        NET_ETH | NET_WIFI => peak.max(1.0),
        other if other.starts_with(DISK_PREFIX) => 100.0,
        _ => 100.0f32.max(peak),
    }
}

/// Map a history buffer into plot coordinates (oldest left, newest right).
pub fn history_points(history: &[f32], plot: Rect, scale_max: f32) -> Vec<Pos2> {
    let history: Vec<f32> = history.iter().copied().filter(|v| v.is_finite()).collect();
    if history.is_empty() {
        return Vec::new();
    }
    let scale = if scale_max.is_finite() && scale_max > 0.0 {
        scale_max
    } else {
        1.0
    };
    let y_at = |v: f32| plot.bottom() - (v / scale).clamp(0.0, 1.0) * plot.height();
    if history.len() == 1 {
        // A single sample is drawn as a flat line so something is visible.
        let y = y_at(history[0]);
        return vec![pos2(plot.left(), y), pos2(plot.right(), y)];
    }
    let last = (history.len() - 1) as f32;
    history
        .iter()
        .enumerate()
        .map(|(i, v)| pos2(plot.left() + plot.width() * (i as f32 / last), y_at(*v)))
        .collect()
}

fn graph_value_text(item: &OverlayItem) -> String {
    if matches!(item.id.as_str(), NET_ETH | NET_WIFI) {
        if let (Some(down), Some(up)) = (item.reading.value, item.reading.secondary) {
            return format_network_speeds_compact(down as f64, up as f64);
        }
    }
    item.reading.text.clone()
}

// ---------------------------------------------------------------------------
// Painting
// ---------------------------------------------------------------------------

fn paint_text_left(
    painter: &egui::Painter,
    left_center: Pos2,
    text: &str,
    size: f32,
    color: Color32,
) -> f32 {
    let galley = painter.layout_no_wrap(text.to_owned(), FontId::proportional(size), color);
    let pos = pos2(left_center.x, left_center.y - galley.size().y * 0.5);
    let w = galley.size().x;
    painter.galley(pos, galley, color);
    w
}

fn paint_text_centered(
    painter: &egui::Painter,
    center: Pos2,
    text: &str,
    size: f32,
    color: Color32,
) {
    let galley = painter.layout_no_wrap(text.to_owned(), FontId::proportional(size), color);
    let pos = pos2(
        center.x - galley.size().x * 0.5,
        center.y - galley.size().y * 0.5,
    );
    painter.galley(pos, galley, color);
}

fn paint_text_row(painter: &egui::Painter, rect: Rect, items: &[OverlayItem]) {
    let cy = rect.center().y;
    let mut x = rect.left() + PAD_X;
    for (i, item) in items.iter().enumerate() {
        let label =
            painter.layout_no_wrap(item.label.clone(), FontId::proportional(FONT_TEXT), muted());
        let value_text = format!(": {}", item.reading.text);
        let value = painter.layout_no_wrap(
            value_text,
            FontId::proportional(FONT_TEXT),
            value_color(item),
        );
        let y = cy - label.size().y * 0.5;
        let label_w = label.size().x;
        let value_w = value.size().x;
        painter.galley(pos2(x, y), label, muted());
        x += label_w;
        painter.galley(pos2(x, y), value, value_color(item));
        x += value_w;
        if i + 1 < items.len() {
            let sep_x = x + TEXT_GAP * 0.5;
            painter.line_segment(
                [pos2(sep_x, cy - 6.0), pos2(sep_x, cy + 6.0)],
                Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 26)),
            );
            x += TEXT_GAP;
        }
    }
}

/// Fit "<sensor>: <value>" inside a tile header, shrinking the font and finally
/// eliding the value so the pair always stays grouped and never clips.
fn fit_tile_header(
    label: &str,
    value: &str,
    avail: f32,
    text_width: impl Fn(&str, f32) -> f32,
) -> (f32, String, String) {
    let mut value = format!(": {value}");
    let mut size = FONT_GRAPH_LABEL;
    while size > 8.0 && text_width(label, size) + text_width(&value, size) > avail {
        size -= 0.5;
    }
    let label_w = text_width(label, size);
    if label_w + text_width(&value, size) > avail {
        let mut elided = value.clone();
        while elided.len() > 2 && label_w + text_width(&format!("{elided}…"), size) > avail {
            elided.pop();
        }
        elided.push('…');
        value = elided;
    }
    (size, label.to_owned(), value)
}

/// Paint the sensor name and its value together as "<sensor>: <value>",
/// left-aligned in `tile` so adjacent sensors cannot be misread.
fn paint_tile_header(painter: &egui::Painter, tile: Rect, item: &OverlayItem, header_cy: f32) {
    let (size, label, value) = fit_tile_header(
        &item.label,
        &graph_value_text(item),
        tile.width() - 2.0,
        |text, size| text_size_of(painter, text, size),
    );
    let label_galley = painter.layout_no_wrap(label, FontId::proportional(size), muted());
    let value_galley = painter.layout_no_wrap(value, FontId::proportional(size), value_color(item));
    let y = header_cy - label_galley.size().y * 0.5;
    let label_w = label_galley.size().x;
    painter.galley(pos2(tile.left(), y), label_galley, muted());
    painter.galley(
        pos2(tile.left() + label_w, y),
        value_galley,
        value_color(item),
    );
}

fn paint_empty(painter: &egui::Painter, rect: Rect) {
    paint_text_left(
        painter,
        pos2(rect.left() + PAD_X, rect.center().y),
        EMPTY_TEXT,
        FONT_TEXT,
        muted(),
    );
}

fn paint_bar_chart(painter: &egui::Painter, rect: Rect, items: &[OverlayItem]) {
    let widths = bar_column_widths(items, |text| text_size_of(painter, text, FONT_BAR));
    let mut x = rect.left() + PAD_X;
    let content_top = rect.top() + PAD_Y;
    let value_cy = content_top + BAR_VALUE_H * 0.5;
    let track_top = content_top + BAR_VALUE_H + BAR_INNER_GAP;
    let track_bottom = track_top + BAR_TRACK_H;
    let label_cy = track_bottom + BAR_INNER_GAP + BAR_LABEL_H * 0.5;

    for (item, col_w) in items.iter().zip(widths.iter().copied()) {
        let center_x = x + col_w * 0.5;
        paint_text_centered(
            painter,
            pos2(center_x, value_cy),
            &bar_value_text(item),
            FONT_BAR,
            value_color(item),
        );

        // One vertical track per sensor; the accent fill grows upward from
        // the bottom proportionally to the current value.
        let track = Rect::from_min_max(
            pos2(center_x - BAR_TRACK_W * 0.5, track_top),
            pos2(center_x + BAR_TRACK_W * 0.5, track_bottom),
        );
        let radius = BAR_TRACK_W * 0.5;
        painter.rect_filled(
            track,
            Rounding::same(radius),
            Color32::from_rgba_unmultiplied(255, 255, 255, 20),
        );
        if let Some(value) = item.reading.value.filter(|v| v.is_finite()) {
            let frac = bar_fraction(
                &item.id,
                value,
                &item.reading.history,
                &item.reading.history2,
            )
            .clamp(0.0, 1.0);
            if frac > 0.0 {
                let fill_h = (BAR_TRACK_H * frac).max(3.0);
                let fill = Rect::from_min_max(
                    pos2(track.left(), track.bottom() - fill_h),
                    pos2(track.right(), track.bottom()),
                );
                painter.rect_filled(fill, Rounding::same(radius), accent(&item.id));
            }
        }

        paint_text_centered(
            painter,
            pos2(center_x, label_cy),
            &item.label,
            FONT_BAR,
            muted(),
        );
        x += col_w + BAR_COL_GAP;
    }
}

fn text_size_of(painter: &egui::Painter, text: &str, size: f32) -> f32 {
    painter
        .layout_no_wrap(text.to_owned(), FontId::proportional(size), Color32::WHITE)
        .size()
        .x
}

fn paint_graphs(painter: &egui::Painter, rect: Rect, items: &[OverlayItem]) {
    let mut x = rect.left() + PAD_X;
    for item in items {
        let tile = Rect::from_min_size(pos2(x, rect.top() + PAD_Y), vec2(TILE_W, TILE_H));
        let header_cy = tile.top() + 7.0;
        paint_tile_header(painter, tile, item, header_cy);

        let plot = Rect::from_min_max(
            pos2(tile.left(), tile.top() + 17.0),
            pos2(tile.right(), tile.bottom() - 1.0),
        );
        // Baseline.
        painter.line_segment(
            [
                pos2(plot.left(), plot.bottom()),
                pos2(plot.right(), plot.bottom()),
            ],
            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 16)),
        );

        let scale = graph_scale_max(&item.id, &item.reading.history, &item.reading.history2);
        let series: [(Color32, &[f32]); 2] = [
            (accent(&item.id), &item.reading.history),
            // Upload series only exists for network sensors.
            (
                Color32::from_rgb(226, 232, 240),
                if matches!(item.id.as_str(), NET_ETH | NET_WIFI) {
                    &item.reading.history2
                } else {
                    &[]
                },
            ),
        ];

        for (color, history) in series {
            let points = history_points(history, plot, scale);
            if points.len() >= 2 {
                painter.add(Shape::line(points, Stroke::new(1.6_f32, color)));
            }
        }

        x += TILE_W + TILE_GAP;
    }
}

/// Progress-ring mode: one tile per active sensor with its label, value and a
/// circular gauge that fills clockwise from 12 o'clock.
fn paint_ring_gauges(painter: &egui::Painter, rect: Rect, items: &[OverlayItem]) {
    let mut x = rect.left() + PAD_X;
    let track_color = Color32::from_rgb(72, 80, 98);
    for item in items {
        let tile = Rect::from_min_size(pos2(x, rect.top() + PAD_Y), vec2(TILE_W, RING_TILE_H));
        let header_cy = tile.top() + 8.0;
        paint_tile_header(painter, tile, item, header_cy);

        let center = pos2(
            tile.center().x,
            tile.top() + RING_HEADER_H + (RING_TILE_H - RING_HEADER_H) * 0.5,
        );
        painter.circle_stroke(center, RING_RADIUS, Stroke::new(RING_STROKE, track_color));

        if let Some(value) = item.reading.value.filter(|v| v.is_finite()) {
            let frac = bar_fraction(
                &item.id,
                value,
                &item.reading.history,
                &item.reading.history2,
            )
            .clamp(0.0, 1.0);
            if frac > 0.0 {
                let color = accent(&item.id);
                if frac >= 0.9999 {
                    painter.circle_stroke(center, RING_RADIUS, Stroke::new(RING_STROKE, color));
                } else {
                    let steps = ((frac * 64.0).ceil() as usize).max(2);
                    let mut points = Vec::with_capacity(steps + 1);
                    for i in 0..=steps {
                        let t = frac * (i as f32 / steps as f32);
                        let ang = -std::f32::consts::FRAC_PI_2 + t * std::f32::consts::TAU;
                        points.push(pos2(
                            center.x + RING_RADIUS * ang.cos(),
                            center.y + RING_RADIUS * ang.sin(),
                        ));
                    }
                    painter.add(Shape::line(points, Stroke::new(RING_STROKE, color)));
                }
            }
        }

        x += TILE_W + TILE_GAP;
    }
}

/// Paint the widget content for the given display type into `rect`.
fn paint_widget(painter: &egui::Painter, rect: Rect, items: &[OverlayItem], config: &AppConfig) {
    if items.is_empty() {
        paint_empty(painter, rect);
        return;
    }
    match config.display_type {
        DisplayType::Text => paint_text_row(painter, rect, items),
        DisplayType::BarChart => paint_bar_chart(painter, rect, items),
        DisplayType::LineGraph => paint_graphs(painter, rect, items),
        DisplayType::ProgressRing => paint_ring_gauges(painter, rect, items),
    }
}

// ---------------------------------------------------------------------------
// Overlay viewport UI (runs for the overlay's own viewport pass)
// ---------------------------------------------------------------------------

/// Entry point called from the deferred viewport closure.
pub fn overlay_ui(ctx: &egui::Context, shared: &Arc<OverlayShared>) {
    let my_viewport = ctx.viewport_id();

    // Never let Alt+F4 / close requests destroy the widget.
    if ctx.input(|i| i.viewport().close_requested()) {
        ctx.send_viewport_cmd(ViewportCommand::CancelClose);
    }

    let config = match shared.state.lock() {
        Ok(st) => st.config.clone(),
        Err(_) => AppConfig::default(),
    };
    let snapshot = shared.latest.lock().ok().and_then(|g| g.clone());
    let items = build_items(&config, snapshot.as_ref());
    let target = measure_target(ctx, &items, config.display_type);

    // ---- Reset / default tracking / clamping --------------------------------
    let ppp = ctx.pixels_per_point();
    let layout_key = layout_key(&config, &items);
    let outer_now = ctx.input(|i| i.viewport().outer_rect);
    let pointer_down = ctx.input(|i| i.pointer.any_down());

    let pending_reset = shared
        .state
        .lock()
        .map(|s| s.pending_reset)
        .unwrap_or(false);
    if pending_reset {
        if let Ok(mut st) = shared.state.lock() {
            st.pending_reset = false;
        }
    }
    if let Ok(mut pos) = shared.pos.lock() {
        if pending_reset {
            pos.default_anchored = true;
            pos.layout_key = None;
            pos.saved = None;
            pos.drag_active = false;
        }
        if pos.default_anchored {
            // Follow the tray: recompute only when the layout changes (not when
            // a value's text width changes), so the widget never drifts or
            // jitters horizontally between ticks.
            if pos.layout_key.as_deref() != Some(layout_key.as_str()) && !pointer_down {
                let new_pos = compute_default_position(target, ppp);
                let needs_move = outer_now
                    .map(|r| (r.min - new_pos).length() > 0.75)
                    .unwrap_or(true);
                if let Ok(mut st) = shared.state.lock() {
                    st.builder_pos = new_pos;
                }
                pos.last = new_pos;
                pos.saved = None;
                pos.layout_key = Some(layout_key.clone());
                if needs_move {
                    ctx.send_viewport_cmd(ViewportCommand::OuterPosition(new_pos));
                }
            }
        } else if !pointer_down && !pos.drag_active {
            // User-positioned widget: keep it inside the monitor work area.
            // This also runs when a value's text width changes or the widget
            // resizes, so it never drifts off-screen.
            let wanted = outer_now.map(|r| r.min).unwrap_or(pos.last);
            let clamped = clamp_to_work_area(wanted, target, ppp);
            if (clamped - wanted).length() > 0.75 {
                ctx.send_viewport_cmd(ViewportCommand::OuterPosition(clamped));
                pos.last = clamped;
                pos.saved = Some([clamped.x, clamped.y]);
                pos.layout_key = Some(layout_key.clone());
            } else if pos.layout_key.as_deref() != Some(layout_key.as_str()) {
                pos.last = wanted;
                pos.saved = Some([wanted.x, wanted.y]);
                pos.layout_key = Some(layout_key.clone());
            }
        }
    }

    // ---- Smooth size animation ---------------------------------------------
    let now = Instant::now();
    let (new_size, animating) = match shared.state.lock() {
        Ok(mut st) => {
            if !st.anim_initialized {
                st.anim_initialized = true;
                st.anim_size = target;
                st.anim_last = now;
                (target, false)
            } else {
                let dt = now
                    .saturating_duration_since(st.anim_last)
                    .as_secs_f32()
                    .clamp(0.001, 0.25);
                st.anim_last = now;
                let diff = target - st.anim_size;
                if diff.length() <= 0.4 {
                    st.anim_size = target;
                    (target, false)
                } else {
                    // Exponential easing: ~95 % of the way in ~0.2 s.
                    let alpha = 1.0 - (-dt / 0.06).exp();
                    st.anim_size += diff * alpha;
                    (st.anim_size, true)
                }
            }
        }
        Err(_) => (target, false),
    };

    let actual = ctx
        .input(|i| i.viewport().inner_rect.map(|r| r.size()))
        .unwrap_or(new_size);
    if (actual - new_size).abs().max_elem() > 0.5 {
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(new_size));
    }
    if animating {
        ctx.request_repaint_of(my_viewport);
    }

    // ---- Paint & interact ----------------------------------------------------
    let mut drag_started = false;
    let mut drag_stopped = false;
    egui::CentralPanel::default()
        .frame(egui::Frame::none())
        .show(ctx, |ui| {
            let (response, painter) =
                ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
            let rect = Rect::from_min_size(Pos2::ZERO, new_size);

            // Rounded translucent panel background (window itself is transparent).
            painter.rect(
                rect.shrink(0.5),
                Rounding::same(PANEL_RADIUS),
                panel_bg(),
                panel_stroke(),
            );
            self::paint_widget(&painter, rect, &items, &config);

            if response.drag_started() {
                drag_started = true;
                ctx.send_viewport_cmd(ViewportCommand::StartDrag);
            }
            if response.drag_stopped() {
                drag_stopped = true;
                ctx.request_repaint();
            }
            if response.secondary_clicked() {
                show_context_menu();
            }
            let cursor = if response.dragged() {
                CursorIcon::Grabbing
            } else {
                CursorIcon::Grab
            };
            let _ = response.on_hover_cursor(cursor);
        });

    // ---- Drag tracking & persistence -----------------------------------------
    // The tray-anchored widget never writes a position to the config; only an
    // actual user drag pins it to an explicit (work-area clamped) position.
    let outer_after = ctx.input(|i| i.viewport().outer_rect);
    let pointer_down_after = ctx.input(|i| i.pointer.any_down());
    if drag_started {
        if let Ok(mut pos) = shared.pos.lock() {
            pos.drag_was_default = pos.default_anchored;
            pos.drag_origin = pos.last;
            pos.drag_active = true;
            pos.default_anchored = false;
        }
    }
    if let Some(outer) = outer_after {
        let p = outer.min;
        if p.x.is_finite() && p.y.is_finite() && p.x.abs() < 100_000.0 && p.y.abs() < 100_000.0 {
            let mut to_save: Option<AppConfig> = None;
            let mut to_move: Option<Pos2> = None;
            if let Ok(mut pos) = shared.pos.lock() {
                pos.last = p;
                let finished = pos.drag_active && (!pointer_down_after || drag_stopped);
                if finished {
                    pos.drag_active = false;
                    if (p - pos.drag_origin).length() > 2.0 {
                        let clamped = clamp_to_work_area(p, target, ppp);
                        pos.default_anchored = false;
                        pos.saved = Some([clamped.x, clamped.y]);
                        pos.layout_key = Some(layout_key.clone());
                        if (clamped - p).length() > 0.75 {
                            to_move = Some(clamped);
                        }
                        let mut cfg = config.clone();
                        cfg.overlay_pos = Some([clamped.x, clamped.y]);
                        to_save = Some(cfg);
                    } else {
                        // A plain click must not pin the widget; restore the
                        // tray anchor if that is where the drag began.
                        pos.default_anchored = pos.drag_was_default;
                        if pos.default_anchored {
                            pos.layout_key = None;
                        }
                    }
                }
            }
            if let Some(new_pos) = to_move {
                ctx.send_viewport_cmd(ViewportCommand::OuterPosition(new_pos));
            }
            if let Some(cfg) = to_save {
                let _ = config::save(&cfg);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Context menu (right-click on the widget)
// ---------------------------------------------------------------------------

thread_local! {
    static OVERLAY_MENU: RefCell<Option<muda::Menu>> = const { RefCell::new(None) };
}

/// Create the native popup menu used for right-clicks on the overlay widget.
/// Must be called on the main thread.
pub fn init_context_menu() {
    OVERLAY_MENU.with(|cell| {
        *cell.borrow_mut() = Some(crate::build_context_menu());
    });
}

/// Show the native Open / Exit menu at the cursor, parented to the overlay.
pub fn show_context_menu() {
    #[cfg(windows)]
    {
        use windows::core::{w, PCWSTR};
        use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, GetWindowThreadProcessId};

        let Ok(hwnd) = (unsafe { FindWindowW(PCWSTR::null(), w!("win11-tray-monitor-overlay")) })
        else {
            return;
        };
        if hwnd.0.is_null() {
            return;
        }
        // Only show the native menu on our own overlay window.
        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut pid as *mut u32));
        }
        if pid != std::process::id() {
            return;
        }
        OVERLAY_MENU.with(|cell| {
            if let Some(menu) = cell.borrow().as_ref() {
                use muda::ContextMenu as _;
                unsafe {
                    menu.show_context_menu_for_hwnd(hwnd.0 as isize, None);
                }
            }
        });
    }
}

// ---------------------------------------------------------------------------
// Default position next to the Windows 11 system tray
// ---------------------------------------------------------------------------

/// Clamp a logical top-left corner so a widget of logical `size` stays inside
/// the work area of the monitor nearest to it.
pub fn clamp_to_work_area(pos: Pos2, size: Vec2, ppp: f32) -> Pos2 {
    let ppp = if ppp.is_finite() && ppp > 0.1 {
        ppp
    } else {
        1.0
    };
    let w_phys = (size.x * ppp).round().max(1.0);
    let h_phys = (size.y * ppp).round().max(1.0);

    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{POINT, RECT};
        use windows::Win32::Graphics::Gdi::{
            GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
        };

        unsafe {
            let center = POINT {
                x: (pos.x * ppp + w_phys * 0.5).round() as i32,
                y: (pos.y * ppp + h_phys * 0.5).round() as i32,
            };
            let monitor = MonitorFromPoint(center, MONITOR_DEFAULTTONEAREST);
            if monitor.0.is_null() {
                return pos;
            }
            let mut info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if !GetMonitorInfoW(monitor, &mut info).as_bool() {
                return pos;
            }
            let work: RECT = info.rcWork;
            let min_x = work.left as f32;
            let max_x = (work.right as f32 - w_phys).max(min_x);
            let min_y = work.top as f32;
            let max_y = (work.bottom as f32 - h_phys).max(min_y);
            let x = (pos.x * ppp).clamp(min_x, max_x);
            let y = (pos.y * ppp).clamp(min_y, max_y);
            pos2(x / ppp, y / ppp)
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (w_phys, h_phys);
        pos
    }
}

/// Compute where the widget should sit by default: just left of the system
/// tray, floating immediately above (or beside) the taskbar.
///
/// `size` and the returned position are in logical points for an overlay
/// window with scale factor `ppp`.
pub fn compute_default_position(size: Vec2, ppp: f32) -> Pos2 {
    let ppp = if ppp.is_finite() && ppp > 0.1 {
        ppp
    } else {
        1.0
    };
    let w_phys = (size.x * ppp).round().max(1.0);
    let h_phys = (size.y * ppp).round().max(1.0);

    #[cfg(windows)]
    {
        use windows::core::{w, PCWSTR};
        use windows::Win32::Foundation::{HWND, RECT};
        use windows::Win32::Graphics::Gdi::{
            GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
        };
        use windows::Win32::UI::WindowsAndMessaging::{
            FindWindowExW, FindWindowW, GetSystemMetrics, GetWindowRect, SystemParametersInfoW,
            SM_CXSCREEN, SM_CYSCREEN, SPI_GETWORKAREA, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
        };

        let physical: Option<(f32, f32)> = unsafe {
            let taskbar = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null())
                .ok()
                .filter(|h| !h.0.is_null());
            taskbar.and_then(|taskbar| {
                let mut tb = RECT::default();
                GetWindowRect(taskbar, &mut tb).ok()?;
                let tb_w = (tb.right - tb.left) as f32;
                let tb_h = (tb.bottom - tb.top) as f32;
                if tb_w <= 0.0 || tb_h <= 0.0 {
                    return None;
                }

                // Monitor bounds of the taskbar (physical pixels).
                let mut mon = RECT {
                    left: 0,
                    top: 0,
                    right: GetSystemMetrics(SM_CXSCREEN),
                    bottom: GetSystemMetrics(SM_CYSCREEN),
                };
                let monitor = MonitorFromWindow(taskbar, MONITOR_DEFAULTTONEAREST);
                if !monitor.0.is_null() {
                    let mut info = MONITORINFO {
                        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                        ..Default::default()
                    };
                    if GetMonitorInfoW(monitor, &mut info).as_bool() {
                        mon = info.rcMonitor;
                    }
                }

                // Tray notification area inside the taskbar (for alignment).
                let mut tray = tb;
                if let Ok(notify) =
                    FindWindowExW(taskbar, None::<&HWND>, w!("TrayNotifyWnd"), PCWSTR::null())
                {
                    if !notify.0.is_null() {
                        let mut r = RECT::default();
                        if GetWindowRect(notify, &mut r).is_ok() && r.right > r.left {
                            tray = r;
                        }
                    }
                }

                let gap = 4.0f32;
                if tb_w >= tb_h {
                    // Horizontal taskbar: along the bottom or top edge.
                    let dist_bottom = (mon.bottom - tb.bottom).abs();
                    let dist_top = (tb.top - mon.top).abs();
                    let on_bottom = dist_bottom <= dist_top;
                    let x = (tray.left as f32 - w_phys - 8.0)
                        .max(mon.left as f32 + gap)
                        .min((mon.right as f32 - w_phys - gap).max(mon.left as f32 + gap));
                    let y_min = mon.top as f32 + gap;
                    let y_max = (mon.bottom as f32 - h_phys - gap).max(y_min);
                    let y = if on_bottom {
                        tb.top as f32 - h_phys - gap
                    } else {
                        tb.bottom as f32 + gap
                    }
                    .clamp(y_min, y_max);
                    Some((x, y))
                } else {
                    // Vertical taskbar: along the left or right edge.
                    let dist_right = (mon.right - tb.right).abs();
                    let dist_left = (tb.left - mon.left).abs();
                    let on_right = dist_right <= dist_left;
                    let x = if on_right {
                        tb.left as f32 - w_phys - gap
                    } else {
                        tb.right as f32 + gap
                    };
                    let y = (tray.top as f32 - h_phys - gap)
                        .max(mon.top as f32 + gap)
                        .min((mon.bottom as f32 - h_phys - gap).max(mon.top as f32 + gap));
                    Some((x, y))
                }
            })
        };

        let (px, py) = physical.unwrap_or_else(|| unsafe {
            // Fallback: bottom-right corner of the primary work area.
            let mut work = RECT::default();
            let ok = SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                Some((&mut work as *mut RECT).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
            .is_ok();
            if ok && work.right > work.left && work.bottom > work.top {
                (
                    (work.right as f32 - w_phys - 10.0).max(work.left as f32),
                    (work.bottom as f32 - h_phys - 6.0).max(work.top as f32),
                )
            } else {
                (
                    (GetSystemMetrics(SM_CXSCREEN) as f32 - w_phys - 10.0).max(0.0),
                    (GetSystemMetrics(SM_CYSCREEN) as f32 - h_phys - 60.0).max(0.0),
                )
            }
        });

        pos2(px / ppp, py / ppp)
    }
    #[cfg(not(windows))]
    {
        let _ = (w_phys, h_phys);
        pos2(40.0, 40.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_points_map_to_plot_rect() {
        let plot = Rect::from_min_max(pos2(0.0, 0.0), pos2(100.0, 40.0));
        // Single sample -> flat line across the plot.
        let one = history_points(&[50.0], plot, 100.0);
        assert_eq!(one.len(), 2);
        assert!((one[0].y - 20.0).abs() < 1e-4);
        assert_eq!(one[0].x, 0.0);
        assert_eq!(one[1].x, 100.0);

        // Three samples spread evenly; 0 % sits on the bottom, 100 % on the top.
        let pts = history_points(&[0.0, 50.0, 100.0], plot, 100.0);
        assert_eq!(pts.len(), 3);
        assert!((pts[0].x - 0.0).abs() < 1e-4 && (pts[0].y - 40.0).abs() < 1e-4);
        assert!((pts[1].x - 50.0).abs() < 1e-4 && (pts[1].y - 20.0).abs() < 1e-4);
        assert!((pts[2].x - 100.0).abs() < 1e-4 && (pts[2].y - 0.0).abs() < 1e-4);

        // Values above the scale are clamped to the top, empty history is empty.
        let clamped = history_points(&[250.0, 10.0], plot, 100.0);
        assert_eq!(clamped[0].y, 0.0);
        assert!(history_points(&[], plot, 100.0).is_empty());
    }

    #[test]
    fn bar_fractions_follow_scale() {
        assert!((bar_fraction(CPU_USAGE, 25.0, &[], &[]) - 0.25).abs() < 1e-6);
        assert!((bar_fraction(CPU_TEMP, 62.0, &[], &[]) - 0.62).abs() < 1e-6);
        assert_eq!(bar_fraction(CPU_USAGE, 150.0, &[], &[]), 1.0);
        assert_eq!(bar_fraction(CPU_USAGE, -5.0, &[], &[]), 0.0);
        assert_eq!(bar_fraction(CPU_POWER, 75.0, &[], &[]), 0.5);
        assert_eq!(bar_fraction(GPU_POWER, 225.0, &[], &[]), 0.5);
        assert_eq!(bar_fraction("disk:C", 40.0, &[], &[]), 0.4);
        // Network bars scale against the observed peak.
        assert_eq!(
            bar_fraction(NET_ETH, 500.0, &[1000.0, 500.0], &[250.0]),
            0.5
        );
        assert_eq!(bar_fraction(NET_ETH, f32::NAN, &[1.0], &[]), 0.0);
    }

    #[test]
    fn graph_scale_rules() {
        assert_eq!(graph_scale_max(CPU_USAGE, &[10.0, 200.0], &[]), 100.0);
        assert_eq!(graph_scale_max(CPU_TEMP, &[60.0], &[]), 100.0);
        assert_eq!(graph_scale_max(GPU_POWER, &[200.0, 300.0], &[]), 450.0);
        assert_eq!(graph_scale_max(GPU_POWER, &[600.0], &[]), 600.0);
        assert_eq!(graph_scale_max(NET_ETH, &[100.0], &[900.0]), 900.0);
        assert_eq!(graph_scale_max(NET_ETH, &[], &[]), 1.0);
    }

    #[test]
    fn graph_value_text_uses_compact_network_units() {
        let mut reading = SensorReading::pending(NET_ETH);
        reading.value = Some(12_400_000.0);
        reading.secondary = Some(1_800_000.0);
        reading.text = "↓12.4 ↑1.8 MB/s".to_string();
        let item = OverlayItem {
            id: NET_ETH.to_string(),
            label: "ETH".to_string(),
            reading,
        };
        assert_eq!(graph_value_text(&item), "↓12.4M ↑1.8M");

        let mut cpu = SensorReading::pending(CPU_USAGE);
        cpu.value = Some(24.0);
        cpu.text = "24%".to_string();
        let item = OverlayItem {
            id: CPU_USAGE.to_string(),
            label: "CPU".to_string(),
            reading: cpu,
        };
        assert_eq!(graph_value_text(&item), "24%");
    }

    #[test]
    fn tile_header_groups_sensor_and_value() {
        // Approximate proportional glyph width for the pure fitting logic.
        let width = |text: &str, size: f32| text.len() as f32 * size * 0.55;

        let (size, label, value) = fit_tile_header("CPU", "24%", TILE_W - 2.0, width);
        assert_eq!(size, FONT_GRAPH_LABEL);
        assert_eq!(format!("{label}{value}"), "CPU: 24%");

        let (size, label, value) = fit_tile_header("ETH", "↓12.4M ↑1.8M", TILE_W - 2.0, width);
        assert!(size < FONT_GRAPH_LABEL);
        assert_eq!(label, "ETH");
        assert!(value.starts_with(": "));
        assert!(width(&label, size) + width(&value, size) <= TILE_W - 2.0);

        let (size, label, value) = fit_tile_header("Disk C", "238 GB / 476 GB", 60.0, width);
        assert_eq!(label, "Disk C");
        assert!(value.ends_with('…'));
        assert!(width(&label, size) + width(&value, size) <= 60.0);
    }

    #[test]
    fn build_items_respects_toggles_order_and_labels() {
        let mut cfg = AppConfig::default();
        cfg.set_enabled("disk:C", true);
        cfg.name_overrides
            .insert(CPU_USAGE.to_string(), "Proc".to_string());
        let snap = TelemetrySnapshot {
            seq: 1,
            readings: Default::default(),
            disks: vec!["disk:C".to_string()],
        };
        let items = build_items(&cfg, Some(&snap));
        let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
        let ids: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                CPU_USAGE,
                CPU_TEMP,
                MEMORY_USAGE,
                GPU_USAGE,
                "disk:C",
                NET_ETH
            ]
        );
        assert_eq!(labels, vec!["Proc", "TEMP", "RAM", "GPU", "Disk C", "ETH"]);
        // Pending readings before the first snapshot.
        let pending = build_items(&cfg, None);
        assert!(pending.iter().all(|i| i.reading.value.is_none()));
    }

    #[test]
    fn default_position_is_finite_and_on_screen() {
        let pos = compute_default_position(vec2(420.0, 30.0), 1.0);
        assert!(pos.x.is_finite() && pos.y.is_finite());
        assert!(pos.x > -10_000.0 && pos.y > -10_000.0);
        let pos_hi = compute_default_position(vec2(420.0, 30.0), 1.5);
        assert!(pos_hi.x.is_finite() && pos_hi.y.is_finite());
    }

    #[test]
    fn default_position_for_tall_widget_stays_visible() {
        // A tall widget (~237 pt) must stay fully inside the work area above
        // the taskbar.
        let size = vec2(320.0, 237.0);
        let pos = compute_default_position(size, 1.0);
        assert!(pos.x >= 0.0, "x={}", pos.x);
        assert!(pos.y >= 0.0, "y={}", pos.y);
        if let Some([work_w, work_h]) = crate::work_area_logical() {
            assert!(pos.y + size.y <= work_h + 0.01, "bottom={}", pos.y + size.y);
            assert!(pos.x + size.x <= work_w + 0.01, "right={}", pos.x + size.x);
        }
    }

    #[test]
    fn bar_chart_is_vertical_with_constant_height() {
        let ctx = egui::Context::default();
        let mut measured = None;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            let make = |count: usize| -> Vec<OverlayItem> {
                (0..count)
                    .map(|i| OverlayItem {
                        id: CPU_USAGE.to_string(),
                        label: format!("S{i}"),
                        reading: SensorReading::pending(CPU_USAGE),
                    })
                    .collect()
            };
            let two = measure_target(ctx, &make(2), DisplayType::BarChart);
            let many = measure_target(ctx, &make(11), DisplayType::BarChart);
            let single = measure_target(ctx, &make(1), DisplayType::ProgressRing);
            measured = Some((two, many, single));
        });
        let (two, many, ring) = measured.unwrap();
        // Height stays constant as sensors are added; width grows with columns.
        assert_eq!(two.y, bar_chart_height().ceil());
        assert_eq!(many.y, two.y);
        assert!(many.x > two.x, "two={two:?} many={many:?}");
        // Progress-ring tiles use their own taller height.
        assert_eq!(ring.y, (PAD_Y * 2.0 + RING_TILE_H).ceil());
    }

    #[test]
    fn layout_key_tracks_geometry_not_values() {
        let cfg = AppConfig::default();
        let mut snap = TelemetrySnapshot {
            seq: 1,
            readings: Default::default(),
            disks: Vec::new(),
        };
        let items_a = build_items(&cfg, Some(&snap));
        let key_a = layout_key(&cfg, &items_a);

        // Reading values/texts do not affect the key.
        let mut cpu = SensorReading::pending(CPU_USAGE);
        cpu.value = Some(97.0);
        cpu.text = "97%".to_string();
        snap.readings.insert(CPU_USAGE.to_string(), cpu);
        snap.seq = 2;
        let items_b = build_items(&cfg, Some(&snap));
        assert_eq!(layout_key(&cfg, &items_b), key_a);

        // Toggling a sensor, changing a label or the display type does.
        let mut cfg_more = cfg.clone();
        cfg_more.set_enabled(CPU_POWER, true);
        let items_more = build_items(&cfg_more, Some(&snap));
        assert_ne!(layout_key(&cfg_more, &items_more), key_a);

        let mut cfg_label = cfg.clone();
        cfg_label
            .name_overrides
            .insert(CPU_USAGE.to_string(), "Proc".to_string());
        let items_label = build_items(&cfg_label, Some(&snap));
        assert_ne!(layout_key(&cfg_label, &items_label), key_a);

        let cfg_bar = AppConfig {
            display_type: DisplayType::BarChart,
            ..cfg.clone()
        };
        assert_ne!(layout_key(&cfg_bar, &items_a), key_a);
    }

    #[test]
    fn all_display_modes_paint_without_panicking() {
        let ctx = egui::Context::default();
        let disks: Vec<String> = vec!["disk:C".to_string(), "disk:D".to_string()];
        let mut snap = TelemetrySnapshot {
            seq: 1,
            readings: Default::default(),
            disks: disks.clone(),
        };
        for id in [
            CPU_USAGE,
            CPU_TEMP,
            CPU_POWER,
            MEMORY_USAGE,
            GPU_USAGE,
            GPU_POWER,
            NET_ETH,
            NET_WIFI,
        ] {
            snap.readings
                .insert(id.to_string(), SensorReading::pending(id));
        }
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                for display_type in DisplayType::ALL {
                    let mut cfg = AppConfig {
                        display_type,
                        ..Default::default()
                    };
                    cfg.set_enabled(CPU_POWER, true);
                    cfg.set_enabled(GPU_POWER, true);
                    cfg.set_enabled(NET_WIFI, true);
                    cfg.set_enabled("disk:C", true);
                    cfg.set_enabled("disk:D", true);
                    let items = build_items(&cfg, Some(&snap));
                    let size = measure_target(ctx, &items, display_type);
                    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                    let painter = ui.painter_at(rect);
                    paint_widget(&painter, rect, &items, &cfg);
                }
            });
        });
    }
}

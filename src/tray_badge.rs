//! Live system-tray badge icons: each selected sensor is rendered into its own
//! small notification-area icon (text, fill bar, sparkline or progress ring),
//! mirroring the RTSS / MSI Afterburner tray readouts.
//!
//! Windows does not offer an API to add wide controls to the taskbar, so the
//! badges are ordinary notification-area icons whose bitmap is re-rendered on
//! every telemetry tick.

use crate::config::{
    self, AppConfig, DisplayType, CPU_POWER, CPU_TEMP, CPU_USAGE, DISK_PREFIX, GPU_POWER,
    GPU_USAGE, MEMORY_USAGE, NET_ETH, NET_WIFI,
};
use crate::telemetry::network::format_rate_compact;
use crate::telemetry::{SensorReading, TelemetrySnapshot};
use std::cell::RefCell;
use std::f32::consts::TAU;
use std::sync::{Arc, Mutex};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

/// Pixel size of the rendered tray badge bitmaps. Windows scales the HICON to
/// the taskbar's small-icon size (16 px at 100 %), so rendering at 2x keeps the
/// numbers and bars smooth on every DPI.
pub const TRAY_BADGE_ICON_SIZE: u32 = 32;

/// Short text painted into a "Number" badge, e.g. `23`, `62°`, `26W`, `↓12M`.
/// Percent signs are omitted to stay legible in a tiny square icon; the full
/// reading is always available in the icon tooltip.
pub fn compact_text(id: &str, reading: &SensorReading) -> String {
    let Some(value) = reading.value.filter(|v| v.is_finite()) else {
        return if reading.text == "…" || reading.text == "." {
            "…".to_string()
        } else {
            "N/A".to_string()
        };
    };
    match id {
        CPU_USAGE | MEMORY_USAGE | GPU_USAGE => format!("{:.0}", value.clamp(0.0, 100.0)),
        CPU_TEMP => format!("{:.0}°", value),
        CPU_POWER | GPU_POWER => format!("{:.0}W", value),
        NET_ETH | NET_WIFI => format!("↓{}", compact_rate(value as f64)),
        other if other.starts_with(DISK_PREFIX) => format!("{:.0}", value.clamp(0.0, 100.0)),
        _ => format!("{:.0}", value),
    }
}

/// Extra-short network rate for a 32 px badge: `12.4M` becomes `12M` once the
/// integer part has two digits, while small rates keep one decimal (`2.5G`).
fn compact_rate(bytes_per_sec: f64) -> String {
    let raw = format_rate_compact(bytes_per_sec);
    if let Some(dot) = raw.find('.') {
        if dot >= 2 {
            if let Some(unit_len) = raw[dot..]
                .char_indices()
                .find(|(_, c)| !c.is_ascii_digit() && *c != '.')
                .map(|(i, _)| i)
            {
                return format!("{}{}", &raw[..dot], &raw[dot + unit_len..]);
            }
        }
    }
    raw
}

/// Tooltip shown when hovering a badge icon.
pub fn tooltip_text(id: &str, reading: &SensorReading) -> String {
    format!("{}: {}", config::sensor_title(id), reading.text)
}

/// Render the RGBA bitmap of a badge icon. Every [`DisplayType`] has a
/// dedicated badge rendering so the tray style picker can offer the same
/// visualization types as the Display Type card:
/// - `Text`: colored compact value glyphs
/// - `BarChart`: one vertical bar on a dark tile that fills from the bottom
/// - `LineGraph`: sharp sparkline of the rolling history on a dark tile
/// - `ProgressRing`: rounded ring gauge that fills clockwise from the top
pub fn render_badge_rgba(
    id: &str,
    reading: &SensorReading,
    style: DisplayType,
    size: u32,
) -> Vec<u8> {
    match style {
        DisplayType::Text => {
            let text = compact_text(id, reading);
            let mask = text_mask(&text, size).unwrap_or_else(|| vec![0u8; (size * size) as usize]);
            let color = if reading.value.is_some() {
                config::sensor_color(id)
            } else {
                [190, 198, 214]
            };
            compose_text_rgba(&mask, size, color)
        }
        DisplayType::BarChart => render_bar_badge_rgba(id, reading, size),
        DisplayType::LineGraph => render_line_graph_rgba(id, reading, size),
        DisplayType::ProgressRing => render_ring_gauge_rgba(id, reading, size),
    }
}

// ---------------------------------------------------------------------------
// Pure software rendering helpers
// ---------------------------------------------------------------------------

fn blend_over(dst: &mut [u8], rgb: [u8; 3], alpha: f32) {
    let a = alpha.clamp(0.0, 1.0);
    if a <= 0.0 {
        return;
    }
    let dst_a = dst[3] as f32 / 255.0;
    let out_a = a + dst_a * (1.0 - a);
    if out_a <= 0.0 {
        dst[..4].fill(0);
        return;
    }
    for c in 0..3 {
        let s = rgb[c] as f32;
        let d = dst[c] as f32;
        dst[c] = ((s * a + d * dst_a * (1.0 - a)) / out_a)
            .round()
            .clamp(0.0, 255.0) as u8;
    }
    dst[3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
}

/// Signed-distance coverage of a rounded rectangle (1.0 at >= 0.5 px inside).
fn rounded_rect_coverage(px: f32, py: f32, x0: f32, y0: f32, x1: f32, y1: f32, radius: f32) -> f32 {
    let cx = (x0 + x1) * 0.5;
    let cy = (y0 + y1) * 0.5;
    let half_w = ((x1 - x0) * 0.5 - radius).max(0.0);
    let half_h = ((y1 - y0) * 0.5 - radius).max(0.0);
    let qx = (px - cx).abs() - half_w;
    let qy = (py - cy).abs() - half_h;
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    let inside = qx.max(qy).min(0.0);
    let sdf = outside + inside - radius;
    (0.5 - sdf).clamp(0.0, 1.0)
}

/// Draw a filled, anti-aliased rounded rectangle into an RGBA buffer.
#[allow(clippy::too_many_arguments)]
fn fill_rounded_rect(
    rgba: &mut [u8],
    size: u32,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    radius: f32,
    rgb: [u8; 3],
    alpha: f32,
) {
    let radius = radius
        .max(0.0)
        .min((x1 - x0).abs() * 0.5)
        .min((y1 - y0).abs() * 0.5);
    let px0 = (x0.floor() as i32 - 1).max(0);
    let py0 = (y0.floor() as i32 - 1).max(0);
    let px1 = (x1.ceil() as i32 + 1).min(size as i32);
    let py1 = (y1.ceil() as i32 + 1).min(size as i32);
    for y in py0..py1 {
        for x in px0..px1 {
            let cov = rounded_rect_coverage(x as f32 + 0.5, y as f32 + 0.5, x0, y0, x1, y1, radius);
            if cov > 0.0 {
                let idx = ((y as u32 * size + x as u32) * 4) as usize;
                blend_over(&mut rgba[idx..idx + 4], rgb, alpha * cov);
            }
        }
    }
}

/// Anti-aliased line segment with round caps/joins (used by the sparkline).
#[allow(clippy::too_many_arguments)]
fn draw_aa_segment(
    rgba: &mut [u8],
    size: u32,
    p0: (f32, f32),
    p1: (f32, f32),
    thickness: f32,
    rgb: [u8; 3],
    alpha: f32,
) {
    let half = thickness * 0.5;
    let (x0, y0) = p0;
    let (x1, y1) = p1;
    let pad = half + 1.0;
    let min_x = (x0.min(x1) - pad).floor().max(0.0) as i32;
    let max_x = (x0.max(x1) + pad).ceil().min(size as f32) as i32;
    let min_y = (y0.min(y1) - pad).floor().max(0.0) as i32;
    let max_y = (y0.max(y1) + pad).ceil().min(size as f32) as i32;
    let vx = x1 - x0;
    let vy = y1 - y0;
    let len2 = vx * vx + vy * vy;
    for y in min_y..max_y {
        for x in min_x..max_x {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let t = if len2 > 0.0 {
                (((px - x0) * vx + (py - y0) * vy) / len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let nx = x0 + vx * t;
            let ny = y0 + vy * t;
            let d = ((px - nx).powi(2) + (py - ny).powi(2)).sqrt();
            let cov = (half + 0.5 - d).clamp(0.0, 1.0);
            if cov > 0.0 {
                let idx = ((y as u32 * size + x as u32) * 4) as usize;
                blend_over(&mut rgba[idx..idx + 4], rgb, alpha * cov);
            }
        }
    }
}

/// Filled anti-aliased circle (round join / cap for the sparkline).
#[allow(clippy::too_many_arguments)]
fn fill_aa_circle(
    rgba: &mut [u8],
    size: u32,
    cx: f32,
    cy: f32,
    radius: f32,
    rgb: [u8; 3],
    alpha: f32,
) {
    let min_x = (cx - radius - 1.0).floor().max(0.0) as i32;
    let max_x = (cx + radius + 1.0).ceil().min(size as f32) as i32;
    let min_y = (cy - radius - 1.0).floor().max(0.0) as i32;
    let max_y = (cy + radius + 1.0).ceil().min(size as f32) as i32;
    for y in min_y..max_y {
        for x in min_x..max_x {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let d = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
            let cov = (radius + 0.5 - d).clamp(0.0, 1.0);
            if cov > 0.0 {
                let idx = ((y as u32 * size + x as u32) * 4) as usize;
                blend_over(&mut rgba[idx..idx + 4], rgb, alpha * cov);
            }
        }
    }
}

/// Dark rounded tile used behind the bar and line-graph badges. It nearly
/// fills the 32 px canvas so it survives Windows scaling the HICON down to the
/// 16 px notification-area size.
fn draw_badge_tile(rgba: &mut [u8], size: u32) {
    let sc = size as f32 / 32.0;
    let (tx0, ty0, tx1, ty1) = (1.5 * sc, 1.5 * sc, 30.5 * sc, 30.5 * sc);
    let radius = 7.0 * sc;
    fill_rounded_rect(rgba, size, tx0, ty0, tx1, ty1, radius, [14, 17, 24], 0.97);
    // Subtle outline: outer coverage minus an inset rounded rect.
    let border = 1.0 * sc;
    for y in 0..size {
        for x in 0..size {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let outer = rounded_rect_coverage(px, py, tx0, ty0, tx1, ty1, radius);
            let inner = rounded_rect_coverage(
                px,
                py,
                tx0 + border,
                ty0 + border,
                tx1 - border,
                ty1 - border,
                (radius - border).max(0.0),
            );
            let cov = (outer - inner).max(0.0);
            if cov > 0.0 {
                let idx = ((y * size + x) * 4) as usize;
                blend_over(&mut rgba[idx..idx + 4], [255, 255, 255], 0.24 * cov);
            }
        }
    }
}

/// Single-bar badge: dark tile with one vertical bar that fills from the
/// bottom proportionally to the current value (`bar_fraction`). No history
/// bars, so it stays clean at 16 px.
fn render_bar_badge_rgba(id: &str, reading: &SensorReading, size: u32) -> Vec<u8> {
    let mut rgba = vec![0u8; (size as usize) * (size as usize) * 4];
    let sc = size as f32 / 32.0;
    let accent = config::sensor_color(id);
    draw_badge_tile(&mut rgba, size);

    // Centered vertical track with room around it for the tile border.
    let track_x0 = 10.0 * sc;
    let track_x1 = 22.0 * sc;
    let track_top = 5.0 * sc;
    let track_bottom = 27.0 * sc;
    let track_h = track_bottom - track_top;
    let radius = 3.5 * sc;

    let value = reading.value.filter(|v| v.is_finite());
    let has_value = value.is_some();
    // Track: neutral faint slot when a reading exists, muted grey when the
    // sensor has no reading so the icon still reads as "bar, no data".
    if has_value {
        fill_rounded_rect(
            &mut rgba,
            size,
            track_x0,
            track_top,
            track_x1,
            track_bottom,
            radius,
            [255, 255, 255],
            0.14,
        );
    } else {
        fill_rounded_rect(
            &mut rgba,
            size,
            track_x0,
            track_top,
            track_x1,
            track_bottom,
            radius,
            [124, 132, 150],
            0.55,
        );
    }

    if let Some(v) = value {
        let frac =
            crate::ui::overlay_widget::bar_fraction(id, v, &reading.history, &reading.history2)
                .clamp(0.0, 1.0);
        if frac > 0.0 {
            let fill_h = (track_h * frac).max(2.5 * sc);
            let y0 = track_bottom - fill_h;
            fill_rounded_rect(
                &mut rgba,
                size,
                track_x0,
                y0,
                track_x1,
                track_bottom,
                radius,
                accent,
                1.0,
            );
        }
    }

    rgba
}

/// Line-graph badge: dark tile with a sharp sparkline through the rolling
/// history buffer (same scaling as the overlay Line Graph).
fn render_line_graph_rgba(id: &str, reading: &SensorReading, size: u32) -> Vec<u8> {
    let mut rgba = vec![0u8; (size as usize) * (size as usize) * 4];
    let sc = size as f32 / 32.0;
    let accent = config::sensor_color(id);
    draw_badge_tile(&mut rgba, size);

    let plot = egui::Rect::from_min_max(
        egui::pos2(5.5 * sc, 6.0 * sc),
        egui::pos2(26.5 * sc, 26.0 * sc),
    );
    let muted = [124u8, 132, 150];

    // Faint baseline along the bottom of the plot.
    draw_aa_segment(
        &mut rgba,
        size,
        (plot.left(), plot.bottom()),
        (plot.right(), plot.bottom()),
        1.0 * sc,
        [255, 255, 255],
        0.18,
    );

    let has_value = reading.value.filter(|v| v.is_finite()).is_some();
    let has_history = reading.history.iter().any(|v| v.is_finite());

    let points: Vec<egui::Pos2> = if has_history {
        let scale =
            crate::ui::overlay_widget::graph_scale_max(id, &reading.history, &reading.history2);
        crate::ui::overlay_widget::history_points(&reading.history, plot, scale)
    } else if has_value {
        // First tick before history was pushed: flat line at the current value.
        let scale = crate::ui::overlay_widget::graph_scale_max(id, &[], &reading.history2);
        crate::ui::overlay_widget::history_points(&[reading.value.unwrap()], plot, scale)
    } else {
        Vec::new()
    };

    let thickness = 2.2 * sc;
    if points.is_empty() {
        // Missing reading: muted flat line across the middle (never blank).
        let mid_y = plot.center().y;
        draw_aa_segment(
            &mut rgba,
            size,
            (plot.left(), mid_y),
            (plot.right(), mid_y),
            thickness,
            muted,
            0.8,
        );
        return rgba;
    }

    for pair in points.windows(2) {
        draw_aa_segment(
            &mut rgba,
            size,
            (pair[0].x, pair[0].y),
            (pair[1].x, pair[1].y),
            thickness,
            accent,
            1.0,
        );
    }
    // Round joins and caps.
    for p in &points {
        fill_aa_circle(&mut rgba, size, p.x, p.y, thickness * 0.5, accent, 1.0);
    }
    rgba
}

/// Rounded ring gauge badge: a hollow rounded ring whose accent arc fills
/// clockwise from 12 o'clock proportionally to the value. The unfilled part is
/// a dim track; no tile behind it, matching the reference tray icon.
fn render_ring_gauge_rgba(id: &str, reading: &SensorReading, size: u32) -> Vec<u8> {
    let mut rgba = vec![0u8; (size as usize) * (size as usize) * 4];
    let sc = size as f32 / 32.0;
    let center = size as f32 * 0.5;
    let ring_r = 12.0 * sc;
    let half_stroke = 2.0 * sc; // 4 px stroke at 32 px, 2 px after scaling to 16
    let accent = config::sensor_color(id);
    let track_color = [72u8, 80, 98];

    let value = reading.value.filter(|v| v.is_finite());
    let frac = value.map(|v| {
        crate::ui::overlay_widget::bar_fraction(id, v, &reading.history, &reading.history2)
            .clamp(0.0, 1.0)
    });

    for y in 0..size {
        for x in 0..size {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let dx = px - center;
            let dy = py - center;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist > ring_r + half_stroke + 1.0 {
                continue;
            }
            let idx = ((y * size + x) * 4) as usize;

            // Track: full dim ring.
            let track_cov = (half_stroke + 0.5 - (dist - ring_r).abs()).clamp(0.0, 1.0);
            if track_cov > 0.0 {
                let alpha = if frac.is_some() { 0.92 } else { 0.55 };
                blend_over(&mut rgba[idx..idx + 4], track_color, alpha * track_cov);
            }

            // Fill arc: clockwise from the top, with rounded ends.
            let Some(frac) = frac else { continue };
            if frac <= 0.0 {
                continue;
            }
            let d_to_arc = if frac >= 0.9999 {
                (dist - ring_r).abs()
            } else {
                // Angle measured clockwise from 12 o'clock, in [0, TAU).
                let ang = dx.atan2(-dy).rem_euclid(TAU);
                let sweep = frac * TAU;
                if ang <= sweep {
                    (dist - ring_r).abs()
                } else {
                    // Nearest point is one of the two rounded end caps.
                    let start = ((px - center).powi(2) + (py - (center - ring_r)).powi(2)).sqrt();
                    let ex = center + ring_r * sweep.sin();
                    let ey = center - ring_r * sweep.cos();
                    let end = ((px - ex).powi(2) + (py - ey).powi(2)).sqrt();
                    start.min(end)
                }
            };
            let fill_cov = (half_stroke + 0.5 - d_to_arc).clamp(0.0, 1.0);
            if fill_cov > 0.0 {
                blend_over(&mut rgba[idx..idx + 4], accent, fill_cov);
            }
        }
    }

    rgba
}

// ---------------------------------------------------------------------------
// Colored value text: dark halo + tinted glyphs
// ---------------------------------------------------------------------------

/// Turn a grayscale glyph coverage mask into a colored RGBA icon with a soft
/// dark outline so the digits stay readable on both dark and light taskbars.
fn compose_text_rgba(mask: &[u8], size: u32, color: [u8; 3]) -> Vec<u8> {
    let s = size as usize;
    let mut rgba = vec![0u8; s * s * 4];
    if mask.len() != s * s {
        return rgba;
    }
    for y in 0..s {
        for x in 0..s {
            let cov = mask[y * s + x] as f32 / 255.0;
            // 8-neighbourhood dilation for the shadow (1 px at 32 px, soft).
            let mut shadow = 0u8;
            for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    let nx = x as i32 + dx;
                    let ny = y as i32 + dy;
                    if nx >= 0 && ny >= 0 && (nx as usize) < s && (ny as usize) < s {
                        shadow = shadow.max(mask[ny as usize * s + nx as usize]);
                    }
                }
            }
            let shadow_a = (shadow as f32 / 255.0) * 0.55;
            let out_a = cov + shadow_a * (1.0 - cov);
            if out_a <= 0.0 {
                continue;
            }
            // Glyph over a black shadow: straight-alpha result.
            let idx = (y * s + x) * 4;
            for c in 0..3 {
                let lit = color[c] as f32 * cov;
                rgba[idx + c] = (lit / out_a).round().clamp(0.0, 255.0) as u8;
            }
            rgba[idx + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
    rgba
}

#[cfg(windows)]
fn text_mask(text: &str, size: u32) -> Option<Vec<u8>> {
    use std::ffi::c_void;
    use windows::core::w;
    use windows::Win32::Foundation::{COLORREF, RECT};
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, DrawTextW,
        SelectObject, SetBkMode, SetTextColor, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
        DIB_RGB_COLORS, DT_CALCRECT, DT_CENTER, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, RGBQUAD,
        TRANSPARENT,
    };

    if text.is_empty() || size == 0 {
        return None;
    }

    let s = size as i32;
    let wide: Vec<u16> = text.encode_utf16().collect();

    unsafe {
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return None;
        }

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: s,
                biHeight: -s,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            bmiColors: [RGBQUAD::default()],
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let bitmap = match CreateDIBSection(
            dc,
            &bmi,
            DIB_RGB_COLORS,
            &mut bits,
            None::<&windows::Win32::Foundation::HANDLE>,
            0,
        ) {
            Ok(bitmap) if !bits.is_null() => bitmap,
            Ok(bitmap) => {
                let _ = DeleteObject(bitmap);
                let _ = DeleteDC(dc);
                return None;
            }
            Err(_) => {
                let _ = DeleteDC(dc);
                return None;
            }
        };

        let old_bitmap = SelectObject(dc, bitmap);
        std::ptr::write_bytes(bits as *mut u8, 0, (size * size * 4) as usize);
        let _ = SetBkMode(dc, TRANSPARENT);
        let _ = SetTextColor(dc, COLORREF(0x00FF_FFFF));

        let make_font = |h: i32| {
            CreateFontW(
                -h,
                0,
                0,
                0,
                700,
                0,
                0,
                0,
                1,
                0,
                0,
                4, // ANTIALIASED_QUALITY: grayscale AA, no sub-pixel colour fringes
                0,
                w!("Segoe UI"),
            )
        };

        let measure = |h: i32| -> Option<(i32, i32)> {
            let font = make_font(h);
            if font.is_invalid() {
                return None;
            }
            let old = SelectObject(dc, font);
            let mut rc = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            let mut buf = wide.clone();
            DrawTextW(
                dc,
                &mut buf,
                &mut rc,
                DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX,
            );
            SelectObject(dc, old);
            let _ = DeleteObject(font);
            Some((rc.right - rc.left, rc.bottom - rc.top))
        };

        let max_h = ((size as f32) * 0.72).round().max(6.0) as i32;
        let min_h = ((size as f32) * 0.40).round().max(5.0) as i32;
        let min_h = min_h.min(max_h);
        let pad = ((size as f32) * 0.06).round().max(1.0) as i32;
        let max_w = s - pad * 2;

        let mut chosen = None;
        for h in (min_h..=max_h).rev() {
            if let Some((w, _)) = measure(h) {
                if w <= max_w {
                    chosen = Some(h);
                    break;
                }
            }
        }
        // Even the smallest font is too wide (long network rates): use it and
        // let DrawText clip the excess rather than dropping the badge.
        let chosen = chosen.unwrap_or(min_h);

        let font = make_font(chosen);
        if font.is_invalid() {
            SelectObject(dc, old_bitmap);
            let _ = DeleteObject(bitmap);
            let _ = DeleteDC(dc);
            return None;
        }
        let old_font = SelectObject(dc, font);

        // Center the measured glyph box vertically (DrawText's VCENTER centres
        // the line box, which leaves descender room digits do not use).
        let mut rc_measure = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        let mut buf = wide.clone();
        DrawTextW(
            dc,
            &mut buf,
            &mut rc_measure,
            DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX,
        );
        let text_w = rc_measure.right - rc_measure.left;
        let text_h = rc_measure.bottom - rc_measure.top;
        let mut rc = RECT {
            left: (s - text_w) / 2,
            top: (s - text_h) / 2,
            right: (s - text_w) / 2 + text_w,
            bottom: (s - text_h) / 2 + text_h,
        };
        let mut buf2 = wide.clone();
        DrawTextW(
            dc,
            &mut buf2,
            &mut rc,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );

        let pixels = std::slice::from_raw_parts(bits as *const u8, (size * size * 4) as usize);
        let mut mask = vec![0u8; (size * size) as usize];
        for (i, m) in mask.iter_mut().enumerate() {
            let b = pixels[i * 4];
            let g = pixels[i * 4 + 1];
            let r = pixels[i * 4 + 2];
            *m = r.max(g).max(b);
        }

        SelectObject(dc, old_font);
        let _ = DeleteObject(font);
        SelectObject(dc, old_bitmap);
        let _ = DeleteObject(bitmap);
        let _ = DeleteDC(dc);
        Some(mask)
    }
}

#[cfg(not(windows))]
fn text_mask(_text: &str, _size: u32) -> Option<Vec<u8>> {
    None
}

// ---------------------------------------------------------------------------
// Live tray badge manager
// ---------------------------------------------------------------------------

struct LiveBadge {
    id: String,
    icon: TrayIcon,
    tooltip: String,
    rgba: Vec<u8>,
    /// Cheap fingerprint of everything that affects the rendered icon so the
    /// expensive GDI text rendering only runs when a value actually changes.
    signature: String,
}

/// Fingerprint of the inputs that determine a badge's icon bitmap.
fn badge_signature(id: &str, reading: &SensorReading, style: DisplayType) -> String {
    let text = compact_text(id, reading);
    let value = reading
        .value
        .filter(|v| v.is_finite())
        .map(|v| format!("{v:.3}"))
        .unwrap_or_default();
    let series = |values: &[f32]| -> String {
        values
            .iter()
            .rev()
            .take(60)
            .filter(|v| v.is_finite())
            .map(|v| format!("{v:.2}"))
            .collect::<Vec<_>>()
            .join(",")
    };
    format!(
        "{style:?}|{text}|{value}|{}|{}",
        series(&reading.history),
        series(&reading.history2)
    )
}

/// Badges that should currently be visible: the master switch must be on, the
/// sensor must be an active sensor and selected in `config.tray_badges`.
/// Returned in canonical sensor order.
fn desired_badges(cfg: &AppConfig, disk_ids: &[String]) -> Vec<(String, DisplayType)> {
    if !cfg.show_tray_badges {
        return Vec::new();
    }
    cfg.active_sensor_ids(disk_ids)
        .into_iter()
        .filter_map(|id| cfg.tray_badges.get(&id).map(|style| (id, *style)))
        .collect()
}

/// Owns the notification-area icons for all configured tray badges and keeps
/// them in sync with the configuration and the latest telemetry snapshot.
#[derive(Default)]
pub struct TrayBadges {
    live: Vec<LiveBadge>,
}

impl TrayBadges {
    pub fn new() -> Self {
        Self { live: Vec::new() }
    }

    /// Reconcile the live tray icons with the current config + snapshot.
    pub fn sync(&mut self, cfg: &AppConfig, snapshot: Option<&TelemetrySnapshot>) {
        let disks: Vec<String> = snapshot.map(|s| s.disks.clone()).unwrap_or_default();
        let desired = desired_badges(cfg, &disks);

        // Drop icons that are no longer wanted (dropping removes the icon).
        self.live
            .retain(|badge| desired.iter().any(|(id, _)| id == &badge.id));

        for (id, style) in desired {
            let reading = snapshot
                .map(|s| s.reading(&id))
                .unwrap_or_else(|| SensorReading::pending(&id));
            let signature = badge_signature(&id, &reading, style);
            let tooltip = tooltip_text(&id, &reading);

            if let Some(live) = self.live.iter_mut().find(|b| b.id == id) {
                if live.signature != signature {
                    let rgba = render_badge_rgba(&id, &reading, style, TRAY_BADGE_ICON_SIZE);
                    if let Ok(icon) =
                        Icon::from_rgba(rgba.clone(), TRAY_BADGE_ICON_SIZE, TRAY_BADGE_ICON_SIZE)
                    {
                        if live.icon.set_icon(Some(icon)).is_ok() {
                            live.rgba = rgba;
                            live.signature = signature;
                        }
                    }
                }
                if live.tooltip != tooltip {
                    let _ = live.icon.set_tooltip(Some(tooltip.as_str()));
                    live.tooltip = tooltip;
                }
                continue;
            }

            let rgba = render_badge_rgba(&id, &reading, style, TRAY_BADGE_ICON_SIZE);
            let Ok(icon) =
                Icon::from_rgba(rgba.clone(), TRAY_BADGE_ICON_SIZE, TRAY_BADGE_ICON_SIZE)
            else {
                continue;
            };
            let builder = TrayIconBuilder::new()
                .with_id(format!("win11-tray-monitor-badge-{id}"))
                .with_menu(Box::new(crate::build_context_menu()))
                .with_tooltip(tooltip.as_str())
                .with_menu_on_left_click(false)
                .with_icon(icon);
            if let Ok(tray) = builder.build() {
                self.live.push(LiveBadge {
                    id,
                    icon: tray,
                    tooltip,
                    rgba,
                    signature,
                });
            }
        }
    }

    /// Remove every badge icon from the notification area.
    pub fn clear(&mut self) {
        self.live.clear();
    }
}

impl Drop for TrayBadges {
    fn drop(&mut self) {
        self.clear();
    }
}

// ---------------------------------------------------------------------------
// Main-thread refresh engine
// ---------------------------------------------------------------------------

struct BadgeEngine {
    badges: TrayBadges,
    config: AppConfig,
    latest: Arc<Mutex<Option<TelemetrySnapshot>>>,
    timer_ms: u64,
    /// Timer id generated by `SetTimer(NULL, 0, ...)`; required by `KillTimer`.
    timer_id: Option<usize>,
}

thread_local! {
    /// Lives on the UI thread because `tray_icon::TrayIcon` is `!Send`.
    static ENGINE: RefCell<Option<BadgeEngine>> = const { RefCell::new(None) };
}

#[cfg(windows)]
unsafe extern "system" fn badge_timer_proc(
    _hwnd: windows::Win32::Foundation::HWND,
    _msg: u32,
    _id: usize,
    _time: u32,
) {
    sync_now();
}

/// Returns the generated timer id so it can be cancelled later.
#[cfg(windows)]
fn start_timer(ms: u64) -> Option<usize> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::SetTimer;
    let id = unsafe {
        SetTimer(
            HWND::default(),
            0,
            ms.clamp(50, u32::MAX as u64) as u32,
            Some(badge_timer_proc),
        )
    };
    (id != 0).then_some(id)
}

#[cfg(not(windows))]
fn start_timer(_ms: u64) -> Option<usize> {
    None
}

#[cfg(windows)]
fn stop_timer(id: Option<usize>) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::KillTimer;
    if let Some(id) = id {
        unsafe {
            let _ = KillTimer(HWND::default(), id);
        }
    }
}

#[cfg(not(windows))]
fn stop_timer(_id: Option<usize>) {}

/// Reconcile the live badge icons with the installed config and the latest
/// telemetry snapshot. Safe to call from any main-thread callback.
pub fn sync_now() {
    ENGINE.with(|cell| {
        let Ok(mut guard) = cell.try_borrow_mut() else {
            return;
        };
        let Some(engine) = guard.as_mut() else {
            return;
        };
        let snapshot = engine.latest.lock().ok().and_then(|g| g.clone());
        engine.badges.sync(&engine.config, snapshot.as_ref());
    });
}

/// Install the badge engine and start refreshing it on the telemetry interval.
/// Must be called on the main/UI thread.
pub fn install(config: AppConfig, latest: Arc<Mutex<Option<TelemetrySnapshot>>>) {
    ENGINE.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut() {
            if let Some(old) = guard.as_mut() {
                stop_timer(old.timer_id);
            }
        }
    });
    let timer_ms = config.tick_ms.max(50);
    let timer_id = start_timer(timer_ms);
    ENGINE.with(|cell| {
        *cell.borrow_mut() = Some(BadgeEngine {
            badges: TrayBadges::new(),
            config,
            latest,
            timer_ms,
            timer_id,
        });
    });
    sync_now();
}

/// Push a changed configuration to the badge engine (and restart the timer if
/// the telemetry interval changed).
pub fn update_config(config: AppConfig) {
    let new_ms = config.tick_ms.max(50);
    let mut retime: Option<u64> = None;
    ENGINE.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut() {
            if let Some(engine) = guard.as_mut() {
                engine.config = config;
                if engine.timer_ms != new_ms {
                    engine.timer_ms = new_ms;
                    stop_timer(engine.timer_id);
                    engine.timer_id = None;
                    retime = Some(new_ms);
                }
            }
        }
    });
    if let Some(ms) = retime {
        let timer_id = start_timer(ms);
        ENGINE.with(|cell| {
            if let Ok(mut guard) = cell.try_borrow_mut() {
                if let Some(engine) = guard.as_mut() {
                    engine.timer_id = timer_id;
                }
            }
        });
    }
    sync_now();
}

/// Stop refreshing and remove every badge icon (called on application exit).
pub fn shutdown() {
    ENGINE.with(|cell| {
        let old = cell.borrow_mut().take();
        if let Some(engine) = old {
            stop_timer(engine.timer_id);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(id: &str, value: Option<f32>, text: &str) -> SensorReading {
        SensorReading {
            id: id.to_string(),
            value,
            secondary: None,
            text: text.to_string(),
            history: Vec::new(),
            history2: Vec::new(),
        }
    }

    #[test]
    fn compact_text_uses_short_units() {
        assert_eq!(
            compact_text(CPU_USAGE, &reading(CPU_USAGE, Some(23.4), "23%")),
            "23"
        );
        assert_eq!(
            compact_text(CPU_TEMP, &reading(CPU_TEMP, Some(62.0), "62°C")),
            "62°"
        );
        assert_eq!(
            compact_text(GPU_POWER, &reading(GPU_POWER, Some(26.0), "26W")),
            "26W"
        );
        assert_eq!(
            compact_text("disk:C", &reading("disk:C", Some(100.0), "100%")),
            "100"
        );
        assert_eq!(
            compact_text(CPU_USAGE, &reading(CPU_USAGE, None, "N/A")),
            "N/A"
        );
        assert_eq!(
            compact_text(CPU_USAGE, &SensorReading::pending(CPU_USAGE)),
            "…"
        );
        let net = compact_text(NET_ETH, &reading(NET_ETH, Some(12_400_000.0), "x"));
        assert_eq!(net, "↓12M");
    }

    #[test]
    fn tooltip_contains_title_and_full_value() {
        let r = reading(CPU_USAGE, Some(23.0), "23%");
        assert_eq!(tooltip_text(CPU_USAGE, &r), "CPU Utilization: 23%");
    }

    fn pixel(rgba: &[u8], size: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * size + x) * 4) as usize;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    }

    fn count_pixels(rgba: &[u8], f: impl Fn(&[u8; 4]) -> bool) -> usize {
        rgba.as_chunks::<4>().0.iter().filter(|p| f(p)).count()
    }

    #[test]
    fn value_badge_renders_visible_colored_glyphs() {
        let r = reading(CPU_USAGE, Some(23.0), "23%");
        let rgba = render_badge_rgba(CPU_USAGE, &r, DisplayType::Text, TRAY_BADGE_ICON_SIZE);
        assert_eq!(
            rgba.len(),
            (TRAY_BADGE_ICON_SIZE * TRAY_BADGE_ICON_SIZE * 4) as usize
        );
        let pixels = rgba.as_chunks::<4>().0;
        let lit = pixels.iter().filter(|p| p[3] > 40).count();
        assert!(lit > 20, "expected visible glyph pixels, got {lit}");
        // Glyph pixels carry the CPU accent color (blue dominant).
        let colored = pixels.iter().filter(|p| p[3] > 180 && p[2] > p[0]).count();
        assert!(
            colored > 10,
            "expected blue-tinted glyph pixels, got {colored}"
        );
        // Corners stay transparent.
        assert_eq!(rgba[3], 0);
    }

    #[test]
    fn na_badge_still_renders_text() {
        let r = reading(CPU_TEMP, None, "N/A");
        let rgba = render_badge_rgba(CPU_TEMP, &r, DisplayType::Text, TRAY_BADGE_ICON_SIZE);
        let lit = rgba.as_chunks::<4>().0.iter().filter(|p| p[3] > 40).count();
        assert!(lit > 20, "expected visible N/A glyph pixels, got {lit}");
    }

    #[test]
    fn bar_badge_is_a_single_fill_bar() {
        let mut high = reading(GPU_USAGE, Some(75.0), "75%");
        high.history = vec![10.0, 25.0, 55.0, 75.0];
        let rgba = render_badge_rgba(
            GPU_USAGE,
            &high,
            DisplayType::BarChart,
            TRAY_BADGE_ICON_SIZE,
        );
        assert_eq!(
            rgba.len(),
            (TRAY_BADGE_ICON_SIZE * TRAY_BADGE_ICON_SIZE * 4) as usize
        );
        // Center is covered by the dark tile.
        assert!(pixel(&rgba, TRAY_BADGE_ICON_SIZE, 16, 16)[3] > 180);
        // Corner stays transparent.
        assert_eq!(rgba[3], 0);
        // One centered bar: green fill in the lower part, track above it.
        let is_green = |p: &[u8; 4]| p[3] > 120 && p[1] > p[0] && p[1] > 150;
        let green = count_pixels(&rgba, is_green);
        assert!(green > 30, "expected green bar pixels, got {green}");
        assert!(is_green(&pixel(&rgba, TRAY_BADGE_ICON_SIZE, 16, 24)));
        assert!(!is_green(&pixel(&rgba, TRAY_BADGE_ICON_SIZE, 16, 7)));
        // Side columns inside the tile stay dark (no mini history bars).
        assert!(!is_green(&pixel(&rgba, TRAY_BADGE_ICON_SIZE, 7, 24)));

        // The bar grows proportionally with the value.
        let mut low = reading(GPU_USAGE, Some(20.0), "20%");
        low.history = high.history.clone();
        let low_rgba =
            render_badge_rgba(GPU_USAGE, &low, DisplayType::BarChart, TRAY_BADGE_ICON_SIZE);
        let low_green = count_pixels(&low_rgba, is_green);
        assert!(
            low_green < green && low_green > 0,
            "low={low_green} high={green}"
        );
        assert!(!is_green(&pixel(&low_rgba, TRAY_BADGE_ICON_SIZE, 16, 12)));
        // A zero reading still shows the tile and its track/stub.
        let zero = reading(GPU_USAGE, Some(0.0), "0%");
        let zero_rgba = render_badge_rgba(
            GPU_USAGE,
            &zero,
            DisplayType::BarChart,
            TRAY_BADGE_ICON_SIZE,
        );
        assert!(pixel(&zero_rgba, TRAY_BADGE_ICON_SIZE, 16, 16)[3] > 180);
    }

    #[test]
    fn bar_badge_handles_missing_values() {
        let r = reading(GPU_USAGE, None, "N/A");
        let rgba = render_badge_rgba(GPU_USAGE, &r, DisplayType::BarChart, TRAY_BADGE_ICON_SIZE);
        let opaque = count_pixels(&rgba, |p| p[3] > 100);
        assert!(opaque > 100, "tile should still render, got {opaque}");
        let accent = count_pixels(&rgba, |p| p[3] > 120 && p[1] > p[0] && p[1] > 150);
        assert_eq!(accent, 0, "missing reading must not draw a value fill");
    }

    #[test]
    fn line_graph_badge_renders_sparkline() {
        let mut r = reading(GPU_USAGE, Some(60.0), "60%");
        r.history = vec![10.0, 40.0, 20.0, 80.0, 60.0];
        let rgba = render_badge_rgba(GPU_USAGE, &r, DisplayType::LineGraph, TRAY_BADGE_ICON_SIZE);
        // Tile covers the centre, corner transparent.
        assert!(pixel(&rgba, TRAY_BADGE_ICON_SIZE, 16, 16)[3] > 180);
        assert_eq!(rgba[3], 0);
        // Green GPU sparkline pixels are drawn across the tile.
        let green = count_pixels(&rgba, |p| p[3] > 120 && p[1] > p[0] && p[1] > 150);
        assert!(green > 25, "expected green sparkline pixels, got {green}");

        let missing = reading(GPU_USAGE, None, "N/A");
        let rgba_missing = render_badge_rgba(
            GPU_USAGE,
            &missing,
            DisplayType::LineGraph,
            TRAY_BADGE_ICON_SIZE,
        );
        assert!(count_pixels(&rgba_missing, |p| p[3] > 100) > 100);
        let green_missing =
            count_pixels(&rgba_missing, |p| p[3] > 120 && p[1] > p[0] && p[1] > 150);
        assert_eq!(green_missing, 0);
    }

    #[test]
    fn ring_gauge_badge_fills_proportionally() {
        let mut high = reading(GPU_USAGE, Some(75.0), "75%");
        high.history = vec![50.0, 75.0];
        let rgba = render_badge_rgba(
            GPU_USAGE,
            &high,
            DisplayType::ProgressRing,
            TRAY_BADGE_ICON_SIZE,
        );
        // No tile: corners and the hollow centre stay transparent.
        assert_eq!(pixel(&rgba, TRAY_BADGE_ICON_SIZE, 0, 0)[3], 0);
        assert_eq!(pixel(&rgba, TRAY_BADGE_ICON_SIZE, 16, 16)[3], 0);
        let is_green = |p: &[u8; 4]| p[3] > 120 && p[1] > p[0] && p[1] > 150;
        let track = count_pixels(&rgba, |p| p[3] > 120 && !is_green(p));
        let high_green = count_pixels(&rgba, is_green);
        assert!(
            high_green > 50,
            "expected green arc pixels, got {high_green}"
        );
        assert!(track > 50, "expected dim ring track pixels, got {track}");
        // Ring pixels sit on the circle: the unfilled top-left is dim track.
        let gap = pixel(&rgba, TRAY_BADGE_ICON_SIZE, 7, 7);
        assert!(gap[3] > 100, "unfilled ring track should be visible");
        assert!(!is_green(&gap));

        let mut low = reading(GPU_USAGE, Some(25.0), "25%");
        low.history = high.history.clone();
        let low_rgba = render_badge_rgba(
            GPU_USAGE,
            &low,
            DisplayType::ProgressRing,
            TRAY_BADGE_ICON_SIZE,
        );
        let low_green = count_pixels(&low_rgba, is_green);
        assert!(
            low_green > 0 && low_green < high_green,
            "low={low_green} high={high_green}"
        );

        // Missing reading: muted track ring only, no accent fill.
        let missing = reading(GPU_USAGE, None, "N/A");
        let missing_rgba = render_badge_rgba(
            GPU_USAGE,
            &missing,
            DisplayType::ProgressRing,
            TRAY_BADGE_ICON_SIZE,
        );
        assert!(count_pixels(&missing_rgba, |p| p[3] > 100) > 100);
        assert_eq!(count_pixels(&missing_rgba, is_green), 0);
    }

    #[test]
    fn every_style_renders_a_visible_badge() {
        let mut r = reading(CPU_USAGE, Some(42.0), "42%");
        r.history = vec![10.0, 20.0, 42.0];
        for style in DisplayType::ALL {
            let rgba = render_badge_rgba(CPU_USAGE, &r, style, TRAY_BADGE_ICON_SIZE);
            let lit = count_pixels(&rgba, |p| p[3] > 60);
            assert!(lit > 30, "{style:?} rendered only {lit} visible pixels");
        }
    }

    #[test]
    fn master_switch_hides_all_badges() {
        let disks = vec!["disk:C".to_string()];
        let mut cfg = AppConfig::default();
        let ids: Vec<String> = desired_badges(&cfg, &disks)
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        // Canonical order with the default selection (Ethernet is not picked).
        assert_eq!(ids, vec![CPU_USAGE, CPU_TEMP, MEMORY_USAGE, GPU_USAGE]);

        // Turning the master switch off removes every badge but keeps the
        // per-sensor selection intact for when it is turned back on.
        cfg.show_tray_badges = false;
        assert!(desired_badges(&cfg, &disks).is_empty());
        assert_eq!(cfg.tray_badges.len(), 4);

        // Disabled sensors never get a badge even if selected.
        cfg.show_tray_badges = true;
        cfg.set_enabled(CPU_TEMP, false);
        let ids: Vec<String> = desired_badges(&cfg, &disks)
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        assert_eq!(ids, vec![CPU_USAGE, MEMORY_USAGE, GPU_USAGE]);
    }
}

//! Win11 Tray Monitor — entry point, system tray icon & native context menu,
//! eframe options and `--minimized` startup handling.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod telemetry;
mod tray_badge;
mod ui;

use egui::{ViewportCommand, ViewportId};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use telemetry::WorkerHandle;
use ui::overlay_widget;
use ui::MonitorApp;

/// Title of the main configuration window (also used to locate its HWND).
pub const ROOT_TITLE: &str = "Win11 Tray Monitor";
/// Named mutex held for the lifetime of the process. Inno Setup's `AppMutex`
/// uses the same name to detect a running instance.
#[cfg(windows)]
pub const INSTANCE_MUTEX_NAME: &str = r"Local\Win11TrayMonitorMutex";
/// `muda` menu id of the "Open" item.
pub const MENU_OPEN: &str = "open";
/// `muda` menu id of the "Exit" item.
pub const MENU_EXIT: &str = "exit";

/// Build the native context menu shared by the tray icon and the overlay
/// widget: **Open** restores the main window, **Exit** terminates cleanly.
pub fn build_context_menu() -> muda::Menu {
    let menu = muda::Menu::new();
    let open = muda::MenuItem::with_id(MENU_OPEN, "Open", true, None);
    let separator = muda::PredefinedMenuItem::separator();
    let exit = muda::MenuItem::with_id(MENU_EXIT, "Exit", true, None);
    let _ = menu.append(&open);
    let _ = menu.append(&separator);
    let _ = menu.append(&exit);
    menu
}

/// Generate the application / tray icon as RGBA bytes: a rounded dark tile
/// with four coloured equalizer bars (matching the on-screen logo).
pub fn make_icon_rgba(size: u32) -> Vec<u8> {
    let s = size as f32;
    let radius = s * 0.22;
    let bars: [(f32, [f32; 3]); 4] = [
        (0.38, [92.0, 152.0, 255.0]),
        (0.80, [74.0, 222.0, 128.0]),
        (0.56, [255.0, 196.0, 64.0]),
        (0.94, [244.0, 114.0, 182.0]),
    ];
    let pad = s * 0.20;
    let inner_w = s - pad * 2.0;
    let gap = inner_w * 0.10;
    let bar_w = (inner_w - gap * 3.0) / 4.0;
    let max_h = s - pad * 2.0;

    let mut rgba = vec![0u8; (size as usize) * (size as usize) * 4];
    for y in 0..size {
        for x in 0..size {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;

            // Signed distance to a rounded rectangle centred on the icon
            // (negative inside, positive outside).
            let cx = px - s * 0.5;
            let cy = py - s * 0.5;
            let half = s * 0.5 - radius;
            let qx = cx.abs() - half;
            let qy = cy.abs() - half;
            let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
            let inside = qx.max(qy).min(0.0);
            let sdf = outside + inside - radius;
            let alpha = (0.5 - sdf).clamp(0.0, 1.0);
            if alpha <= 0.0 {
                continue;
            }

            let mut rgb = [22.0f32, 28.0, 44.0];
            let bar_x = px - pad;
            let bar_top_max = s - pad;
            for (i, (h, color)) in bars.iter().enumerate() {
                let left = i as f32 * (bar_w + gap);
                let bar_h = max_h * h;
                let top = bar_top_max - bar_h;
                if bar_x >= left && bar_x <= left + bar_w && py >= top && py <= bar_top_max {
                    rgb = *color;
                }
            }

            let idx = ((y * size + x) * 4) as usize;
            rgba[idx] = rgb[0].round().clamp(0.0, 255.0) as u8;
            rgba[idx + 1] = rgb[1].round().clamp(0.0, 255.0) as u8;
            rgba[idx + 2] = rgb[2].round().clamp(0.0, 255.0) as u8;
            rgba[idx + 3] = (alpha * 255.0).round() as u8;
        }
    }
    rgba
}

/// Restrict dynamic DLL loads to System32 before any dependency is initialised.
/// This prevents a `nvml.dll` (or any other unqualified `LoadLibrary`) placed
/// next to the executable from being loaded from the application directory.
#[cfg(windows)]
fn harden_dll_loading() {
    use windows::Win32::System::LibraryLoader::{
        SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_SYSTEM32,
    };

    unsafe {
        let _ = SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32);
    }
}

#[cfg(not(windows))]
fn harden_dll_loading() {}

/// Handle kept alive (intentionally never closed) until the OS tears down the
/// process, so the named mutex stays signaled for Inno Setup's `AppMutex`.
#[cfg(windows)]
static INSTANCE_MUTEX: std::sync::OnceLock<isize> = std::sync::OnceLock::new();

/// Create the single-instance / installer-detection mutex.
///
/// Returns `true` for the first instance (or if mutex creation fails, to avoid
/// blocking startup on a locked-down machine). When another instance already
/// holds the mutex, its window is restored and `false` is returned.
#[cfg(windows)]
fn acquire_instance_mutex() -> bool {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows::Win32::System::Threading::CreateMutexW;

    let name: Vec<u16> = INSTANCE_MUTEX_NAME
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    match unsafe { CreateMutexW(None, false, PCWSTR(name.as_ptr())) } {
        Ok(handle) => {
            let already_exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
            let _ = INSTANCE_MUTEX.set(handle.0 as isize);
            if already_exists {
                focus_existing_instance();
                false
            } else {
                true
            }
        }
        Err(_) => true,
    }
}

#[cfg(not(windows))]
fn acquire_instance_mutex() -> bool {
    true
}

/// Bring the already running instance's main window to the foreground.
#[cfg(windows)]
fn focus_existing_instance() {
    use windows::core::{w, PCWSTR};
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, SetForegroundWindow, ShowWindow, SW_RESTORE,
    };

    if let Ok(hwnd) = unsafe { FindWindowW(PCWSTR::null(), w!("Win11 Tray Monitor")) } {
        if !hwnd.0.is_null() {
            let _ = unsafe { ShowWindow(hwnd, SW_RESTORE) };
            let _ = unsafe { SetForegroundWindow(hwnd) };
        }
    }
}

#[cfg(windows)]
fn root_hwnd() -> Option<windows::Win32::Foundation::HWND> {
    use windows::core::{w, PCWSTR};
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, GetWindowThreadProcessId};

    let hwnd = unsafe { FindWindowW(PCWSTR::null(), w!("Win11 Tray Monitor")) }.ok()?;
    if hwnd.0.is_null() {
        return None;
    }
    // Window titles are spoofable; only act on our own window.
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid as *mut u32));
    }
    if pid == std::process::id() {
        Some(hwnd)
    } else {
        None
    }
}

/// Shared control block used by the tray icon handler, the native menu handler
/// and the overlay context menu. Handlers fire on the main thread while the
/// main window may be hidden — a state in which `App::update` is not running —
/// so window visibility is restored/hidden directly where necessary.
pub struct AppControl {
    pub ctx: egui::Context,
    pub overlay_id: ViewportId,
    /// Whether the main window is logically shown.
    pub main_visible: AtomicBool,
    /// Set after the main window was restored with raw `ShowWindow`, asking
    /// `App::update` to sync winit's visibility flag via `ViewportCommand`.
    pub pending_sync_visible: AtomicBool,
    /// Set by Exit; makes `App::update` stop cancelling close requests.
    pub exiting: AtomicBool,
    pub worker: Arc<WorkerHandle>,
}

impl AppControl {
    pub fn new(ctx: egui::Context, overlay_id: ViewportId, worker: Arc<WorkerHandle>) -> Self {
        Self {
            ctx,
            overlay_id,
            main_visible: AtomicBool::new(true),
            pending_sync_visible: AtomicBool::new(false),
            exiting: AtomicBool::new(false),
            worker,
        }
    }

    /// Show and focus the main window (tray "Open"/left click, widget "Open").
    pub fn open_main(&self) {
        if self.exiting.load(Ordering::SeqCst) {
            return;
        }
        let was_visible = self.main_visible.swap(true, Ordering::SeqCst);

        #[cfg(windows)]
        unsafe {
            use windows::Win32::Foundation::HWND;
            use windows::Win32::UI::WindowsAndMessaging::{
                IsIconic, IsWindowVisible, SetForegroundWindow, SetWindowPos, ShowWindow,
                SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_RESTORE,
            };
            if let Some(hwnd) = root_hwnd() {
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                } else if !was_visible || !IsWindowVisible(hwnd).as_bool() {
                    // A hidden winit window does not process queued viewport
                    // commands, so reveal it natively first; `update` then syncs
                    // winit's own visibility flag. `SetWindowPos(SWP_SHOWWINDOW)`
                    // is used instead of `ShowWindow(SW_SHOWNORMAL)` because the
                    // latter can re-open a hidden window in a maximized state,
                    // losing the restored size. Nothing is moved, resized or
                    // re-ordered here.
                    let _ = SetWindowPos(
                        hwnd,
                        HWND::default(),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    );
                }
                let _ = SetForegroundWindow(hwnd);
            }
        }

        if !was_visible {
            self.pending_sync_visible.store(true, Ordering::SeqCst);
        }
        self.ctx
            .send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Focus);
        self.ctx.request_repaint();
    }

    /// Hide the main window into the system tray.
    pub fn hide_main(&self) {
        if self.exiting.load(Ordering::SeqCst) {
            return;
        }
        if !self.main_visible.swap(false, Ordering::SeqCst) {
            return;
        }
        self.ctx
            .send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Visible(false));
        self.ctx.request_repaint();
    }

    /// Tray left click: toggle the main window's visibility.
    pub fn toggle_main(&self) {
        if self.main_visible.load(Ordering::SeqCst) {
            self.hide_main();
        } else {
            self.open_main();
        }
    }

    /// Cleanly terminate: stop polling (dropping all PawnIO handles), remove
    /// tray resources, close the viewports and exit the event loop. Safe to call
    /// from the tray menu or the widget context menu.
    pub fn request_exit(&self) {
        if self.exiting.swap(true, Ordering::SeqCst) {
            return;
        }
        // Stop the telemetry worker first and join it: this drops the Collector
        // and its PawnIO device handles before the driver can be uninstalled.
        self.worker.shutdown();
        // Remove live badge icons and cancel their Win32 refresh timer.
        crate::tray_badge::shutdown();

        // A hidden window receives no paint events, so make it visible first;
        // `App::update` then sends `ViewportCommand::Close` without cancelling.
        #[cfg(windows)]
        unsafe {
            use windows::Win32::Foundation::HWND;
            use windows::Win32::UI::WindowsAndMessaging::{
                SetWindowPos, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW,
            };
            if let Some(hwnd) = root_hwnd() {
                let _ = SetWindowPos(
                    hwnd,
                    HWND::default(),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
        }
        self.ctx
            .send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Close);
        self.ctx.request_repaint();

        // Failsafe: if the hidden eframe event loop does not process the close
        // command promptly, terminate anyway so no process lingers in Task
        // Manager (and no detached thread keeps PawnIO handles open).
        let _ = std::thread::Builder::new()
            .name("win11tm-exit".to_string())
            .spawn(|| {
                std::thread::sleep(Duration::from_millis(600));
                std::process::exit(0);
            });
    }
}

fn parse_args() -> bool {
    std::env::args()
        .skip(1)
        .any(|arg| arg.eq_ignore_ascii_case("--minimized") || arg == "-m")
}

/// Size of the primary monitor's work area (screen minus taskbar) in logical
/// points, so the main window is never created larger than the desktop.
#[cfg(windows)]
fn work_area_logical() -> Option<[f32; 2]> {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::UI::HiDpi::GetDpiForSystem;
    use windows::Win32::UI::WindowsAndMessaging::{
        SystemParametersInfoW, SPI_GETWORKAREA, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    };

    let mut rect = RECT::default();
    unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut rect as *mut RECT as *mut core::ffi::c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .ok()?;
    }
    let w = rect.right - rect.left;
    let h = rect.bottom - rect.top;
    if w <= 0 || h <= 0 {
        return None;
    }
    let dpi = unsafe { GetDpiForSystem() };
    let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
    Some([w as f32 / scale, h as f32 / scale])
}

#[cfg(not(windows))]
fn work_area_logical() -> Option<[f32; 2]> {
    None
}

/// Largest inner size that still fits the desktop work area once the title bar
/// and the invisible Win11 resize borders are accounted for.
fn max_window_size_for(work_area: Option<[f32; 2]>) -> egui::Vec2 {
    match work_area {
        Some([w, h]) => egui::vec2((w - 16.0).max(760.0), (h - 48.0).max(560.0)),
        None => egui::vec2(f32::INFINITY, f32::INFINITY),
    }
}

fn main() -> eframe::Result<()> {
    harden_dll_loading();
    if !acquire_instance_mutex() {
        return Ok(());
    }
    let minimized_flag = parse_args();
    let mut cfg = config::load();
    cfg.sanitize();
    // Reflect the actual registry state (the user may have removed the entry).
    cfg.autostart = config::autostart_registered();
    let start_minimized = minimized_flag || cfg.start_minimized;

    // Never open larger than the desktop: clamp the restored size to the work
    // area and let the app clamp its content minimum the same way.
    let max_window_size = max_window_size_for(work_area_logical());
    cfg.window_size[0] = cfg.window_size[0].min(max_window_size.x);
    cfg.window_size[1] = cfg.window_size[1].min(max_window_size.y);

    let icon_size = 64u32;
    let icon = egui::IconData {
        rgba: make_icon_rgba(icon_size),
        width: icon_size,
        height: icon_size,
    };

    let viewport = egui::ViewportBuilder::default()
        .with_title(ROOT_TITLE)
        .with_app_id("win11-tray-monitor")
        .with_inner_size(cfg.window_size)
        .with_min_inner_size([760.0, 560.0])
        .with_icon(Arc::new(icon))
        .with_resizable(true);

    let options = eframe::NativeOptions {
        viewport,
        centered: true,
        persist_window: false,
        ..Default::default()
    };

    eframe::run_native(
        ROOT_TITLE,
        options,
        Box::new(move |cc| {
            Ok(
                Box::new(MonitorApp::new(cc, cfg, start_minimized, max_window_size))
                    as Box<dyn eframe::App>,
            )
        }),
    )
}

/// Keep the overlay module referenced from the binary root for its
/// thread-local menu helpers.
#[allow(dead_code)]
fn _overlay_menu_hooks() {
    let _ = overlay_widget::OVERLAY_TITLE;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn max_window_size_leaves_room_for_the_frame() {
        assert_eq!(
            max_window_size_for(Some([1366.0, 728.0])),
            egui::vec2(1350.0, 680.0)
        );
        // Tiny work areas keep the absolute floor of the window.
        assert_eq!(
            max_window_size_for(Some([800.0, 560.0])),
            egui::vec2(784.0, 560.0)
        );
        // No information -> unconstrained.
        let none = max_window_size_for(None);
        assert!(none.x.is_infinite() && none.y.is_infinite());
    }

    #[test]
    fn tray_icon_has_expected_shape_and_transparent_corners() {
        let size = 32u32;
        let rgba = make_icon_rgba(size);
        assert_eq!(rgba.len(), (size * size * 4) as usize);
        // Corner pixels are fully transparent.
        assert_eq!(rgba[3], 0);
        let last = rgba.len() - 1;
        assert_eq!(rgba[last], 0);
        // The tile is mostly opaque and contains the bright equalizer bars.
        let total = (size * size) as usize;
        let mut opaque = 0usize;
        let mut bright = 0usize;
        let pixels: &[[u8; 4]] = rgba.as_chunks::<4>().0;
        for px in pixels {
            if px[3] > 200 {
                opaque += 1;
                if px[0].max(px[1]).max(px[2]) > 80 {
                    bright += 1;
                }
            }
        }
        assert!(opaque > total / 3, "opaque={opaque} total={total}");
        assert!(bright > total / 20, "bright={bright} total={total}");
        // The four bar colours are all present.
        let has = |r: u8, g: u8, b: u8| {
            pixels
                .iter()
                .any(|p| p[0] == r && p[1] == g && p[2] == b && p[3] == 255)
        };
        assert!(has(92, 152, 255));
        assert!(has(74, 222, 128));
        assert!(has(255, 196, 64));
        assert!(has(244, 114, 182));
    }

    #[test]
    fn icon_data_is_valid_for_eframe() {
        let icon = egui::IconData {
            rgba: make_icon_rgba(64),
            width: 64,
            height: 64,
        };
        assert_eq!(icon.rgba.len(), 64 * 64 * 4);
    }
}

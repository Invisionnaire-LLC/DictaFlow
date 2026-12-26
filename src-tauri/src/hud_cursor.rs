use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use tauri::{AppHandle, LogicalPosition, LogicalSize, Manager, WebviewWindow};

pub const STYLE: &str = "cursor";

const CURSOR_OFFSET_X: f64 = 16.0;
const CURSOR_OFFSET_Y: f64 = -10.0;
const FOLLOW_POLL_MS: u64 = 33;
const HUD_W_LOGICAL: f64 = 110.0;
const HUD_H_LOGICAL: f64 = 40.0;

pub fn normalize_hud_style(style: &str) -> String {
    match style {
        "classic" => "classic".to_string(),
        STYLE => STYLE.to_string(),
        _ => "notch".to_string(),
    }
}

pub fn uses_waveform(style: &str) -> bool {
    style == "classic" || style == STYLE
}

pub fn is_cursor_style(style: &str) -> bool {
    style == STYLE
}

pub fn position_hud_at_cursor(window: &WebviewWindow) {
    let Some((mouse, monitor)) = mouse_and_monitor(window) else {
        tracing::warn!("cursor hud: mouse position unavailable; pill may appear in wrong place");
        return;
    };

    // The pill is wider while it shows live text.
    let width = match (window.inner_size(), window.scale_factor()) {
        (Ok(size), Ok(scale)) => size.to_logical::<f64>(scale).width,
        _ => HUD_W_LOGICAL,
    };
    let _ = window.set_position(pill_position(mouse, width, monitor_bounds(&monitor)));
    crate::mark_hud_placed_programmatically(window);
}

/// Startup sanity check — logs whether cursor tracking is likely to work.
pub fn log_tracking_readiness(window: &WebviewWindow) {
    match mouse_and_monitor(window) {
        Some(((x, y), monitor)) => {
            tracing::info!(
                "cursor hud ready (mouse at {x}, {y} points, scale {})",
                monitor.scale_factor()
            );
        }
        None => {
            tracing::warn!(
                "cursor hud: mouse tracking unavailable at startup; \
                 pill will not follow cursor until this resolves"
            );
        }
    }
}

pub fn show(app: &AppHandle) {
    let app = app.clone();
    let _ = app.clone().run_on_main_thread(move || {
        if let Some(hud) = app.get_webview_window("hud") {
            position_hud_at_cursor(&hud);
            let _ = hud.show();
        }
    });
}

/// Hide the pill, unless it is needed. Checked on the main thread, where recordings
/// start, so a late hide never hides a new recording or cuts a notice short.
pub fn hide(app: &AppHandle) {
    let app = app.clone();
    crate::main_thread::run_void(app.clone(), move || {
        if crate::current_state(&app) == crate::state::AppState::Recording {
            return;
        }
        stop_follow(&app);
        if crate::hud_notice_active() {
            return;
        }
        if let Some(hud) = app.get_webview_window("hud") {
            let _ = hud.hide();
        }
    });
}

pub fn on_recording_start(app: &AppHandle) {
    show(app);
    start_follow(app);
}

pub fn start_follow(app: &AppHandle) {
    stop_follow(app);
    let cancel = Arc::new(AtomicBool::new(false));
    if let Some(ctx) = app.try_state::<crate::AppContext>() {
        *ctx.hud_follow_cancel.lock() = Some(cancel.clone());
    }

    if let Some(hud) = app.get_webview_window("hud") {
        let app = app.clone();
        crate::main_thread::run_void(app.clone(), move || position_hud_at_cursor(&hud));
    }

    let app = app.clone();
    thread::spawn(move || {
        while !cancel.load(Ordering::Relaxed) {
            let active = app
                .try_state::<crate::AppContext>()
                .map(|ctx| *ctx.state.lock() == crate::state::AppState::Recording)
                .unwrap_or(false);
            if !active {
                break;
            }
            if let Some(hud) = app.get_webview_window("hud") {
                let app = app.clone();
                let _ = app
                    .clone()
                    .run_on_main_thread(move || position_hud_at_cursor(&hud));
            }
            thread::sleep(Duration::from_millis(FOLLOW_POLL_MS));
        }
    });
}

pub fn stop_follow(app: &AppHandle) {
    if let Some(ctx) = app.try_state::<crate::AppContext>() {
        if let Some(cancel) = ctx.hud_follow_cancel.lock().take() {
            cancel.store(true, Ordering::Relaxed);
        }
    }
}

/// `(x, y, width, height)` in points, from the top left of the main display.
type Bounds = (f64, f64, f64, f64);

/// Where the pill goes, in points. Not in pixels: tao converts those with the scale of the
/// monitor the pill is still on, which sends it to the wrong place when the scales differ.
fn pill_position(mouse: (f64, f64), width: f64, monitor: Bounds) -> LogicalPosition<f64> {
    let (mx, my, mw, mh) = monitor;
    LogicalPosition::new(
        (mouse.0 + CURSOR_OFFSET_X).clamp(mx, mx + (mw - width).max(0.0)),
        (mouse.1 + CURSOR_OFFSET_Y).clamp(my, my + (mh - HUD_H_LOGICAL).max(0.0)),
    )
}

/// Tauri gives each monitor in its own pixels, so undo that with its own scale.
fn bounds_in_points(x: i32, y: i32, w: u32, h: u32, scale: f64) -> Bounds {
    (
        f64::from(x) / scale,
        f64::from(y) / scale,
        f64::from(w) / scale,
        f64::from(h) / scale,
    )
}

fn monitor_bounds(monitor: &tauri::Monitor) -> Bounds {
    let (pos, size) = (monitor.position(), monitor.size());
    bounds_in_points(
        pos.x,
        pos.y,
        size.width,
        size.height,
        monitor.scale_factor(),
    )
}

/// The monitor under the mouse, or the first one if none is.
fn monitor_index(monitors: &[Bounds], (x, y): (f64, f64)) -> usize {
    monitors
        .iter()
        .position(|&(mx, my, mw, mh)| x >= mx && x < mx + mw && y >= my && y < my + mh)
        .unwrap_or(0)
}

/// Mouse position in points and the monitor it is on. `None` outside macOS.
pub fn mouse_and_monitor(window: &WebviewWindow) -> Option<((f64, f64), tauri::Monitor)> {
    let mouse = tao_logical_mouse()?;
    let mut monitors = window.app_handle().available_monitors().ok()?;
    if monitors.is_empty() {
        return None;
    }
    let bounds: Vec<Bounds> = monitors.iter().map(monitor_bounds).collect();
    Some((mouse, monitors.swap_remove(monitor_index(&bounds, mouse))))
}

/// Global mouse in Tauri's logical desktop space (top-left origin, y down).
#[cfg(target_os = "macos")]
#[allow(deprecated, unexpected_cfgs)]
fn tao_logical_mouse() -> Option<(f64, f64)> {
    use cocoa::foundation::NSPoint;
    use core_graphics::display::CGDisplay;
    use objc::{class, msg_send, sel, sel_impl};

    unsafe {
        let point: NSPoint = msg_send![class!(NSEvent), mouseLocation];
        let main_h = CGDisplay::main().pixels_high() as f64;
        Some(tao_logical_from_cocoa(point.x, point.y, main_h))
    }
}

#[cfg(not(target_os = "macos"))]
fn tao_logical_mouse() -> Option<(f64, f64)> {
    None
}

/// Cocoa's mouse origin is bottom-left; Tauri's is top-left of the main display.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn tao_logical_from_cocoa(cocoa_x: f64, cocoa_y: f64, main_height: f64) -> (f64, f64) {
    (cocoa_x, main_height - cocoa_y)
}

pub fn position_cursor_hud(window: &WebviewWindow) {
    let _ = window.set_size(LogicalSize::new(HUD_W_LOGICAL, HUD_H_LOGICAL));
    position_hud_at_cursor(window);
}

pub fn set_cursor_hud_size(window: &WebviewWindow, expanded: bool) {
    let width = if expanded { 200.0 } else { HUD_W_LOGICAL };
    let _ = window.set_size(LogicalSize::new(width, HUD_H_LOGICAL));
    position_hud_at_cursor(window);
}

pub fn tracking_status() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        if tao_logical_mouse().is_some() {
            "ready"
        } else {
            "unavailable"
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        "unsupported"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tao_logical_flips_cocoa_y_against_main_display_height() {
        assert_eq!(
            tao_logical_from_cocoa(2491.0, 1155.0, 1117.0),
            (2491.0, -38.0)
        );
    }

    /// Real layout, in the order macOS lists it: 1 (MacBook, main), 4 (above 2 and 3), 3, 2.
    /// Cocoa frames `(x, y, w, h)` from the bottom left, plus the scale.
    const LAYOUT: [(f64, f64, f64, f64, f64); 4] = [
        (0.0, 0.0, 1728.0, 1117.0, 2.0),
        (2465.0, 1117.0, 3440.0, 1440.0, 1.0),
        (4288.0, -323.0, 2560.0, 1440.0, 1.0),
        (1728.0, -323.0, 2560.0, 1440.0, 1.0),
    ];
    const M1: usize = 0;
    const M2: usize = 3;
    const M3: usize = 2;
    const M4: usize = 1;
    const WIDE: f64 = 200.0;

    /// Each monitor in its own pixels, as tao reports it.
    fn pixels() -> Vec<((i32, i32, i32, i32), f64)> {
        LAYOUT
            .iter()
            .map(|&(x, y, w, h, s)| {
                let px = |v: f64| (v * s) as i32;
                ((px(x), px(1117.0 - y - h), px(w), px(h)), s)
            })
            .collect()
    }

    /// Place the pill for a Cocoa mouse position. Returns the monitor the mouse is on and
    /// the pill's top left corner, checking that the pill stays inside that monitor and
    /// lands on the same spot whatever the scale of the monitor it comes from.
    fn place(mouse_x: f64, mouse_y: f64, width: f64) -> (usize, (f64, f64)) {
        let monitors: Vec<Bounds> = pixels()
            .iter()
            .map(|&((x, y, w, h), s)| bounds_in_points(x, y, w as u32, h as u32, s))
            .collect();
        let mouse = tao_logical_from_cocoa(mouse_x, mouse_y, 1117.0);
        let index = monitor_index(&monitors, mouse);
        let (mx, my, mw, mh) = monitors[index];
        let wanted = tauri::Position::from(pill_position(mouse, width, monitors[index]));
        // What tao does with the position, from a scale 2 and from a scale 1 monitor.
        let (from_1, from_others) = (wanted.to_logical(2.0), wanted.to_logical(1.0));
        assert_eq!(from_1, from_others);
        let LogicalPosition { x, y } = from_1;
        assert!(x >= mx && x + width <= mx + mw, "x {x} on {index}");
        assert!(y >= my && y + HUD_H_LOGICAL <= my + mh, "y {y} on {index}");
        (index, (x, y))
    }

    #[test]
    fn pill_goes_to_the_mouse_on_every_monitor() {
        for width in [HUD_W_LOGICAL, WIDE] {
            assert_eq!(place(3000.0, 500.0, width), (M2, (3016.0, 607.0)));
            assert_eq!(place(5000.0, 500.0, width), (M3, (5016.0, 607.0)));
            assert_eq!(place(3000.0, 1800.0, width), (M4, (3016.0, -693.0)));
            assert_eq!(place(1000.0, 500.0, width), (M1, (1016.0, 607.0)));
        }
    }

    #[test]
    fn pill_stays_on_the_mouse_side_of_shared_edges() {
        let w = HUD_W_LOGICAL;
        // 1 | 2
        assert_eq!(place(1727.9, 500.0, w), (M1, (1618.0, 607.0)));
        assert_eq!(place(1727.9, 500.0, WIDE), (M1, (1528.0, 607.0)));
        assert_eq!(place(1728.0, 500.0, w), (M2, (1744.0, 607.0)));
        // 2 | 3
        assert_eq!(place(4287.9, 500.0, w), (M2, (4178.0, 607.0)));
        assert_eq!(place(4287.9, 500.0, WIDE), (M2, (4088.0, 607.0)));
        assert_eq!(place(4288.0, 500.0, w), (M3, (4304.0, 607.0)));
        // 4 above 2 and 3. A mouse on the top row of a screen has y == its Cocoa maxY.
        assert_eq!(place(3000.0, 1117.0, w), (M2, (3016.0, 0.0)));
        assert_eq!(place(3000.0, 1117.1, w), (M4, (3016.0, -40.0)));
        assert_eq!(place(5000.0, 1117.0, w), (M3, (5016.0, 0.0)));
        assert_eq!(place(5000.0, 1117.1, w), (M4, (5016.0, -40.0)));
    }

    #[test]
    fn saved_notch_placement_is_read_with_the_scale_it_was_saved_with() {
        use crate::settings::{HudAnchor, HudPosition, Settings};
        let saved = |x: f64, y: f64, scale: f64, with_anchor: bool| {
            let (left, top) = ((x * scale) as i32, (y * scale) as i32);
            let right = left + (WIDE * scale) as i32;
            Settings {
                hud_anchor: with_anchor.then_some(HudAnchor { right, top }),
                hud_position: Some(HudPosition {
                    x: right - (64.0 * scale) as i32,
                    y: top,
                }),
                ..Default::default()
            }
        };
        let scale = |s: &Settings| crate::saved_notch_scale(s, &pixels());

        assert_eq!(scale(&saved(1000.0, 250.0, 2.0, true)), Some(2.0));
        // Pixel (2000, 500) also exists on monitor 1, which is listed first.
        assert_eq!(scale(&saved(2000.0, 500.0, 1.0, true)), Some(1.0));
        assert_eq!(scale(&saved(5000.0, 500.0, 1.0, true)), Some(1.0));
        assert_eq!(scale(&saved(3000.0, -700.0, 1.0, true)), Some(1.0));
        // Older settings only have `hud_position`.
        assert_eq!(scale(&saved(500.0, 250.0, 2.0, false)), Some(2.0));
        assert_eq!(scale(&saved(5000.0, 500.0, 1.0, false)), Some(1.0));

        // Monitor 2 unplugged: still shown on monitor 1 instead of off-screen.
        let only_1 = &pixels()[..1];
        let gone = saved(2000.0, 500.0, 1.0, true);
        assert_eq!(crate::saved_notch_scale(&gone, only_1), Some(2.0));
        let far = saved(5000.0, 500.0, 1.0, true);
        assert_eq!(crate::saved_notch_scale(&far, only_1), None);
        assert_eq!(scale(&Settings::default()), None);
    }
}

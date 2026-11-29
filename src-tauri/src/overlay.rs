//! The overlay window: a frameless, transparent, always-on-top window that holds Clanky
//! and, when it is open, the chat bubble under him.
//!
//! The window is only as big as its content, so it never blocks clicks on the desktop
//! around Clanky. When the content changes size, the window grows or shrinks around
//! Clanky's position, so he stays exactly where he is on screen.

use tauri::{LogicalPosition, LogicalSize, Manager, WebviewWindow};

pub const LABEL: &str = "main";

/// Size of the window with only Clanky in it (logical px). Must match `.stage` in the UI.
pub const COLLAPSED: (f64, f64) = (168.0, 152.0);
/// Height the window needs with the bubble open at its tallest.
const EXPANDED_HEIGHT: f64 = 600.0;
/// Distance from the edges of the screen's work area.
const MARGIN: f64 = 24.0;

pub fn window(app: &tauri::AppHandle) -> Option<WebviewWindow> {
    app.get_webview_window(LABEL)
}

/// Work area of the window's monitor as (x, y, width, height) in logical px.
fn work_area(win: &WebviewWindow) -> Option<(f64, f64, f64, f64)> {
    let monitor = win
        .current_monitor()
        .ok()
        .flatten()
        .or_else(|| win.primary_monitor().ok().flatten())?;
    let scale = monitor.scale_factor();
    let area = monitor.work_area();
    let pos = area.position.to_logical::<f64>(scale);
    let size = area.size.to_logical::<f64>(scale);
    Some((pos.x, pos.y, size.width, size.height))
}

/// Puts Clanky near the bottom-right corner, high enough that the bubble fits under him.
pub fn place_default(win: &WebviewWindow) -> tauri::Result<()> {
    let (w, h) = COLLAPSED;
    win.set_size(LogicalSize::new(w, h))?;
    if let Some((x, y, width, height)) = work_area(win) {
        let left = x + width - MARGIN - 200.0 - w / 2.0;
        let top = (y + height - MARGIN - EXPANDED_HEIGHT).max(y + MARGIN);
        win.set_position(LogicalPosition::new(left, top))?;
    }
    Ok(())
}

/// Resizes the window to `width` × `height` (logical px) and keeps the top centre (where
/// Clanky is) in place. Keeps the window inside the work area horizontally.
pub fn fit(win: &WebviewWindow, width: f64, height: f64) -> tauri::Result<()> {
    let width = width.clamp(COLLAPSED.0, 640.0);
    let height = height.clamp(COLLAPSED.1, 900.0);
    let scale = win.scale_factor()?;
    let pos = win.outer_position()?.to_logical::<f64>(scale);
    let size = win.outer_size()?.to_logical::<f64>(scale);
    let mut left = pos.x + (size.width - width) / 2.0;
    if let Some((x, _, area_width, _)) = work_area(win) {
        left = left.clamp(x, (x + area_width - width).max(x));
    }
    // Shrinking first and moving second (or the other way round when growing) avoids a
    // frame where the window covers more of the desktop than either layout needs.
    if width < size.width {
        win.set_size(LogicalSize::new(width, height))?;
        win.set_position(LogicalPosition::new(left, pos.y))?;
    } else {
        win.set_position(LogicalPosition::new(left, pos.y))?;
        win.set_size(LogicalSize::new(width, height))?;
    }
    Ok(())
}

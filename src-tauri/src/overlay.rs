//! The overlay window: a frameless, transparent, always-on-top window that holds Clanky
//! and, when it is open, the chat bubble under him.
//!
//! The window is only as big as its content, so it never blocks clicks on the desktop
//! around Clanky. When the content changes size, the window grows or shrinks around
//! Clanky's position (the top centre of the window), so he stays where he is on screen.
//!
//! Dragging Clanky switches the placement to "free" and remembers where he was dropped.

use clanky_core::preferences::{Placement, Point, Preferences, PreferencesService};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{LogicalPosition, LogicalSize, Manager, PhysicalPosition, WebviewWindow, WindowEvent};

pub const LABEL: &str = "main";

/// Smallest window: Clanky at 75 %.
const MIN_SIZE: (f64, f64) = (120.0, 100.0);
/// Height the window needs with the bubble open at its tallest (at 100 %).
const EXPANDED_HEIGHT: f64 = 600.0;
/// Distance between the screen edge and the centre of Clanky.
const EDGE_TO_CENTRE: f64 = 224.0;
const MARGIN: f64 = 24.0;
/// Wait this long after the last move before saving a dragged position.
const SAVE_DELAY: Duration = Duration::from_millis(500);

/// The last position this module moved the window to, so our own moves are not
/// mistaken for a drag.
static LAST_SET: Mutex<Option<PhysicalPosition<i32>>> = Mutex::new(None);
static MOVE_GENERATION: AtomicU64 = AtomicU64::new(0);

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

/// True when `p` lies on one of the connected monitors.
fn on_screen(win: &WebviewWindow, p: Point) -> bool {
    win.available_monitors().is_ok_and(|monitors| {
        monitors.iter().any(|m| {
            let scale = m.scale_factor();
            let pos = m.position().to_logical::<f64>(scale);
            let size = m.size().to_logical::<f64>(scale);
            p.x >= pos.x && p.x < pos.x + size.width && p.y >= pos.y && p.y < pos.y + size.height
        })
    })
}

fn set_position(win: &WebviewWindow, left: f64, top: f64) -> tauri::Result<()> {
    let scale = win.scale_factor()?;
    let pos = LogicalPosition::new(left, top).to_physical::<i32>(scale);
    *LAST_SET.lock().unwrap() = Some(pos);
    win.set_position(pos)
}

/// Moves Clanky to where the preferences say he sits.
pub fn place(win: &WebviewWindow, prefs: &Preferences) -> tauri::Result<()> {
    let scale = win.scale_factor()?;
    let width = win.outer_size()?.to_logical::<f64>(scale).width;
    if prefs.placement == Placement::Free {
        if let Some(anchor) = prefs.anchor.filter(|&a| on_screen(win, a)) {
            return set_position(win, anchor.x - width / 2.0, anchor.y);
        }
    }
    let Some((x, y, area_width, area_height)) = work_area(win) else {
        return Ok(());
    };
    let centre = match prefs.placement {
        Placement::BottomLeft => x + EDGE_TO_CENTRE,
        _ => x + area_width - EDGE_TO_CENTRE,
    };
    let height = EXPANDED_HEIGHT * prefs.size as f64 / 100.0;
    let top = (y + area_height - MARGIN - height).max(y + MARGIN);
    set_position(win, centre - width / 2.0, top)
}

/// Resizes the window to `width` × `height` (logical px) and keeps the top centre (where
/// Clanky is) in place. Keeps the window inside the work area horizontally.
pub fn fit(win: &WebviewWindow, width: f64, height: f64) -> tauri::Result<()> {
    let width = width.clamp(MIN_SIZE.0, 640.0);
    let height = height.clamp(MIN_SIZE.1, 900.0);
    let scale = win.scale_factor()?;
    let pos = win.outer_position()?.to_logical::<f64>(scale);
    let size = win.outer_size()?.to_logical::<f64>(scale);
    if (size.width - width).abs() < 0.5 && (size.height - height).abs() < 0.5 {
        return Ok(());
    }
    let mut left = pos.x + (size.width - width) / 2.0;
    if let Some((x, _, area_width, _)) = work_area(win) {
        left = left.clamp(x, (x + area_width - width).max(x));
    }
    // Shrink before moving, or move before growing, so the window never covers more of
    // the desktop than either layout needs.
    if width < size.width {
        win.set_size(LogicalSize::new(width, height))?;
        set_position(win, left, pos.y)?;
    } else {
        set_position(win, left, pos.y)?;
        win.set_size(LogicalSize::new(width, height))?;
    }
    Ok(())
}

/// Remembers where you drop Clanky after dragging him.
pub fn watch_drags(win: &WebviewWindow, prefs: Arc<PreferencesService>) {
    let handle = win.clone();
    win.on_window_event(move |event| {
        let WindowEvent::Moved(pos) = event else {
            return;
        };
        if *LAST_SET.lock().unwrap() == Some(*pos) {
            return;
        }
        let generation = MOVE_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
        let win = handle.clone();
        let prefs = prefs.clone();
        std::thread::spawn(move || {
            std::thread::sleep(SAVE_DELAY);
            if MOVE_GENERATION.load(Ordering::SeqCst) != generation {
                return; // still moving
            }
            let (Ok(scale), Ok(pos), Ok(size)) =
                (win.scale_factor(), win.outer_position(), win.outer_size())
            else {
                return;
            };
            *LAST_SET.lock().unwrap() = Some(pos);
            let pos = pos.to_logical::<f64>(scale);
            let size = size.to_logical::<f64>(scale);
            let anchor = Point {
                x: pos.x + size.width / 2.0,
                y: pos.y,
            };
            if let Err(e) = prefs.update(|p| {
                p.placement = Placement::Free;
                p.anchor = Some(anchor);
            }) {
                eprintln!("[clanky] could not save Clanky's position: {e}");
            }
        });
    });
}

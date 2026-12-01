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
use tauri::{
    Emitter, LogicalPosition, LogicalSize, Manager, PhysicalPosition, WebviewWindow, WindowEvent,
};

pub const LABEL: &str = "main";

/// Smallest window height: Clanky at 75 %.
const MIN_HEIGHT: f64 = 100.0;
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

/// On macOS a window lives on one Space, so Clanky would stay behind on the desktop when
/// you switch to another Space or a full-screen app. This puts him on every Space and
/// lets him float over full-screen apps too. Must run on the main thread.
#[cfg(target_os = "macos")]
pub fn follow_spaces(win: &WebviewWindow) {
    use objc2_app_kit::{NSWindow, NSWindowCollectionBehavior as B};
    let Ok(ptr) = win.ns_window() else {
        return;
    };
    // SAFETY: Tauri hands out a valid NSWindow pointer for as long as the window exists,
    // and we are on the main thread.
    let ns_window: &NSWindow = unsafe { &*ptr.cast::<NSWindow>() };
    let wanted = B::CanJoinAllSpaces | B::FullScreenAuxiliary | B::Stationary | B::IgnoresCycle;
    let current = ns_window.collectionBehavior();
    if current & wanted != wanted {
        ns_window.setCollectionBehavior((current - B::MoveToActiveSpace) | wanted);
    }
    eprintln!(
        "[clanky] overlay spaces: behavior {:#x}, level {}",
        ns_window.collectionBehavior().0,
        ns_window.level()
    );
}

#[cfg(not(target_os = "macos"))]
pub fn follow_spaces(_win: &WebviewWindow) {}

/// Event for the page: Clanky was shown, or is about to be hidden. The page plays his
/// entrance or exit and, after an exit, calls `overlay_hidden` with the same generation.
pub const VISIBILITY_EVENT: &str = "overlay:visibility";
/// Hide anyway if the page has not finished his exit by then.
const EXIT_TIMEOUT: Duration = Duration::from_millis(1500);

#[derive(Clone, serde::Serialize)]
struct Visibility {
    visible: bool,
    generation: u64,
}

/// Counts show and hide requests, so a late exit never hides Clanky after he came back.
static VISIBILITY_GENERATION: AtomicU64 = AtomicU64::new(0);

/// Shows or hides Clanky on the desktop. Hidden, he keeps running from the tray and his
/// other windows. Showing is immediate and the page then plays his entrance; hiding waits
/// for the page to play his exit (see [`finish_hide`]).
pub fn set_visible(win: &WebviewWindow, visible: bool) {
    let generation = VISIBILITY_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    if !visible {
        if !win.is_visible().unwrap_or(false) {
            return hide(win);
        }
        let _ = win.emit(
            VISIBILITY_EVENT,
            Visibility {
                visible,
                generation,
            },
        );
        let win = win.clone();
        std::thread::spawn(move || {
            std::thread::sleep(EXIT_TIMEOUT);
            finish_hide(&win, generation);
        });
        return;
    }
    if let Err(e) = win.show() {
        eprintln!("[clanky] could not show Clanky: {e}");
        return;
    }
    let _ = win.emit(
        VISIBILITY_EVENT,
        Visibility {
            visible,
            generation,
        },
    );
    // Showing the window must not have changed which Spaces it joins, but check once.
    let shown = win.clone();
    let _ = win.run_on_main_thread(move || follow_spaces(&shown));
}

/// Hides the window once Clanky's exit for `generation` is over, unless he was shown or
/// hidden again since.
pub fn finish_hide(win: &WebviewWindow, generation: u64) {
    if VISIBILITY_GENERATION.load(Ordering::SeqCst) == generation {
        hide(win);
    }
}

fn hide(win: &WebviewWindow) {
    if let Err(e) = win.hide() {
        eprintln!("[clanky] could not hide Clanky: {e}");
    }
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
    let width = WIDTH;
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

/// Fixed window width: room for the open bubble and its shadow. The window never changes
/// width or moves when the bubble opens, so Clanky can't jump; the empty area around him
/// lets clicks through (see [`watch_cursor`]).
pub const WIDTH: f64 = 420.0;

/// Sets the window height (logical px). The top edge stays put, so nothing on screen moves.
pub fn fit(win: &WebviewWindow, height: f64) -> tauri::Result<()> {
    let height = height.clamp(MIN_HEIGHT, 900.0);
    let scale = win.scale_factor()?;
    let size = win.outer_size()?.to_logical::<f64>(scale);
    if (size.width - WIDTH).abs() < 0.5 && (size.height - height).abs() < 0.5 {
        return Ok(());
    }
    win.set_size(LogicalSize::new(WIDTH, height))
}

/// A rectangle in logical px, relative to the window's top-left corner.
#[derive(Debug, Clone, Copy, serde::Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// The parts of the window that take clicks: Clanky, and the bubble when it is open.
static HIT_REGIONS: Mutex<Vec<Rect>> = Mutex::new(Vec::new());

pub fn set_hit_regions(regions: Vec<Rect>) {
    *HIT_REGIONS.lock().unwrap() = regions;
}

/// Event for the page: `true` when the cursor is over Clanky or the bubble, `false` when
/// it leaves them.
pub const HOVER_EVENT: &str = "overlay:hover";

/// Lets clicks pass through the window wherever the cursor is not over Clanky or the
/// bubble. The OS can't do this for a transparent window by itself, so the cursor is
/// checked a few times per second.
pub fn watch_cursor(win: &WebviewWindow) {
    const INTERVAL: Duration = Duration::from_millis(40);
    let win = win.clone();
    std::thread::spawn(move || {
        let mut ignoring: Option<bool> = None;
        loop {
            std::thread::sleep(INTERVAL);
            let (Ok(cursor), Ok(pos), Ok(scale)) = (
                win.cursor_position(),
                win.outer_position(),
                win.scale_factor(),
            ) else {
                if win.is_visible().is_err() {
                    return; // window is gone
                }
                continue;
            };
            let x = (cursor.x - pos.x as f64) / scale;
            let y = (cursor.y - pos.y as f64) / scale;
            let over = HIT_REGIONS
                .lock()
                .unwrap()
                .iter()
                .any(|r| x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height);
            let ignore = !over;
            if ignoring != Some(ignore) && win.set_ignore_cursor_events(ignore).is_ok() {
                ignoring = Some(ignore);
                // The page can't see the cursor leave once clicks pass through, so tell it.
                let _ = win.emit(HOVER_EVENT, over);
            }
        }
    });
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

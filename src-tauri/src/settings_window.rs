//! The settings window. Frameless with its own title bar, and real glass where the OS
//! offers it: acrylic on Windows, vibrancy on macOS. Elsewhere it falls back to a solid
//! panel, because a transparent window without blur is unreadable over busy desktops.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

pub const LABEL: &str = "settings";

static NATIVE_GLASS: AtomicBool = AtomicBool::new(false);

/// "native" when the OS draws the glass behind the window, otherwise "solid".
pub fn glass_mode() -> &'static str {
    if NATIVE_GLASS.load(Ordering::Relaxed) {
        "native"
    } else {
        "solid"
    }
}

/// Opens the settings window, or brings it to the front if it is already open.
pub fn open(app: &AppHandle) -> tauri::Result<()> {
    open_glass_window(
        app,
        LABEL,
        "settings.html",
        "Clanky settings",
        (880.0, 600.0),
        (640.0, 460.0),
    )
}

/// Opens a frameless glass window with its own title bar, or focuses it if it is open.
pub fn open_glass_window(
    app: &AppHandle,
    label: &str,
    page: &str,
    title: &str,
    size: (f64, f64),
    min_size: (f64, f64),
) -> tauri::Result<()> {
    if let Some(win) = app.get_webview_window(label) {
        let _ = win.unminimize();
        win.show()?;
        return win.set_focus();
    }

    let glass_possible = cfg!(any(target_os = "windows", target_os = "macos"));
    let win = WebviewWindowBuilder::new(app, label, WebviewUrl::App(page.into()))
        .title(title)
        .inner_size(size.0, size.1)
        .min_inner_size(min_size.0, min_size.1)
        .decorations(false)
        .transparent(glass_possible)
        // On Windows 11 the shadow also gives the window its rounded corners.
        .shadow(true)
        .visible(false)
        .center()
        .build()?;

    NATIVE_GLASS.store(glass_possible && apply_glass(&win), Ordering::Relaxed);
    // The page shows the window once it has applied the glass mode, so it never flashes
    // the wrong background. If the page fails to load, show it anyway.
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(1500));
        let _ = win.show();
    });
    Ok(())
}

#[cfg(target_os = "windows")]
pub(crate) fn apply_glass(win: &tauri::WebviewWindow) -> bool {
    // A light anthracite tint under the page's own (see tokens.css): the blurred desktop
    // shows through as liquid glass, still dark enough for cream text.
    window_vibrancy::apply_acrylic(win, Some((40, 34, 31, 120))).is_ok()
}

#[cfg(target_os = "macos")]
pub(crate) fn apply_glass(win: &tauri::WebviewWindow) -> bool {
    use window_vibrancy::{NSVisualEffectMaterial, NSVisualEffectState};
    window_vibrancy::apply_vibrancy(
        win,
        NSVisualEffectMaterial::HudWindow,
        Some(NSVisualEffectState::Active),
        Some(16.0),
    )
    .is_ok()
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub(crate) fn apply_glass(_: &tauri::WebviewWindow) -> bool {
    false
}

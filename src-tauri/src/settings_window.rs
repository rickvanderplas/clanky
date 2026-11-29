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
    if let Some(win) = app.get_webview_window(LABEL) {
        let _ = win.unminimize();
        win.show()?;
        return win.set_focus();
    }

    let glass_possible = cfg!(any(target_os = "windows", target_os = "macos"));
    let win = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("settings.html".into()))
        .title("Clanky settings")
        .inner_size(880.0, 600.0)
        .min_inner_size(640.0, 460.0)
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
fn apply_glass(win: &tauri::WebviewWindow) -> bool {
    // Tint matches the brand's window glass: anthracite at about 0.64.
    window_vibrancy::apply_acrylic(win, Some((46, 40, 37, 163))).is_ok()
}

#[cfg(target_os = "macos")]
fn apply_glass(win: &tauri::WebviewWindow) -> bool {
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
fn apply_glass(_: &tauri::WebviewWindow) -> bool {
    false
}

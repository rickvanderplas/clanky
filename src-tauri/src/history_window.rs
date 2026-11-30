//! The chat history: every conversation with Clanky, to read again, copy, delete or pick
//! up in the bubble. Same glass and title bar as the settings window.

use tauri::AppHandle;

pub const LABEL: &str = "history";

pub fn open(app: &AppHandle) -> tauri::Result<()> {
    crate::settings_window::open_glass_window(
        app,
        LABEL,
        "history.html",
        "Clanky chat history",
        (980.0, 680.0),
        (620.0, 420.0),
    )
}

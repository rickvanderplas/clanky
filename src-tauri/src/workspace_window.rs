//! The workspace: Clanky's review-first coding window (ADR 0002). Same glass and title
//! bar as the settings window.

use tauri::AppHandle;

pub const LABEL: &str = "workspace";

pub fn open(app: &AppHandle) -> tauri::Result<()> {
    crate::settings_window::open_glass_window(
        app,
        LABEL,
        "workspace.html",
        "Clanky workspace",
        (1320.0, 860.0),
        (900.0, 600.0),
    )
}

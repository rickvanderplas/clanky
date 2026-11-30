//! The workspace: one window for every project (ADR 0003) with its overview, chat and
//! threads, code review (ADR 0002), artifacts and settings. Same glass and title bar as
//! the settings window.

use tauri::AppHandle;

pub const LABEL: &str = "workspace";

pub fn open(app: &AppHandle) -> tauri::Result<()> {
    crate::settings_window::open_glass_window(
        app,
        LABEL,
        "workspace.html",
        "Clanky workspace",
        (1320.0, 860.0),
        (960.0, 600.0),
    )
}

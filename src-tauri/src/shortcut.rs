//! Global shortcut that shows or hides Clanky on the desktop, from any app.

use crate::AppState;
use clanky_core::preferences::{Preferences, PreferencesService};
use tauri::{AppHandle, State};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

/// Win+Alt+C on Windows and Linux. On macOS Cmd+Option+C is Finder's "Copy as pathname",
/// so Control+Option+C.
pub const DEFAULT: &str = if cfg!(target_os = "macos") {
    "Control+Alt+C"
} else {
    "Super+Alt+C"
};

/// The shortcut in use, or `None` when it is turned off.
fn effective(prefs: &Preferences) -> Option<&str> {
    match prefs.overlay_shortcut.as_deref() {
        None => Some(DEFAULT),
        Some("") => None,
        Some(s) => Some(s),
    }
}

fn parse(text: &str) -> Result<Shortcut, String> {
    text.parse::<Shortcut>()
        .map_err(|_| format!("\"{text}\" is not a shortcut Clanky can use."))
}

pub fn plugin() -> tauri::plugin::TauriPlugin<tauri::Wry> {
    tauri_plugin_global_shortcut::Builder::new()
        .with_handler(|app, _shortcut, event| {
            if event.state() == ShortcutState::Pressed {
                crate::tray::set_shown(app, !crate::tray::shown(app));
            }
        })
        .build()
}

/// Registers the shortcut from the preferences, replacing any earlier one. `previous` is
/// `None` at startup.
pub fn apply(app: &AppHandle, previous: Option<&Preferences>, prefs: &Preferences) {
    if previous.is_some_and(|p| effective(p) == effective(prefs)) {
        return;
    }
    let shortcuts = app.global_shortcut();
    let _ = shortcuts.unregister_all();
    if let Some(text) = effective(prefs) {
        if let Err(e) = parse(text).and_then(|s| shortcuts.register(s).map_err(|e| e.to_string())) {
            eprintln!("[clanky] could not register the shortcut {text}: {e}");
        }
    }
}

#[derive(serde::Serialize)]
pub struct ShortcutView {
    /// The shortcut in use; empty when it is off.
    current: String,
    default: String,
}

#[tauri::command]
pub fn shortcut_view(state: State<AppState>) -> ShortcutView {
    let prefs = service(&state).map(|p| p.get()).unwrap_or_default();
    ShortcutView {
        current: effective(&prefs).unwrap_or_default().to_string(),
        default: DEFAULT.to_string(),
    }
}

/// Sets the shortcut: `None` for the default, an empty string to turn it off. Fails
/// without changing anything when another app already holds the new shortcut.
#[tauri::command]
pub fn shortcut_set(
    app: AppHandle,
    state: State<AppState>,
    shortcut: Option<String>,
) -> Result<Preferences, String> {
    let prefs = service(&state)?;
    let current = prefs.get();
    let mut next = current.clone();
    next.overlay_shortcut = shortcut.map(|s| s.trim().to_string());
    if effective(&next) == effective(&current) {
        return prefs.set(next);
    }
    if let Some(text) = effective(&next) {
        let wanted = parse(text)?;
        let shortcuts = app.global_shortcut();
        // Try it before saving; `apply` registers it for real once the change is saved.
        let _ = shortcuts.unregister_all();
        let taken = shortcuts.register(wanted).is_err();
        let _ = shortcuts.unregister_all();
        if taken {
            apply(&app, None, &current);
            return Err("Another app already uses this shortcut.".into());
        }
    }
    prefs.set(next)
}

fn service(state: &State<AppState>) -> Result<std::sync::Arc<PreferencesService>, String> {
    state
        .kernel
        .lock()
        .unwrap()
        .services()
        .get::<PreferencesService>()
        .ok_or_else(|| "Preferences are not available.".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_and_off() {
        let mut p = Preferences::default();
        assert_eq!(effective(&p), Some(DEFAULT));
        p.overlay_shortcut = Some(String::new());
        assert_eq!(effective(&p), None);
        p.overlay_shortcut = Some("Control+Shift+K".into());
        assert_eq!(effective(&p), Some("Control+Shift+K"));
    }

    #[test]
    fn parses_what_the_settings_window_sends() {
        for s in [DEFAULT, "Super+Alt+KeyC", "Control+Shift+Digit1", "Alt+F9"] {
            assert!(parse(s).is_ok(), "{s}");
        }
        assert!(parse("Alt+Super").is_err());
    }
}

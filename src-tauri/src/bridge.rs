//! Commands and events between the Rust core and the web UI.
//! Each module that the UI needs gets its commands here, grouped per module.

use crate::AppState;
use clanky_agent::{ConnectionsService, ConnectionsUpdate, ConnectionsView};
use clanky_core::avatar::{AvatarService, AvatarView};
use clanky_core::chat::{ChatChanged, ChatNudge, ChatService, ChatView};
use clanky_core::preferences::{Preferences, PreferencesChanged, PreferencesService};
use clanky_core::presence::PresenceService;
use clanky_core::status::{Status, StatusChanged, StatusService};
use clanky_core::{Kernel, ModuleStatus};
use serde::Serialize;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, State};

/// Event name the UI listens to; payload is an [`AvatarView`].
pub const AVATAR_VIEW_EVENT: &str = "avatar:view";
/// Payload is a [`ChatView`].
pub const CHAT_VIEW_EVENT: &str = "chat:view";
/// No payload: Clanky wants to talk, the UI nudges and opens the bubble.
pub const CHAT_NUDGE_EVENT: &str = "chat:nudge";
/// Payload is the new [`Preferences`].
pub const PREFS_EVENT: &str = "prefs:changed";

fn service<T: Send + Sync + 'static>(state: &State<AppState>) -> Result<Arc<T>, String> {
    state
        .kernel
        .lock()
        .unwrap()
        .services()
        .get::<T>()
        .ok_or_else(|| format!("service {} is not running", std::any::type_name::<T>()))
}

/// Forwards core events the UI cares about.
pub fn forward_events(app: &AppHandle, kernel: &Kernel) {
    let events = kernel.events();
    if let Some(avatar) = kernel.services().get::<AvatarService>() {
        let app = app.clone();
        events.subscribe::<StatusChanged>(move |e| {
            let _ = app.emit(AVATAR_VIEW_EVENT, avatar.view_for(e.status));
        });
    }
    let handle = app.clone();
    events.subscribe::<ChatChanged>(move |e| {
        let _ = handle.emit(CHAT_VIEW_EVENT, &e.0);
    });
    let handle = app.clone();
    events.subscribe::<ChatNudge>(move |_| {
        let _ = handle.emit(CHAT_NUDGE_EVENT, ());
    });
    let handle = app.clone();
    events.subscribe::<PreferencesChanged>(move |e| {
        crate::apply_preferences(&handle, Some(&e.previous), &e.current);
        let _ = handle.emit(PREFS_EVENT, &e.current);
    });
}

// --- core ---

#[derive(Serialize)]
pub struct AppInfo {
    name: String,
    version: String,
    os: &'static str,
}

#[tauri::command]
pub fn app_info(app: AppHandle) -> AppInfo {
    let pkg = app.package_info();
    AppInfo {
        name: pkg.name.clone(),
        version: display_version(&pkg.version.to_string()),
        os: std::env::consts::OS,
    }
}

/// Dev builds show `<version>-dev+<commit>`; release builds the plain version.
fn display_version(version: &str) -> String {
    if env!("CLANKY_CHANNEL") == "release" {
        version.to_string()
    } else {
        format!("{version}-dev+{}", env!("CLANKY_BUILD"))
    }
}

/// Opens a link from a chat message or artifact in the default browser or mail app.
/// Only web and mail links: anything else in a model's text stays inert.
#[tauri::command]
pub fn open_link(app: AppHandle, url: String) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    let lower = url.trim().to_ascii_lowercase();
    if !["http://", "https://", "mailto:"]
        .iter()
        .any(|scheme| lower.starts_with(scheme))
    {
        return Err("Only web and mail links can be opened.".into());
    }
    app.opener()
        .open_url(url.trim(), None::<&str>)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn modules_list(state: State<AppState>) -> Vec<ModuleStatus> {
    state.kernel.lock().unwrap().list()
}

// --- status ---

#[tauri::command]
pub fn status_set(state: State<AppState>, status: Status) -> Result<(), String> {
    service::<StatusService>(&state)?.set(status);
    Ok(())
}

// --- avatar ---

#[tauri::command]
pub fn avatar_view(state: State<AppState>) -> Result<AvatarView, String> {
    Ok(service::<AvatarService>(&state)?.view())
}

/// How Clanky looks in a given status, e.g. for the preview in settings.
#[tauri::command]
pub fn avatar_view_for(state: State<AppState>, status: Status) -> Result<AvatarView, String> {
    Ok(service::<AvatarService>(&state)?.view_for(status))
}

// --- chat ---

#[tauri::command]
pub fn chat_view(state: State<AppState>) -> Result<ChatView, String> {
    Ok(service::<ChatService>(&state)?.view())
}

/// Returns false when the message was not sent (empty, or Clanky is still answering).
#[tauri::command]
pub fn chat_send(state: State<AppState>, text: String) -> Result<bool, String> {
    Ok(service::<ChatService>(&state)?.send(&text))
}

#[tauri::command]
pub fn chat_acknowledge(state: State<AppState>) -> Result<(), String> {
    service::<ChatService>(&state)?.acknowledge();
    Ok(())
}

// --- overlay window ---

/// Sets the overlay window's height to fit its content; nothing on screen moves.
#[tauri::command]
pub fn overlay_fit(window: tauri::WebviewWindow, height: f64) -> Result<(), String> {
    crate::overlay::fit(&window, height).map_err(|e| e.to_string())
}

/// Shows Clanky's menu (same as the tray menu) at the cursor.
#[tauri::command]
pub fn overlay_menu(app: AppHandle, window: tauri::WebviewWindow) -> Result<(), String> {
    let menu = crate::tray::menu(&app).map_err(|e| e.to_string())?;
    window.popup_menu(&menu).map_err(|e| e.to_string())
}

/// The parts of the overlay that take clicks; elsewhere clicks go to the desktop.
#[tauri::command]
pub fn overlay_hit_regions(regions: Vec<crate::overlay::Rect>) {
    crate::overlay::set_hit_regions(regions);
}

// --- preferences and settings window ---

#[tauri::command]
pub fn prefs_get(state: State<AppState>) -> Result<Preferences, String> {
    Ok(service::<PreferencesService>(&state)?.get())
}

/// Saves the preferences and returns what was stored (out-of-range values corrected).
#[tauri::command]
pub fn prefs_set(state: State<AppState>, prefs: Preferences) -> Result<Preferences, String> {
    service::<PreferencesService>(&state)?.set(prefs)
}

// Async so the window is not created on the thread that handles the command (deadlocks
// on Windows).
#[tauri::command]
pub async fn settings_open(app: AppHandle) -> Result<(), String> {
    crate::settings_window::open(&app).map_err(|e| e.to_string())
}

/// "native" when the OS draws glass behind the settings window, otherwise "solid".
#[tauri::command]
pub fn settings_glass() -> &'static str {
    crate::settings_window::glass_mode()
}

// --- presence ---

/// You interacted with Clanky: reset his sleep timer and wake him if he was asleep.
#[tauri::command]
pub fn presence_activity(state: State<AppState>) -> Result<(), String> {
    service::<PresenceService>(&state)?.activity();
    Ok(())
}

/// Plays the greeting; the overlay calls this once it is ready to show it.
#[tauri::command]
pub fn presence_greet(state: State<AppState>) -> Result<(), String> {
    service::<PresenceService>(&state)?.greet();
    Ok(())
}

// --- connections (which model Clanky's brain uses) ---
// Async: these may run `claude auth status` or touch the keychain, which can take a moment.

#[tauri::command]
pub async fn connections_view(state: State<'_, AppState>) -> Result<ConnectionsView, String> {
    Ok(service::<ConnectionsService>(&state)?.view())
}

#[tauri::command]
pub async fn connections_set(
    state: State<'_, AppState>,
    change: ConnectionsUpdate,
) -> Result<ConnectionsView, String> {
    service::<ConnectionsService>(&state)?.update(change)
}

/// Saves the Claude API key in the OS keychain; an empty key removes it.
#[tauri::command]
pub async fn connections_set_api_key(
    state: State<'_, AppState>,
    key: String,
) -> Result<ConnectionsView, String> {
    service::<ConnectionsService>(&state)?.set_api_key(&key)
}

/// Opens a terminal with the official `claude auth login`.
#[tauri::command]
pub async fn connections_claude_login(state: State<'_, AppState>) -> Result<(), String> {
    service::<ConnectionsService>(&state)?.claude_login()
}

#[tauri::command]
pub async fn connections_refresh(state: State<'_, AppState>) -> Result<ConnectionsView, String> {
    Ok(service::<ConnectionsService>(&state)?.refresh())
}

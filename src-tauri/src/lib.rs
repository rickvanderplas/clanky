//! Tauri shell: builds the module kernel from `clanky-core`, exposes it to the web UI
//! through commands and forwards core events. All app logic lives in Rust; the web UI only draws.

mod bridge;
mod overlay;
mod settings_window;
mod tray;
mod workspace_window;

use clanky_agent::AgentModule;
use clanky_code::CodeModule;
use clanky_core::avatar::AvatarModule;
use clanky_core::chat::ChatModule;
use clanky_core::preferences::{Preferences, PreferencesModule, PreferencesService};
use clanky_core::presence::PresenceModule;
use clanky_core::status::StatusModule;
use clanky_core::{FileStore, Kernel};
use std::sync::{Arc, Mutex};
use tauri::Manager;
use tauri_plugin_autostart::ManagerExt;

/// Shared app state for commands.
pub struct AppState {
    pub kernel: Mutex<Kernel>,
}

/// All modules of Clanky. New feature? Add a module to `clanky-core` (or its own crate)
/// and register it here. Order does not matter: the kernel sorts by dependencies.
fn build_kernel(app: &tauri::App) -> Result<Kernel, Box<dyn std::error::Error>> {
    let settings_dir = app.path().app_config_dir()?.join("settings");
    let mut kernel = Kernel::new(Arc::new(FileStore::new(settings_dir)));

    let manifest = app
        .path()
        .resource_dir()
        .ok()
        .map(|dir| dir.join("sprites/clanky/manifest.json"))
        .filter(|p| p.exists());

    kernel.register(PreferencesModule)?;
    kernel.register(StatusModule)?;
    kernel.register(AvatarModule::new(manifest, "sprites/clanky/"))?;
    kernel.register(ChatModule::default())?;
    kernel.register(PresenceModule::default())?;
    let database = app.path().app_data_dir()?.join("clanky.db");
    kernel.register(AgentModule::new().with_database(database))?;
    let worktrees = app.path().app_data_dir()?.join("worktrees");
    kernel.register(CodeModule::new(worktrees))?;
    kernel.start()?;

    for m in kernel.list() {
        if m.state != clanky_core::ModuleState::Running {
            eprintln!(
                "[clanky] module {}: {:?} {}",
                m.id,
                m.state,
                m.reason.unwrap_or_default()
            );
        }
    }
    Ok(kernel)
}

/// Applies the preferences that live in the shell. `previous` is `None` at startup.
pub(crate) fn apply_preferences(
    app: &tauri::AppHandle,
    previous: Option<&Preferences>,
    prefs: &Preferences,
) {
    if let Some(win) = overlay::window(app) {
        if previous.map_or(true, |p| p.stay_on_top != prefs.stay_on_top) {
            let _ = win.set_always_on_top(prefs.stay_on_top);
        }
        // A drag already put the window where the new anchor says; only an explicit
        // change of placement moves it.
        if previous.map_or(true, |p| {
            p.placement != prefs.placement || p.size != prefs.size
        }) {
            let _ = overlay::place(&win, prefs);
        }
    }
    let autostart = app.autolaunch();
    if autostart.is_enabled().ok() != Some(prefs.start_at_login) {
        let result = if prefs.start_at_login {
            autostart.enable()
        } else {
            autostart.disable()
        };
        if let Err(e) = result {
            eprintln!("[clanky] could not change start at login: {e}");
        }
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .setup(|app| {
            let kernel = build_kernel(app)?;
            bridge::forward_events(app.handle(), &kernel);
            bridge::forward_code_events(app.handle(), &kernel);
            let prefs = kernel.services().get::<PreferencesService>();
            app.manage(AppState {
                kernel: Mutex::new(kernel),
            });
            if let Some(prefs) = prefs {
                apply_preferences(app.handle(), None, &prefs.get());
                if let Some(win) = overlay::window(app.handle()) {
                    overlay::watch_drags(&win, prefs);
                }
            }
            if let Some(win) = overlay::window(app.handle()) {
                overlay::watch_cursor(&win);
                win.show()?;
            }
            tray::create(app.handle())?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            bridge::app_info,
            bridge::modules_list,
            bridge::status_set,
            bridge::avatar_view,
            bridge::avatar_view_for,
            bridge::chat_view,
            bridge::chat_send,
            bridge::chat_acknowledge,
            bridge::overlay_fit,
            bridge::overlay_hit_regions,
            bridge::overlay_menu,
            bridge::prefs_get,
            bridge::prefs_set,
            bridge::settings_open,
            bridge::settings_glass,
            bridge::presence_activity,
            bridge::presence_greet,
            bridge::connections_view,
            bridge::connections_set,
            bridge::connections_set_api_key,
            bridge::connections_claude_login,
            bridge::connections_refresh,
            bridge::workspace_open,
            bridge::code_overview,
            bridge::code_events,
            bridge::code_diff,
            bridge::code_add_repo,
            bridge::code_start,
            bridge::code_send,
            bridge::code_answer,
            bridge::code_cancel,
            bridge::code_accept,
            bridge::code_reject,
            bridge::code_undo,
        ])
        .run(tauri::generate_context!())
        .expect("failed to start Clanky");
}

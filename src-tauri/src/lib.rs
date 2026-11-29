//! Tauri shell: builds the module kernel from `clanky-core`, exposes it to the web UI
//! through commands and forwards core events. All app logic lives in Rust; the web UI only draws.

mod bridge;
mod overlay;
mod tray;

use clanky_agent::AgentModule;
use clanky_core::avatar::AvatarModule;
use clanky_core::chat::ChatModule;
use clanky_core::status::StatusModule;
use clanky_core::{FileStore, Kernel};
use std::sync::{Arc, Mutex};
use tauri::Manager;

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

    kernel.register(StatusModule)?;
    kernel.register(AvatarModule::new(manifest, "sprites/clanky/"))?;
    kernel.register(ChatModule::default())?;
    kernel.register(AgentModule::new())?;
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

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            let kernel = build_kernel(app)?;
            bridge::forward_events(app.handle(), &kernel);
            app.manage(AppState {
                kernel: Mutex::new(kernel),
            });
            if let Some(win) = overlay::window(app.handle()) {
                overlay::place_default(&win)?;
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
            bridge::chat_view,
            bridge::chat_send,
            bridge::chat_acknowledge,
            bridge::overlay_fit,
        ])
        .run(tauri::generate_context!())
        .expect("failed to start Clanky");
}

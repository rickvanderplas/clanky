//! Commands and events between the Rust core and the web UI.
//! Each module that the UI needs gets its commands here, grouped per module.

use crate::AppState;
use clanky_core::avatar::{AvatarService, AvatarView};
use clanky_core::status::{Status, StatusChanged, StatusService};
use clanky_core::{Kernel, ModuleStatus};
use serde::Serialize;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, State};

/// Event name the UI listens to; payload is an [`AvatarView`].
pub const AVATAR_VIEW_EVENT: &str = "avatar:view";

fn service<T: Send + Sync + 'static>(state: &State<AppState>) -> Result<Arc<T>, String> {
    state
        .kernel
        .lock()
        .unwrap()
        .services()
        .get::<T>()
        .ok_or_else(|| format!("service {} is not running", std::any::type_name::<T>()))
}

/// Pushes a fresh avatar view to the UI whenever the status changes.
pub fn forward_events(app: &AppHandle, kernel: &Kernel) {
    let Some(avatar) = kernel.services().get::<AvatarService>() else {
        return;
    };
    let app = app.clone();
    kernel.events().subscribe::<StatusChanged>(move |e| {
        let _ = app.emit(AVATAR_VIEW_EVENT, avatar.view_for(e.status));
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

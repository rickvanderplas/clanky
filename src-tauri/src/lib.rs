//! Tauri shell: builds the module kernel from `clanky-core`, exposes it to the web UI
//! through commands and forwards core events. All app logic lives in Rust; the web UI only draws.

mod assistant;
mod bridge;
mod github;
mod history_window;
mod overlay;
mod projects;
mod settings_window;
mod shortcut;
mod sync;
mod terminal_window;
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
use clanky_github::GitHubModule;
use clanky_tools::ToolsModule;
use std::sync::{Arc, Mutex};
use tauri::Manager;
use tauri_plugin_autostart::ManagerExt;

/// Shared app state for commands.
pub struct AppState {
    pub kernel: Mutex<Kernel>,
    /// Sync with the owner's Clanky server; none without a database.
    pub sync: Option<std::sync::Arc<sync::SyncService>>,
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
    kernel.register(ToolsModule::new())?;
    let worktrees = app.path().app_data_dir()?.join("worktrees");
    kernel.register(CodeModule::new(worktrees))?;
    kernel.register(GitHubModule::new())?;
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
        // At startup `run` shows the window itself, once it is set up.
        if previous.is_some_and(|p| p.show_on_desktop != prefs.show_on_desktop) {
            overlay::set_visible(&win, prefs.show_on_desktop);
        }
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
    tray::sync(app, prefs);
    shortcut::apply(app, previous, prefs);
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
    #[allow(unused_mut)]
    let mut app = tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .plugin(tauri_plugin_notification::init())
        .plugin(shortcut::plugin())
        .register_uri_scheme_protocol("artifact", |ctx, request| {
            projects::artifact_protocol(ctx.app_handle(), &request)
        })
        .setup(|app| {
            let kernel = build_kernel(app)?;
            bridge::forward_events(app.handle(), &kernel);
            assistant::install(app.handle(), &kernel);
            terminal_window::install(app.handle(), &kernel);
            bridge::forward_code_events(app.handle(), &kernel);
            let prefs = kernel.services().get::<PreferencesService>();
            let sync = sync::SyncService::start(app.handle(), &kernel);
            app.manage(AppState {
                kernel: Mutex::new(kernel),
                sync,
            });
            let show = prefs.as_ref().map_or(true, |p| p.get().show_on_desktop);
            if let Some(prefs) = prefs {
                apply_preferences(app.handle(), None, &prefs.get());
                if let Some(win) = overlay::window(app.handle()) {
                    overlay::watch_drags(&win, prefs);
                }
            }
            if let Some(win) = overlay::window(app.handle()) {
                overlay::follow_spaces(&win);
                overlay::watch_cursor(&win);
                if show {
                    overlay::set_visible(&win, true);
                }
            }
            tray::create(app.handle())?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            bridge::app_info,
            bridge::open_link,
            bridge::modules_list,
            bridge::status_set,
            bridge::avatar_view,
            bridge::avatar_view_for,
            bridge::chat_view,
            bridge::chat_send,
            bridge::chat_acknowledge,
            bridge::chat_new,
            bridge::chat_history,
            bridge::chat_saved,
            bridge::chat_delete,
            bridge::chat_resume,
            bridge::history_open,
            bridge::overlay_fit,
            bridge::overlay_hidden,
            bridge::overlay_hit_regions,
            bridge::menu_action,
            bridge::clipboard_read,
            bridge::clipboard_write,
            bridge::prefs_get,
            bridge::prefs_set,
            bridge::settings_open,
            shortcut::shortcut_view,
            shortcut::shortcut_set,
            bridge::settings_glass,
            bridge::presence_activity,
            bridge::presence_greet,
            bridge::connections_view,
            bridge::connections_set,
            bridge::connections_set_api_key,
            bridge::connections_claude_login,
            bridge::connections_refresh,
            assistant::tools_view,
            assistant::tools_set,
            assistant::tools_set_search_key,
            assistant::tools_add_folder,
            bridge::profile_view,
            bridge::profile_set,
            bridge::usage_summary,
            bridge::usage_report,
            projects::projects_open,
            projects::projects_list,
            projects::project_create,
            projects::project_view,
            projects::project_update,
            sync::sync_view,
            sync::sync_connect,
            sync::sync_now,
            sync::sync_disconnect,
            sync::sync_devices,
            sync::sync_new_code,
            sync::sync_revoke,
            sync::sync_rename,
            projects::project_delete,
            projects::project_settings,
            projects::project_put_source,
            projects::project_set_member,
            projects::project_add_source,
            projects::project_remove_source,
            projects::project_memory_edit,
            projects::project_memory_delete,
            projects::artifact_view,
            projects::artifact_restore,
            projects::artifact_set_network,
            projects::library_upload,
            projects::thread_view,
            projects::thread_stop,
            projects::thread_send,
            projects::thread_rename,
            projects::decision_answer,
            projects::project_chat_lines,
            projects::project_chat_send,
            bridge::workspace_open,
            terminal_window::terminal_open,
            terminal_window::terminal_tabs,
            terminal_window::terminal_new,
            terminal_window::terminal_input,
            terminal_window::terminal_resize,
            terminal_window::terminal_snapshot,
            terminal_window::terminal_rename,
            terminal_window::terminal_set_clanky,
            terminal_window::terminal_interrupt,
            terminal_window::terminal_close,
            bridge::code_overview,
            bridge::code_events,
            bridge::code_diff,
            bridge::code_add_repo,
            bridge::code_set_repo,
            bridge::code_rename_project,
            bridge::code_delete_project,
            bridge::code_open_folder,
            bridge::code_fetch,
            bridge::code_start,
            bridge::code_send,
            bridge::code_answer,
            bridge::code_cancel,
            bridge::code_accept,
            bridge::code_reject,
            bridge::code_undo,
            github::github_view,
            github::github_sign_in,
            github::github_cancel,
            github::github_set_token,
            github::github_sign_out,
            github::github_open,
            github::code_open_pr,
        ])
        .build(tauri::generate_context!())
        .expect("failed to start Clanky");
    // A desktop companion, not a regular app: no Dock icon, and Clanky can float over
    // other apps' full-screen Spaces. This only takes effect before the app launches,
    // so it can't go in `setup`.
    #[cfg(target_os = "macos")]
    app.set_activation_policy(tauri::ActivationPolicy::Accessory);
    app.run(|app, event| {
        if let tauri::RunEvent::Exit = event {
            terminal_window::shutdown(app);
        }
    });
}

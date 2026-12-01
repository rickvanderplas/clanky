//! Commands and events between the Rust core and the web UI.
//! Each module that the UI needs gets its commands here, grouped per module.

use crate::AppState;
use clanky_agent::{
    ConnectionsService, ConnectionsUpdate, ConnectionsView, Directory, Principal, Profile,
    ProfileService, ProfileUpdate, ProjectContext, ProjectId, ProjectService, Source, UsageReport,
    UsageService, UsageSummary,
};
use clanky_code::service::BackendInfo;
use clanky_code::{CodeService, PermissionAnswer, StartTask, TaskEvent, TaskId, TaskInfo};
use clanky_core::avatar::{AvatarService, AvatarView};
use clanky_core::chat::{
    ChatChanged, ChatHistoryChanged, ChatNudge, ChatService, ChatSummary, ChatView, SavedChat,
};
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
/// The chat history changed: a conversation was saved, picked up again or deleted.
pub const CHAT_HISTORY_EVENT: &str = "chat:history";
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
    events.subscribe::<ChatHistoryChanged>(move |_| {
        let _ = handle.emit(CHAT_HISTORY_EVENT, ());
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

/// Empties the bubble and starts a new conversation; the old one stays in the history.
#[tauri::command]
pub fn chat_new(state: State<AppState>) -> Result<(), String> {
    service::<ChatService>(&state)?.new_chat();
    Ok(())
}

/// The chat history, newest first; only the chats that mention `query` when it is given.
#[tauri::command]
pub fn chat_history(
    state: State<AppState>,
    query: Option<String>,
) -> Result<Vec<ChatSummary>, String> {
    Ok(service::<ChatService>(&state)?.history(query.as_deref().unwrap_or("")))
}

#[tauri::command]
pub fn chat_saved(state: State<AppState>, id: u64) -> Result<Option<SavedChat>, String> {
    Ok(service::<ChatService>(&state)?.saved_chat(id))
}

#[tauri::command]
pub fn chat_delete(state: State<AppState>, id: u64) -> Result<(), String> {
    service::<ChatService>(&state)?.delete_chat(id);
    Ok(())
}

/// Brings a conversation from the history back into the bubble and opens it.
#[tauri::command]
pub fn chat_resume(app: AppHandle, state: State<AppState>, id: u64) -> Result<(), String> {
    if !service::<ChatService>(&state)?.resume(id) {
        return Err("That chat is no longer in the history.".into());
    }
    let _ = app.emit(crate::tray::CHAT_OPEN_EVENT, ());
    if let Some(win) = crate::overlay::window(&app) {
        let _ = win.set_focus();
    }
    Ok(())
}

#[tauri::command]
pub async fn history_open(app: AppHandle) -> Result<(), String> {
    crate::history_window::open(&app).map_err(|e| e.to_string())
}

// --- overlay window ---

/// Sets the overlay window's height to fit its content; nothing on screen moves.
#[tauri::command]
pub fn overlay_fit(window: tauri::WebviewWindow, height: f64) -> Result<(), String> {
    crate::overlay::fit(&window, height).map_err(|e| e.to_string())
}

/// Clanky's exit animation is over; hides the overlay unless he was shown again since.
#[tauri::command]
pub fn overlay_hidden(window: tauri::WebviewWindow, generation: u64) {
    crate::overlay::finish_hide(&window, generation);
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

/// The owner's name, what Clanky calls them, and how formally.
#[tauri::command]
pub async fn profile_view(state: State<'_, AppState>) -> Result<Profile, String> {
    Ok(service::<ProfileService>(&state)?.view())
}

#[tauri::command]
pub async fn profile_set(
    state: State<'_, AppState>,
    change: ProfileUpdate,
) -> Result<Profile, String> {
    service::<ProfileService>(&state)?.update(change)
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

/// Tokens, cost and plan limits for the settings window.
#[tauri::command]
pub async fn usage_summary(state: State<'_, AppState>) -> Result<UsageSummary, String> {
    Ok(service::<UsageService>(&state)?.summary(None, clanky_agent::usage::now()))
}

/// The usage page: the last `days` days, with days starting at local midnight.
#[tauri::command]
pub async fn usage_report(
    state: State<'_, AppState>,
    days: u32,
    utc_offset: i64,
) -> Result<UsageReport, String> {
    Ok(service::<UsageService>(&state)?.report(days, clanky_agent::usage::now(), utc_offset))
}

// --- coding workspace ---

/// Payload of [`CODE_EVENT`].
#[derive(Clone, Serialize)]
pub struct CodeEventPayload {
    pub task: TaskId,
    pub event: TaskEvent,
}

/// Every event of every coding task; the workspace filters by task.
pub const CODE_EVENT: &str = "code:event";

/// Forwards coding task events to the workspace window.
pub fn forward_code_events(app: &AppHandle, kernel: &Kernel) {
    if let Some(code) = kernel.services().get::<CodeService>() {
        let handle = app.clone();
        code.subscribe(move |task, event| {
            let _ = handle.emit(
                CODE_EVENT,
                CodeEventPayload {
                    task,
                    event: event.clone(),
                },
            );
        });
    }
}

/// The person at this desktop.
pub(crate) fn desktop_principal(state: &State<AppState>) -> Result<Principal, String> {
    Ok(service::<Directory>(state)?.resolve("desktop", None))
}

#[derive(Serialize)]
pub struct CodeProject {
    /// As a string: random 63-bit ids do not fit a JavaScript number.
    pub id: String,
    pub name: String,
    pub repo: Option<String>,
    /// The repository's `origin`, e.g. `github.com/owner/name`.
    pub remote: Option<String>,
    pub can_manage: bool,
}

/// `origin`'s url from the repository's git config, without reading anything else.
fn origin_of(repo: &std::path::Path) -> Option<String> {
    let config = std::fs::read_to_string(repo.join(".git").join("config")).ok()?;
    let mut in_origin = false;
    for line in config.lines().map(str::trim) {
        if line.starts_with('[') {
            in_origin = line == "[remote \"origin\"]";
        } else if in_origin {
            if let Some(url) = line.strip_prefix("url").map(str::trim) {
                let url = url.trim_start_matches('=').trim();
                let url = url
                    .trim_start_matches("https://")
                    .trim_start_matches("git@")
                    .replacen(':', "/", if url.starts_with("git@") { 1 } else { 0 });
                return Some(url.trim_end_matches(".git").to_string());
            }
        }
    }
    None
}

#[derive(Serialize)]
pub struct CodeOverview {
    pub projects: Vec<CodeProject>,
    pub tasks: Vec<TaskInfo>,
    pub agents: Vec<BackendInfo>,
}

#[tauri::command]
pub async fn workspace_open(app: AppHandle) -> Result<(), String> {
    crate::workspace_window::open(&app).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn code_overview(state: State<AppState>) -> Result<CodeOverview, String> {
    let who = desktop_principal(&state)?;
    let code = service::<CodeService>(&state)?;
    let projects = service::<ProjectService>(&state)?
        .list(&who, false)
        .into_iter()
        .map(|p| {
            let repo = ProjectContext::of(&p).repo;
            CodeProject {
                id: p.id.0.to_string(),
                remote: repo.as_deref().and_then(origin_of),
                repo: repo.map(|r| r.display().to_string()),
                can_manage: p
                    .role_of(&who)
                    .is_some_and(clanky_agent::ProjectRole::can_manage),
                name: p.name,
            }
        })
        .collect();
    Ok(CodeOverview {
        projects,
        tasks: code.list(&who),
        agents: code.backends(),
    })
}

#[tauri::command]
pub fn code_events(state: State<AppState>, task: TaskId) -> Result<Vec<TaskEvent>, String> {
    service::<CodeService>(&state)?.events(&desktop_principal(&state)?, task)
}

#[tauri::command]
pub async fn code_diff(state: State<'_, AppState>, task: TaskId) -> Result<String, String> {
    service::<CodeService>(&state)?.diff(&desktop_principal(&state)?, task)
}

/// Makes a project for a local repository, or returns the one that has it.
#[tauri::command]
pub fn code_add_repo(state: State<AppState>, path: String) -> Result<String, String> {
    let who = desktop_principal(&state)?;
    let projects = service::<ProjectService>(&state)?;
    let path = std::path::PathBuf::from(path.trim());
    if !path.join(".git").exists() {
        return Err(format!("{} is not a git repository", path.display()));
    }
    if let Some(p) = projects
        .list(&who, false)
        .into_iter()
        .find(|p| ProjectContext::of(p).repo.as_deref() == Some(path.as_path()))
    {
        return Ok(p.id.0.to_string());
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Project".into());
    let project = projects.create(&who, &name).map_err(|e| e.to_string())?;
    projects
        .add_source(&who, project.id, Source::Repo { path, remote: None })
        .map_err(|e| e.to_string())?;
    Ok(project.id.0.to_string())
}

fn project_id(text: &str) -> Result<ProjectId, String> {
    text.parse()
        .map(ProjectId)
        .map_err(|_| "unknown project".into())
}

/// Links `path` as the project's repository, in place of the one it had; an empty path
/// unlinks it. The repository itself is never touched.
#[tauri::command]
pub fn code_set_repo(state: State<AppState>, project: String, path: String) -> Result<(), String> {
    let who = desktop_principal(&state)?;
    let projects = service::<ProjectService>(&state)?;
    let id = project_id(&project)?;
    let path = crate::projects::expand_home(path.trim());
    if !path.as_os_str().is_empty() && !path.join(".git").exists() {
        return Err(format!("{} is not a git repository", path.display()));
    }
    let current = projects.get(&who, id).map_err(|e| e.to_string())?;
    if let Some(index) = current
        .sources
        .iter()
        .position(|s| matches!(s, Source::Repo { .. }))
    {
        projects
            .remove_source(&who, id, index)
            .map_err(|e| e.to_string())?;
    }
    // Tasks worked in the old repository: they stop, their logs stay readable.
    if let Ok(code) = service::<CodeService>(&state) {
        for task in code.list(&who).into_iter().filter(|t| t.project == id.0) {
            let _ = code.cancel(&who, task.id);
        }
    }
    if !path.as_os_str().is_empty() {
        projects
            .add_source(&who, id, Source::Repo { path, remote: None })
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// The project's repository on this device.
fn repo_of(state: &State<AppState>, project: &str) -> Result<std::path::PathBuf, String> {
    let who = desktop_principal(state)?;
    let p = service::<ProjectService>(state)?
        .get(&who, project_id(project)?)
        .map_err(|e| e.to_string())?;
    ProjectContext::of(&p)
        .repo
        .ok_or_else(|| "this project has no repository".into())
}

/// Shows the repository folder in Finder or Explorer.
#[tauri::command]
pub fn code_open_folder(
    app: AppHandle,
    state: State<AppState>,
    project: String,
) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    let path = repo_of(&state, &project)?;
    app.opener()
        .open_path(path.display().to_string(), None::<&str>)
        .map_err(|e| e.to_string())
}

/// Runs `git fetch` in the repository and says what came in.
#[tauri::command]
pub async fn code_fetch(state: State<'_, AppState>, project: String) -> Result<String, String> {
    let path = repo_of(&state, &project)?;
    let out = std::process::Command::new("git")
        .args(["fetch", "--prune"])
        .current_dir(&path)
        .output()
        .map_err(|e| format!("could not run git: {e}"))?;
    let text = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if !out.status.success() {
        return Err(if text.is_empty() {
            "git fetch failed".into()
        } else {
            text
        });
    }
    Ok(if text.is_empty() {
        "Already up to date.".into()
    } else {
        "Fetched from the remote.".into()
    })
}

/// Renames a project from the workspace.
#[tauri::command]
pub fn code_rename_project(
    state: State<AppState>,
    project: String,
    name: String,
) -> Result<(), String> {
    let who = desktop_principal(&state)?;
    service::<ProjectService>(&state)?
        .update(
            &who,
            project_id(&project)?,
            clanky_agent::ProjectUpdate {
                name: Some(name),
                ..Default::default()
            },
        )
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Deletes a project from the workspace: its coding tasks are cancelled first. The
/// repository and its worktrees on disk stay.
#[tauri::command]
pub fn code_delete_project(state: State<AppState>, project: String) -> Result<(), String> {
    let who = desktop_principal(&state)?;
    let id = project_id(&project)?;
    // Check the right before cancelling anything.
    let p = service::<ProjectService>(&state)?
        .get(&who, id)
        .map_err(|e| e.to_string())?;
    if !p
        .role_of(&who)
        .is_some_and(clanky_agent::ProjectRole::can_manage)
    {
        return Err("only the project's owner can delete it".into());
    }
    if let Ok(code) = service::<CodeService>(&state) {
        for task in code.list(&who).into_iter().filter(|t| t.project == id.0) {
            let _ = code.cancel(&who, task.id);
        }
    }
    crate::projects::delete_project(&state, &who, id)
}

#[tauri::command]
pub fn code_start(
    state: State<AppState>,
    project: String,
    goal: String,
    agent: Option<String>,
) -> Result<TaskId, String> {
    let who = desktop_principal(&state)?;
    let project = project.parse().map_err(|_| "unknown project")?;
    let project = service::<ProjectService>(&state)?
        .get(&who, ProjectId(project))
        .map_err(|e| e.to_string())?;
    service::<CodeService>(&state)?.start(StartTask {
        principal: who,
        project,
        goal,
        backend: agent,
        test_command: None,
        resume: None,
        thread: None,
    })
}

/// A follow-up message. With another agent than the task's, that agent takes over.
#[tauri::command]
pub async fn code_send(
    state: State<'_, AppState>,
    task: TaskId,
    text: String,
    agent: Option<String>,
) -> Result<(), String> {
    let who = desktop_principal(&state)?;
    let code = service::<CodeService>(&state)?;
    match agent {
        Some(a) => code.switch_agent(&who, task, &a, &text),
        None => code.send(&who, task, &text),
    }
}

#[tauri::command]
pub fn code_answer(
    state: State<AppState>,
    task: TaskId,
    request: String,
    answer: PermissionAnswer,
) -> Result<(), String> {
    service::<CodeService>(&state)?.answer(&desktop_principal(&state)?, task, &request, answer)
}

#[tauri::command]
pub fn code_cancel(state: State<AppState>, task: TaskId) -> Result<(), String> {
    service::<CodeService>(&state)?.cancel(&desktop_principal(&state)?, task)
}

/// Commits the work on the task branch. Returns the branch name.
#[tauri::command]
pub async fn code_accept(state: State<'_, AppState>, task: TaskId) -> Result<String, String> {
    service::<CodeService>(&state)?.accept(&desktop_principal(&state)?, task, None)
}

#[tauri::command]
pub async fn code_reject(state: State<'_, AppState>, task: TaskId) -> Result<(), String> {
    service::<CodeService>(&state)?.reject(&desktop_principal(&state)?, task)
}

#[tauri::command]
pub async fn code_undo(state: State<'_, AppState>, task: TaskId) -> Result<(), String> {
    service::<CodeService>(&state)?.undo(&desktop_principal(&state)?, task)
}

// --- clipboard, for the right-click menus ---

#[tauri::command]
pub fn clipboard_read(app: AppHandle) -> Result<String, String> {
    use tauri_plugin_clipboard_manager::ClipboardExt;
    app.clipboard().read_text().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn clipboard_write(app: AppHandle, text: String) -> Result<(), String> {
    use tauri_plugin_clipboard_manager::ClipboardExt;
    app.clipboard().write_text(text).map_err(|e| e.to_string())
}

/// Runs an item from Clanky's menu (the tray menu), for the in-page menu on Clanky.
#[tauri::command]
pub fn menu_action(app: AppHandle, id: String) {
    crate::tray::run(&app, &id);
}

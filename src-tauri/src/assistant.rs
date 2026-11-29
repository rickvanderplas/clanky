//! The assistant tools in the shell: confirmations as a native dialog (rfd; the Tauri
//! dialog plugin still pins an older GTK than Tauri itself), notifications
//! through the OS, and the commands of Settings → Tools.

use crate::AppState;
use clanky_agent::confirm::describe;
use clanky_agent::{Confirmations, Confirmer, Principal, ToolCall, ToolSpec};
use clanky_tools::{Notifier, ToolsService, ToolsUpdate, ToolsView};
use rfd::{FileDialog, MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};
use std::sync::Arc;
use tauri::{AppHandle, State};
use tauri_plugin_notification::NotificationExt;

/// Asks with a native dialog. Turns run on background threads, so blocking is fine; on the
/// main thread it would freeze the app, so a call from there is declined.
struct DialogConfirmer;

const ALLOW: &str = "Allow";

impl Confirmer for DialogConfirmer {
    fn confirm(&self, _: &Principal, tool: &ToolSpec, call: &ToolCall) -> bool {
        if std::thread::current().name() == Some("main") {
            eprintln!("[clanky] declined {} on the main thread", tool.name);
            return false;
        }
        let answer = MessageDialog::new()
            .set_title("Clanky asks first")
            .set_description(describe(tool, call))
            .set_level(MessageLevel::Warning)
            .set_buttons(MessageButtons::OkCancelCustom(ALLOW.into(), "Don't".into()))
            .show();
        matches!(answer, MessageDialogResult::Ok | MessageDialogResult::Yes)
            || answer == MessageDialogResult::Custom(ALLOW.into())
    }
}

struct OsNotifier(AppHandle);

impl Notifier for OsNotifier {
    fn notify(&self, title: &str, body: &str) -> Result<(), String> {
        self.0
            .notification()
            .builder()
            .title(title)
            .body(body)
            .show()
            .map_err(|e| e.to_string())
    }
}

/// Connects the core's confirmations and notifications to this app.
pub fn install(app: &AppHandle, kernel: &clanky_core::Kernel) {
    if let Some(c) = kernel.services().get::<Confirmations>() {
        c.set(Some(Arc::new(DialogConfirmer)));
    }
    if let Some(t) = kernel.services().get::<ToolsService>() {
        t.set_notifier(Some(Arc::new(OsNotifier(app.clone()))));
    }
}

fn tools(state: &State<AppState>) -> Result<Arc<ToolsService>, String> {
    state
        .kernel
        .lock()
        .unwrap()
        .services()
        .get::<ToolsService>()
        .ok_or_else(|| "the tools module is not running".to_string())
}

#[tauri::command]
pub async fn tools_view(state: State<'_, AppState>) -> Result<ToolsView, String> {
    Ok(tools(&state)?.view())
}

#[tauri::command]
pub async fn tools_set(
    state: State<'_, AppState>,
    change: ToolsUpdate,
) -> Result<ToolsView, String> {
    tools(&state)?.update(change)
}

/// Saves the chosen search service's API key in the OS keychain; empty removes it.
#[tauri::command]
pub async fn tools_set_search_key(
    state: State<'_, AppState>,
    key: String,
) -> Result<ToolsView, String> {
    tools(&state)?.set_search_key(&key)
}

/// Lets the person pick a folder and adds it to the allowed folders.
#[tauri::command]
pub async fn tools_add_folder(state: State<'_, AppState>) -> Result<ToolsView, String> {
    let service = tools(&state)?;
    let Some(path) = FileDialog::new()
        .set_title("Folder Clanky may use")
        .pick_folder()
    else {
        return Ok(service.view());
    };
    let mut roots = service.view().file_roots;
    roots.push(path.display().to_string());
    service.update(ToolsUpdate {
        file_roots: Some(roots),
        ..Default::default()
    })
}

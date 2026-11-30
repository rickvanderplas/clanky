//! The shared terminal window: tabs with a real shell that the person and Clanky both type
//! in. The tabs live in `clanky_tools::terminal`; this window draws them and forwards keys.

use crate::AppState;
use clanky_tools::terminal::{TabView, TerminalSink, Terminals};
use serde::Serialize;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, State};

pub const LABEL: &str = "terminal";

/// Output of a tab: `{ id, data }`.
pub const OUTPUT_EVENT: &str = "terminal:output";
/// The tabs changed.
pub const TABS_EVENT: &str = "terminal:tabs";

pub fn open(app: &AppHandle) -> tauri::Result<()> {
    crate::settings_window::open_glass_window(
        app,
        LABEL,
        "terminal.html",
        "Clanky terminal",
        (1040.0, 680.0),
        (560.0, 320.0),
    )
}

#[derive(Clone, Serialize)]
struct Output<'a> {
    id: u32,
    data: &'a str,
}

struct WindowSink(AppHandle);

impl TerminalSink for WindowSink {
    fn output(&self, id: u32, data: &str) {
        let _ = self.0.emit_to(LABEL, OUTPUT_EVENT, Output { id, data });
    }

    fn tabs(&self, tabs: Vec<TabView>) {
        let _ = self.0.emit_to(LABEL, TABS_EVENT, tabs);
    }

    fn show(&self) {
        let app = self.0.clone();
        // Tool calls run off the main thread; windows are made on it.
        let _ = self.0.run_on_main_thread(move || {
            if app.get_webview_window(LABEL).is_none() {
                if let Err(e) = open(&app) {
                    eprintln!("[clanky] could not open the terminal: {e}");
                }
            }
        });
    }
}

/// Connects the tabs to the window.
pub fn install(app: &AppHandle, kernel: &clanky_core::Kernel) {
    if let Some(t) = kernel.services().get::<Terminals>() {
        t.set_sink(Some(Arc::new(WindowSink(app.clone()))));
    }
}

/// Stops every shell when Clanky quits.
pub fn shutdown(app: &AppHandle) {
    if let Some(state) = app.try_state::<AppState>() {
        if let Some(t) = state.kernel.lock().unwrap().services().get::<Terminals>() {
            t.close_all();
        }
    }
}

fn terminals(state: &State<AppState>) -> Result<Arc<Terminals>, String> {
    state
        .kernel
        .lock()
        .unwrap()
        .services()
        .get::<Terminals>()
        .ok_or_else(|| "the terminal is not running".to_string())
}

#[tauri::command]
pub async fn terminal_open(app: AppHandle) -> Result<(), String> {
    open(&app).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn terminal_tabs(state: State<AppState>) -> Result<Vec<TabView>, String> {
    Ok(terminals(&state)?.list())
}

#[tauri::command]
pub async fn terminal_new(
    state: State<'_, AppState>,
    cwd: Option<String>,
    cols: u16,
    rows: u16,
) -> Result<TabView, String> {
    terminals(&state)?.open(None, cwd.as_deref(), cols, rows)
}

#[tauri::command]
pub fn terminal_input(state: State<AppState>, id: u32, data: String) -> Result<(), String> {
    terminals(&state)?.input(id, &data)
}

#[tauri::command]
pub fn terminal_resize(
    state: State<AppState>,
    id: u32,
    cols: u16,
    rows: u16,
) -> Result<(), String> {
    terminals(&state)?.resize(id, cols, rows)
}

#[tauri::command]
pub fn terminal_snapshot(state: State<AppState>, id: u32) -> Result<String, String> {
    terminals(&state)?.snapshot(id)
}

#[tauri::command]
pub fn terminal_rename(state: State<AppState>, id: u32, title: String) -> Result<(), String> {
    terminals(&state)?.rename(id, &title)
}

#[tauri::command]
pub fn terminal_set_clanky(state: State<AppState>, id: u32, allowed: bool) -> Result<(), String> {
    terminals(&state)?.set_clanky_allowed(id, allowed)
}

#[tauri::command]
pub fn terminal_interrupt(state: State<AppState>, id: u32) -> Result<(), String> {
    terminals(&state)?.interrupt(id)
}

#[tauri::command]
pub fn terminal_close(state: State<AppState>, id: u32) -> Result<(), String> {
    terminals(&state)?.close(id)
}

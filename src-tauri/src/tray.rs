//! Tray icon: the overlay has no title bar, so this is where you find Clanky's menu.

use crate::AppState;
use clanky_core::chat::{ChatService, Reply};
use clanky_core::preferences::{Preferences, PreferencesService};
use std::sync::atomic::{AtomicUsize, Ordering};
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager};

/// Event the UI listens to: open the chat bubble.
pub const CHAT_OPEN_EVENT: &str = "chat:open";

/// Lines for "Make Clanky say something", until real modules give him things to say.
fn sample_line(n: usize) -> Reply {
    match n % 3 {
        0 => Reply::text("Hi, I'm Clanky. Click me whenever you want to talk.")
            .with_suggestions(["Hello", "What can you do?"]),
        1 => Reply::text("Nothing needs your attention right now. I'll tap you on the shoulder when something does.")
            .with_suggestions(["Thanks"]),
        _ => Reply::text("My brain isn't connected yet, but the chat works. Try typing something.")
            .with_suggestions(["Testing, testing"]),
    }
}

fn chat(app: &AppHandle) -> Option<std::sync::Arc<ChatService>> {
    app.state::<AppState>()
        .kernel
        .lock()
        .unwrap()
        .services()
        .get::<ChatService>()
}

/// The tray's "Show Clanky on desktop" item, kept so its check mark follows the setting.
struct ShowItem(CheckMenuItem<tauri::Wry>);

/// Shows or hides Clanky on the desktop and remembers it.
pub fn set_shown(app: &AppHandle, shown: bool) {
    let prefs = app
        .state::<AppState>()
        .kernel
        .lock()
        .unwrap()
        .services()
        .get::<PreferencesService>();
    if let Some(prefs) = prefs {
        if let Err(e) = prefs.update(|p| p.show_on_desktop = shown) {
            eprintln!("[clanky] could not change show on desktop: {e}");
        }
    }
}

/// Whether Clanky is on the desktop.
pub fn shown(app: &AppHandle) -> bool {
    app.state::<AppState>()
        .kernel
        .lock()
        .unwrap()
        .services()
        .get::<PreferencesService>()
        .map_or(true, |p| p.get().show_on_desktop)
}

/// Brings the tray menu in line with changed preferences.
pub fn sync(app: &AppHandle, prefs: &Preferences) {
    if let Some(item) = app.try_state::<ShowItem>() {
        let _ = item.0.set_checked(prefs.show_on_desktop);
    }
}

/// Clanky's tray menu. Right-clicking Clanky shows the same actions in-page.
pub fn menu(app: &AppHandle, shown: bool) -> tauri::Result<Menu<tauri::Wry>> {
    let talk = MenuItem::with_id(app, "talk", "Talk to Clanky", true, None::<&str>)?;
    let history = MenuItem::with_id(app, "history", "Chat history", true, None::<&str>)?;
    let say = MenuItem::with_id(app, "say", "Make Clanky say something", true, None::<&str>)?;
    let workspace = MenuItem::with_id(app, "workspace", "Workspace", true, None::<&str>)?;
    let terminal = MenuItem::with_id(app, "terminal", "Terminal", true, None::<&str>)?;
    let settings = MenuItem::with_id(app, "settings", "Settings", true, None::<&str>)?;
    let show = CheckMenuItem::with_id(
        app,
        "show_on_desktop",
        "Show Clanky on desktop",
        true,
        shown,
        None::<&str>,
    )?;
    app.manage(ShowItem(show.clone()));
    let quit = MenuItem::with_id(app, "quit", "Quit Clanky", true, None::<&str>)?;
    Menu::with_items(
        app,
        &[
            &talk,
            &history,
            &say,
            &workspace,
            &terminal,
            &settings,
            &PredefinedMenuItem::separator(app)?,
            &show,
            &PredefinedMenuItem::separator(app)?,
            &quit,
        ],
    )
}

/// Handles a click in Clanky's menu, wherever it was shown.
pub fn run(app: &AppHandle, id: &str) {
    static SAID: AtomicUsize = AtomicUsize::new(0);
    match id {
        "talk" => {
            // The chat lives in the overlay, so talking brings Clanky back.
            set_shown(app, true);
            let _ = app.emit(CHAT_OPEN_EVENT, ());
        }
        "new_chat" => {
            if let Some(chat) = chat(app) {
                chat.new_chat();
            }
        }
        "history" => {
            if let Err(e) = crate::history_window::open(app) {
                eprintln!("[clanky] could not open the chat history: {e}");
            }
        }
        "say" => {
            set_shown(app, true);
            if let Some(chat) = chat(app) {
                chat.say(sample_line(SAID.fetch_add(1, Ordering::Relaxed)));
            }
        }
        // "projects" is the old name for the workspace, kept for menus that still send it.
        "workspace" | "projects" => {
            if let Err(e) = crate::workspace_window::open(app) {
                eprintln!("[clanky] could not open the workspace: {e}");
            }
        }
        "terminal" => {
            if let Err(e) = crate::terminal_window::open(app) {
                eprintln!("[clanky] could not open the terminal: {e}");
            }
        }
        "settings" => {
            if let Err(e) = crate::settings_window::open(app) {
                eprintln!("[clanky] could not open settings: {e}");
            }
        }
        // The native check mark has already flipped; the setting decides and `sync`
        // puts the mark right.
        "show_on_desktop" => set_shown(app, !shown(app)),
        "hide" => set_shown(app, false),
        "show" => set_shown(app, true),
        "quit" => app.exit(0),
        _ => {}
    }
}

pub fn create(app: &AppHandle) -> tauri::Result<()> {
    // One handler for the tray menu; the in-page menu reaches it through `menu_action`.
    app.on_menu_event(|app, event| run(app, event.id().as_ref()));
    let mut tray = TrayIconBuilder::with_id("clanky")
        .tooltip("Clanky")
        .menu(&menu(app, shown(app))?);
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

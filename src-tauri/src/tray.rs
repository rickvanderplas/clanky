//! Tray icon: the overlay has no title bar, so this is where you find Clanky's menu.

use crate::AppState;
use clanky_core::chat::{ChatService, Reply};
use std::sync::atomic::{AtomicUsize, Ordering};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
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

pub fn create(app: &AppHandle) -> tauri::Result<()> {
    let talk = MenuItem::with_id(app, "talk", "Talk to Clanky", true, None::<&str>)?;
    let say = MenuItem::with_id(app, "say", "Make Clanky say something", true, None::<&str>)?;
    let settings = MenuItem::with_id(app, "settings", "Settings", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit Clanky", true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &talk,
            &say,
            &settings,
            &PredefinedMenuItem::separator(app)?,
            &quit,
        ],
    )?;

    static SAID: AtomicUsize = AtomicUsize::new(0);
    let mut tray = TrayIconBuilder::with_id("clanky")
        .tooltip("Clanky")
        .menu(&menu)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "talk" => {
                let _ = app.emit(CHAT_OPEN_EVENT, ());
            }
            "say" => {
                if let Some(chat) = chat(app) {
                    chat.say(sample_line(SAID.fetch_add(1, Ordering::Relaxed)));
                }
            }
            "settings" => {
                if let Err(e) = crate::settings_window::open(app) {
                    eprintln!("[clanky] could not open settings: {e}");
                }
            }
            "quit" => app.exit(0),
            _ => {}
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

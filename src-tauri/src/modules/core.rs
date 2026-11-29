//! Basisdiensten voor alle modules: app-info en instellingen per module
//! als JSON-bestand in de config-map van de gebruiker.

use serde::Serialize;
use serde_json::{Map, Value};
use std::{fs, path::PathBuf};
use tauri::{
    plugin::{Builder, TauriPlugin},
    AppHandle, Manager, Runtime,
};

#[derive(Serialize)]
struct AppInfo {
    name: String,
    version: String,
    os: &'static str,
}

#[tauri::command]
fn app_info<R: Runtime>(app: AppHandle<R>) -> AppInfo {
    let pkg = app.package_info();
    AppInfo {
        name: pkg.name.clone(),
        version: pkg.version.to_string(),
        os: std::env::consts::OS,
    }
}

/// Alleen kebab-case-namen, zodat een namespace nooit buiten de settings-map kan wijzen.
pub(crate) fn valid_namespace(ns: &str) -> bool {
    let mut chars = ns.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && ns.len() <= 64
}

fn settings_path<R: Runtime>(app: &AppHandle<R>, namespace: &str) -> Result<PathBuf, String> {
    if !valid_namespace(namespace) {
        return Err(format!("ongeldige namespace: {namespace}"));
    }
    let dir = app
        .path()
        .app_config_dir()
        .map_err(|e| e.to_string())?
        .join("settings");
    Ok(dir.join(format!("{namespace}.json")))
}

#[tauri::command]
fn settings_load<R: Runtime>(app: AppHandle<R>, namespace: String) -> Result<Map<String, Value>, String> {
    let path = settings_path(&app, &namespace)?;
    match fs::read_to_string(&path) {
        Ok(text) => match serde_json::from_str::<Value>(&text) {
            Ok(Value::Object(map)) => Ok(map),
            // Kapot of onverwacht bestand: begin leeg in plaats van de app te blokkeren.
            _ => Ok(Map::new()),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Map::new()),
        Err(e) => Err(e.to_string()),
    }
}

#[tauri::command]
fn settings_save<R: Runtime>(
    app: AppHandle<R>,
    namespace: String,
    data: Map<String, Value>,
) -> Result<(), String> {
    let path = settings_path(&app, &namespace)?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let text = serde_json::to_string_pretty(&data).map_err(|e| e.to_string())?;
    // Eerst naar een tijdelijk bestand, dan hernoemen: nooit een half geschreven bestand.
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, text).map_err(|e| e.to_string())?;
    fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("clanky-core")
        .invoke_handler(tauri::generate_handler![app_info, settings_load, settings_save])
        .build()
}

#[cfg(test)]
mod tests {
    use super::valid_namespace;

    #[test]
    fn namespace_validation() {
        assert!(valid_namespace("avatar"));
        assert!(valid_namespace("usage-limits2"));
        assert!(!valid_namespace(""));
        assert!(!valid_namespace("../etc"));
        assert!(!valid_namespace("Avatar"));
        assert!(!valid_namespace("a/b"));
        assert!(!valid_namespace("1abc"));
    }
}

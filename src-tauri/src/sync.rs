//! Keeps this device in sync with the owner's Clanky server (ADR 0004).
//!
//! A background thread pushes what changed here and long-polls for what changed
//! elsewhere. Shared settings travel as changes too: every change to a shared key is
//! recorded, and received ones are written back into the module's settings. The
//! server address lives in the database's device-only meta table; the device token in
//! the system keychain.

use crate::AppState;
use clanky_agent::sync::{table, Change};
use clanky_agent::SqliteStore;
use clanky_core::preferences::PreferencesService;
use clanky_core::settings::SettingsObserver;
use clanky_core::{Kernel, Settings};
use clanky_sync::protocol::DeviceInfo;
use clanky_sync::{Client, ClientError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, State};

pub const STATUS_EVENT: &str = "sync-status";
/// Something arrived from another device: open windows reload what they show.
pub const CHANGED_EVENT: &str = "sync-changed";

const CONFIG_KEY: &str = "sync_config";
const KEYCHAIN_SERVICE: &str = "clanky";
const TOKEN_ENTRY: &str = "sync-token";
/// How long a pull waits for news before the loop pushes again.
const WAIT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Config {
    address: String,
    server_name: String,
    device_id: String,
    device_name: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Status {
    NotConnected,
    Syncing,
    UpToDate {
        at: u64,
    },
    Offline {
        since: u64,
    },
    Error {
        why: String,
    },
    /// The server no longer knows this device: revoked elsewhere.
    Revoked,
}

#[derive(Clone, Serialize)]
pub struct SyncView {
    connected: bool,
    address: String,
    server_name: String,
    device_name: String,
    status: Status,
}

struct Inner {
    status: Status,
    /// Set to wake the loop early: after connecting, or Sync now.
    poke: bool,
}

pub struct SyncService {
    store: Arc<SqliteStore>,
    settings: Vec<(String, Settings)>,
    prefs: Option<Arc<PreferencesService>>,
    inner: Mutex<Inner>,
    wake: Condvar,
    app: AppHandle,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn token() -> Option<String> {
    keyring::Entry::new(KEYCHAIN_SERVICE, TOKEN_ENTRY)
        .ok()?
        .get_password()
        .ok()
}

fn set_token(value: Option<&str>) -> Result<(), String> {
    let entry = keyring::Entry::new(KEYCHAIN_SERVICE, TOKEN_ENTRY).map_err(|e| e.to_string())?;
    match value {
        Some(v) => entry.set_password(v).map_err(|e| e.to_string()),
        None => match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.to_string()),
        },
    }
}

/// A name for this computer, for the device list.
fn computer_name() -> String {
    std::env::var("COMPUTERNAME")
        .ok()
        .or_else(|| {
            std::process::Command::new("hostname")
                .output()
                .ok()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        })
        .map(|n| n.trim_end_matches(".local").to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "This computer".into())
}

/// Records changes to shared settings made here, so they reach the other devices.
struct Recorder(Arc<SqliteStore>);

impl SettingsObserver for Recorder {
    fn shared_changed(&self, namespace: &str, key: &str, value: &Value) {
        self.0.record_setting(namespace, key, value);
    }
}

impl SyncService {
    /// Starts syncing when the agent module has a database; otherwise there is nothing
    /// to sync.
    pub fn start(app: &AppHandle, kernel: &Kernel) -> Option<Arc<Self>> {
        let store = kernel.services().get::<SqliteStore>()?;
        let settings: Vec<(String, Settings)> = kernel
            .module_settings()
            .into_iter()
            .map(|(id, s)| (id.to_string(), s))
            .collect();
        let recorder = Arc::new(Recorder(store.clone()));
        for (_, s) in &settings {
            s.observe(recorder.clone());
        }
        let service = Arc::new(Self {
            store,
            settings,
            prefs: kernel.services().get::<PreferencesService>(),
            inner: Mutex::new(Inner {
                status: Status::NotConnected,
                poke: false,
            }),
            wake: Condvar::new(),
            app: app.clone(),
        });
        let worker = service.clone();
        std::thread::Builder::new()
            .name("clanky-sync".into())
            .spawn(move || worker.run())
            .ok()?;
        Some(service)
    }

    fn config(&self) -> Option<Config> {
        serde_json::from_str(&self.store.meta(CONFIG_KEY)?).ok()
    }

    fn client(&self) -> Option<(Config, Client)> {
        let config = self.config()?;
        let client = Client::new(&config.address, &token()?, self.store.clone()).ok()?;
        Some((config, client))
    }

    fn set_status(&self, status: Status) {
        let changed = {
            let mut inner = self.inner.lock().unwrap();
            let changed = inner.status != status;
            inner.status = status;
            changed
        };
        if changed {
            let _ = self.app.emit(STATUS_EVENT, self.view());
        }
    }

    pub fn view(&self) -> SyncView {
        let config = self.config();
        let status = self.inner.lock().unwrap().status.clone();
        SyncView {
            connected: config.is_some(),
            address: config
                .as_ref()
                .map(|c| c.address.clone())
                .unwrap_or_default(),
            server_name: config
                .as_ref()
                .map(|c| c.server_name.clone())
                .unwrap_or_default(),
            device_name: config.map(|c| c.device_name).unwrap_or_else(computer_name),
            status,
        }
    }

    /// Wakes the loop: sync now.
    pub fn poke(&self) {
        self.inner.lock().unwrap().poke = true;
        self.wake.notify_all();
    }

    /// Sleeps up to `d`, or until poked.
    fn rest(&self, d: Duration) {
        let inner = self.inner.lock().unwrap();
        let (mut inner, _) = self.wake.wait_timeout_while(inner, d, |i| !i.poke).unwrap();
        inner.poke = false;
    }

    fn run(&self) {
        let mut backoff = Duration::from_secs(2);
        let mut offline_since = None;
        loop {
            let Some((_, client)) = self.client() else {
                self.set_status(Status::NotConnected);
                self.rest(Duration::from_secs(3600));
                continue;
            };
            if !self.store.outbox().is_empty() {
                self.set_status(Status::Syncing);
            }
            match client.sync(WAIT) {
                Ok(report) => {
                    backoff = Duration::from_secs(2);
                    offline_since = None;
                    self.apply_settings(&report.received);
                    if report.applied > 0 {
                        let _ = self.app.emit(CHANGED_EVENT, report.applied);
                    }
                    self.set_status(Status::UpToDate { at: now() });
                }
                Err(ClientError::Unauthorized) => {
                    self.set_status(Status::Revoked);
                    self.rest(Duration::from_secs(3600));
                }
                Err(ClientError::Offline(_)) => {
                    let since = *offline_since.get_or_insert_with(now);
                    self.set_status(Status::Offline { since });
                    self.rest(backoff);
                    backoff = (backoff * 2).min(Duration::from_secs(60));
                }
                Err(e) => {
                    self.set_status(Status::Error { why: e.to_string() });
                    self.rest(backoff);
                    backoff = (backoff * 2).min(Duration::from_secs(60));
                }
            }
        }
    }

    /// Writes shared settings that came from other devices into the modules' settings.
    fn apply_settings(&self, received: &[Change]) {
        let mut preferences = false;
        for change in received.iter().filter(|c| c.table == table::SETTINGS) {
            let p = &change.payload;
            let (Some(ns), Some(key)) = (p["namespace"].as_str(), p["key"].as_str()) else {
                continue;
            };
            let Some((_, settings)) = self.settings.iter().find(|(id, _)| id == ns) else {
                continue;
            };
            if settings
                .apply_shared(key, p["value"].clone())
                .unwrap_or(false)
                && ns == "preferences"
            {
                preferences = true;
            }
        }
        if preferences {
            if let Some(prefs) = &self.prefs {
                prefs.reload();
            }
        }
    }

    /// Pairs with a server using a one-time code, then starts syncing. The first device
    /// on a server brings its shared settings along; later ones take the server's.
    pub fn connect(&self, address: &str, code: &str) -> Result<(), String> {
        let name = computer_name();
        let paired =
            clanky_sync::client::pair(address, code.trim(), &name).map_err(|e| e.to_string())?;
        set_token(Some(&paired.token))?;
        let config = Config {
            address: clanky_sync::client::check_address(address).map_err(|e| e.to_string())?,
            server_name: paired.server_name,
            device_id: paired.device_id,
            device_name: name,
        };
        self.store.set_meta(
            CONFIG_KEY,
            &serde_json::to_string(&config).unwrap_or_default(),
        );
        if let Some((_, client)) = self.client() {
            if client.status().map(|s| s.seq == 0).unwrap_or(false) {
                for (ns, settings) in &self.settings {
                    for (key, value) in settings.shared_values() {
                        self.store.record_setting(ns, &key, &value);
                    }
                }
            }
        }
        self.set_status(Status::Syncing);
        self.poke();
        Ok(())
    }

    /// Forgets the server here. This device's data stays.
    pub fn disconnect(&self) -> Result<(), String> {
        set_token(None)?;
        self.store.set_meta(CONFIG_KEY, "");
        self.set_status(Status::NotConnected);
        Ok(())
    }

    fn connected(&self) -> Result<Client, String> {
        self.client()
            .map(|(_, c)| c)
            .ok_or_else(|| "this device is not connected to a server".into())
    }
}

fn service(state: &State<AppState>) -> Result<Arc<SyncService>, String> {
    state
        .sync
        .clone()
        .ok_or_else(|| "sync needs Clanky's database, which did not open".into())
}

#[tauri::command]
pub fn sync_view(state: State<AppState>) -> Result<SyncView, String> {
    Ok(service(&state)?.view())
}

#[tauri::command]
pub async fn sync_connect(
    state: State<'_, AppState>,
    address: String,
    code: String,
) -> Result<SyncView, String> {
    let s = service(&state)?;
    s.connect(&address, &code)?;
    Ok(s.view())
}

#[tauri::command]
pub fn sync_now(state: State<AppState>) -> Result<(), String> {
    service(&state)?.poke();
    Ok(())
}

#[tauri::command]
pub fn sync_disconnect(state: State<AppState>) -> Result<(), String> {
    service(&state)?.disconnect()
}

#[tauri::command]
pub async fn sync_devices(state: State<'_, AppState>) -> Result<Vec<DeviceInfo>, String> {
    service(&state)?
        .connected()?
        .devices()
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn sync_new_code(state: State<'_, AppState>) -> Result<String, String> {
    service(&state)?
        .connected()?
        .create_code()
        .map(|c| c.code)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn sync_revoke(state: State<'_, AppState>, device: String) -> Result<(), String> {
    service(&state)?
        .connected()?
        .revoke(&device)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn sync_rename(state: State<'_, AppState>, name: String) -> Result<(), String> {
    let s = service(&state)?;
    s.connected()?.rename(&name).map_err(|e| e.to_string())?;
    if let Some(mut config) = s.config() {
        config.device_name = name.trim().to_string();
        s.store.set_meta(
            CONFIG_KEY,
            &serde_json::to_string(&config).unwrap_or_default(),
        );
    }
    Ok(())
}

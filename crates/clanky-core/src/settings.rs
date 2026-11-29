//! Per-module settings, persisted as one JSON object per module.
//!
//! Each key is either shared by all devices of a person or kept on this device
//! (ADR 0004). A module declares its shared keys with [`Settings::share`]; every other
//! key stays on the device, so nothing is synced by accident.

use serde::{de::DeserializeOwned, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::{fs, io};

/// Backend that persists one JSON object per namespace (= module id).
pub trait SettingsStore: Send + Sync {
    fn load(&self, namespace: &str) -> io::Result<Map<String, Value>>;
    fn save(&self, namespace: &str, data: &Map<String, Value>) -> io::Result<()>;
}

/// True for kebab-case names, so a namespace can never point outside the settings directory.
pub fn valid_namespace(ns: &str) -> bool {
    let mut chars = ns.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && ns.len() <= 64
}

/// Stores each namespace as `<dir>/<namespace>.json`.
pub struct FileStore {
    dir: PathBuf,
}

impl FileStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    fn path(&self, ns: &str) -> io::Result<PathBuf> {
        if !valid_namespace(ns) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid namespace: {ns}"),
            ));
        }
        Ok(self.dir.join(format!("{ns}.json")))
    }
}

impl SettingsStore for FileStore {
    fn load(&self, ns: &str) -> io::Result<Map<String, Value>> {
        match fs::read_to_string(self.path(ns)?) {
            // A corrupt or unexpected file starts empty instead of blocking the app.
            Ok(text) => Ok(match serde_json::from_str(&text) {
                Ok(Value::Object(map)) => map,
                _ => Map::new(),
            }),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Map::new()),
            Err(e) => Err(e),
        }
    }

    fn save(&self, ns: &str, data: &Map<String, Value>) -> io::Result<()> {
        let path = self.path(ns)?;
        fs::create_dir_all(&self.dir)?;
        let text = serde_json::to_string_pretty(data).map_err(io::Error::other)?;
        // Write to a temp file, then rename: never leave a half-written file behind.
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, text)?;
        fs::rename(tmp, path)
    }
}

/// In-memory store for tests and headless use.
#[derive(Default)]
pub struct MemoryStore {
    data: Mutex<HashMap<String, Map<String, Value>>>,
}

impl SettingsStore for MemoryStore {
    fn load(&self, ns: &str) -> io::Result<Map<String, Value>> {
        Ok(self
            .data
            .lock()
            .unwrap()
            .get(ns)
            .cloned()
            .unwrap_or_default())
    }

    fn save(&self, ns: &str, data: &Map<String, Value>) -> io::Result<()> {
        self.data
            .lock()
            .unwrap()
            .insert(ns.to_string(), data.clone());
        Ok(())
    }
}

/// Whether a setting follows the person to all their devices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingScope {
    /// The same on every device, synced through the hub.
    Shared,
    /// Only on this device: window position, start at login, local paths.
    Device,
}

/// Told about every change to a shared key made on this device, so it can be synced.
pub trait SettingsObserver: Send + Sync {
    fn shared_changed(&self, namespace: &str, key: &str, value: &Value);
}

/// Settings of one module. Cheap to clone; clones share the same data.
#[derive(Clone)]
pub struct Settings {
    namespace: String,
    store: Arc<dyn SettingsStore>,
    data: Arc<Mutex<Map<String, Value>>>,
    shared: Arc<Mutex<BTreeSet<String>>>,
    observer: Arc<Mutex<Option<Arc<dyn SettingsObserver>>>>,
}

impl Settings {
    pub fn load(namespace: &str, store: Arc<dyn SettingsStore>) -> io::Result<Self> {
        let data = store.load(namespace)?;
        Ok(Self {
            namespace: namespace.to_string(),
            store,
            data: Arc::new(Mutex::new(data)),
            shared: Arc::default(),
            observer: Arc::default(),
        })
    }

    pub fn namespace(&self) -> &str {
        &self.namespace
    }

    /// Marks keys as shared by all devices. Other keys stay on this device.
    pub fn share(&self, keys: &[&str]) {
        self.shared
            .lock()
            .unwrap()
            .extend(keys.iter().map(|k| k.to_string()));
    }

    pub fn scope(&self, key: &str) -> SettingScope {
        if self.shared.lock().unwrap().contains(key) {
            SettingScope::Shared
        } else {
            SettingScope::Device
        }
    }

    /// The stored values of the shared keys.
    pub fn shared_values(&self) -> Map<String, Value> {
        let shared = self.shared.lock().unwrap();
        self.data
            .lock()
            .unwrap()
            .iter()
            .filter(|(k, _)| shared.contains(*k))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    /// Sets who hears about changes to shared keys.
    pub fn observe(&self, observer: Arc<dyn SettingsObserver>) {
        *self.observer.lock().unwrap() = Some(observer);
    }

    /// Stores a shared value that came from another device, without reporting it back.
    /// Returns whether anything changed; device keys are refused.
    pub fn apply_shared(&self, key: &str, value: Value) -> io::Result<bool> {
        if self.scope(key) != SettingScope::Shared {
            return Ok(false);
        }
        let snapshot = {
            let mut data = self.data.lock().unwrap();
            if data.get(key) == Some(&value) {
                return Ok(false);
            }
            data.insert(key.to_string(), value);
            data.clone()
        };
        self.store.save(&self.namespace, &snapshot).map(|_| true)
    }

    /// Reports the shared keys that differ between `before` and `after`.
    fn report(&self, before: &Map<String, Value>, after: &Map<String, Value>) {
        let Some(observer) = self.observer.lock().unwrap().clone() else {
            return;
        };
        let shared = self.shared.lock().unwrap().clone();
        for key in &shared {
            if let Some(value) = after.get(key) {
                if before.get(key) != Some(value) {
                    observer.shared_changed(&self.namespace, key, value);
                }
            }
        }
    }

    /// Returns the stored value, or `default` when it is missing or has the wrong type.
    pub fn get<T: DeserializeOwned>(&self, key: &str, default: T) -> T {
        self.data
            .lock()
            .unwrap()
            .get(key)
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or(default)
    }

    /// All stored values.
    pub fn snapshot(&self) -> Map<String, Value> {
        self.data.lock().unwrap().clone()
    }

    /// Replaces all stored values and persists them immediately.
    pub fn replace(&self, data: Map<String, Value>) -> io::Result<()> {
        let before = std::mem::replace(&mut *self.data.lock().unwrap(), data.clone());
        self.store.save(&self.namespace, &data)?;
        self.report(&before, &data);
        Ok(())
    }

    /// Stores `value` and persists the module's settings immediately.
    pub fn set<T: Serialize>(&self, key: &str, value: T) -> io::Result<()> {
        let (before, snapshot) = {
            let mut data = self.data.lock().unwrap();
            let before = data.clone();
            data.insert(
                key.to_string(),
                serde_json::to_value(value).map_err(io::Error::other)?,
            );
            (before, data.clone())
        };
        self.store.save(&self.namespace, &snapshot)?;
        self.report(&before, &snapshot);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn namespace_validation() {
        assert!(valid_namespace("avatar"));
        assert!(valid_namespace("usage-limits2"));
        for bad in ["", "../etc", "Avatar", "a/b", "1abc"] {
            assert!(!valid_namespace(bad), "{bad}");
        }
    }

    #[test]
    fn settings_roundtrip() {
        let store: Arc<dyn SettingsStore> = Arc::new(MemoryStore::default());
        let s = Settings::load("avatar", store.clone()).unwrap();
        assert_eq!(s.get("volume", 0.5f32), 0.5);
        s.set("volume", 0.25f32).unwrap();
        let again = Settings::load("avatar", store).unwrap();
        assert_eq!(again.get("volume", 0.5f32), 0.25);
        assert_eq!(again.get::<String>("volume", "fallback".into()), "fallback");
    }

    #[derive(Default)]
    struct Seen(Mutex<Vec<(String, Value)>>);

    impl SettingsObserver for Seen {
        fn shared_changed(&self, _: &str, key: &str, value: &Value) {
            self.0
                .lock()
                .unwrap()
                .push((key.to_string(), value.clone()));
        }
    }

    #[test]
    fn only_shared_keys_are_reported_and_applied() {
        let store: Arc<dyn SettingsStore> = Arc::new(MemoryStore::default());
        let s = Settings::load("preferences", store.clone()).unwrap();
        s.share(&["size"]);
        let seen = Arc::new(Seen::default());
        s.observe(seen.clone());
        s.set("size", 120).unwrap();
        s.set("anchor", "10,20").unwrap();
        s.set("size", 120).unwrap(); // unchanged: not reported again
        assert_eq!(
            *seen.0.lock().unwrap(),
            vec![("size".to_string(), Value::from(120))]
        );
        assert_eq!(s.scope("anchor"), SettingScope::Device);
        assert_eq!(s.shared_values().len(), 1);

        assert!(s.apply_shared("size", Value::from(90)).unwrap());
        assert!(!s.apply_shared("anchor", Value::from("0,0")).unwrap());
        assert_eq!(seen.0.lock().unwrap().len(), 1);
        let again = Settings::load("preferences", store).unwrap();
        assert_eq!(again.get("size", 0), 90);
        assert_eq!(again.get("anchor", String::new()), "10,20");
    }

    #[test]
    fn file_store_roundtrip_and_rejects_bad_namespace() {
        let dir = std::env::temp_dir().join(format!("clanky-settings-test-{}", std::process::id()));
        let store = FileStore::new(&dir);
        let mut m = Map::new();
        m.insert("a".into(), Value::from(1));
        store.save("core", &m).unwrap();
        assert_eq!(store.load("core").unwrap(), m);
        assert_eq!(store.load("missing").unwrap(), Map::new());
        assert!(store.save("../x", &m).is_err());
        let _ = fs::remove_dir_all(dir);
    }
}

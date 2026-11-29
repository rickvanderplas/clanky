//! Per-module settings, persisted as one JSON object per module.

use serde::{de::DeserializeOwned, Serialize};
use serde_json::{Map, Value};
use std::collections::HashMap;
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

/// Settings of one module. Cheap to clone; clones share the same data.
#[derive(Clone)]
pub struct Settings {
    namespace: String,
    store: Arc<dyn SettingsStore>,
    data: Arc<Mutex<Map<String, Value>>>,
}

impl Settings {
    pub fn load(namespace: &str, store: Arc<dyn SettingsStore>) -> io::Result<Self> {
        let data = store.load(namespace)?;
        Ok(Self {
            namespace: namespace.to_string(),
            store,
            data: Arc::new(Mutex::new(data)),
        })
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
        *self.data.lock().unwrap() = data.clone();
        self.store.save(&self.namespace, &data)
    }

    /// Stores `value` and persists the module's settings immediately.
    pub fn set<T: Serialize>(&self, key: &str, value: T) -> io::Result<()> {
        let snapshot = {
            let mut data = self.data.lock().unwrap();
            data.insert(
                key.to_string(),
                serde_json::to_value(value).map_err(io::Error::other)?,
            );
            data.clone()
        };
        self.store.save(&self.namespace, &snapshot)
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

//! What you can change in the settings window. Stored as `preferences.json` in the settings
//! directory; every change is saved immediately and published as [`PreferencesChanged`].
//!
//! The core only stores and validates. Applying a preference (window on top, start at
//! login, sprite size) is up to the shell and the UI, which listen for the event.

use crate::{Context, EventBus, Module, ModuleError, Settings};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::{Arc, Mutex};

/// Where Clanky sits on the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Placement {
    BottomLeft,
    #[default]
    BottomRight,
    /// Wherever you dragged him; see [`Preferences::anchor`].
    Free,
}

/// A point on the desktop in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    /// Start Clanky when you sign in.
    pub start_at_login: bool,
    /// Keep Clanky above other windows.
    pub stay_on_top: bool,
    /// Show Clanky on the desktop. When off, he keeps running from the tray and his
    /// windows (workspace, chat history, terminal, settings).
    pub show_on_desktop: bool,
    /// Global shortcut that shows or hides Clanky, such as `Super+Alt+C`. `None` is the
    /// platform's default; an empty string turns it off.
    pub overlay_shortcut: Option<String>,
    pub placement: Placement,
    /// Top centre of Clanky's window when `placement` is [`Placement::Free`].
    pub anchor: Option<Point>,
    /// Clanky's size in percent, 75 to 150.
    pub size: u32,
    /// Animation frame rate: 60 or 30.
    pub fps: u32,
    /// Open the bubble by itself when Clanky has something to say.
    pub auto_open_chat: bool,
    /// Show suggested replies as buttons.
    pub suggested_replies: bool,
    /// Close the bubble after this many seconds without activity; 0 is never.
    pub auto_close_secs: u32,
    /// Clanky falls asleep after this many minutes without activity; 0 is never.
    pub sleep_after_mins: u32,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            start_at_login: false,
            stay_on_top: true,
            show_on_desktop: true,
            overlay_shortcut: None,
            placement: Placement::BottomRight,
            anchor: None,
            size: 100,
            fps: 60,
            auto_open_chat: true,
            suggested_replies: true,
            auto_close_secs: 15,
            sleep_after_mins: 5,
        }
    }
}

pub const SIZE_RANGE: std::ops::RangeInclusive<u32> = 75..=150;
pub const FPS_OPTIONS: [u32; 2] = [60, 30];
pub const AUTO_CLOSE_OPTIONS: [u32; 3] = [8, 15, 0];
pub const SLEEP_AFTER_OPTIONS: [u32; 3] = [5, 15, 0];

impl Preferences {
    /// Brings out-of-range values back to something valid.
    pub fn sanitized(mut self) -> Self {
        let d = Self::default();
        self.size = self.size.clamp(*SIZE_RANGE.start(), *SIZE_RANGE.end());
        if !FPS_OPTIONS.contains(&self.fps) {
            self.fps = d.fps;
        }
        if !AUTO_CLOSE_OPTIONS.contains(&self.auto_close_secs) {
            self.auto_close_secs = d.auto_close_secs;
        }
        if self
            .anchor
            .is_some_and(|p| !p.x.is_finite() || !p.y.is_finite())
        {
            self.anchor = None;
        }
        if let Some(s) = &mut self.overlay_shortcut {
            *s = s.trim().to_string();
        }
        if self.placement == Placement::Free && self.anchor.is_none() {
            self.placement = d.placement;
        }
        self
    }
}

/// Reads the stored values one by one; a broken value falls back to its default without
/// taking the others with it.
fn load(settings: &Settings) -> Preferences {
    let Ok(Value::Object(mut merged)) = serde_json::to_value(Preferences::default()) else {
        return Preferences::default();
    };
    for (key, value) in settings.snapshot() {
        let mut trial = merged.clone();
        trial.insert(key, value);
        if serde_json::from_value::<Preferences>(Value::Object(trial.clone())).is_ok() {
            merged = trial;
        }
    }
    serde_json::from_value(Value::Object(merged)).unwrap_or_default()
}

/// Published after every change.
#[derive(Debug, Clone)]
pub struct PreferencesChanged {
    pub previous: Preferences,
    pub current: Preferences,
}

/// Preferences that are the same on every device (ADR 0004). Placement, position,
/// start at login, stay on top, show on desktop and the shortcut belong to the device.
const SHARED: &[&str] = &[
    "size",
    "fps",
    "auto_open_chat",
    "suggested_replies",
    "auto_close_secs",
    "sleep_after_mins",
];

/// Service provided by [`PreferencesModule`].
pub struct PreferencesService {
    events: EventBus,
    settings: Settings,
    current: Mutex<Preferences>,
}

impl PreferencesService {
    pub fn new(events: EventBus, settings: Settings) -> Self {
        settings.share(SHARED);
        let current = load(&settings).sanitized();
        Self {
            events,
            settings,
            current: Mutex::new(current),
        }
    }

    pub fn get(&self) -> Preferences {
        self.current.lock().unwrap().clone()
    }

    /// Validates, saves and publishes `prefs`. Returns what was stored.
    pub fn set(&self, prefs: Preferences) -> Result<Preferences, String> {
        let prefs = prefs.sanitized();
        let previous = {
            let mut cur = self.current.lock().unwrap();
            if *cur == prefs {
                return Ok(prefs);
            }
            std::mem::replace(&mut *cur, prefs.clone())
        };
        let saved = match serde_json::to_value(&prefs) {
            Ok(Value::Object(map)) => self.settings.replace(map).map_err(|e| e.to_string()),
            Ok(_) => Err("preferences are not an object".to_string()),
            Err(e) => Err(e.to_string()),
        };
        self.events.publish(PreferencesChanged {
            previous,
            current: prefs.clone(),
        });
        saved.map(|_| prefs)
    }

    /// Reads the stored preferences again, after shared values came from another
    /// device, and publishes the change.
    pub fn reload(&self) {
        let prefs = load(&self.settings).sanitized();
        let previous = {
            let mut cur = self.current.lock().unwrap();
            if *cur == prefs {
                return;
            }
            std::mem::replace(&mut *cur, prefs.clone())
        };
        self.events.publish(PreferencesChanged {
            previous,
            current: prefs,
        });
    }

    /// Changes some preferences, e.g. `svc.update(|p| p.size = 120)`.
    pub fn update(&self, change: impl FnOnce(&mut Preferences)) -> Result<Preferences, String> {
        let mut prefs = self.get();
        change(&mut prefs);
        self.set(prefs)
    }
}

pub struct PreferencesModule;

impl Module for PreferencesModule {
    fn id(&self) -> &'static str {
        "preferences"
    }
    fn name(&self) -> &'static str {
        "Preferences"
    }
    fn setup(&mut self, ctx: &Context) -> Result<(), ModuleError> {
        ctx.provide(Arc::new(PreferencesService::new(
            ctx.events.clone(),
            ctx.settings.clone(),
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MemoryStore, SettingsStore};

    fn settings(store: &Arc<dyn SettingsStore>) -> Settings {
        Settings::load("preferences", store.clone()).unwrap()
    }

    #[test]
    fn persists_and_publishes_changes() {
        let store: Arc<dyn SettingsStore> = Arc::new(MemoryStore::default());
        let bus = EventBus::new();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        bus.subscribe::<PreferencesChanged>(move |e| s.lock().unwrap().push(e.current.size));

        let svc = PreferencesService::new(bus.clone(), settings(&store));
        assert_eq!(svc.get(), Preferences::default());
        svc.update(|p| p.size = 120).unwrap();
        svc.update(|p| p.size = 120).unwrap(); // no change, no event
        assert_eq!(*seen.lock().unwrap(), [120]);

        let again = PreferencesService::new(bus, settings(&store));
        assert_eq!(again.get().size, 120);
    }

    #[test]
    fn shared_values_from_another_device_reload() {
        let store: Arc<dyn SettingsStore> = Arc::new(MemoryStore::default());
        let bus = EventBus::new();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        bus.subscribe::<PreferencesChanged>(move |e| s.lock().unwrap().push(e.current.size));
        let settings = settings(&store);
        let svc = PreferencesService::new(bus, settings.clone());
        assert!(settings.apply_shared("size", Value::from(130)).unwrap());
        assert!(!settings
            .apply_shared("start_at_login", Value::from(true))
            .unwrap());
        svc.reload();
        assert_eq!(svc.get().size, 130);
        assert!(!svc.get().start_at_login);
        assert_eq!(*seen.lock().unwrap(), [130]);
    }

    #[test]
    fn sanitizes_bad_values() {
        let p = Preferences {
            size: 400,
            fps: 144,
            auto_close_secs: 3,
            placement: Placement::Free,
            anchor: None,
            ..Preferences::default()
        }
        .sanitized();
        assert_eq!(p.size, 150);
        assert_eq!(p.fps, 60);
        assert_eq!(p.auto_close_secs, 15);
        assert_eq!(p.placement, Placement::BottomRight);
    }

    #[test]
    fn broken_file_values_fall_back_per_field() {
        let store: Arc<dyn SettingsStore> = Arc::new(MemoryStore::default());
        let s = settings(&store);
        s.set("size", 90).unwrap();
        s.set("fps", "fast").unwrap();
        let svc = PreferencesService::new(EventBus::new(), settings(&store));
        assert_eq!((svc.get().size, svc.get().fps), (90, 60));
    }

    #[test]
    fn show_on_desktop_persists_per_device() {
        let store: Arc<dyn SettingsStore> = Arc::new(MemoryStore::default());
        let settings = settings(&store);
        let svc = PreferencesService::new(EventBus::new(), settings.clone());
        assert!(svc.get().show_on_desktop);
        svc.update(|p| p.show_on_desktop = false).unwrap();
        assert!(
            !PreferencesService::new(EventBus::new(), settings.clone())
                .get()
                .show_on_desktop
        );
        assert!(!settings
            .apply_shared("show_on_desktop", Value::from(true))
            .unwrap());
    }
}

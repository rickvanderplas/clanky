//! UI-independent core of Clanky.
//!
//! Everything Clanky can do lives in a [`Module`]. The [`Kernel`] starts modules in
//! dependency order, isolates failures and gives each module a [`Context`] with the shared
//! [`EventBus`] and [`Services`] plus its own [`Settings`]. This crate has no UI or Tauri
//! dependencies, so the same core can later back an iOS app.

pub mod avatar;
pub mod chat;
pub mod events;
pub mod kernel;
pub mod module;
pub mod preferences;
pub mod presence;
pub mod services;
pub mod settings;
pub mod sprites;
pub mod status;

pub use events::{EventBus, Subscription};
pub use kernel::{Kernel, ModuleState, ModuleStatus};
pub use module::{Context, Module, ModuleError};
pub use services::Services;
pub use settings::{
    FileStore, MemoryStore, SettingScope, Settings, SettingsObserver, SettingsStore,
};

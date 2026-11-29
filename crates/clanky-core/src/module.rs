//! The module contract. Modules never reference each other directly; they talk through
//! [`Services`] (request/response) and the [`EventBus`] (notifications).

use crate::{EventBus, Services, Settings};
use std::any::Any;
use std::fmt;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleError(pub String);

impl fmt::Display for ModuleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ModuleError {}

impl From<String> for ModuleError {
    fn from(s: String) -> Self {
        Self(s)
    }
}

impl From<&str> for ModuleError {
    fn from(s: &str) -> Self {
        Self(s.to_string())
    }
}

impl From<std::io::Error> for ModuleError {
    fn from(e: std::io::Error) -> Self {
        Self(e.to_string())
    }
}

/// Everything a module receives from the kernel.
#[derive(Clone)]
pub struct Context {
    pub id: &'static str,
    pub events: EventBus,
    pub services: Services,
    /// Module-scoped settings, stored under the module id.
    pub settings: Settings,
}

impl Context {
    /// Provides a service owned by this module; it is removed again on teardown.
    pub fn provide<T: Any + Send + Sync>(&self, value: Arc<T>) -> Result<(), ModuleError> {
        self.services.provide(self.id, value).map_err(ModuleError)
    }

    /// Fetches a service, failing with a clear error if no module provides it.
    pub fn require<T: Any + Send + Sync>(&self) -> Result<Arc<T>, ModuleError> {
        self.services
            .get::<T>()
            .ok_or_else(|| ModuleError(format!("missing service {}", std::any::type_name::<T>())))
    }
}

pub trait Module: Send {
    /// Unique kebab-case id, e.g. "avatar". Also the name of the settings file.
    fn id(&self) -> &'static str;
    /// Human-readable name.
    fn name(&self) -> &'static str;
    /// Modules that must be running before this one starts.
    fn depends_on(&self) -> &'static [&'static str] {
        &[]
    }
    fn setup(&mut self, ctx: &Context) -> Result<(), ModuleError>;
    fn teardown(&mut self, _ctx: &Context) {}
}

//! Service registry: modules expose functionality to each other by type, without
//! knowing which module provides it.

use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::sync::{Arc, RwLock};

struct Entry {
    owner: String,
    value: Arc<dyn Any + Send + Sync>,
}

#[derive(Default, Clone)]
pub struct Services {
    inner: Arc<RwLock<HashMap<TypeId, Entry>>>,
}

impl Services {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers `value` as the service of type `T`. Fails if another module already provides it.
    pub fn provide<T: Any + Send + Sync>(&self, owner: &str, value: Arc<T>) -> Result<(), String> {
        let mut map = self.inner.write().unwrap();
        if let Some(existing) = map.get(&TypeId::of::<T>()) {
            return Err(format!(
                "service {} is already provided by module \"{}\"",
                std::any::type_name::<T>(),
                existing.owner
            ));
        }
        map.insert(
            TypeId::of::<T>(),
            Entry {
                owner: owner.to_string(),
                value,
            },
        );
        Ok(())
    }

    pub fn get<T: Any + Send + Sync>(&self) -> Option<Arc<T>> {
        let map = self.inner.read().unwrap();
        map.get(&TypeId::of::<T>())
            .and_then(|e| e.value.clone().downcast::<T>().ok())
    }

    pub fn has<T: Any + Send + Sync>(&self) -> bool {
        self.inner.read().unwrap().contains_key(&TypeId::of::<T>())
    }

    /// Removes every service registered by `owner` (on teardown or failed setup).
    pub fn remove_owned_by(&self, owner: &str) {
        self.inner.write().unwrap().retain(|_, e| e.owner != owner);
    }
}

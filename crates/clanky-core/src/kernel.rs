//! Starts modules in dependency order. A failing module only takes down the modules
//! that depend on it; the rest of Clanky keeps running.

use crate::{Context, EventBus, Module, Services, Settings, SettingsStore};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleState {
    Registered,
    Running,
    Failed,
    Skipped,
    Stopped,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModuleStatus {
    pub id: &'static str,
    pub name: &'static str,
    pub state: ModuleState,
    pub reason: Option<String>,
}

/// Published once after [`Kernel::start`] with the ids of the running modules.
#[derive(Debug, Clone)]
pub struct KernelReady {
    pub modules: Vec<&'static str>,
}

pub struct Kernel {
    events: EventBus,
    services: Services,
    store: Arc<dyn SettingsStore>,
    modules: Vec<Box<dyn Module>>,
    status: HashMap<&'static str, ModuleStatus>,
    contexts: HashMap<&'static str, Context>,
    started: Vec<&'static str>,
    disabled: HashSet<String>,
}

fn valid_id(id: &str) -> bool {
    crate::settings::valid_namespace(id)
}

impl Kernel {
    /// The settings of every module that has started, by module id; what sync reads
    /// and writes (ADR 0004).
    pub fn module_settings(&self) -> Vec<(&'static str, Settings)> {
        let mut all: Vec<_> = self
            .contexts
            .iter()
            .map(|(id, ctx)| (*id, ctx.settings.clone()))
            .collect();
        all.sort_by_key(|(id, _)| *id);
        all
    }

    pub fn new(store: Arc<dyn SettingsStore>) -> Self {
        Self {
            events: EventBus::new(),
            services: Services::new(),
            store,
            modules: Vec::new(),
            status: HashMap::new(),
            contexts: HashMap::new(),
            started: Vec::new(),
            disabled: HashSet::new(),
        }
    }

    pub fn events(&self) -> &EventBus {
        &self.events
    }

    pub fn services(&self) -> &Services {
        &self.services
    }

    /// Module ids that should not be started (e.g. turned off by the user).
    pub fn disable(&mut self, ids: impl IntoIterator<Item = impl Into<String>>) -> &mut Self {
        self.disabled.extend(ids.into_iter().map(Into::into));
        self
    }

    pub fn register(&mut self, module: impl Module + 'static) -> Result<&mut Self, String> {
        let id = module.id();
        if !valid_id(id) {
            return Err(format!("invalid module id \"{id}\" (expected kebab-case)"));
        }
        if self.status.contains_key(id) {
            return Err(format!("module \"{id}\" is registered twice"));
        }
        self.status.insert(
            id,
            ModuleStatus {
                id,
                name: module.name(),
                state: ModuleState::Registered,
                reason: None,
            },
        );
        self.modules.push(Box::new(module));
        Ok(self)
    }

    /// Status of every registered module, in registration order.
    pub fn list(&self) -> Vec<ModuleStatus> {
        self.modules
            .iter()
            .map(|m| self.status[m.id()].clone())
            .collect()
    }

    /// Topological order of module indices. Errors on a cycle; missing dependencies
    /// are handled in [`Kernel::start`].
    pub fn resolve_order(&self) -> Result<Vec<usize>, String> {
        let index: HashMap<&str, usize> = self
            .modules
            .iter()
            .enumerate()
            .map(|(i, m)| (m.id(), i))
            .collect();
        let mut order = Vec::new();
        let mut done = HashSet::new();
        let mut visiting = Vec::new();

        fn visit(
            i: usize,
            modules: &[Box<dyn Module>],
            index: &HashMap<&str, usize>,
            done: &mut HashSet<usize>,
            visiting: &mut Vec<usize>,
            order: &mut Vec<usize>,
        ) -> Result<(), String> {
            if done.contains(&i) {
                return Ok(());
            }
            if let Some(pos) = visiting.iter().position(|&v| v == i) {
                let cycle: Vec<&str> = visiting[pos..]
                    .iter()
                    .chain([&i])
                    .map(|&v| modules[v].id())
                    .collect();
                return Err(format!("circular dependency: {}", cycle.join(" -> ")));
            }
            visiting.push(i);
            for dep in modules[i].depends_on() {
                if let Some(&d) = index.get(dep) {
                    visit(d, modules, index, done, visiting, order)?;
                }
            }
            visiting.pop();
            done.insert(i);
            order.push(i);
            Ok(())
        }

        for i in 0..self.modules.len() {
            visit(
                i,
                &self.modules,
                &index,
                &mut done,
                &mut visiting,
                &mut order,
            )?;
        }
        Ok(order)
    }

    pub fn start(&mut self) -> Result<(), String> {
        for i in self.resolve_order()? {
            let id = self.modules[i].id();
            if self.disabled.contains(id) {
                self.set_state(id, ModuleState::Skipped, Some("disabled".into()));
                continue;
            }
            let blocker = self.modules[i]
                .depends_on()
                .iter()
                .find(|d| self.status.get(*d).map(|s| s.state) != Some(ModuleState::Running));
            if let Some(dep) = blocker {
                let why = if self.status.contains_key(dep) {
                    format!("dependency \"{dep}\" is not running")
                } else {
                    format!("dependency \"{dep}\" is missing")
                };
                self.set_state(id, ModuleState::Skipped, Some(why));
                continue;
            }
            let settings = match Settings::load(id, self.store.clone()) {
                Ok(s) => s,
                Err(e) => {
                    self.set_state(id, ModuleState::Failed, Some(format!("settings: {e}")));
                    continue;
                }
            };
            let ctx = Context {
                id,
                events: self.events.clone(),
                services: self.services.clone(),
                settings,
            };
            let module = &mut self.modules[i];
            let result =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| module.setup(&ctx)))
                    .unwrap_or_else(|_| Err("setup panicked".into()));
            match result {
                Ok(()) => {
                    self.contexts.insert(id, ctx);
                    self.started.push(id);
                    self.set_state(id, ModuleState::Running, None);
                }
                Err(e) => {
                    self.services.remove_owned_by(id);
                    self.set_state(id, ModuleState::Failed, Some(e.0));
                }
            }
        }
        self.events.publish(KernelReady {
            modules: self.started.clone(),
        });
        Ok(())
    }

    /// Tears down running modules in reverse start order.
    pub fn stop(&mut self) {
        for id in std::mem::take(&mut self.started).into_iter().rev() {
            if let (Some(module), Some(ctx)) = (
                self.modules.iter_mut().find(|m| m.id() == id),
                self.contexts.remove(id),
            ) {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    module.teardown(&ctx)
                }));
            }
            self.services.remove_owned_by(id);
            self.set_state(id, ModuleState::Stopped, None);
        }
    }

    fn set_state(&mut self, id: &str, state: ModuleState, reason: Option<String>) {
        if let Some(s) = self.status.get_mut(id) {
            s.state = state;
            s.reason = reason;
        }
    }
}

impl Drop for Kernel {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MemoryStore, ModuleError};
    use std::sync::Mutex;

    struct TestModule {
        id: &'static str,
        deps: &'static [&'static str],
        fail: bool,
        log: Arc<Mutex<Vec<String>>>,
    }

    impl Module for TestModule {
        fn id(&self) -> &'static str {
            self.id
        }
        fn name(&self) -> &'static str {
            self.id
        }
        fn depends_on(&self) -> &'static [&'static str] {
            self.deps
        }
        fn setup(&mut self, ctx: &Context) -> Result<(), ModuleError> {
            if self.fail {
                ctx.provide(Arc::new(42u32))?;
                return Err("broken".into());
            }
            self.log.lock().unwrap().push(format!("setup {}", self.id));
            Ok(())
        }
        fn teardown(&mut self, _ctx: &Context) {
            self.log
                .lock()
                .unwrap()
                .push(format!("teardown {}", self.id));
        }
    }

    fn kernel() -> (Kernel, Arc<Mutex<Vec<String>>>) {
        (
            Kernel::new(Arc::new(MemoryStore::default())),
            Arc::default(),
        )
    }

    fn m(
        id: &'static str,
        deps: &'static [&'static str],
        log: &Arc<Mutex<Vec<String>>>,
    ) -> TestModule {
        TestModule {
            id,
            deps,
            fail: false,
            log: log.clone(),
        }
    }

    fn states(k: &Kernel) -> Vec<(&'static str, ModuleState)> {
        k.list().into_iter().map(|s| (s.id, s.state)).collect()
    }

    #[test]
    fn starts_in_dependency_order_and_stops_in_reverse() {
        let (mut k, log) = kernel();
        k.register(m("c", &["b"], &log)).unwrap();
        k.register(m("a", &[], &log)).unwrap();
        k.register(m("b", &["a"], &log)).unwrap();
        k.start().unwrap();
        k.stop();
        assert_eq!(
            *log.lock().unwrap(),
            [
                "setup a",
                "setup b",
                "setup c",
                "teardown c",
                "teardown b",
                "teardown a"
            ]
        );
    }

    #[test]
    fn rejects_cycles_duplicates_and_invalid_ids() {
        let (mut k, log) = kernel();
        k.register(m("a", &["b"], &log)).unwrap();
        k.register(m("b", &["a"], &log)).unwrap();
        assert!(k.resolve_order().unwrap_err().contains("circular"));
        assert!(k.register(m("a", &[], &log)).is_err());
        assert!(k.register(m("Bad", &[], &log)).is_err());
    }

    #[test]
    fn isolates_failures_and_skips_dependents() {
        let (mut k, log) = kernel();
        k.register(TestModule {
            id: "broken",
            deps: &[],
            fail: true,
            log: log.clone(),
        })
        .unwrap();
        k.register(m("child", &["broken"], &log)).unwrap();
        k.register(m("other", &[], &log)).unwrap();
        k.register(m("orphan", &["missing"], &log)).unwrap();
        k.register(m("off", &[], &log)).unwrap();
        k.disable(["off"]);
        k.start().unwrap();
        assert_eq!(
            states(&k),
            [
                ("broken", ModuleState::Failed),
                ("child", ModuleState::Skipped),
                ("other", ModuleState::Running),
                ("orphan", ModuleState::Skipped),
                ("off", ModuleState::Skipped),
            ]
        );
        // Services from a failed setup are removed again.
        assert!(!k.services().has::<u32>());
    }
}

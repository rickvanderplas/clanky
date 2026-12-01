//! Tools the model can call. Modules register them in the [`ToolRegistry`] service; every
//! call receives the [`Principal`] it runs for.

use crate::identity::Principal;
use crate::project::Project;
use crate::thread::ThreadId;
use serde::Serialize;
use serde_json::Value;
use std::fmt;
use std::sync::{Arc, RwLock};

/// What a tool can do to the world. Ordered from harmless to most sensitive; the
/// [`crate::policy::Policy`] decides per effect who may use it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    /// Reads information.
    Read,
    /// Changes Clanky's own state or the user's data.
    Write,
    /// Acts outside Clanky: sends, buys, posts, switches devices.
    External,
    /// Touches secrets, settings or other users.
    Sensitive,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ToolSpec {
    /// `<module>_<action>` by convention, e.g. `memory_remember`. Only `a-z`, `0-9`, `_`
    /// and `-`, at most 64 characters, so every provider accepts it.
    pub name: String,
    pub description: String,
    /// JSON Schema of the input object.
    pub input_schema: Value,
    pub effect: Effect,
}

/// Everything a tool learns about the call besides its input.
pub struct ToolContext<'a> {
    pub principal: &'a Principal,
    pub conversation_id: &'a str,
    /// The project the conversation runs in, if any.
    pub project: Option<&'a Project>,
    /// The thread this call runs in; `None` in a normal or project chat.
    pub thread: Option<ThreadId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolError(pub String);

impl fmt::Display for ToolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ToolError {}

impl From<&str> for ToolError {
    fn from(s: &str) -> Self {
        Self(s.to_string())
    }
}

impl From<String> for ToolError {
    fn from(s: String) -> Self {
        Self(s)
    }
}

pub trait Tool: Send + Sync {
    fn spec(&self) -> &ToolSpec;
    /// Runs the tool. The returned text goes back to the model as data.
    fn call(&self, ctx: &ToolContext, input: Value) -> Result<String, ToolError>;
    /// True when this call only reads, so it needs no yes even though the tool usually
    /// asks first (e.g. a shell command that lists a folder).
    fn harmless(&self, _input: &Value) -> bool {
        false
    }
}

pub fn valid_tool_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

/// Registry of all tools, provided as a service by the `agent` module. A module registers
/// its tools in `setup` and removes them with [`ToolRegistry::remove_owned_by`] in
/// `teardown`.
#[derive(Default)]
pub struct ToolRegistry {
    tools: RwLock<Vec<(String, Arc<dyn Tool>)>>,
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&self, owner: &str, tool: impl Tool + 'static) -> Result<(), String> {
        let name = tool.spec().name.clone();
        if !valid_tool_name(&name) {
            return Err(format!("invalid tool name \"{name}\""));
        }
        let mut tools = self.tools.write().unwrap();
        if tools.iter().any(|(_, t)| t.spec().name == name) {
            return Err(format!("tool \"{name}\" is registered twice"));
        }
        tools.push((owner.to_string(), Arc::new(tool)));
        Ok(())
    }

    pub fn get(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.tools
            .read()
            .unwrap()
            .iter()
            .find(|(_, t)| t.spec().name == name)
            .map(|(_, t)| t.clone())
    }

    /// Specs of all tools, in registration order.
    pub fn specs(&self) -> Vec<ToolSpec> {
        self.tools
            .read()
            .unwrap()
            .iter()
            .map(|(_, t)| t.spec().clone())
            .collect()
    }

    pub fn remove_owned_by(&self, owner: &str) {
        self.tools.write().unwrap().retain(|(o, _)| o != owner);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Named(ToolSpec);

    impl Tool for Named {
        fn spec(&self) -> &ToolSpec {
            &self.0
        }
        fn call(&self, _: &ToolContext, _: Value) -> Result<String, ToolError> {
            Ok(String::new())
        }
    }

    fn named(name: &str) -> Named {
        Named(ToolSpec {
            name: name.into(),
            description: String::new(),
            input_schema: json!({"type": "object"}),
            effect: Effect::Read,
        })
    }

    #[test]
    fn registers_validates_and_removes_by_owner() {
        let reg = ToolRegistry::new();
        reg.register("weather", named("weather_today")).unwrap();
        reg.register("status", named("status_set")).unwrap();
        assert!(reg.register("weather", named("weather_today")).is_err());
        assert!(reg.register("weather", named("weather.today")).is_err());
        assert!(reg.register("weather", named("")).is_err());
        assert!(reg.get("status_set").is_some());
        reg.remove_owned_by("weather");
        let names: Vec<_> = reg.specs().into_iter().map(|s| s.name).collect();
        assert_eq!(names, ["status_set"]);
    }
}

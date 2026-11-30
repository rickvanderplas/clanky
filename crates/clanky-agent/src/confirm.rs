//! Where confirmations go. The agent module hands every agent the same
//! [`Confirmations`]; the app shell plugs in a real prompt (a dialog, the chat bubble)
//! once its UI is up. Until then, and on headless installs, every request is declined.

use crate::agent::Confirmer;
use crate::identity::Principal;
use crate::message::ToolCall;
use crate::tool::ToolSpec;
use std::sync::{Arc, RwLock};

/// A [`Confirmer`] that forwards to whatever the shell installed.
#[derive(Default)]
pub struct Confirmations {
    inner: RwLock<Option<Arc<dyn Confirmer>>>,
}

impl Confirmations {
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the prompt that asks the person; `None` declines everything again.
    pub fn set(&self, confirmer: Option<Arc<dyn Confirmer>>) {
        *self.inner.write().unwrap() = confirmer;
    }
}

impl Confirmer for Confirmations {
    fn confirm(&self, principal: &Principal, tool: &ToolSpec, call: &ToolCall) -> bool {
        let inner = self.inner.read().unwrap().clone();
        inner.is_some_and(|c| c.confirm(principal, tool, call))
    }
}

/// A short, human description of a tool call for a confirmation prompt, e.g.
/// `Run a shell command: ls -la`. Uses the input field that says most about the call.
pub fn describe(tool: &ToolSpec, call: &ToolCall) -> String {
    const KEYS: &[&str] = &["command", "path", "from", "target", "url", "name", "query"];
    let detail = KEYS
        .iter()
        .find_map(|k| call.input.get(*k).and_then(|v| v.as_str()))
        .map(str::to_string)
        .unwrap_or_else(|| call.input.to_string());
    let what = tool
        .description
        .split(['.', '\n'])
        .next()
        .unwrap_or(&tool.name)
        .trim();
    let detail: String = detail.chars().take(400).collect();
    format!("{what}: {detail}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::{Assurance, Role, UserId};
    use crate::tool::Effect;
    use serde_json::json;

    struct Yes;

    impl Confirmer for Yes {
        fn confirm(&self, _: &Principal, _: &ToolSpec, _: &ToolCall) -> bool {
            true
        }
    }

    fn fixtures() -> (Principal, ToolSpec, ToolCall) {
        (
            Principal {
                user: UserId::new("owner"),
                role: Role::Owner,
                assurance: Assurance::Verified,
                display_name: "Sam".into(),
            },
            ToolSpec {
                name: "shell_run".into(),
                description: "Run a shell command. Asks first.".into(),
                input_schema: json!({}),
                effect: Effect::External,
            },
            ToolCall {
                id: "1".into(),
                name: "shell_run".into(),
                input: json!({"command": "ls -la", "timeout_secs": 5}),
            },
        )
    }

    #[test]
    fn declines_until_a_prompt_is_installed() {
        let (p, spec, call) = fixtures();
        let c = Confirmations::new();
        assert!(!c.confirm(&p, &spec, &call));
        c.set(Some(Arc::new(Yes)));
        assert!(c.confirm(&p, &spec, &call));
        c.set(None);
        assert!(!c.confirm(&p, &spec, &call));
    }

    #[test]
    fn describes_calls_by_their_main_field() {
        let (_, spec, call) = fixtures();
        assert_eq!(describe(&spec, &call), "Run a shell command: ls -la");
    }
}

//! Where confirmations go. The agent module hands every agent the same
//! [`Confirmations`]; the app shell plugs in a real prompt (a dialog, the chat bubble)
//! once its UI is up. Until then, and on headless installs, every request is declined.

use crate::agent::{Confirmer, Place};
use crate::identity::Principal;
use crate::message::ToolCall;
use crate::thread::{DecisionOption, ThreadManager};
use crate::tool::ToolSpec;
use std::sync::{Arc, RwLock, Weak};
use std::time::Duration;

/// A [`Confirmer`] that forwards to whatever the shell installed. Calls inside a
/// project go to the project's own prompt (a card in its chat or thread) when one is set.
#[derive(Default)]
pub struct Confirmations {
    inner: RwLock<Option<Arc<dyn Confirmer>>>,
    in_projects: RwLock<Option<Arc<dyn Confirmer>>>,
}

impl Confirmations {
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the prompt that asks the person; `None` declines everything again.
    pub fn set(&self, confirmer: Option<Arc<dyn Confirmer>>) {
        *self.inner.write().unwrap() = confirmer;
    }

    /// Sets the prompt for calls inside a project; `None` sends them to [`Self::set`]'s.
    pub fn set_in_projects(&self, confirmer: Option<Arc<dyn Confirmer>>) {
        *self.in_projects.write().unwrap() = confirmer;
    }
}

impl Confirmer for Confirmations {
    fn confirm(&self, principal: &Principal, tool: &ToolSpec, call: &ToolCall) -> bool {
        let inner = self.inner.read().unwrap().clone();
        inner.is_some_and(|c| c.confirm(principal, tool, call))
    }

    fn confirm_at(
        &self,
        principal: &Principal,
        tool: &ToolSpec,
        call: &ToolCall,
        place: Place,
    ) -> bool {
        if place.project.is_some() {
            let in_projects = self.in_projects.read().unwrap().clone();
            if let Some(c) = in_projects {
                return c.confirm_at(principal, tool, call, place);
            }
        }
        self.confirm(principal, tool, call)
    }
}

/// How long a card for a tool call waits for the person before Clanky lets it go.
const PATIENCE: Duration = Duration::from_secs(30 * 60);

/// Asks inside a project with a card instead of a dialog: in the thread when the call
/// runs in one, else in the project chat. The step waits for the answer.
pub struct CardConfirmer {
    threads: Weak<ThreadManager>,
}

impl CardConfirmer {
    pub fn new(threads: &Arc<ThreadManager>) -> Self {
        Self {
            threads: Arc::downgrade(threads),
        }
    }
}

impl Confirmer for CardConfirmer {
    fn confirm(&self, _: &Principal, _: &ToolSpec, _: &ToolCall) -> bool {
        false
    }

    fn confirm_at(
        &self,
        principal: &Principal,
        tool: &ToolSpec,
        call: &ToolCall,
        place: Place,
    ) -> bool {
        let (Some(project), Some(threads)) = (place.project, self.threads.upgrade()) else {
            return false;
        };
        let option = |label: &str, consequence: &str| DecisionOption {
            label: label.into(),
            consequence: consequence.into(),
        };
        let (what, detail) = describe_parts(tool, call);
        let answer = threads.ask_and_wait(
            place.thread,
            project,
            &principal.user,
            &format!("{what}?"),
            &detail,
            vec![
                option("Allow", "Clanky does this once and carries on."),
                option("Don't allow", "Clanky skips it and finds another way."),
            ],
            0,
            PATIENCE,
        );
        answer == Some(0)
    }
}

/// A short, human description of a tool call for a confirmation prompt, e.g.
/// `Run a shell command: ls -la`. Uses the input field that says most about the call.
pub fn describe(tool: &ToolSpec, call: &ToolCall) -> String {
    let (what, detail) = describe_parts(tool, call);
    format!("{what}: {detail}")
}

/// [`describe`] in two parts: what the tool does, and the detail of this call.
pub fn describe_parts(tool: &ToolSpec, call: &ToolCall) -> (String, String) {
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
        .trim()
        .to_string();
    let detail: String = detail.chars().take(400).collect();
    (what, detail)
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

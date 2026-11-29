//! How an agent's request maps onto Clanky's policy.
//!
//! Each [`ActionKind`] is checked as a pseudo tool (`code_agent_read`, ...) with an
//! effect, so the ADR 0001 matrix and per-user, per-project overrides apply unchanged:
//! "Always in this project" is an override on that pseudo tool.

use crate::event::ActionKind;
use clanky_agent::{Decision, Effect, Policy, Principal, ToolSpec};
use serde_json::json;

/// The policy entry for an action kind.
pub fn spec_for(kind: ActionKind) -> ToolSpec {
    let (name, effect, description) = match kind {
        ActionKind::Read => (
            "code_agent_read",
            Effect::Read,
            "A coding agent reads files",
        ),
        ActionKind::Edit => (
            "code_agent_edit",
            Effect::Write,
            "A coding agent changes files in its task worktree",
        ),
        // Commands are not sandboxed on every OS, so they need a yes by default.
        ActionKind::Execute => (
            "code_agent_execute",
            Effect::External,
            "A coding agent runs a command",
        ),
        ActionKind::Network => (
            "code_agent_network",
            Effect::External,
            "A coding agent uses the network",
        ),
        ActionKind::Other => (
            "code_agent_other",
            Effect::External,
            "A coding agent uses another tool",
        ),
    };
    ToolSpec {
        name: name.into(),
        description: description.into(),
        input_schema: json!({"type": "object"}),
        effect,
    }
}

pub fn decide(
    policy: &Policy,
    principal: &Principal,
    kind: ActionKind,
    project: Option<&str>,
) -> Decision {
    policy.decide_in(principal, &spec_for(kind), project)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clanky_agent::{Assurance, Role, UserId};

    #[test]
    fn owner_defaults_and_project_overrides() {
        let policy = Policy::new();
        let owner = Principal {
            user: UserId::new("owner"),
            role: Role::Owner,
            assurance: Assurance::Verified,
            display_name: "Rick".into(),
        };
        assert_eq!(
            decide(&policy, &owner, ActionKind::Read, None),
            Decision::Allow
        );
        assert_eq!(
            decide(&policy, &owner, ActionKind::Edit, None),
            Decision::Allow
        );
        assert_eq!(
            decide(&policy, &owner, ActionKind::Execute, Some("1")),
            Decision::Confirm
        );
        policy.set_override(
            owner.user.clone(),
            "code_agent_execute",
            Some("1"),
            Decision::Allow,
        );
        assert_eq!(
            decide(&policy, &owner, ActionKind::Execute, Some("1")),
            Decision::Allow
        );
        assert_eq!(
            decide(&policy, &owner, ActionKind::Execute, Some("2")),
            Decision::Confirm
        );

        let guest = Principal::guest();
        assert_eq!(
            decide(&policy, &guest, ActionKind::Edit, None),
            Decision::Deny
        );
    }
}

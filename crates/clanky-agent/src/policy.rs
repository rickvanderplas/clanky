//! Who may run which tool: role × assurance × tool effect, with per-user overrides.

use crate::identity::{Principal, Role, UserId};
use crate::tool::{Effect, ToolSpec};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::RwLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Allow,
    /// Ask the speaker before running the tool.
    Confirm,
    Deny,
}

/// The default matrix from ADR 0001. Anyone who is not verified gets guest rights.
pub fn default_decision(principal: &Principal, effect: Effect) -> Decision {
    let role = if principal.is_verified() {
        principal.role
    } else {
        Role::Guest
    };
    match (role, effect) {
        (_, Effect::Read) => Decision::Allow,
        (Role::Owner | Role::Member, Effect::Write) => Decision::Allow,
        (Role::Child, Effect::Write) => Decision::Confirm,
        (Role::Owner | Role::Member, Effect::External) => Decision::Confirm,
        (Role::Owner, Effect::Sensitive) => Decision::Confirm,
        _ => Decision::Deny,
    }
}

/// Default matrix plus overrides set by the owner per user and tool.
#[derive(Default)]
pub struct Policy {
    overrides: RwLock<HashMap<(UserId, String), Decision>>,
}

impl Policy {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_override(&self, user: UserId, tool: &str, decision: Decision) {
        self.overrides
            .write()
            .unwrap()
            .insert((user, tool.to_string()), decision);
    }

    pub fn clear_override(&self, user: &UserId, tool: &str) {
        self.overrides
            .write()
            .unwrap()
            .remove(&(user.clone(), tool.to_string()));
    }

    pub fn decide(&self, principal: &Principal, tool: &ToolSpec) -> Decision {
        // Overrides never lift an unverified speaker above guest rights for changes.
        if !principal.is_verified() && tool.effect >= Effect::Write {
            return Decision::Deny;
        }
        self.overrides
            .read()
            .unwrap()
            .get(&(principal.user.clone(), tool.name.clone()))
            .copied()
            .unwrap_or_else(|| default_decision(principal, tool.effect))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::Assurance;
    use serde_json::json;

    fn p(role: Role, assurance: Assurance) -> Principal {
        Principal {
            user: UserId::new("u"),
            role,
            assurance,
            display_name: "U".into(),
        }
    }

    fn spec(effect: Effect) -> ToolSpec {
        ToolSpec {
            name: "t".into(),
            description: String::new(),
            input_schema: json!({}),
            effect,
        }
    }

    #[test]
    fn matrix_matches_the_adr() {
        use Decision::*;
        use Effect::*;
        let v = Assurance::Verified;
        let rows = [
            (Role::Owner, [Allow, Allow, Confirm, Confirm]),
            (Role::Member, [Allow, Allow, Confirm, Deny]),
            (Role::Child, [Allow, Confirm, Deny, Deny]),
            (Role::Guest, [Allow, Deny, Deny, Deny]),
        ];
        for (role, expected) in rows {
            let got = [Read, Write, External, Sensitive].map(|e| default_decision(&p(role, v), e));
            assert_eq!(got, expected, "{role:?}");
        }
        // A claimed owner only gets guest rights.
        let claimed = p(Role::Owner, Assurance::Claimed);
        assert_eq!(default_decision(&claimed, Write), Deny);
        assert_eq!(default_decision(&claimed, Read), Allow);
    }

    #[test]
    fn overrides_apply_but_never_to_unverified_changes() {
        let policy = Policy::new();
        policy.set_override(UserId::new("u"), "t", Decision::Allow);
        assert_eq!(
            policy.decide(
                &p(Role::Child, Assurance::Verified),
                &spec(Effect::External)
            ),
            Decision::Allow
        );
        assert_eq!(
            policy.decide(&p(Role::Owner, Assurance::Claimed), &spec(Effect::Write)),
            Decision::Deny
        );
        policy.clear_override(&UserId::new("u"), "t");
        assert_eq!(
            policy.decide(
                &p(Role::Child, Assurance::Verified),
                &spec(Effect::External)
            ),
            Decision::Deny
        );
    }
}

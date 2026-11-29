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

/// Override key: user, tool, and optionally a project (e.g. a repository) the override is
/// limited to.
type OverrideKey = (UserId, String, Option<String>);

/// Default matrix plus overrides per user and tool, optionally per project
/// ("always allow in this project").
#[derive(Default)]
pub struct Policy {
    overrides: RwLock<HashMap<OverrideKey, Decision>>,
}

impl Policy {
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets an override for `user` and `tool`, everywhere (`project: None`) or only in one
    /// project.
    pub fn set_override(
        &self,
        user: UserId,
        tool: &str,
        project: Option<&str>,
        decision: Decision,
    ) {
        self.overrides.write().unwrap().insert(
            (user, tool.to_string(), project.map(str::to_string)),
            decision,
        );
    }

    pub fn clear_override(&self, user: &UserId, tool: &str, project: Option<&str>) {
        self.overrides.write().unwrap().remove(&(
            user.clone(),
            tool.to_string(),
            project.map(str::to_string),
        ));
    }

    pub fn decide(&self, principal: &Principal, tool: &ToolSpec) -> Decision {
        self.decide_in(principal, tool, None)
    }

    /// Like [`Policy::decide`], for a call inside `project`. A project override wins over
    /// a global one.
    pub fn decide_in(
        &self,
        principal: &Principal,
        tool: &ToolSpec,
        project: Option<&str>,
    ) -> Decision {
        // Overrides never lift an unverified speaker above guest rights for changes.
        if !principal.is_verified() && tool.effect >= Effect::Write {
            return Decision::Deny;
        }
        let overrides = self.overrides.read().unwrap();
        let key = |p: Option<&str>| {
            (
                principal.user.clone(),
                tool.name.clone(),
                p.map(str::to_string),
            )
        };
        project
            .and_then(|p| overrides.get(&key(Some(p))))
            .or_else(|| overrides.get(&key(None)))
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
    fn project_overrides_win_inside_their_project() {
        let policy = Policy::new();
        let kid = p(Role::Child, Assurance::Verified);
        policy.set_override(UserId::new("u"), "t", Some("clanky"), Decision::Allow);
        let write = spec(Effect::Write);
        assert_eq!(
            policy.decide_in(&kid, &write, Some("clanky")),
            Decision::Allow
        );
        assert_eq!(
            policy.decide_in(&kid, &write, Some("other")),
            Decision::Confirm
        );
        assert_eq!(policy.decide(&kid, &write), Decision::Confirm);
    }

    #[test]
    fn overrides_apply_but_never_to_unverified_changes() {
        let policy = Policy::new();
        policy.set_override(UserId::new("u"), "t", None, Decision::Allow);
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
        policy.clear_override(&UserId::new("u"), "t", None);
        assert_eq!(
            policy.decide(
                &p(Role::Child, Assurance::Verified),
                &spec(Effect::External)
            ),
            Decision::Deny
        );
    }
}

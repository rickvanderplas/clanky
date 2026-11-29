//! Scoped memory. Every read and write takes a [`UserScope`], which can only be built
//! from a [`Principal`] (and the open [`Project`]), so code cannot reach another user's
//! private memories or a project the speaker is not in.

use crate::identity::{Principal, Role, UserId};
use crate::project::{Project, ProjectId};
use crate::tool::{Effect, Tool, ToolContext, ToolError, ToolSpec};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// Visible to one user only.
    Private,
    /// Shared by all verified members of the household.
    Household,
    /// Shared by the members of one project, recalled only inside it.
    Project(ProjectId),
}

/// Who wrote a memory, shown next to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    /// Saved by Clanky during a conversation.
    #[default]
    Clanky,
    /// Saved during a coding agent run.
    CodingRun,
    /// Written or edited by a person.
    Person,
}

impl Origin {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Clanky => "clanky",
            Self::CodingRun => "coding_run",
            Self::Person => "person",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "coding_run" => Self::CodingRun,
            "person" => Self::Person,
            _ => Self::Clanky,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Memory {
    pub id: u64,
    pub scope: Scope,
    /// Author; for private memories also the only reader.
    pub owner: UserId,
    pub text: String,
    pub created: SystemTime,
    #[serde(default)]
    pub origin: Origin,
}

/// What a principal may see and change. Fields are private on purpose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserScope {
    user: UserId,
    private: bool,
    household_read: bool,
    household_write: bool,
    /// The open project and whether this speaker may write its memory.
    project: Option<(ProjectId, bool)>,
}

impl UserScope {
    pub fn of(p: &Principal) -> Self {
        let trusted = p.is_verified() && p.role != Role::Guest;
        Self {
            user: p.user.clone(),
            private: trusted,
            household_read: trusted,
            household_write: trusted && matches!(p.role, Role::Owner | Role::Member),
            project: None,
        }
    }

    /// Scope for a turn inside `project`: adds its memory for members and leaves out
    /// household memory unless the project includes it.
    pub fn in_project(p: &Principal, project: &Project) -> Self {
        let mut scope = Self::of(p);
        if let Some(role) = project.role_of(p) {
            scope.project = Some((project.id, role.can_write()));
            if !project.include_household {
                scope.household_read = false;
                scope.household_write = false;
            }
        }
        scope
    }

    /// Scope of a tool call: the speaker, inside the open project if there is one.
    pub fn of_call(ctx: &ToolContext) -> Self {
        match ctx.project {
            Some(project) => Self::in_project(ctx.principal, project),
            None => Self::of(ctx.principal),
        }
    }

    /// The open project, if the speaker is a member.
    pub fn project(&self) -> Option<ProjectId> {
        self.project.map(|(id, _)| id)
    }

    /// Who this scope belongs to.
    pub fn user(&self) -> &UserId {
        &self.user
    }

    pub(crate) fn can_read(&self, m: &Memory) -> bool {
        match m.scope {
            Scope::Private => self.private && m.owner == self.user,
            Scope::Household => self.household_read,
            Scope::Project(id) => self.project.is_some_and(|(p, _)| p == id),
        }
    }

    pub(crate) fn can_write(&self, scope: Scope) -> bool {
        match scope {
            Scope::Private => self.private,
            Scope::Household => self.household_write,
            Scope::Project(id) => self.project == Some((id, true)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryError(pub String);

impl fmt::Display for MemoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for MemoryError {}

pub trait MemoryStore: Send + Sync {
    fn remember(&self, who: &UserScope, scope: Scope, text: &str) -> Result<Memory, MemoryError> {
        self.remember_from(who, scope, text, Origin::Clanky)
    }
    /// Like [`MemoryStore::remember`], recording who wrote it.
    fn remember_from(
        &self,
        who: &UserScope,
        scope: Scope,
        text: &str,
        origin: Origin,
    ) -> Result<Memory, MemoryError>;
    /// Every memory of `scope` that `who` can see, newest first.
    fn list(&self, who: &UserScope, scope: Scope) -> Vec<Memory>;
    /// Replaces the text of a memory `who` may change; it becomes the person's.
    fn edit(&self, who: &UserScope, id: u64, text: &str) -> Result<Memory, MemoryError>;
    /// Memories visible to `who` that best match `query`; an empty query returns the newest.
    fn recall(&self, who: &UserScope, query: &str, limit: usize) -> Vec<Memory>;
    /// Deletes a memory `who` can see and is allowed to change. Returns false if not found.
    fn forget(&self, who: &UserScope, id: u64) -> Result<bool, MemoryError>;
    /// Administrative: removes every private memory of a deleted user.
    fn purge_user(&self, user: &UserId) -> usize;
    /// Administrative: removes every memory of a deleted project.
    fn purge_project(&self, project: ProjectId) -> usize;
}

#[derive(Default)]
pub struct InMemoryStore {
    inner: Mutex<(u64, Vec<Memory>)>,
}

impl InMemoryStore {
    pub fn new() -> Self {
        Self::default()
    }
}

/// The memories `who` may read that best match `query`; shared by every store.
pub(crate) fn rank<'a>(
    memories: impl Iterator<Item = &'a Memory>,
    who: &UserScope,
    query: &str,
    limit: usize,
) -> Vec<Memory> {
    let query = words(query);
    let mut hits: Vec<(usize, &Memory)> = memories
        .filter(|m| who.can_read(m))
        .map(|m| {
            let text = words(&m.text);
            (query.iter().filter(|q| text.contains(q)).count(), m)
        })
        .filter(|(score, _)| query.is_empty() || *score > 0)
        .collect();
    // Best match first; on a tie, project memories before personal ones, then newest.
    let in_project = |m: &Memory| matches!(m.scope, Scope::Project(_));
    hits.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then(in_project(b.1).cmp(&in_project(a.1)))
            .then(b.1.id.cmp(&a.1.id))
    });
    hits.into_iter()
        .take(limit)
        .map(|(_, m)| m.clone())
        .collect()
}

fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() > 2)
        .map(str::to_lowercase)
        .collect()
}

impl MemoryStore for InMemoryStore {
    fn remember_from(
        &self,
        who: &UserScope,
        scope: Scope,
        text: &str,
        origin: Origin,
    ) -> Result<Memory, MemoryError> {
        if !who.can_write(scope) {
            return Err(MemoryError(format!(
                "not allowed to write {scope:?} memory"
            )));
        }
        let text = text.trim();
        if text.is_empty() {
            return Err(MemoryError("memory text is empty".into()));
        }
        let mut inner = self.inner.lock().unwrap();
        inner.0 += 1;
        let memory = Memory {
            id: inner.0,
            scope,
            owner: who.user.clone(),
            text: text.to_string(),
            created: SystemTime::now(),
            origin,
        };
        inner.1.push(memory.clone());
        Ok(memory)
    }

    fn list(&self, who: &UserScope, scope: Scope) -> Vec<Memory> {
        let inner = self.inner.lock().unwrap();
        let mut list: Vec<Memory> = inner
            .1
            .iter()
            .filter(|m| m.scope == scope && who.can_read(m))
            .cloned()
            .collect();
        list.sort_by_key(|m| std::cmp::Reverse(m.id));
        list
    }

    fn edit(&self, who: &UserScope, id: u64, text: &str) -> Result<Memory, MemoryError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(MemoryError("memory text is empty".into()));
        }
        let mut inner = self.inner.lock().unwrap();
        let m = inner
            .1
            .iter_mut()
            .find(|m| m.id == id && who.can_read(m))
            .ok_or_else(|| MemoryError("memory not found".into()))?;
        if !who.can_write(m.scope) {
            return Err(MemoryError("not allowed to change this memory".into()));
        }
        m.text = text.to_string();
        m.origin = Origin::Person;
        Ok(m.clone())
    }

    fn recall(&self, who: &UserScope, query: &str, limit: usize) -> Vec<Memory> {
        let inner = self.inner.lock().unwrap();
        rank(inner.1.iter(), who, query, limit)
    }

    fn forget(&self, who: &UserScope, id: u64) -> Result<bool, MemoryError> {
        let mut inner = self.inner.lock().unwrap();
        let Some(pos) = inner.1.iter().position(|m| m.id == id && who.can_read(m)) else {
            return Ok(false);
        };
        if !who.can_write(inner.1[pos].scope) {
            return Err(MemoryError("not allowed to delete this memory".into()));
        }
        inner.1.remove(pos);
        Ok(true)
    }

    fn purge_user(&self, user: &UserId) -> usize {
        let mut inner = self.inner.lock().unwrap();
        let before = inner.1.len();
        inner
            .1
            .retain(|m| !(m.scope == Scope::Private && &m.owner == user));
        before - inner.1.len()
    }

    fn purge_project(&self, project: ProjectId) -> usize {
        let mut inner = self.inner.lock().unwrap();
        let before = inner.1.len();
        inner.1.retain(|m| m.scope != Scope::Project(project));
        before - inner.1.len()
    }
}

/// `memory_remember`: lets the model save a fact for the current speaker.
pub struct RememberTool {
    store: Arc<dyn MemoryStore>,
    spec: ToolSpec,
}

impl RememberTool {
    pub fn new(store: Arc<dyn MemoryStore>) -> Self {
        Self {
            store,
            spec: ToolSpec {
                name: "memory_remember".into(),
                description: "Save a short fact for later conversations. Use scope \
                              \"project\" in a project for its decisions and conventions, \
                              \"household\" only for facts everyone in the household may know."
                    .into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "text": {"type": "string"},
                        "scope": {"type": "string", "enum": ["private", "household", "project"]}
                    },
                    "required": ["text"]
                }),
                effect: Effect::Write,
            },
        }
    }
}

impl Tool for RememberTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn call(&self, ctx: &ToolContext, input: Value) -> Result<String, ToolError> {
        let text = input["text"].as_str().ok_or("missing \"text\"")?;
        let scope = match input["scope"].as_str() {
            None | Some("private") => Scope::Private,
            Some("household") => Scope::Household,
            Some("project") => Scope::Project(
                ctx.project
                    .map(|p| p.id)
                    .ok_or("no project is open in this conversation")?,
            ),
            Some(other) => return Err(format!("unknown scope \"{other}\"").into()),
        };
        let m = self
            .store
            .remember(&UserScope::of_call(ctx), scope, text)
            .map_err(|e| ToolError(e.0))?;
        Ok(format!("Saved memory {}.", m.id))
    }
}

/// `memory_recall`: searches the current speaker's memories.
pub struct RecallTool {
    store: Arc<dyn MemoryStore>,
    spec: ToolSpec,
}

impl RecallTool {
    pub fn new(store: Arc<dyn MemoryStore>) -> Self {
        Self {
            store,
            spec: ToolSpec {
                name: "memory_recall".into(),
                description:
                    "Search saved facts about the current user, household and open project.".into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {"query": {"type": "string"}},
                    "required": ["query"]
                }),
                effect: Effect::Read,
            },
        }
    }
}

impl Tool for RecallTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn call(&self, ctx: &ToolContext, input: Value) -> Result<String, ToolError> {
        let query = input["query"].as_str().unwrap_or_default();
        let hits = self.store.recall(&UserScope::of_call(ctx), query, 10);
        if hits.is_empty() {
            return Ok("No matching memories.".into());
        }
        Ok(hits
            .iter()
            .map(|m| format!("- {}", m.text))
            .collect::<Vec<_>>()
            .join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::Assurance;

    fn p(id: &str, role: Role, assurance: Assurance) -> Principal {
        Principal {
            user: UserId::new(id),
            role,
            assurance,
            display_name: id.into(),
        }
    }

    #[test]
    fn private_memories_never_cross_users() {
        let store = InMemoryStore::new();
        let a = UserScope::of(&p("a", Role::Owner, Assurance::Verified));
        let b = UserScope::of(&p("b", Role::Member, Assurance::Verified));
        let a_claimed = UserScope::of(&p("a", Role::Owner, Assurance::Claimed));
        let guest = UserScope::of(&Principal::guest());

        let secret = store
            .remember(&a, Scope::Private, "A likes dark coffee")
            .unwrap();
        store
            .remember(&b, Scope::Household, "The wifi router is in the hall")
            .unwrap();

        assert_eq!(store.recall(&a, "coffee", 5).len(), 1);
        assert!(store.recall(&b, "coffee", 5).is_empty());
        assert!(store.recall(&a_claimed, "coffee", 5).is_empty());
        assert!(store.recall(&guest, "", 5).is_empty());
        assert_eq!(store.recall(&a, "wifi router", 5).len(), 1);

        assert_eq!(store.forget(&b, secret.id), Ok(false));
        assert!(store.remember(&guest, Scope::Private, "x").is_err());
        assert_eq!(store.purge_user(&UserId::new("a")), 1);
        assert!(store.recall(&a, "coffee", 5).is_empty());
    }

    #[test]
    fn children_read_but_do_not_write_household_memory() {
        let store = InMemoryStore::new();
        let kid = UserScope::of(&p("kid", Role::Child, Assurance::Verified));
        let owner = UserScope::of(&p("o", Role::Owner, Assurance::Verified));
        let shared = store
            .remember(&owner, Scope::Household, "Dinner is at six")
            .unwrap();
        assert!(store.remember(&kid, Scope::Household, "No school").is_err());
        assert!(store
            .remember(&kid, Scope::Private, "Likes dinosaurs")
            .is_ok());
        assert_eq!(store.recall(&kid, "dinner", 5).len(), 1);
        assert!(store.forget(&kid, shared.id).is_err());
    }
}

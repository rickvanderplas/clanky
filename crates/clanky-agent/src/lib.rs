//! Multi-user agent harness for Clanky.
//!
//! One [`Agent`] turn resolves who is speaking ([`identity`]), builds a context with that
//! person's memories ([`memory`]) and the tools they may use ([`tool`], [`policy`]), then
//! loops between a [`provider::ModelProvider`] and the tools until the model answers.
//! The design is described in `docs/adr/0001-agent-harness.md`.
//!
//! The API is synchronous: a turn runs on the caller's thread and streams text through a
//! callback, so this crate needs no async runtime.

pub mod agent;
pub mod artifact;
pub mod bridge;
pub mod confirm;
pub mod connections;
pub mod identity;
pub mod memory;
pub mod message;
pub mod module;
pub mod policy;
pub mod profile;
pub mod project;
pub mod provider;
pub mod sqlite;
pub mod sync;
pub mod thread;
pub mod tool;
pub mod usage;

pub use agent::{Agent, AgentConfig, AgentError, Confirmer, Place, Turn, TurnOutcome};
pub use artifact::{Artifact, ArtifactId, ArtifactKind, ArtifactService};
pub use bridge::{McpAccess, ToolBridge, ToolBridges};
pub use confirm::Confirmations;
pub use connections::{
    ConnectionsService, ConnectionsUpdate, ConnectionsView, Keychain, MemorySecrets, SecretStore,
};
pub use identity::{Assurance, Directory, Formality, Principal, Role, User, UserId};
pub use memory::{InMemoryStore, Memory, MemoryStore, Origin, Scope, UserScope};
pub use message::{Message, ToolCall};
pub use module::{AgentModule, ProjectChat, ProjectChatLine};
pub use policy::{Decision, Policy};
pub use profile::{Profile, ProfileService, ProfileUpdate};
pub use project::{
    InMemoryProjects, Project, ProjectContext, ProjectError, ProjectId, ProjectRole,
    ProjectService, ProjectUpdate, Source,
};
pub use provider::{ModelProvider, ModelRequest, ModelResponse, ProviderError};
pub use sqlite::SqliteStore;
pub use thread::{Limits, Runner, Thread, ThreadId, ThreadManager, ThreadRunner, ThreadState};
pub use tool::{Effect, Tool, ToolContext, ToolError, ToolRegistry, ToolSpec};
pub use usage::{PlanLimits, Usage, UsageRecord, UsageReport, UsageService, UsageSummary};

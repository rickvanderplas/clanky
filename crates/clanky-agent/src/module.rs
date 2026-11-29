//! The `agent` module: provides the shared [`ToolRegistry`], [`Directory`] and
//! [`MemoryStore`] services and registers the built-in memory tools. The [`crate::Agent`]
//! itself is assembled once a model provider is configured.

use crate::identity::{Directory, Role, User, UserId};
use crate::memory::{InMemoryStore, MemoryStore, RecallTool, RememberTool};
use crate::tool::ToolRegistry;
use clanky_core::{Context, Module, ModuleError};
use std::sync::Arc;

/// Channels that run on this machine; a message without a speaker there is the local user.
pub const LOCAL_CHANNELS: &[&str] = &["desktop"];

pub struct AgentModule {
    tools: Arc<ToolRegistry>,
}

impl AgentModule {
    pub fn new() -> Self {
        Self {
            tools: Arc::new(ToolRegistry::new()),
        }
    }
}

impl Default for AgentModule {
    fn default() -> Self {
        Self::new()
    }
}

impl Module for AgentModule {
    fn id(&self) -> &'static str {
        "agent"
    }

    fn name(&self) -> &'static str {
        "Agent"
    }

    fn depends_on(&self) -> &'static [&'static str] {
        &["status"]
    }

    fn setup(&mut self, ctx: &Context) -> Result<(), ModuleError> {
        let owner_name: String = ctx.settings.get("owner_name", "Owner".to_string());
        let directory = Directory::with_owner(
            User {
                id: UserId::new("owner"),
                display_name: owner_name,
                role: Role::Owner,
                local_only: false,
            },
            LOCAL_CHANNELS,
        );
        let memory: Arc<dyn MemoryStore> = Arc::new(InMemoryStore::new());
        self.tools
            .register(ctx.id, RememberTool::new(memory.clone()))?;
        self.tools
            .register(ctx.id, RecallTool::new(memory.clone()))?;

        ctx.provide(self.tools.clone())?;
        ctx.provide(Arc::new(directory))?;
        ctx.provide(Arc::new(memory))
    }

    fn teardown(&mut self, ctx: &Context) {
        self.tools.remove_owned_by(ctx.id);
    }
}

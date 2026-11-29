//! The `agent` module: provides the shared [`ToolRegistry`], [`Directory`] and
//! [`MemoryStore`] services, registers the built-in memory tools, and installs the agent
//! as the chat's [`Brain`].
//!
//! Settings (`agent.json`):
//!
//! | Key | Default | Meaning |
//! |---|---|---|
//! | `provider` | auto | `anthropic`, `openai-compatible`, `claude-cli`, or empty to pick the first that is configured, in that order |
//! | `anthropic_model` | `claude-opus-5-5` | Claude API model; the key comes from `ANTHROPIC_API_KEY` |
//! | `effort` | `medium` | Claude API effort |
//! | `local_base_url` | `http://localhost:11434/v1` | OpenAI-compatible server (Ollama default) |
//! | `local_model` | empty | Model name on that server; empty disables the local provider |
//! | `claude_cli_path` | `claude` | Claude Code executable for the `claude-cli` provider |
//! | `claude_cli_model` | empty | `--model` for Claude Code, e.g. `opus` |
//! | `owner_name` | `Owner` | How Clanky addresses the owner |
//! | `persona` | butler, see [`crate::agent::PERSONA`] | Clanky's character; tone still adapts to children and guests |

use crate::agent::{Agent, AgentConfig, StatusSink, Turn, PERSONA};
use crate::identity::{Directory, Role, User, UserId};
use crate::memory::{InMemoryStore, MemoryStore, RecallTool, RememberTool};
use crate::provider::anthropic::AnthropicConfig;
use crate::provider::claude_cli::ClaudeCliConfig;
use crate::provider::openai::{OpenAiConfig, DEFAULT_BASE_URL};
use crate::provider::{
    AnthropicProvider, ClaudeCliProvider, ModelProvider, OpenAiCompatibleProvider,
};
use crate::tool::ToolRegistry;
use clanky_core::chat::{Brain, BrainRequest, ChatService, Reply, ReplyStream};
use clanky_core::status::StatusService;
use clanky_core::{Context, Module, ModuleError, Settings};
use std::sync::Arc;

/// Channels that run on this machine; a message without a speaker there is the local user.
pub const LOCAL_CHANNELS: &[&str] = &["desktop"];

/// Answers chat messages with the agent.
pub struct AgentBrain {
    agent: Arc<Agent>,
}

impl AgentBrain {
    pub fn new(agent: Arc<Agent>) -> Self {
        Self { agent }
    }
}

impl Brain for AgentBrain {
    fn reply(
        &self,
        request: BrainRequest<'_>,
        stream: &mut dyn ReplyStream,
    ) -> Result<Reply, String> {
        let inbound = request.inbound;
        let turn = Turn {
            conversation_id: &inbound.conversation_id,
            channel: &inbound.channel,
            speaker: inbound.speaker.as_deref(),
            text: &inbound.text,
        };
        self.agent
            .run_turn(turn, &mut |t| stream.delta(t))
            .map(|outcome| Reply::text(outcome.text))
            .map_err(|e| e.to_string())
    }
}

/// Explains how to connect a model while none is configured.
struct SetupBrain(String);

impl Brain for SetupBrain {
    fn reply(&self, _: BrainRequest<'_>, _: &mut dyn ReplyStream) -> Result<Reply, String> {
        Ok(Reply::text(format!(
            "I don't have a brain yet: {} Set ANTHROPIC_API_KEY, configure a local model \
             (local_model in agent.json), or install and sign in to Claude Code.",
            self.0
        )))
    }
}

struct StatusAdapter(Arc<StatusService>);

impl StatusSink for StatusAdapter {
    fn set(&self, status: clanky_core::status::Status) {
        self.0.set(status);
    }
}

fn non_empty(s: String) -> Option<String> {
    let s = s.trim().to_string();
    (!s.is_empty()).then_some(s)
}

fn local_provider(settings: &Settings) -> Option<Arc<dyn ModelProvider>> {
    let model = non_empty(settings.get("local_model", String::new()))?;
    Some(Arc::new(OpenAiCompatibleProvider::new(OpenAiConfig {
        base_url: settings.get("local_base_url", DEFAULT_BASE_URL.to_string()),
        model,
        api_key: None,
    })))
}

fn on_path(program: &str) -> bool {
    if program.contains(['/', '\\']) {
        return std::path::Path::new(program).is_file();
    }
    let exts: &[&str] = if cfg!(windows) {
        &[".exe", ".cmd", ".bat"]
    } else {
        &[""]
    };
    std::env::var_os("PATH").is_some_and(|paths| {
        std::env::split_paths(&paths).any(|dir| {
            exts.iter()
                .any(|e| dir.join(format!("{program}{e}")).is_file())
        })
    })
}

/// Picks the main provider from the settings and environment.
pub fn main_provider(settings: &Settings) -> Result<Arc<dyn ModelProvider>, String> {
    let choice = settings.get("provider", String::new());
    let api_key = std::env::var("ANTHROPIC_API_KEY").ok().and_then(non_empty);
    let cli_path = settings.get("claude_cli_path", "claude".to_string());

    let anthropic = |key: String| -> Arc<dyn ModelProvider> {
        let mut config = AnthropicConfig::new(key);
        config.model = settings.get("anthropic_model", config.model.clone());
        config.effort = non_empty(settings.get("effort", "medium".to_string()));
        Arc::new(AnthropicProvider::new(config))
    };
    let claude_cli = || -> Arc<dyn ModelProvider> {
        Arc::new(ClaudeCliProvider::new(ClaudeCliConfig {
            program: cli_path.clone(),
            model: non_empty(settings.get("claude_cli_model", String::new())),
            effort: None,
        }))
    };

    match choice.as_str() {
        "anthropic" => api_key
            .map(anthropic)
            .ok_or_else(|| "the Claude API needs ANTHROPIC_API_KEY.".to_string()),
        "openai-compatible" => {
            local_provider(settings).ok_or_else(|| "local_model is not set.".to_string())
        }
        "claude-cli" => Ok(claude_cli()),
        "" => api_key
            .map(anthropic)
            .or_else(|| local_provider(settings))
            .or_else(|| on_path(&cli_path).then(claude_cli))
            .ok_or_else(|| "no model is configured.".to_string()),
        other => Err(format!("unknown provider \"{other}\".")),
    }
}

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
        &["status", "chat"]
    }

    fn setup(&mut self, ctx: &Context) -> Result<(), ModuleError> {
        let owner_name: String = ctx.settings.get("owner_name", "Owner".to_string());
        let directory = Arc::new(Directory::with_owner(
            User {
                id: UserId::new("owner"),
                display_name: owner_name,
                role: Role::Owner,
                local_only: false,
            },
            LOCAL_CHANNELS,
        ));
        let memory: Arc<dyn MemoryStore> = Arc::new(InMemoryStore::new());
        self.tools
            .register(ctx.id, RememberTool::new(memory.clone()))?;
        self.tools
            .register(ctx.id, RecallTool::new(memory.clone()))?;

        let chat = ctx.require::<ChatService>()?;
        let status = ctx.require::<StatusService>()?;
        match main_provider(&ctx.settings) {
            Ok(provider) => {
                let mut agent = Agent::new(
                    provider,
                    self.tools.clone(),
                    directory.clone(),
                    memory.clone(),
                )
                .with_status(Arc::new(StatusAdapter(status)))
                .with_config(AgentConfig {
                    persona: non_empty(ctx.settings.get("persona", String::new()))
                        .unwrap_or_else(|| PERSONA.to_string()),
                    ..AgentConfig::default()
                });
                if let Some(local) = local_provider(&ctx.settings) {
                    agent = agent.with_local_provider(local);
                }
                chat.set_brain(Arc::new(AgentBrain::new(Arc::new(agent))));
            }
            Err(why) => chat.set_brain(Arc::new(SetupBrain(why))),
        }

        ctx.provide(self.tools.clone())?;
        ctx.provide(directory)?;
        ctx.provide(Arc::new(memory))
    }

    fn teardown(&mut self, ctx: &Context) {
        self.tools.remove_owned_by(ctx.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clanky_core::MemoryStore as SettingsMemory;

    fn settings(pairs: &[(&str, &str)]) -> Settings {
        let s = Settings::load("agent", Arc::new(SettingsMemory::default())).unwrap();
        for (k, v) in pairs {
            s.set(k, v.to_string()).unwrap();
        }
        s
    }

    #[test]
    fn picks_explicit_providers() {
        let local = settings(&[("provider", "openai-compatible"), ("local_model", "llama")]);
        assert_eq!(main_provider(&local).unwrap().id(), "openai-compatible");
        let cli = settings(&[("provider", "claude-cli")]);
        assert_eq!(main_provider(&cli).unwrap().id(), "claude-cli");
        assert!(main_provider(&settings(&[("provider", "openai-compatible")])).is_err());
        assert!(main_provider(&settings(&[("provider", "nope")])).is_err());
    }
}

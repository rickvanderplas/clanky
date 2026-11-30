//! Model provider abstraction. Adapters (Claude API, OpenAI-compatible local runtimes)
//! implement [`ModelProvider`]; [`MockProvider`] replays scripted responses for tests.

pub mod anthropic;
pub mod claude_cli;
pub mod openai;
mod sse;

pub use anthropic::AnthropicProvider;
pub use claude_cli::ClaudeCliProvider;
pub use openai::OpenAiCompatibleProvider;

use crate::message::{Message, RawBlocks, ToolCall};
use crate::tool::ToolSpec;
use crate::usage::{PlanLimits, Usage};
use std::collections::VecDeque;
use std::fmt;
use std::sync::Mutex;

#[derive(Debug, Clone, PartialEq)]
pub struct ModelRequest {
    pub system: String,
    pub messages: Vec<Message>,
    /// The tools this speaker may use. A provider that runs its own agent loop, such as
    /// Claude Code, cannot call them and maps them to its own equivalents instead.
    pub tools: Vec<ToolSpec>,
    pub max_tokens: u32,
    /// Clanky's tools over MCP, for a provider that [runs its own
    /// loop](ModelProvider::runs_own_loop). `None` when no bridge is installed.
    pub mcp: Option<crate::bridge::McpAccess>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ModelResponse {
    pub text: String,
    /// Empty when the model gave its final answer.
    pub tool_calls: Vec<ToolCall>,
    /// Provider-specific blocks to replay on the next request, see [`RawBlocks`].
    pub raw: Option<RawBlocks>,
    /// Tokens and cost of this call, when the provider reports them.
    pub usage: Option<Usage>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderError(pub String);

impl fmt::Display for ProviderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ProviderError {}

pub trait ModelProvider: Send + Sync {
    /// Stable id, e.g. "anthropic" or "openai-compatible".
    fn id(&self) -> &str;
    /// The plan limits this provider last reported, e.g. Claude Code's 5-hour and weekly
    /// windows. Read after every call, also a failed one.
    fn plan_limits(&self) -> Option<PlanLimits> {
        None
    }
    /// Runs its own agent loop and calls tools itself, through [`ModelRequest::mcp`],
    /// instead of returning tool calls.
    fn runs_own_loop(&self) -> bool {
        false
    }
    /// Runs one completion. Streamed text is passed to `on_text` as it arrives; the
    /// returned response holds the complete text and any tool calls.
    fn complete(
        &self,
        req: &ModelRequest,
        on_text: &mut dyn FnMut(&str),
    ) -> Result<ModelResponse, ProviderError>;
}

/// Replays scripted responses in order and records every request.
#[derive(Default)]
pub struct MockProvider {
    script: Mutex<VecDeque<Result<ModelResponse, ProviderError>>>,
    requests: Mutex<Vec<ModelRequest>>,
}

impl MockProvider {
    pub fn new(script: impl IntoIterator<Item = ModelResponse>) -> Self {
        Self {
            script: Mutex::new(script.into_iter().map(Ok).collect()),
            requests: Mutex::default(),
        }
    }

    pub fn push(&self, response: Result<ModelResponse, ProviderError>) {
        self.script.lock().unwrap().push_back(response);
    }

    pub fn requests(&self) -> Vec<ModelRequest> {
        self.requests.lock().unwrap().clone()
    }
}

impl ModelProvider for MockProvider {
    fn id(&self) -> &str {
        "mock"
    }

    fn complete(
        &self,
        req: &ModelRequest,
        on_text: &mut dyn FnMut(&str),
    ) -> Result<ModelResponse, ProviderError> {
        self.requests.lock().unwrap().push(req.clone());
        let next = self
            .script
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Err(ProviderError("mock script is empty".into())))?;
        if !next.text.is_empty() {
            on_text(&next.text);
        }
        Ok(next)
    }
}

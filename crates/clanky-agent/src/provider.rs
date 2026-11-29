//! Model provider abstraction. Adapters (Claude API, OpenAI-compatible local runtimes)
//! implement [`ModelProvider`]; [`MockProvider`] replays scripted responses for tests.

use crate::message::{Message, ToolCall};
use crate::tool::ToolSpec;
use std::collections::VecDeque;
use std::fmt;
use std::sync::Mutex;

#[derive(Debug, Clone, PartialEq)]
pub struct ModelRequest {
    pub system: String,
    pub messages: Vec<Message>,
    pub tools: Vec<ToolSpec>,
    pub max_tokens: u32,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ModelResponse {
    pub text: String,
    /// Empty when the model gave its final answer.
    pub tool_calls: Vec<ToolCall>,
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

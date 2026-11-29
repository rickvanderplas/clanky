//! Provider-neutral conversation types. Provider adapters translate these to and from
//! their own wire formats, so nothing provider-specific leaks into the agent loop.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A tool invocation requested by the model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    /// Provider-assigned id, echoed back in the matching [`Message::ToolResult`].
    pub id: String,
    pub name: String,
    pub input: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "snake_case")]
pub enum Message {
    User {
        text: String,
        /// Context Clanky added for this turn (e.g. recalled memories), sent before `text`.
        /// Stored with the message so the history stays append-only.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context: Option<String>,
    },
    Assistant {
        text: String,
        tool_calls: Vec<ToolCall>,
        /// The provider's own content blocks (thinking, signatures, ...), replayed
        /// verbatim to the same provider. Other providers use `text` and `tool_calls`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        raw: Option<RawBlocks>,
    },
    ToolResult {
        call_id: String,
        content: String,
        is_error: bool,
    },
}

/// Provider-specific content of an assistant turn.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RawBlocks {
    /// [`crate::provider::ModelProvider::id`] of the provider that produced it.
    pub provider: String,
    pub blocks: Value,
}

impl Message {
    pub fn user(text: impl Into<String>) -> Self {
        Self::User {
            text: text.into(),
            context: None,
        }
    }
}

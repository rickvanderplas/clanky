//! Lets a provider that runs its own agent loop, such as Claude Code, call Clanky's tools.
//!
//! Such a provider can't hand tool calls back to the [`Agent`](crate::Agent). Instead the
//! agent opens a session on Clanky's MCP server for the turn and passes its address in
//! [`ModelRequest::mcp`](crate::ModelRequest). The server applies the same policy, and
//! asks the person through the same [`Confirmer`], as a normal tool call. The `code`
//! module runs the server and installs it here.

use crate::agent::Confirmer;
use crate::identity::Principal;
use crate::project::Project;
use crate::thread::ThreadId;
use std::sync::{Arc, RwLock};

/// Where a provider reaches Clanky's tools for one turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpAccess {
    /// Streamable HTTP endpoint on `127.0.0.1`.
    pub url: String,
    /// Bearer token of this session.
    pub token: String,
}

/// Opens and closes tool sessions for a turn.
pub trait ToolBridge: Send + Sync {
    /// A session for `principal`, or `None` when tools can't be served.
    fn open(
        &self,
        principal: &Principal,
        conversation_id: &str,
        project: Option<&Project>,
        thread: Option<ThreadId>,
        confirmer: Arc<dyn Confirmer>,
    ) -> Option<McpAccess>;
    fn close(&self, token: &str);
}

/// The installed bridge, if any. Provided by the `agent` module.
#[derive(Default)]
pub struct ToolBridges {
    inner: RwLock<Option<Arc<dyn ToolBridge>>>,
}

impl ToolBridges {
    pub fn set(&self, bridge: Option<Arc<dyn ToolBridge>>) {
        *self.inner.write().unwrap() = bridge;
    }

    pub fn get(&self) -> Option<Arc<dyn ToolBridge>> {
        self.inner.read().unwrap().clone()
    }
}

/// Closes the session when the turn ends, however it ends.
pub(crate) struct OpenSession {
    pub bridge: Arc<dyn ToolBridge>,
    pub access: McpAccess,
}

impl Drop for OpenSession {
    fn drop(&mut self) {
        self.bridge.close(&self.access.token);
    }
}

//! The contract every coding agent adapter implements.

use crate::event::{PermissionAnswer, PermissionRequest, TaskEvent};
use std::fmt;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendError(pub String);

impl fmt::Display for BackendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for BackendError {}

impl From<String> for BackendError {
    fn from(s: String) -> Self {
        Self(s)
    }
}

impl From<&str> for BackendError {
    fn from(s: &str) -> Self {
        Self(s.to_string())
    }
}

/// How to reach Clanky's MCP server for this run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpEndpoint {
    pub url: String,
    /// Bearer token bound to the run's principal and project.
    pub token: String,
}

/// Everything a backend needs to start a run.
#[derive(Debug, Clone)]
pub struct RunSpec {
    /// The worktree the agent works in.
    pub cwd: PathBuf,
    /// The person's request.
    pub goal: String,
    /// Project instructions, empty if none.
    pub instructions: String,
    /// Extra directories the agent may read.
    pub extra_dirs: Vec<PathBuf>,
    pub mcp: Option<McpEndpoint>,
    /// Agent session to continue instead of starting a new one.
    pub resume: Option<String>,
}

/// Where a run reports to. Implemented by the task service.
pub trait RunSink: Send + Sync {
    fn event(&self, event: TaskEvent);
    /// Blocks until the request is answered (by policy or by the person).
    fn permission(&self, request: PermissionRequest) -> PermissionAnswer;
}

/// A running agent session. Methods take `&self`: one thread waits while others send
/// or cancel.
pub trait Run: Send + Sync {
    /// Sends a follow-up message from the person. Starts a new turn if none is running.
    fn send(&self, text: &str) -> Result<(), BackendError>;
    /// Stops the current turn and ends the session.
    fn cancel(&self);
    /// Blocks until the current turn (and any messages queued during it) ends. Returns
    /// the agent's final message.
    fn wait(&self) -> Result<String, BackendError>;
    /// True while a turn runs or waits to be collected by [`Run::wait`].
    fn busy(&self) -> bool;
}

pub trait CodingBackend: Send + Sync {
    /// Stable id, e.g. `claude-code` or `codex`.
    fn id(&self) -> &str;
    /// Name for the agent picker.
    fn name(&self) -> &str;
    /// Whether the agent's program can be found.
    fn available(&self) -> bool;
    fn start(
        &self,
        spec: RunSpec,
        sink: std::sync::Arc<dyn RunSink>,
    ) -> Result<std::sync::Arc<dyn Run>, BackendError>;
}

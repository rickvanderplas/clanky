//! Coding harness for Clanky (`docs/adr/0002-coding-harness-and-github.md`).
//!
//! Clanky does not write code itself. It starts a coding agent (Claude Code through its
//! headless CLI, or any agent that speaks ACP) in a git worktree of the project's
//! repository, answers the agent's permission requests with Clanky's own [`Policy`]
//! (`clanky_agent::Policy`), serves Clanky's tools to the agent over MCP and, when the
//! run ends, builds a review summary from facts it computes itself.
//!
//! Like `clanky-agent`, the API is synchronous: every run lives on its own threads.

pub mod acp;
pub mod backend;
pub mod claude;
pub mod context;
pub mod event;
pub mod mcp;
pub mod module;
pub mod permission;
pub mod service;
pub mod summary;
pub mod thread_runner;
pub mod tools;
pub mod worktree;

pub use backend::{BackendError, CodingBackend, Run, RunSink, RunSpec};
pub use context::ProjectContext;
pub use event::{PermissionAnswer, PermissionRequest, TaskEvent, TaskState};
pub use module::CodeModule;
pub use service::{CodeService, PullRequestDraft, StartTask, TaskId, TaskInfo};
pub use summary::{Facts, Risk, RunSummary};

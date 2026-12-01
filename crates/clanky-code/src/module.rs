//! The `code` module: provides [`CodeService`], serves Clanky's tools to coding agents
//! over MCP and registers `code_task`, `code_status` and `code_cancel`.
//!
//! Settings (`code.json`): `default_agent` (`claude-code`, `codex` or `goose`),
//! `claude_program`, `codex_program`, `goose_program`, and `narrator` (`claude-cli` to let
//! the user's Claude Code write review narratives, `off` for none).

use crate::acp::{AcpBackend, AcpConfig};
use crate::backend::CodingBackend;
use crate::claude::{ClaudeCodeBackend, ClaudeCodeConfig};
use crate::mcp::{ChatBridge, McpHandler, McpServer};
use crate::service::CodeService;
use crate::thread_runner::CodingRunner;
use crate::tools::{CancelTool, StatusTool, TaskTool};
use clanky_agent::module::find_program;
use clanky_agent::provider::claude_cli::{ClaudeCliConfig, ClaudeCliProvider};
use clanky_agent::{Policy, ToolBridges, ToolRegistry};
use clanky_agent::{ProjectService, ThreadManager};
use clanky_core::{Context, Module, ModuleError};
use std::path::PathBuf;
use std::sync::Arc;

pub struct CodeModule {
    workdir: PathBuf,
}

impl CodeModule {
    /// `workdir` holds the task worktrees, e.g. `<app data>/worktrees`.
    pub fn new(workdir: PathBuf) -> Self {
        Self { workdir }
    }
}

impl Module for CodeModule {
    fn id(&self) -> &'static str {
        "code"
    }

    fn name(&self) -> &'static str {
        "Coding"
    }

    fn depends_on(&self) -> &'static [&'static str] {
        &["agent"]
    }

    fn setup(&mut self, ctx: &Context) -> Result<(), ModuleError> {
        let tools = ctx.require::<ToolRegistry>()?;
        let policy = match ctx.services.get::<Policy>() {
            Some(p) => p,
            None => {
                let p = Arc::new(Policy::new());
                ctx.provide(p.clone())?;
                p
            }
        };
        let s = &ctx.settings;
        let claude_program: String = s.get("claude_program", "claude".to_string());
        let mut codex = AcpConfig::codex();
        codex.program = s.get("codex_program", codex.program.clone());
        let mut goose = AcpConfig::goose();
        goose.program = s.get("goose_program", goose.program.clone());
        let backends: Vec<Arc<dyn CodingBackend>> = vec![
            Arc::new(ClaudeCodeBackend::new(ClaudeCodeConfig {
                program: claude_program.clone(),
                model: None,
            })),
            Arc::new(AcpBackend::new(codex)),
            Arc::new(AcpBackend::new(goose)),
        ];
        let mcp = match McpServer::start(McpHandler::new(tools.clone(), policy.clone())) {
            Ok(server) => Some(server),
            Err(e) => {
                eprintln!("[clanky] coding agents get no Clanky tools: {e}");
                None
            }
        };
        // The chat brain on Claude Code reaches the same tools through this server.
        if let (Some(server), Some(bridges)) = (&mcp, ctx.services.get::<ToolBridges>()) {
            bridges.set(Some(Arc::new(ChatBridge::new(server, tools.clone()))));
        }
        let svc = CodeService::new(backends, policy, mcp, self.workdir.clone());
        let default_agent: String = s.get("default_agent", "claude-code".to_string());
        svc.set_default_backend(&default_agent);
        if s.get("narrator", "claude-cli".to_string()) == "claude-cli" {
            if let Some(program) = find_program(&claude_program) {
                svc.set_narrator(Some(Arc::new(ClaudeCliProvider::new(ClaudeCliConfig {
                    program,
                    ..ClaudeCliConfig::default()
                }))));
            }
        }

        // Project threads can run on a coding agent.
        if let (Some(threads), Some(projects)) = (
            ctx.services.get::<ThreadManager>(),
            ctx.services.get::<ProjectService>(),
        ) {
            threads.set_runner(
                "coding",
                Arc::new(CodingRunner::new(svc.clone(), projects, &threads)),
            );
        }
        tools.register(ctx.id, TaskTool::new(svc.clone()))?;
        tools.register(ctx.id, StatusTool::new(svc.clone()))?;
        tools.register(ctx.id, CancelTool::new(svc.clone()))?;
        ctx.provide(Arc::new(svc))
    }

    fn teardown(&mut self, ctx: &Context) {
        if let Some(bridges) = ctx.services.get::<ToolBridges>() {
            bridges.set(None);
        }
        if let Some(tools) = ctx.services.get::<ToolRegistry>() {
            tools.remove_owned_by(ctx.id);
        }
    }
}

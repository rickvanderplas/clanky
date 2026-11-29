//! Tools the Clanky agent uses to hand work to a coding agent: `code_task`,
//! `code_status` and `code_cancel`.

use crate::service::{CodeService, StartTask};
use clanky_agent::{Effect, Tool, ToolContext, ToolError, ToolSpec};
use serde_json::{json, Value};

pub struct TaskTool {
    spec: ToolSpec,
    svc: CodeService,
}

impl TaskTool {
    pub fn new(svc: CodeService) -> Self {
        Self {
            spec: ToolSpec {
                name: "code_task".into(),
                description: "Starts a coding agent on the current project's repository, in its own branch and worktree. \
Use it for any change to code. Progress, permission requests and the review appear in Clanky's workspace."
                    .into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "goal": {"type": "string", "description": "What to build or fix, in the person's words."},
                        "agent": {"type": "string", "description": "Optional coding agent id, e.g. claude-code or codex."}
                    },
                    "required": ["goal"]
                }),
                effect: Effect::Write,
            },
            svc,
        }
    }
}

impl Tool for TaskTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn call(&self, ctx: &ToolContext, input: Value) -> Result<String, ToolError> {
        let project = ctx
            .project
            .ok_or("code_task needs a project; ask the person which project to work in")?;
        let goal = input["goal"].as_str().unwrap_or_default().trim();
        if goal.is_empty() {
            return Err("goal is empty".into());
        }
        let id = self.svc.start(StartTask {
            principal: ctx.principal.clone(),
            project: project.clone(),
            goal: goal.into(),
            backend: input["agent"].as_str().map(String::from),
            test_command: None,
            resume: None,
            thread: ctx.thread,
        })?;
        Ok(format!(
            "Started coding task {id} in project \"{}\". It runs in its own branch; progress and the review show in the workspace.",
            project.name
        ))
    }
}

pub struct StatusTool {
    spec: ToolSpec,
    svc: CodeService,
}

impl StatusTool {
    pub fn new(svc: CodeService) -> Self {
        Self {
            spec: ToolSpec {
                name: "code_status".into(),
                description: "Lists the person's coding tasks with their state and branch.".into(),
                input_schema: json!({"type": "object", "properties": {}}),
                effect: Effect::Read,
            },
            svc,
        }
    }
}

impl Tool for StatusTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn call(&self, ctx: &ToolContext, _: Value) -> Result<String, ToolError> {
        let tasks = self.svc.list(ctx.principal);
        if tasks.is_empty() {
            return Ok("No coding tasks.".into());
        }
        Ok(tasks
            .iter()
            .map(|t| {
                format!(
                    "Task {} ({:?}, {}, {}): {}",
                    t.id,
                    t.state,
                    t.backend,
                    t.branch.as_deref().unwrap_or("no branch yet"),
                    t.goal
                )
            })
            .collect::<Vec<_>>()
            .join("\n"))
    }
}

pub struct CancelTool {
    spec: ToolSpec,
    svc: CodeService,
}

impl CancelTool {
    pub fn new(svc: CodeService) -> Self {
        Self {
            spec: ToolSpec {
                name: "code_cancel".into(),
                description: "Stops a running coding task. Its work stays for review.".into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {"task": {"type": "integer"}},
                    "required": ["task"]
                }),
                effect: Effect::Write,
            },
            svc,
        }
    }
}

impl Tool for CancelTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn call(&self, ctx: &ToolContext, input: Value) -> Result<String, ToolError> {
        let id = input["task"].as_u64().ok_or("task must be a number")?;
        self.svc.cancel(ctx.principal, id)?;
        Ok(format!("Stopped task {id}."))
    }
}

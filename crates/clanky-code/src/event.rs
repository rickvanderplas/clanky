//! Events of a coding task, as the workspace UI and thread runners see them.

use crate::summary::{RunSummary, TestRun};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// What kind of action the agent asks for. Decides which policy entry applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    /// Reading files or searching.
    Read,
    /// Changing files inside the worktree.
    Edit,
    /// Running a command.
    Execute,
    /// Network access: fetching pages, web search.
    Network,
    /// Anything else, including Clanky's own tools served over MCP.
    Other,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PermissionRequest {
    /// Unique within the task.
    pub id: String,
    /// The agent's own name for the tool, e.g. `Bash` or `edit`.
    pub tool: String,
    pub kind: ActionKind,
    /// One line for the UI, e.g. the command or the file path.
    pub title: String,
    pub input: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionAnswer {
    AllowOnce,
    /// Allow, and remember it for this kind of action in this project.
    AlwaysInProject,
    Deny,
}

impl PermissionAnswer {
    pub fn allows(self) -> bool {
        self != Self::Deny
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    Starting,
    Running,
    /// Waiting for a permission answer.
    NeedsYou,
    /// The agent finished; the result waits for review.
    Review,
    Accepted,
    Rejected,
    Failed,
    Cancelled,
}

impl TaskState {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Starting | Self::Running | Self::NeedsYou)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TaskEvent {
    State {
        state: TaskState,
    },
    /// Streamed text from the agent.
    Text {
        text: String,
    },
    /// The agent's step list, replaced as a whole on every update.
    Plan {
        steps: Vec<PlanStep>,
    },
    /// The agent used a tool (read a file, ran a command, ...), for the agent log.
    ToolUse {
        id: String,
        tool: String,
        kind: ActionKind,
        title: String,
    },
    Permission {
        request: PermissionRequest,
    },
    PermissionAnswered {
        id: String,
        answer: PermissionAnswer,
        /// True when Clanky's policy decided without asking.
        automatic: bool,
    },
    /// Which coding agent works on the task: once at the start, and again when the
    /// person hands the task to another agent.
    Agent {
        backend: String,
    },
    /// The person's own message, sent into the run.
    UserMessage {
        text: String,
    },
    /// The agent's session id, for resuming later.
    Session {
        id: String,
    },
    Test {
        run: TestRun,
    },
    Finished {
        summary: Box<RunSummary>,
    },
    Failed {
        error: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanStep {
    pub text: String,
    pub status: StepStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepStatus {
    Pending,
    InProgress,
    Done,
}

impl StepStatus {
    pub fn parse(s: &str) -> Self {
        match s {
            "completed" | "done" => Self::Done,
            "in_progress" | "active" => Self::InProgress,
            _ => Self::Pending,
        }
    }
}

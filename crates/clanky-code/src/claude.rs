//! Claude Code as a coding backend, driven through its own headless CLI:
//!
//! ```text
//! claude -p --input-format stream-json --output-format stream-json --verbose \
//!   --include-partial-messages --permission-prompt-tool mcp__clanky__approve \
//!   --mcp-config <json> [--append-system-prompt <instructions>] [--add-dir <dir>]... \
//!   [--resume <session>]
//! ```
//!
//! It runs the user's own, unmodified `claude` with the user's own login; Clanky never
//! touches Claude Code's credentials (ADR 0002). Every permission Claude Code cannot
//! settle from its own settings is asked through Clanky's MCP `approve` tool, which
//! applies Clanky's policy.

use crate::backend::{BackendError, CodingBackend, McpEndpoint, Run, RunSink, RunSpec};
use crate::event::{ActionKind, PlanStep, StepStatus, TaskEvent};
use clanky_agent::module::{background_command, find_program};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

pub const ID: &str = "claude-code";
/// The permission tool as Claude Code names it: `mcp__<server>__<tool>`.
pub const PERMISSION_TOOL: &str = "mcp__clanky__approve";

#[derive(Debug, Clone)]
pub struct ClaudeCodeConfig {
    pub program: String,
    /// `--model`, `None` for the CLI default.
    pub model: Option<String>,
}

impl Default for ClaudeCodeConfig {
    fn default() -> Self {
        Self {
            program: "claude".into(),
            model: None,
        }
    }
}

pub struct ClaudeCodeBackend {
    config: ClaudeCodeConfig,
}

impl ClaudeCodeBackend {
    pub fn new(config: ClaudeCodeConfig) -> Self {
        Self { config }
    }
}

/// The MCP config Claude Code receives with `--mcp-config`.
pub fn mcp_config(mcp: &McpEndpoint) -> String {
    json!({
        "mcpServers": {
            "clanky": {
                "type": "http",
                "url": mcp.url,
                "headers": { "Authorization": format!("Bearer {}", mcp.token) }
            }
        }
    })
    .to_string()
}

pub fn args(config: &ClaudeCodeConfig, spec: &RunSpec, resume: Option<&str>) -> Vec<String> {
    let mut args: Vec<String> = [
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
    ]
    .map(String::from)
    .into();
    if let Some(mcp) = &spec.mcp {
        args.extend([
            "--mcp-config".into(),
            mcp_config(mcp),
            "--permission-prompt-tool".into(),
            PERMISSION_TOOL.into(),
        ]);
    }
    if !spec.instructions.trim().is_empty() {
        args.extend(["--append-system-prompt".into(), spec.instructions.clone()]);
    }
    for dir in &spec.extra_dirs {
        args.extend(["--add-dir".into(), dir.display().to_string()]);
    }
    if let Some(m) = &config.model {
        args.extend(["--model".into(), m.clone()]);
    }
    if let Some(id) = resume {
        args.extend(["--resume".into(), id.to_string()]);
    }
    args
}

/// One user message on Claude Code's `stream-json` input.
pub fn user_line(text: &str) -> String {
    let mut line = json!({
        "type": "user",
        "message": { "role": "user", "content": text }
    })
    .to_string();
    line.push('\n');
    line
}

/// Maps Claude Code's tool names onto Clanky's action kinds.
pub fn kind_of(tool: &str) -> ActionKind {
    match tool {
        "Read" | "Glob" | "Grep" | "LS" | "NotebookRead" | "TodoWrite" => ActionKind::Read,
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => ActionKind::Edit,
        "Bash" | "BashOutput" | "KillShell" | "KillBash" => ActionKind::Execute,
        "WebFetch" | "WebSearch" => ActionKind::Network,
        _ => ActionKind::Other,
    }
}

/// One line for the UI: the command, the path or the query.
pub fn title_of(tool: &str, input: &Value) -> String {
    let field = [
        "command",
        "file_path",
        "notebook_path",
        "path",
        "pattern",
        "url",
        "query",
    ]
    .iter()
    .find_map(|k| input[*k].as_str());
    let text = match field {
        Some(f) => format!("{tool}: {f}"),
        None => tool.to_string(),
    };
    text.lines()
        .next()
        .unwrap_or_default()
        .chars()
        .take(200)
        .collect()
}

/// The end of a turn.
#[derive(Debug, Clone, PartialEq)]
pub struct TurnResult {
    pub text: String,
    pub is_error: bool,
}

/// Turns one line of Claude Code's `stream-json` output into task events. Returns the
/// turn result when the line ends the turn.
pub fn parse_line(line: &str, emit: &mut dyn FnMut(TaskEvent)) -> Option<TurnResult> {
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return None;
    };
    // Nested agents (Task tool) report with a parent id; only the top level is shown.
    let top_level = v["parent_tool_use_id"].is_null();
    match v["type"].as_str() {
        Some("system") if v["subtype"] == "init" => {
            if let Some(id) = v["session_id"].as_str() {
                emit(TaskEvent::Session { id: id.into() });
            }
        }
        Some("stream_event") if top_level => {
            let ev = &v["event"];
            if ev["type"] == "content_block_delta" && ev["delta"]["type"] == "text_delta" {
                let t = ev["delta"]["text"].as_str().unwrap_or_default();
                if !t.is_empty() {
                    emit(TaskEvent::Text { text: t.into() });
                }
            }
        }
        Some("assistant") if top_level => {
            for block in v["message"]["content"].as_array().into_iter().flatten() {
                if block["type"] != "tool_use" {
                    continue;
                }
                let tool = block["name"].as_str().unwrap_or_default();
                let input = &block["input"];
                if tool == "TodoWrite" {
                    let steps = input["todos"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|t| PlanStep {
                            text: t["content"].as_str().unwrap_or_default().into(),
                            status: StepStatus::parse(t["status"].as_str().unwrap_or_default()),
                        })
                        .collect();
                    emit(TaskEvent::Plan { steps });
                    continue;
                }
                emit(TaskEvent::ToolUse {
                    id: block["id"].as_str().unwrap_or_default().into(),
                    tool: tool.into(),
                    kind: kind_of(tool),
                    title: title_of(tool, input),
                });
            }
        }
        Some("result") => {
            return Some(TurnResult {
                text: v["result"].as_str().unwrap_or_default().to_string(),
                is_error: v["is_error"].as_bool().unwrap_or(false),
            });
        }
        _ => {}
    }
    None
}

type Shared<T> = Arc<Mutex<Option<T>>>;

struct ClaudeRun {
    config: ClaudeCodeConfig,
    spec: RunSpec,
    sink: Arc<dyn RunSink>,
    child: Shared<Child>,
    stdin: Shared<ChildStdin>,
    session: Shared<String>,
    reader: Mutex<Option<JoinHandle<Result<String, BackendError>>>>,
    cancelled: AtomicBool,
}

impl ClaudeRun {
    fn start_turn(&self, text: &str) -> Result<(), BackendError> {
        let resume = self.session.lock().unwrap().clone();
        let resume = resume.or_else(|| self.spec.resume.clone());
        let mut child = background_command(&self.config.program)
            .args(args(&self.config, &self.spec, resume.as_deref()))
            .current_dir(&self.spec.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| {
                BackendError(format!(
                    "cannot start Claude Code (\"{}\"): {e}. Is it installed and signed in?",
                    self.config.program
                ))
            })?;
        let mut stdin = child.stdin.take().expect("piped stdin");
        stdin
            .write_all(user_line(text).as_bytes())
            .map_err(|e| BackendError(format!("cannot talk to Claude Code: {e}")))?;
        let stdout = child.stdout.take().expect("piped stdout");
        let mut stderr = child.stderr.take().expect("piped stderr");
        *self.stdin.lock().unwrap() = Some(stdin);
        *self.child.lock().unwrap() = Some(child);

        let (sink, stdin, session, child) = (
            self.sink.clone(),
            self.stdin.clone(),
            self.session.clone(),
            self.child.clone(),
        );
        *self.reader.lock().unwrap() = Some(std::thread::spawn(move || {
            let err_reader = std::thread::spawn(move || {
                let mut s = String::new();
                let _ = stderr.read_to_string(&mut s);
                s
            });
            let mut result = None;
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                let mut emit = |ev: TaskEvent| {
                    if let TaskEvent::Session { id } = &ev {
                        *session.lock().unwrap() = Some(id.clone());
                    }
                    sink.event(ev);
                };
                if let Some(r) = parse_line(&line, &mut emit) {
                    // The turn is over: close stdin so the CLI exits once queued
                    // messages are done.
                    stdin.lock().unwrap().take();
                    result = Some(r);
                }
            }
            stdin.lock().unwrap().take();
            let status = child.lock().unwrap().take().map(|mut c| c.wait());
            let stderr = err_reader.join().unwrap_or_default();
            match result {
                Some(r) if !r.is_error => Ok(r.text),
                Some(r) => Err(BackendError(format!("Claude Code: {}", r.text))),
                None => {
                    let detail = stderr.trim().chars().take(300).collect::<String>();
                    let code = status
                        .and_then(|s| s.ok())
                        .map(|s| s.to_string())
                        .unwrap_or_default();
                    Err(BackendError(format!(
                        "Claude Code ended without a result {code}{}{detail}",
                        if detail.is_empty() { "" } else { ": " }
                    )))
                }
            }
        }));
        Ok(())
    }
}

impl Run for ClaudeRun {
    fn send(&self, text: &str) -> Result<(), BackendError> {
        // While a turn runs, Claude Code queues extra input messages itself.
        if let Some(stdin) = self.stdin.lock().unwrap().as_mut() {
            if stdin.write_all(user_line(text).as_bytes()).is_ok() {
                return Ok(());
            }
        }
        // A finished turn nobody collected yet: its result is superseded.
        let old = self.reader.lock().unwrap().take();
        if let Some(r) = old {
            let _ = r.join();
        }
        self.start_turn(text)
    }

    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
        self.stdin.lock().unwrap().take();
        if let Some(c) = self.child.lock().unwrap().as_mut() {
            let _ = c.kill();
        }
    }

    fn wait(&self) -> Result<String, BackendError> {
        let reader = self.reader.lock().unwrap().take();
        let result = match reader {
            Some(r) => r
                .join()
                .unwrap_or_else(|_| Err("Claude Code reader crashed".into())),
            None => Ok(String::new()),
        };
        if self.cancelled.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        result
    }

    fn busy(&self) -> bool {
        self.reader.lock().unwrap().is_some()
    }
}

impl Drop for ClaudeRun {
    fn drop(&mut self) {
        if let Some(c) = self.child.lock().unwrap().as_mut() {
            let _ = c.kill();
        }
    }
}

impl CodingBackend for ClaudeCodeBackend {
    fn id(&self) -> &str {
        ID
    }

    fn name(&self) -> &str {
        "Claude Code"
    }

    fn available(&self) -> bool {
        find_program(&self.config.program).is_some()
    }

    fn start(&self, spec: RunSpec, sink: Arc<dyn RunSink>) -> Result<Arc<dyn Run>, BackendError> {
        let goal = spec.goal.clone();
        let run = ClaudeRun {
            config: ClaudeCodeConfig {
                program: find_program(&self.config.program)
                    .unwrap_or_else(|| self.config.program.clone()),
                ..self.config.clone()
            },
            spec,
            sink,
            child: Arc::default(),
            stdin: Arc::default(),
            session: Arc::default(),
            reader: Mutex::default(),
            cancelled: AtomicBool::new(false),
        };
        run.start_turn(&goal)?;
        Ok(Arc::new(run))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn spec() -> RunSpec {
        RunSpec {
            cwd: PathBuf::from("/work/t1"),
            goal: "Fix it".into(),
            instructions: "Use English.".into(),
            extra_dirs: vec![PathBuf::from("/docs")],
            mcp: Some(McpEndpoint {
                url: "http://127.0.0.1:4000/mcp".into(),
                token: "tok".into(),
            }),
            resume: None,
        }
    }

    #[test]
    fn builds_the_command_line() {
        let a = args(&ClaudeCodeConfig::default(), &spec(), Some("s1"));
        let joined = a.join(" ");
        assert!(joined.starts_with("-p --input-format stream-json --output-format stream-json"));
        assert!(joined.contains("--permission-prompt-tool mcp__clanky__approve"));
        assert!(joined.contains("--append-system-prompt Use English."));
        assert!(joined.contains("--add-dir /docs"));
        assert!(joined.ends_with("--resume s1"));
        let cfg: Value =
            serde_json::from_str(&a[a.iter().position(|x| x == "--mcp-config").unwrap() + 1])
                .unwrap();
        assert_eq!(
            cfg["mcpServers"]["clanky"]["headers"]["Authorization"],
            "Bearer tok"
        );

        let mut bare = spec();
        bare.instructions = "  ".into();
        bare.mcp = None;
        let a = args(&ClaudeCodeConfig::default(), &bare, None).join(" ");
        assert!(!a.contains("--append-system-prompt"));
        assert!(!a.contains("--permission-prompt-tool"));
    }

    #[test]
    fn parses_stream_json_into_events() {
        let lines = [
            r#"{"type":"system","subtype":"init","session_id":"abc"}"#,
            r#"{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"On it"}}}"#,
            r#"{"type":"assistant","parent_tool_use_id":null,"message":{"content":[{"type":"text","text":"On it"},{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"cargo test\nmore"}}]}}"#,
            r#"{"type":"assistant","parent_tool_use_id":null,"message":{"content":[{"type":"tool_use","id":"t2","name":"TodoWrite","input":{"todos":[{"content":"Read code","status":"completed"},{"content":"Fix","status":"in_progress"}]}}]}}"#,
            r#"{"type":"assistant","parent_tool_use_id":"t9","message":{"content":[{"type":"tool_use","id":"t3","name":"Read","input":{}}]}}"#,
            r#"not json"#,
            r#"{"type":"result","is_error":false,"result":"Done."}"#,
        ];
        let mut events = vec![];
        let mut result = None;
        for l in lines {
            if let Some(r) = parse_line(l, &mut |e| events.push(e)) {
                result = Some(r);
            }
        }
        assert_eq!(events[0], TaskEvent::Session { id: "abc".into() });
        assert_eq!(
            events[1],
            TaskEvent::Text {
                text: "On it".into()
            }
        );
        assert_eq!(
            events[2],
            TaskEvent::ToolUse {
                id: "t1".into(),
                tool: "Bash".into(),
                kind: ActionKind::Execute,
                title: "Bash: cargo test".into()
            }
        );
        let TaskEvent::Plan { steps } = &events[3] else {
            panic!("expected a plan")
        };
        assert_eq!(steps[0].status, StepStatus::Done);
        assert_eq!(steps[1].status, StepStatus::InProgress);
        assert_eq!(events.len(), 4, "nested agents are not shown");
        assert_eq!(
            result,
            Some(TurnResult {
                text: "Done.".into(),
                is_error: false
            })
        );
    }

    #[test]
    fn input_lines_are_stream_json() {
        let v: Value = serde_json::from_str(user_line("hi").trim()).unwrap();
        assert_eq!(v["message"]["content"], "hi");
        assert_eq!(kind_of("Write"), ActionKind::Edit);
        assert_eq!(kind_of("mcp__x__y"), ActionKind::Other);
    }
}

//! Agents that speak ACP (Agent Client Protocol): Codex through `codex-acp`, goose
//! through `goose acp`, and any other ACP agent.
//!
//! ACP is JSON-RPC 2.0 over the agent's stdin/stdout, one message per line. Clanky is the
//! client: it opens a session in the worktree, sends prompts, shows `session/update`
//! notifications and answers `session/request_permission` with its own policy. Clanky
//! does not offer file or terminal access to the agent; agents use their own.

use crate::backend::{BackendError, CodingBackend, McpEndpoint, Run, RunSink, RunSpec};
use crate::event::{
    ActionKind, PermissionAnswer, PermissionRequest, PlanStep, StepStatus, TaskEvent,
};
use clanky_agent::module::{background_command, find_program};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};

pub const PROTOCOL_VERSION: u64 = 1;

#[derive(Debug, Clone)]
pub struct AcpConfig {
    pub id: String,
    pub name: String,
    pub program: String,
    pub args: Vec<String>,
}

impl AcpConfig {
    /// Codex through Zed's ACP adapter (`codex-acp`).
    pub fn codex() -> Self {
        Self {
            id: "codex".into(),
            name: "Codex".into(),
            program: "codex-acp".into(),
            args: vec![],
        }
    }

    pub fn goose() -> Self {
        Self {
            id: "goose".into(),
            name: "goose".into(),
            program: "goose".into(),
            args: vec!["acp".into()],
        }
    }
}

pub struct AcpBackend {
    config: AcpConfig,
}

impl AcpBackend {
    pub fn new(config: AcpConfig) -> Self {
        Self { config }
    }
}

/// Maps ACP tool kinds onto Clanky's action kinds.
pub fn kind_of(acp_kind: &str) -> ActionKind {
    match acp_kind {
        "read" | "search" | "think" => ActionKind::Read,
        "edit" | "delete" | "move" => ActionKind::Edit,
        "execute" => ActionKind::Execute,
        "fetch" => ActionKind::Network,
        _ => ActionKind::Other,
    }
}

/// The MCP server entry for `session/new`, if the agent can use HTTP MCP servers.
pub fn mcp_servers(mcp: Option<&McpEndpoint>, agent_http: bool) -> Value {
    match mcp {
        Some(m) if agent_http => json!([{
            "type": "http",
            "name": "clanky",
            "url": m.url,
            "headers": [{ "name": "Authorization", "value": format!("Bearer {}", m.token) }]
        }]),
        _ => json!([]),
    }
}

/// Picks the option that matches Clanky's answer, or `None` to cancel.
pub fn pick_option(options: &[Value], answer: PermissionAnswer) -> Option<String> {
    let wanted: &[&str] = match answer {
        PermissionAnswer::AllowOnce => &["allow_once", "allow_always"],
        // Clanky remembers "always" itself; the agent only gets this one call.
        PermissionAnswer::AlwaysInProject => &["allow_once", "allow_always"],
        PermissionAnswer::Deny => &["reject_once", "reject_always"],
    };
    wanted.iter().find_map(|k| {
        options
            .iter()
            .find(|o| o["kind"] == *k)
            .and_then(|o| o["optionId"].as_str().map(String::from))
    })
}

/// Turns one `session/update` into task events. Returns streamed message text.
pub fn parse_update(update: &Value, emit: &mut dyn FnMut(TaskEvent)) -> Option<String> {
    match update["sessionUpdate"].as_str()? {
        "agent_message_chunk" => {
            let text = update["content"]["text"].as_str()?.to_string();
            emit(TaskEvent::Text { text: text.clone() });
            Some(text)
        }
        "tool_call" => {
            emit(TaskEvent::ToolUse {
                id: update["toolCallId"].as_str().unwrap_or_default().into(),
                tool: update["kind"].as_str().unwrap_or("other").into(),
                kind: kind_of(update["kind"].as_str().unwrap_or_default()),
                title: update["title"].as_str().unwrap_or_default().into(),
            });
            None
        }
        "plan" => {
            let steps = update["entries"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|e| PlanStep {
                    text: e["content"].as_str().unwrap_or_default().into(),
                    status: StepStatus::parse(e["status"].as_str().unwrap_or_default()),
                })
                .collect();
            emit(TaskEvent::Plan { steps });
            None
        }
        _ => None,
    }
}

type Pending = Arc<Mutex<HashMap<u64, Sender<Result<Value, String>>>>>;

/// A JSON-RPC connection to the agent process.
struct Connection {
    stdin: Arc<Mutex<ChildStdin>>,
    pending: Pending,
    next_id: AtomicU64,
}

impl Connection {
    fn write(stdin: &Mutex<ChildStdin>, msg: &Value) -> Result<(), String> {
        let mut line = msg.to_string();
        line.push('\n');
        stdin
            .lock()
            .unwrap()
            .write_all(line.as_bytes())
            .map_err(|e| format!("agent closed its input: {e}"))
    }

    fn request(&self, method: &str, params: Value) -> Result<Value, BackendError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = channel();
        self.pending.lock().unwrap().insert(id, tx);
        Self::write(
            &self.stdin,
            &json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}),
        )?;
        rx.recv()
            .map_err(|_| BackendError(format!("agent exited during {method}")))?
            .map_err(|e| BackendError(format!("{method}: {e}")))
    }

    fn notify(&self, method: &str, params: Value) {
        let _ = Self::write(
            &self.stdin,
            &json!({"jsonrpc": "2.0", "method": method, "params": params}),
        );
    }
}

#[derive(Default)]
struct Progress {
    queued: usize,
    last_text: String,
    error: Option<String>,
    closed: bool,
}

struct AcpRun {
    child: Arc<Mutex<Child>>,
    conn: Arc<Connection>,
    session_id: String,
    prompts: Mutex<Option<Sender<String>>>,
    progress: Arc<(Mutex<Progress>, Condvar)>,
}

impl AcpRun {
    fn enqueue(&self, text: &str) -> Result<(), BackendError> {
        self.progress.0.lock().unwrap().queued += 1;
        let sent = self
            .prompts
            .lock()
            .unwrap()
            .as_ref()
            .map(|tx| tx.send(text.to_string()).is_ok());
        if sent == Some(true) {
            Ok(())
        } else {
            self.progress.0.lock().unwrap().queued -= 1;
            Err(BackendError("session ended".into()))
        }
    }
}

impl Run for AcpRun {
    fn send(&self, text: &str) -> Result<(), BackendError> {
        self.enqueue(text)
    }

    fn cancel(&self) {
        self.conn
            .notify("session/cancel", json!({"sessionId": self.session_id}));
        self.prompts.lock().unwrap().take();
        let _ = self.child.lock().unwrap().kill();
        let (lock, cvar) = &*self.progress;
        let mut p = lock.lock().unwrap();
        p.closed = true;
        p.error = Some("cancelled".into());
        cvar.notify_all();
    }

    fn busy(&self) -> bool {
        self.progress.0.lock().unwrap().queued > 0
    }

    fn wait(&self) -> Result<String, BackendError> {
        let (lock, cvar) = &*self.progress;
        let mut p = lock.lock().unwrap();
        while p.queued > 0 && !p.closed {
            p = cvar.wait(p).unwrap();
        }
        match p.error.take() {
            Some(e) => Err(BackendError(e)),
            None => Ok(std::mem::take(&mut p.last_text)),
        }
    }
}

impl Drop for AcpRun {
    fn drop(&mut self) {
        let _ = self.child.lock().unwrap().kill();
    }
}

fn reader_loop(
    stdout: impl BufRead,
    conn: Arc<Connection>,
    sink: Arc<dyn RunSink>,
    text: Arc<Mutex<String>>,
    progress: Arc<(Mutex<Progress>, Condvar)>,
) {
    let next_permission = AtomicU64::new(1);
    for line in stdout.lines() {
        let Ok(line) = line else { break };
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let method = msg["method"].as_str();
        match (method, msg.get("id")) {
            // A response to one of our requests.
            (None, Some(id)) => {
                let Some(id) = id.as_u64() else { continue };
                if let Some(tx) = conn.pending.lock().unwrap().remove(&id) {
                    let result = match msg.get("error") {
                        Some(e) => Err(e["message"].as_str().unwrap_or("error").to_string()),
                        None => Ok(msg["result"].clone()),
                    };
                    let _ = tx.send(result);
                }
            }
            (Some("session/update"), None) => {
                let mut emit = |e| sink.event(e);
                if let Some(t) = parse_update(&msg["params"]["update"], &mut emit) {
                    text.lock().unwrap().push_str(&t);
                }
            }
            (Some("session/request_permission"), Some(id)) => {
                let (id, params) = (id.clone(), msg["params"].clone());
                let (sink, conn) = (sink.clone(), conn.clone());
                let n = next_permission.fetch_add(1, Ordering::Relaxed);
                // Answering can take a while (the person decides); keep reading.
                std::thread::spawn(move || {
                    let call = &params["toolCall"];
                    let request = PermissionRequest {
                        id: format!("acp-{n}"),
                        tool: call["kind"].as_str().unwrap_or("other").into(),
                        kind: kind_of(call["kind"].as_str().unwrap_or_default()),
                        title: call["title"].as_str().unwrap_or_default().into(),
                        input: call["rawInput"].clone(),
                    };
                    let answer = sink.permission(request);
                    let options = params["options"].as_array().cloned().unwrap_or_default();
                    let outcome = match pick_option(&options, answer) {
                        Some(option) => json!({"outcome": "selected", "optionId": option}),
                        None => json!({"outcome": "cancelled"}),
                    };
                    let _ = Connection::write(
                        &conn.stdin,
                        &json!({"jsonrpc": "2.0", "id": id, "result": {"outcome": outcome}}),
                    );
                });
            }
            // Any other request: Clanky offers no file or terminal access.
            (Some(_), Some(id)) => {
                let _ = Connection::write(
                    &conn.stdin,
                    &json!({"jsonrpc": "2.0", "id": id,
                            "error": {"code": -32601, "message": "not supported by Clanky"}}),
                );
            }
            _ => {}
        }
    }
    // The agent is gone: fail every waiting request and the run.
    conn.pending.lock().unwrap().clear();
    let (lock, cvar) = &*progress;
    let mut p = lock.lock().unwrap();
    if p.queued > 0 && p.error.is_none() {
        p.error = Some("the agent exited".into());
    }
    p.closed = true;
    cvar.notify_all();
}

fn prompt_loop(
    conn: Arc<Connection>,
    session_id: String,
    prompts: Receiver<String>,
    text: Arc<Mutex<String>>,
    progress: Arc<(Mutex<Progress>, Condvar)>,
) {
    for prompt in prompts {
        text.lock().unwrap().clear();
        let result = conn.request(
            "session/prompt",
            json!({"sessionId": session_id, "prompt": [{"type": "text", "text": prompt}]}),
        );
        let (lock, cvar) = &*progress;
        let mut p = lock.lock().unwrap();
        p.queued = p.queued.saturating_sub(1);
        match result {
            Ok(r) if r["stopReason"] == "refusal" => p.error = Some("the agent refused".into()),
            Ok(_) => p.last_text = text.lock().unwrap().clone(),
            Err(e) => p.error = Some(e.0),
        }
        cvar.notify_all();
    }
}

impl CodingBackend for AcpBackend {
    fn id(&self) -> &str {
        &self.config.id
    }

    fn name(&self) -> &str {
        &self.config.name
    }

    fn available(&self) -> bool {
        find_program(&self.config.program).is_some()
    }

    fn start(&self, spec: RunSpec, sink: Arc<dyn RunSink>) -> Result<Arc<dyn Run>, BackendError> {
        let program =
            find_program(&self.config.program).unwrap_or_else(|| self.config.program.clone());
        let mut child = background_command(&program)
            .args(&self.config.args)
            .current_dir(&spec.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| {
                BackendError(format!(
                    "cannot start {} (\"{}\"): {e}. Is it installed?",
                    self.config.name, self.config.program
                ))
            })?;
        let stdout = child.stdout.take().expect("piped stdout");
        let conn = Arc::new(Connection {
            stdin: Arc::new(Mutex::new(child.stdin.take().expect("piped stdin"))),
            pending: Arc::default(),
            next_id: AtomicU64::new(1),
        });
        let child = Arc::new(Mutex::new(child));
        let text = Arc::new(Mutex::new(String::new()));
        let progress: Arc<(Mutex<Progress>, Condvar)> = Arc::default();
        {
            let (conn, sink, text, progress) =
                (conn.clone(), sink.clone(), text.clone(), progress.clone());
            std::thread::spawn(move || {
                reader_loop(BufReader::new(stdout), conn, sink, text, progress)
            });
        }
        let fail = |e: BackendError| {
            let _ = child.lock().unwrap().kill();
            e
        };

        let init = conn
            .request(
                "initialize",
                json!({
                    "protocolVersion": PROTOCOL_VERSION,
                    "clientCapabilities": {
                        "fs": {"readTextFile": false, "writeTextFile": false},
                        "terminal": false
                    },
                    "clientInfo": {"name": "clanky", "version": env!("CARGO_PKG_VERSION")}
                }),
            )
            .map_err(fail)?;
        let caps = &init["agentCapabilities"];
        let http = caps["mcpCapabilities"]["http"].as_bool().unwrap_or(false);
        let servers = mcp_servers(spec.mcp.as_ref(), http);
        let cwd = spec.cwd.display().to_string();
        let session_id = match &spec.resume {
            Some(id) if caps["loadSession"].as_bool().unwrap_or(false) => {
                conn.request(
                    "session/load",
                    json!({"sessionId": id, "cwd": cwd, "mcpServers": servers}),
                )
                .map_err(fail)?;
                id.clone()
            }
            _ => conn
                .request("session/new", json!({"cwd": cwd, "mcpServers": servers}))
                .map_err(fail)?["sessionId"]
                .as_str()
                .ok_or_else(|| fail("the agent returned no session id".into()))?
                .to_string(),
        };
        sink.event(TaskEvent::Session {
            id: session_id.clone(),
        });

        let (tx, rx) = channel();
        {
            let (conn, id, text, progress) =
                (conn.clone(), session_id.clone(), text, progress.clone());
            std::thread::spawn(move || prompt_loop(conn, id, rx, text, progress));
        }
        let run = AcpRun {
            child,
            conn,
            session_id,
            prompts: Mutex::new(Some(tx)),
            progress,
        };
        // Instructions go in front of the first prompt (ACP has no system prompt).
        let first = if spec.instructions.trim().is_empty() {
            spec.goal.clone()
        } else {
            format!(
                "<project_instructions>\n{}\n</project_instructions>\n\n{}",
                spec.instructions.trim(),
                spec.goal
            )
        };
        run.enqueue(&first)?;
        Ok(Arc::new(run))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_matching_permission_options() {
        let options = vec![
            json!({"optionId": "a1", "kind": "allow_once"}),
            json!({"optionId": "a2", "kind": "allow_always"}),
            json!({"optionId": "r1", "kind": "reject_once"}),
        ];
        assert_eq!(
            pick_option(&options, PermissionAnswer::AllowOnce).as_deref(),
            Some("a1")
        );
        assert_eq!(
            pick_option(&options, PermissionAnswer::AlwaysInProject).as_deref(),
            Some("a1")
        );
        assert_eq!(
            pick_option(&options, PermissionAnswer::Deny).as_deref(),
            Some("r1")
        );
        assert_eq!(pick_option(&options[..2], PermissionAnswer::Deny), None);
    }

    #[test]
    fn parses_session_updates() {
        let mut events = vec![];
        let text = parse_update(
            &json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Hi"}}),
            &mut |e| events.push(e),
        );
        assert_eq!(text.as_deref(), Some("Hi"));
        parse_update(
            &json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "title": "cargo test", "kind": "execute"}),
            &mut |e| events.push(e),
        );
        parse_update(
            &json!({"sessionUpdate": "plan", "entries": [{"content": "Fix", "status": "pending"}]}),
            &mut |e| events.push(e),
        );
        assert_eq!(
            events[1],
            TaskEvent::ToolUse {
                id: "c1".into(),
                tool: "execute".into(),
                kind: ActionKind::Execute,
                title: "cargo test".into()
            }
        );
        assert!(
            matches!(&events[2], TaskEvent::Plan { steps } if steps[0].status == StepStatus::Pending)
        );
    }

    #[test]
    fn offers_mcp_only_to_http_capable_agents() {
        let m = McpEndpoint {
            url: "http://127.0.0.1:1/mcp".into(),
            token: "t".into(),
        };
        assert_eq!(
            mcp_servers(Some(&m), true)[0]["headers"][0]["value"],
            "Bearer t"
        );
        assert_eq!(mcp_servers(Some(&m), false), json!([]));
    }
}

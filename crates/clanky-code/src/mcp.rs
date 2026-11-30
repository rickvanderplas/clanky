//! Clanky's MCP server: serves the tools in the [`ToolRegistry`] to coding agents, plus
//! the `approve` tool Claude Code uses as its permission prompt.
//!
//! It speaks MCP's Streamable HTTP transport (plain JSON responses) on `127.0.0.1` only.
//! Every session has its own bearer token, bound to one principal and project, so an
//! agent only gets the tools that person may use, scoped to that project. The chat brain
//! uses it too when it runs on Claude Code ([`ChatBridge`]).

use crate::claude;
use crate::event::{ActionKind, PermissionAnswer, PermissionRequest};
use clanky_agent::{
    Confirmer, Decision, Effect, McpAccess, Policy, Principal, Project, ThreadId, ToolBridge,
    ToolCall, ToolContext, ToolRegistry, ToolSpec,
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub const APPROVE_TOOL: &str = "approve";
const PROTOCOL_VERSION: &str = "2025-06-18";

/// The bearer token matches no open session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnknownSession;

/// Asks for permission on behalf of a session; blocks until answered.
pub type Approver = Arc<dyn Fn(PermissionRequest) -> PermissionAnswer + Send + Sync>;

#[derive(Clone)]
pub struct McpSession {
    pub principal: Principal,
    pub project: Option<Project>,
    /// Conversation id handed to tools, e.g. `code-7`.
    pub conversation_id: String,
    /// The project thread the task runs for, if any.
    pub thread: Option<ThreadId>,
    pub approver: Approver,
}

struct Inner {
    tools: Arc<ToolRegistry>,
    policy: Arc<Policy>,
    sessions: Mutex<HashMap<String, McpSession>>,
    next: AtomicU64,
}

/// Handles MCP requests. [`McpServer::start`] puts it behind HTTP.
#[derive(Clone)]
pub struct McpHandler {
    inner: Arc<Inner>,
}

impl McpHandler {
    pub fn new(tools: Arc<ToolRegistry>, policy: Arc<Policy>) -> Self {
        Self {
            inner: Arc::new(Inner {
                tools,
                policy,
                sessions: Mutex::default(),
                next: AtomicU64::new(1),
            }),
        }
    }

    /// Opens a session and returns its token.
    pub fn open(&self, session: McpSession) -> String {
        let n = self.inner.next.fetch_add(1, Ordering::Relaxed);
        let token = format!("{n}-{}", random_hex());
        self.inner
            .sessions
            .lock()
            .unwrap()
            .insert(token.clone(), session);
        token
    }

    pub fn close(&self, token: &str) {
        self.inner.sessions.lock().unwrap().remove(token);
    }

    fn project_key(session: &McpSession) -> Option<String> {
        session.project.as_ref().map(|p| p.id.to_string())
    }

    /// Registry tools this session may see.
    fn visible(&self, session: &McpSession) -> Vec<ToolSpec> {
        let project = Self::project_key(session);
        self.inner
            .tools
            .specs()
            .into_iter()
            .filter(|t| {
                self.inner
                    .policy
                    .decide_in(&session.principal, t, project.as_deref())
                    != Decision::Deny
            })
            .collect()
    }

    /// Handles one JSON-RPC message for the session behind `token`. `None` means "no
    /// response" (a notification); `Err` means the token is unknown.
    pub fn handle(&self, token: &str, msg: &Value) -> Result<Option<Value>, UnknownSession> {
        let session = self
            .inner
            .sessions
            .lock()
            .unwrap()
            .get(token)
            .cloned()
            .ok_or(UnknownSession)?;
        let Some(id) = msg.get("id").cloned() else {
            return Ok(None);
        };
        let params = &msg["params"];
        let result = match msg["method"].as_str().unwrap_or_default() {
            "initialize" => Ok(json!({
                "protocolVersion": params["protocolVersion"].as_str().unwrap_or(PROTOCOL_VERSION),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "clanky", "version": env!("CARGO_PKG_VERSION")}
            })),
            "ping" => Ok(json!({})),
            "tools/list" => {
                let mut tools: Vec<Value> = self
                    .visible(&session)
                    .into_iter()
                    .map(|t| {
                        json!({"name": t.name, "description": t.description, "inputSchema": t.input_schema})
                    })
                    .collect();
                tools.push(json!({
                    "name": APPROVE_TOOL,
                    "description": "Asks Clanky whether a tool call may run.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "tool_name": {"type": "string"},
                            "input": {"type": "object"},
                            "tool_use_id": {"type": "string"}
                        },
                        "required": ["tool_name", "input"]
                    }
                }));
                Ok(json!({"tools": tools}))
            }
            "tools/call" => Ok(self.call(&session, params)),
            other => Err(json!({"code": -32601, "message": format!("unknown method {other}")})),
        };
        Ok(Some(match result {
            Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
            Err(e) => json!({"jsonrpc": "2.0", "id": id, "error": e}),
        }))
    }

    fn call(&self, session: &McpSession, params: &Value) -> Value {
        let name = params["name"].as_str().unwrap_or_default();
        let args = params["arguments"].clone();
        let text_result = |text: String, is_error: bool| json!({"content": [{"type": "text", "text": text}], "isError": is_error});
        if name == APPROVE_TOOL {
            return text_result(self.approve(session, &args).to_string(), false);
        }
        let Some(tool) = self.inner.tools.get(name) else {
            return text_result(format!("unknown tool {name}"), true);
        };
        let project = Self::project_key(session);
        let allowed =
            match self
                .inner
                .policy
                .decide_in(&session.principal, tool.spec(), project.as_deref())
            {
                Decision::Allow => true,
                Decision::Deny => false,
                Decision::Confirm => (session.approver)(PermissionRequest {
                    id: format!("mcp-{}", random_hex()),
                    tool: name.into(),
                    kind: ActionKind::Other,
                    title: format!("Clanky tool {name}"),
                    input: args.clone(),
                })
                .allows(),
            };
        if !allowed {
            return text_result(format!("{name} was not allowed"), true);
        }
        let ctx = ToolContext {
            principal: &session.principal,
            conversation_id: &session.conversation_id,
            project: session.project.as_ref(),
            thread: session.thread,
        };
        match tool.call(&ctx, args) {
            Ok(text) => text_result(text, false),
            Err(e) => text_result(e.0, true),
        }
    }

    /// Claude Code's permission prompt. Answers with Claude Code's expected JSON.
    fn approve(&self, session: &McpSession, args: &Value) -> Value {
        let tool = args["tool_name"].as_str().unwrap_or_default();
        let input = args["input"].clone();
        // Clanky's own tools were already checked by `tools/call`.
        let allowed = tool.starts_with("mcp__clanky__")
            || (session.approver)(PermissionRequest {
                id: args["tool_use_id"]
                    .as_str()
                    .map(String::from)
                    .unwrap_or_else(random_hex),
                tool: tool.into(),
                kind: claude::kind_of(tool),
                title: claude::title_of(tool, &input),
                input: input.clone(),
            })
            .allows();
        if allowed {
            json!({"behavior": "allow", "updatedInput": input})
        } else {
            json!({"behavior": "deny", "message": "Not allowed by Clanky."})
        }
    }
}

/// Serves the tools to the chat brain when it runs on Claude Code: one MCP session per
/// turn, with confirmations going to the agent's own [`Confirmer`] (the dialog).
pub struct ChatBridge {
    handler: McpHandler,
    url: String,
    tools: Arc<ToolRegistry>,
}

impl ChatBridge {
    pub fn new(server: &McpServer, tools: Arc<ToolRegistry>) -> Self {
        Self {
            handler: server.handler.clone(),
            url: server.url().to_string(),
            tools,
        }
    }
}

impl ToolBridge for ChatBridge {
    fn open(
        &self,
        principal: &Principal,
        conversation_id: &str,
        project: Option<&Project>,
        thread: Option<ThreadId>,
        confirmer: Arc<dyn Confirmer>,
    ) -> Option<McpAccess> {
        let (who, tools) = (principal.clone(), self.tools.clone());
        let approver: Approver = Arc::new(move |req: PermissionRequest| {
            let spec = tools
                .get(&req.tool)
                .map(|t| t.spec().clone())
                .unwrap_or_else(|| ToolSpec {
                    name: req.tool.clone(),
                    description: req.title.clone(),
                    input_schema: json!({}),
                    effect: Effect::External,
                });
            let call = ToolCall {
                id: req.id,
                name: req.tool,
                input: req.input,
            };
            if confirmer.confirm(&who, &spec, &call) {
                PermissionAnswer::AllowOnce
            } else {
                PermissionAnswer::Deny
            }
        });
        let token = self.handler.open(McpSession {
            principal: principal.clone(),
            project: project.cloned(),
            conversation_id: conversation_id.to_string(),
            thread,
            approver,
        });
        Some(McpAccess {
            url: self.url.clone(),
            token,
        })
    }

    fn close(&self, token: &str) {
        self.handler.close(token);
    }
}

/// 128 bits from the OS-seeded hasher; enough for a local, short-lived bearer token.
fn random_hex() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    let mut out = String::new();
    for _ in 0..2 {
        let mut h = RandomState::new().build_hasher();
        h.write_u128(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default(),
        );
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out
}

/// The HTTP side: `POST /mcp` on `127.0.0.1` with a random port.
pub struct McpServer {
    pub handler: McpHandler,
    url: String,
    server: Arc<tiny_http::Server>,
}

impl McpServer {
    pub fn start(handler: McpHandler) -> Result<Self, String> {
        let server = Arc::new(
            tiny_http::Server::http("127.0.0.1:0").map_err(|e| format!("MCP server: {e}"))?,
        );
        let port = server
            .server_addr()
            .to_ip()
            .map(|a| a.port())
            .ok_or("MCP server has no port")?;
        let (srv, h) = (server.clone(), handler.clone());
        std::thread::spawn(move || {
            for request in srv.incoming_requests() {
                let h = h.clone();
                // Approvals can wait for a person; never block other calls.
                std::thread::spawn(move || serve(&h, request));
            }
        });
        Ok(Self {
            handler,
            url: format!("http://127.0.0.1:{port}/mcp"),
            server,
        })
    }

    pub fn url(&self) -> &str {
        &self.url
    }
}

impl Drop for McpServer {
    fn drop(&mut self) {
        self.server.unblock();
    }
}

fn serve(handler: &McpHandler, mut request: tiny_http::Request) {
    use tiny_http::{Header, Method, Response};
    let respond = |request: tiny_http::Request, code: u16, body: String| {
        let header = Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..]).unwrap();
        let _ = request.respond(
            Response::from_string(body)
                .with_status_code(code)
                .with_header(header),
        );
    };
    if request.url() != "/mcp" {
        return respond(request, 404, String::new());
    }
    if *request.method() != Method::Post {
        return respond(request, 405, String::new());
    }
    let token = request
        .headers()
        .iter()
        .find(|h| h.field.equiv("Authorization"))
        .and_then(|h| h.value.as_str().strip_prefix("Bearer ").map(String::from))
        .unwrap_or_default();
    let mut body = String::new();
    if std::io::Read::read_to_string(request.as_reader(), &mut body).is_err() {
        return respond(request, 400, String::new());
    }
    let Ok(msg) = serde_json::from_str::<Value>(&body) else {
        return respond(request, 400, String::new());
    };
    let reply = |m: &Value| handler.handle(&token, m);
    let out = if let Some(batch) = msg.as_array() {
        let mut replies = vec![];
        for m in batch {
            match reply(m) {
                Ok(Some(r)) => replies.push(r),
                Ok(None) => {}
                Err(UnknownSession) => return respond(request, 401, String::new()),
            }
        }
        (!replies.is_empty()).then_some(Value::Array(replies))
    } else {
        match reply(&msg) {
            Ok(r) => r,
            Err(UnknownSession) => return respond(request, 401, String::new()),
        }
    };
    match out {
        Some(v) => respond(request, 200, v.to_string()),
        None => respond(request, 202, String::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clanky_agent::{Assurance, Role, Tool, ToolError, UserId};
    use std::io::Read;

    struct Echo(ToolSpec);

    impl Tool for Echo {
        fn spec(&self) -> &ToolSpec {
            &self.0
        }
        fn call(&self, ctx: &ToolContext, input: Value) -> Result<String, ToolError> {
            Ok(format!("{} {}", ctx.principal.display_name, input["say"]))
        }
    }

    fn echo(name: &str, effect: Effect) -> Echo {
        Echo(ToolSpec {
            name: name.into(),
            description: "echo".into(),
            input_schema: json!({"type": "object"}),
            effect,
        })
    }

    fn session(role: Role, answer: PermissionAnswer) -> McpSession {
        McpSession {
            principal: Principal {
                user: UserId::new("u"),
                role,
                assurance: Assurance::Verified,
                display_name: "Rick".into(),
            },
            project: None,
            conversation_id: "code-1".into(),
            thread: None,
            approver: Arc::new(move |_| answer),
        }
    }

    fn handler() -> McpHandler {
        let tools = Arc::new(ToolRegistry::new());
        tools
            .register("t", echo("memory_recall", Effect::Read))
            .unwrap();
        tools
            .register("t", echo("shop_buy", Effect::External))
            .unwrap();
        McpHandler::new(tools, Arc::new(Policy::new()))
    }

    fn call(h: &McpHandler, token: &str, method: &str, params: Value) -> Value {
        h.handle(
            token,
            &json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}),
        )
        .unwrap()
        .unwrap()
    }

    #[test]
    fn lists_only_permitted_tools_and_rejects_unknown_tokens() {
        let h = handler();
        let child = h.open(session(Role::Child, PermissionAnswer::Deny));
        let names: Vec<String> = call(&h, &child, "tools/list", json!({}))["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(names, ["memory_recall", "approve"]);
        assert!(h
            .handle("nope", &json!({"id": 1, "method": "ping"}))
            .is_err());
        assert_eq!(
            h.handle(&child, &json!({"method": "notifications/initialized"})),
            Ok(None)
        );
        h.close(&child);
        assert!(h
            .handle(&child, &json!({"id": 1, "method": "ping"}))
            .is_err());
    }

    #[test]
    fn calls_tools_with_policy_and_confirmation() {
        let h = handler();
        let yes = h.open(session(Role::Owner, PermissionAnswer::AllowOnce));
        let no = h.open(session(Role::Owner, PermissionAnswer::Deny));
        let r = call(
            &h,
            &yes,
            "tools/call",
            json!({"name": "memory_recall", "arguments": {"say": "hi"}}),
        );
        assert_eq!(r["result"]["content"][0]["text"], "Rick \"hi\"");
        // External needs confirmation for the owner.
        let r = call(
            &h,
            &yes,
            "tools/call",
            json!({"name": "shop_buy", "arguments": {}}),
        );
        assert_eq!(r["result"]["isError"], false);
        let r = call(
            &h,
            &no,
            "tools/call",
            json!({"name": "shop_buy", "arguments": {}}),
        );
        assert_eq!(r["result"]["isError"], true);
    }

    #[test]
    fn approve_answers_in_claude_code_format() {
        let h = handler();
        let yes = h.open(session(Role::Owner, PermissionAnswer::AllowOnce));
        let no = h.open(session(Role::Owner, PermissionAnswer::Deny));
        let args = json!({"name": "approve", "arguments": {"tool_name": "Bash", "input": {"command": "ls"}}});
        let text = |v: Value| -> Value {
            serde_json::from_str(v["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
        };
        let ok = text(call(&h, &yes, "tools/call", args.clone()));
        assert_eq!(ok["behavior"], "allow");
        assert_eq!(ok["updatedInput"]["command"], "ls");
        assert_eq!(text(call(&h, &no, "tools/call", args))["behavior"], "deny");
    }

    #[test]
    fn serves_over_http() {
        let server = McpServer::start(handler()).unwrap();
        let token = server
            .handler
            .open(session(Role::Owner, PermissionAnswer::AllowOnce));
        let post = |auth: &str, body: &str| ureq_post(server.url(), auth, body);
        let (code, body) = post(
            &format!("Bearer {token}"),
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
        );
        assert_eq!(code, 200);
        assert!(body.contains("\"serverInfo\""));
        assert_eq!(
            post(
                "Bearer wrong",
                r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#
            )
            .0,
            401
        );
        assert_eq!(
            post(
                &format!("Bearer {token}"),
                r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#
            )
            .0,
            202
        );
    }

    struct Answer(bool, Arc<Mutex<Vec<String>>>);

    impl Confirmer for Answer {
        fn confirm(&self, _: &Principal, tool: &ToolSpec, call: &ToolCall) -> bool {
            self.1
                .lock()
                .unwrap()
                .push(format!("{} {}", tool.description, call.name));
            self.0
        }
    }

    #[test]
    fn chat_bridge_asks_the_agents_confirmer() {
        let tools = Arc::new(ToolRegistry::new());
        tools
            .register("t", echo("shop_buy", Effect::External))
            .unwrap();
        let server =
            McpServer::start(McpHandler::new(tools.clone(), Arc::new(Policy::new()))).unwrap();
        let bridge = ChatBridge::new(&server, tools);
        let asked = Arc::new(Mutex::new(Vec::new()));
        let who = session(Role::Owner, PermissionAnswer::Deny).principal;
        let open = |yes: bool| {
            bridge
                .open(
                    &who,
                    "chat",
                    None,
                    None,
                    Arc::new(Answer(yes, asked.clone())),
                )
                .unwrap()
        };
        let yes = open(true);
        assert_eq!(yes.url, server.url());
        let buy = json!({"name": "shop_buy", "arguments": {"say": "milk"}});
        let r = call(&server.handler, &yes.token, "tools/call", buy.clone());
        assert_eq!(r["result"]["isError"], false);
        let no = open(false);
        let r = call(&server.handler, &no.token, "tools/call", buy);
        assert_eq!(r["result"]["isError"], true);
        assert_eq!(*asked.lock().unwrap(), ["echo shop_buy", "echo shop_buy"]);
        bridge.close(&yes.token);
        assert!(server
            .handler
            .handle(&yes.token, &json!({"id": 1, "method": "ping"}))
            .is_err());
    }

    /// Minimal HTTP POST over a TCP socket, to avoid a client dependency in tests.
    fn ureq_post(url: &str, auth: &str, body: &str) -> (u16, String) {
        use std::io::Write;
        let addr = url.trim_start_matches("http://").trim_end_matches("/mcp");
        let mut s = std::net::TcpStream::connect(addr).unwrap();
        write!(
            s,
            "POST /mcp HTTP/1.1\r\nHost: {addr}\r\nAuthorization: {auth}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        let code = out[9..12].parse().unwrap();
        let body = out.split("\r\n\r\n").nth(1).unwrap_or_default().to_string();
        (code, body)
    }
}

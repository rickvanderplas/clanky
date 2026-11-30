//! Runs the user's own Claude Code CLI (`claude -p`) as a model, with their own login.
//!
//! Claude Code runs its own agent loop, so it calls Clanky's tools itself, through Clanky's
//! MCP server (see [`crate::bridge`]): `terminal_run` becomes `mcp__clanky__terminal_run`.
//! The server applies the policy and asks the person first, as for any other provider;
//! Claude Code's own permission prompt goes to the same place. Where Claude Code has its
//! own read-only equivalent, it gets that too: `web_fetch` becomes `WebFetch` and
//! `web_search` becomes `WebSearch`, so switching a group off in Settings still counts.
//! Every other built-in tool stays off. The prompt carries the local time. The user's Claude Code settings, hooks and MCP servers are not
//! loaded, so Clanky's brain calls do not trigger them.

use super::{ModelProvider, ModelRequest, ModelResponse, ProviderError};
use crate::bridge::McpAccess;
use crate::message::Message;
use crate::module::background_command;
use crate::tool::ToolSpec;
use crate::usage::{LimitWindow, PlanLimits, Usage};
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::Stdio;

pub const ID: &str = "claude-cli";

/// Clanky's MCP server as Claude Code names it, and its permission prompt tool.
const MCP_SERVER: &str = "clanky";
const PERMISSION_TOOL: &str = "mcp__clanky__approve";

/// Clanky's tools that Claude Code has a read-only built-in for.
const BUILT_INS: &[(&str, &str)] = &[("web_fetch", "WebFetch"), ("web_search", "WebSearch")];

/// Claude Code's built-in tools for the tools this speaker may use.
pub fn built_in_tools(tools: &[ToolSpec]) -> Vec<&'static str> {
    BUILT_INS
        .iter()
        .filter(|(ours, _)| tools.iter().any(|t| t.name == *ours))
        .map(|(_, theirs)| *theirs)
        .collect()
}

#[derive(Debug, Clone)]
pub struct ClaudeCliConfig {
    /// Path or name of the executable.
    pub program: String,
    /// `--model`, e.g. "opus" or "sonnet". `None` uses the CLI default.
    pub model: Option<String>,
    /// `--effort`. `None` uses the CLI default.
    pub effort: Option<String>,
}

impl Default for ClaudeCliConfig {
    fn default() -> Self {
        Self {
            program: "claude".into(),
            model: None,
            effort: None,
        }
    }
}

pub struct ClaudeCliProvider {
    config: ClaudeCliConfig,
    /// The plan limits from the last run.
    limits: std::sync::Mutex<Option<PlanLimits>>,
}

impl ClaudeCliProvider {
    pub fn new(config: ClaudeCliConfig) -> Self {
        Self {
            config,
            limits: Default::default(),
        }
    }

    pub fn args(&self, system: &str, tools: &[ToolSpec], mcp: Option<&McpAccess>) -> Vec<String> {
        let built_ins = built_in_tools(tools).join(",");
        let mut args: Vec<String> = [
            "-p",
            "--output-format",
            "stream-json",
            "--verbose",
            "--include-partial-messages",
            "--tools",
            &built_ins,
        ]
        .map(String::from)
        .into();
        // Read-only built-ins run without a prompt. Clanky's own tools do too: the MCP
        // server checks the policy and asks the person itself.
        let mut allowed: Vec<String> = built_in_tools(tools)
            .iter()
            .map(|t| t.to_string())
            .collect();
        if let Some(mcp) = mcp {
            allowed.push(format!("mcp__{MCP_SERVER}"));
            let config = serde_json::json!({
                "mcpServers": {
                    MCP_SERVER: {
                        "type": "http",
                        "url": mcp.url,
                        "headers": { "Authorization": format!("Bearer {}", mcp.token) }
                    }
                }
            });
            args.extend([
                "--mcp-config".into(),
                config.to_string(),
                "--permission-prompt-tool".into(),
                PERMISSION_TOOL.into(),
            ]);
        }
        if !allowed.is_empty() {
            args.extend(["--allowedTools".into(), allowed.join(",")]);
        }
        args.extend(
            [
                "--no-session-persistence",
                "--strict-mcp-config",
                "--setting-sources",
                "",
            ]
            .map(String::from),
        );
        if !system.is_empty() {
            args.extend(["--system-prompt".into(), system.into()]);
        }
        if let Some(m) = &self.config.model {
            args.extend(["--model".into(), m.clone()]);
        }
        if let Some(e) = &self.config.effort {
            args.extend(["--effort".into(), e.clone()]);
        }
        args
    }
}

/// Renders the conversation as one prompt: earlier turns as a transcript, then the
/// latest user message, preceded by the local time when given.
pub fn prompt(messages: &[Message], now: Option<&str>) -> String {
    let last_user = messages
        .iter()
        .rposition(|m| matches!(m, Message::User { .. }));
    let mut out = String::new();
    let mut transcript = String::new();
    for (i, m) in messages.iter().enumerate() {
        let (who, text) = match m {
            Message::User { text, .. } => ("User", text),
            Message::Assistant { text, .. } => ("Clanky", text),
            Message::ToolResult { .. } => continue,
        };
        if Some(i) == last_user || text.is_empty() {
            continue;
        }
        transcript.push_str(&format!("[{who}]\n{text}\n\n"));
    }
    if !transcript.is_empty() {
        out.push_str("<conversation_so_far>\n");
        out.push_str(&transcript);
        out.push_str("</conversation_so_far>\n\n");
    }
    if let Some(Message::User { text, context }) = last_user.map(|i| &messages[i]) {
        if let Some(c) = context {
            out.push_str(c);
            out.push_str("\n\n");
        }
        if let Some(now) = now {
            out.push_str(&format!("Local time: {now}\n\n"));
        }
        out.push_str(text);
    }
    out
}

/// Reads Claude Code's `stream-json` output.
pub fn read_stream(
    reader: impl BufRead,
    on_text: &mut dyn FnMut(&str),
) -> Result<ModelResponse, ProviderError> {
    read_stream_with(reader, on_text, &mut |_| {})
}

/// Like [`read_stream`], and passes on the plan limits Claude Code reports.
pub fn read_stream_with(
    reader: impl BufRead,
    on_text: &mut dyn FnMut(&str),
    on_limits: &mut dyn FnMut(PlanLimits),
) -> Result<ModelResponse, ProviderError> {
    let mut streamed = String::new();
    // A new message after a tool call starts a new paragraph.
    let mut new_message = false;
    for line in reader.lines() {
        let line = line.map_err(|e| ProviderError(format!("claude output interrupted: {e}")))?;
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        match v["type"].as_str() {
            Some("stream_event") => {
                let ev = &v["event"];
                // Only top-level text; nested agents carry a parent tool use id.
                if !v["parent_tool_use_id"].is_null() {
                    continue;
                }
                if ev["type"] == "message_start" {
                    new_message = !streamed.is_empty();
                } else if ev["type"] == "content_block_delta" && ev["delta"]["type"] == "text_delta"
                {
                    let t = ev["delta"]["text"].as_str().unwrap_or_default();
                    if t.is_empty() {
                        continue;
                    }
                    if std::mem::take(&mut new_message) {
                        streamed.push_str("\n\n");
                        on_text("\n\n");
                    }
                    streamed.push_str(t);
                    on_text(t);
                }
            }
            Some("rate_limit_event") => {
                if let Some(limits) = limits(&v["rate_limit_info"]) {
                    on_limits(limits);
                }
            }
            Some("result") => {
                let text = v["result"].as_str().unwrap_or_default().to_string();
                if v["is_error"].as_bool().unwrap_or(false) {
                    return Err(ProviderError(format!("Claude Code: {text}")));
                }
                // The result holds only the last message; what was streamed holds all.
                return Ok(ModelResponse {
                    text: if streamed.is_empty() { text } else { streamed },
                    usage: Some(usage(&v)),
                    ..ModelResponse::default()
                });
            }
            _ => {}
        }
    }
    Err(ProviderError("Claude Code ended without a result".into()))
}

/// Tokens and API-equivalent cost from the `result` line.
fn usage(result: &Value) -> Usage {
    let u = &result["usage"];
    let n = |k: &str| u[k].as_u64().unwrap_or(0);
    Usage {
        model: result["modelUsage"]
            .as_object()
            .and_then(|m| m.keys().next().cloned()),
        input_tokens: n("input_tokens"),
        output_tokens: n("output_tokens"),
        cache_read_tokens: n("cache_read_input_tokens"),
        cache_write_tokens: n("cache_creation_input_tokens"),
        cost_usd: result["total_cost_usd"].as_f64(),
    }
}

/// The 5-hour and weekly windows from a `rate_limit_event`.
fn limits(info: &Value) -> Option<PlanLimits> {
    let window = |kind: &str, w: &Value| LimitWindow {
        kind: kind.to_string(),
        utilization: w["utilization"].as_f64(),
        resets_at: w["resetsAt"].as_u64(),
        status: w["status"].as_str().unwrap_or("allowed").to_string(),
    };
    let windows: Vec<LimitWindow> = match info["unifiedWindows"].as_object() {
        Some(all) => all.iter().map(|(k, w)| window(k, w)).collect(),
        None => vec![window(info["rateLimitType"].as_str()?, info)],
    };
    Some(PlanLimits {
        provider: ID.into(),
        windows,
        updated: crate::usage::now(),
    })
}

impl ModelProvider for ClaudeCliProvider {
    fn id(&self) -> &str {
        ID
    }

    fn plan_limits(&self) -> Option<PlanLimits> {
        self.limits.lock().unwrap().clone()
    }

    fn runs_own_loop(&self) -> bool {
        true
    }

    fn complete(
        &self,
        req: &ModelRequest,
        on_text: &mut dyn FnMut(&str),
    ) -> Result<ModelResponse, ProviderError> {
        let mut child = background_command(&self.config.program)
            .args(self.args(&req.system, &req.tools, req.mcp.as_ref()))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| {
                ProviderError(format!(
                    "cannot start Claude Code (\"{}\"): {e}. Is it installed and signed in?",
                    self.config.program
                ))
            })?;
        let now =
            (req.tools.iter().any(|t| t.name == "clock_now") || req.mcp.is_some()).then(|| {
                chrono::Local::now()
                    .format("%A %-d %B %Y, %H:%M (%:z)")
                    .to_string()
            });
        let input = prompt(&req.messages, now.as_deref());
        // Write on a thread so a large prompt cannot deadlock against unread output.
        let mut stdin = child.stdin.take().expect("piped stdin");
        let writer = std::thread::spawn(move || stdin.write_all(input.as_bytes()));
        let stdout = child.stdout.take().expect("piped stdout");
        let result = read_stream_with(BufReader::new(stdout), on_text, &mut |l| {
            *self.limits.lock().unwrap() = Some(l);
        });
        let _ = writer.join();
        let mut stderr = String::new();
        if let Some(mut e) = child.stderr.take() {
            let _ = e.read_to_string(&mut stderr);
        }
        let status = child.wait();
        match result {
            Err(e) if !stderr.trim().is_empty() => Err(ProviderError(format!(
                "{}: {}",
                e.0,
                stderr.trim().chars().take(300).collect::<String>()
            ))),
            Ok(_) if status.as_ref().is_ok_and(|s| !s.success()) => Err(ProviderError(format!(
                "Claude Code exited with {}",
                status.unwrap()
            ))),
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_history_as_a_transcript() {
        let messages = vec![
            Message::user("Hi"),
            Message::Assistant {
                text: "Hello!".into(),
                tool_calls: vec![],
                raw: None,
            },
            Message::User {
                text: "What milk?".into(),
                context: Some("Saved memories: oat milk".into()),
            },
        ];
        let p = prompt(&messages, None);
        assert!(p.starts_with("<conversation_so_far>\n[User]\nHi\n\n[Clanky]\nHello!"));
        assert!(p.ends_with("Saved memories: oat milk\n\nWhat milk?"));
        assert_eq!(prompt(&[Message::user("Solo")], None), "Solo");
        assert_eq!(
            prompt(
                &[Message::user("Weather?")],
                Some("Monday 30 November 2026, 20:48")
            ),
            "Local time: Monday 30 November 2026, 20:48\n\nWeather?"
        );
    }

    fn spec(name: &str) -> ToolSpec {
        ToolSpec {
            name: name.into(),
            description: String::new(),
            input_schema: serde_json::json!({"type": "object"}),
            effect: crate::tool::Effect::Read,
        }
    }

    fn flag<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
        let i = args.iter().position(|a| a == name)?;
        args.get(i + 1).map(String::as_str)
    }

    #[test]
    fn web_tools_become_claude_code_built_ins() {
        let p = ClaudeCliProvider::new(ClaudeCliConfig::default());
        let all = [spec("web_fetch"), spec("web_search"), spec("shell_run")];
        let args = p.args("sys", &all, None);
        assert_eq!(flag(&args, "--tools"), Some("WebFetch,WebSearch"));
        assert_eq!(flag(&args, "--allowedTools"), Some("WebFetch,WebSearch"));
        assert_eq!(flag(&args, "--setting-sources"), Some(""));

        // Web search switched off in Settings: only reading pages remains.
        let args = p.args("sys", &[spec("web_fetch")], None);
        assert_eq!(flag(&args, "--tools"), Some("WebFetch"));

        // No web tools: every built-in stays off and nothing is pre-approved.
        let args = p.args("sys", &[spec("memory_recall")], None);
        assert_eq!(flag(&args, "--tools"), Some(""));
        assert!(!args.iter().any(|a| a == "--allowedTools"));
        assert!(!args.iter().any(|a| a == "--mcp-config"));
    }

    #[test]
    fn clankys_tools_come_over_mcp() {
        let p = ClaudeCliProvider::new(ClaudeCliConfig::default());
        let mcp = McpAccess {
            url: "http://127.0.0.1:4000/mcp".into(),
            token: "t0k".into(),
        };
        let args = p.args(
            "sys",
            &[spec("web_fetch"), spec("terminal_run")],
            Some(&mcp),
        );
        assert_eq!(flag(&args, "--allowedTools"), Some("WebFetch,mcp__clanky"));
        assert_eq!(
            flag(&args, "--permission-prompt-tool"),
            Some("mcp__clanky__approve")
        );
        assert!(args.iter().any(|a| a == "--strict-mcp-config"));
        let cfg: Value = serde_json::from_str(flag(&args, "--mcp-config").unwrap()).unwrap();
        assert_eq!(
            cfg["mcpServers"]["clanky"]["url"],
            "http://127.0.0.1:4000/mcp"
        );
        assert_eq!(
            cfg["mcpServers"]["clanky"]["headers"]["Authorization"],
            "Bearer t0k"
        );
        assert!(p.runs_own_loop());
    }

    #[test]
    fn text_around_a_tool_call_becomes_paragraphs() {
        let delta = |t: &str| {
            format!("{{\"type\":\"stream_event\",\"parent_tool_use_id\":null,\"event\":{{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{{\"type\":\"text_delta\",\"text\":\"{t}\"}}}}}}\n")
        };
        let start = "{\"type\":\"stream_event\",\"parent_tool_use_id\":null,\"event\":{\"type\":\"message_start\"}}\n";
        let out = [
            start.to_string(),
            delta("Let me look."),
            start.to_string(),
            delta("Rain tomorrow."),
            "{\"type\":\"result\",\"is_error\":false,\"result\":\"Rain tomorrow.\"}\n".into(),
        ]
        .concat();
        let mut streamed = String::new();
        let resp = read_stream(out.as_bytes(), &mut |t| streamed.push_str(t)).unwrap();
        assert_eq!(streamed, "Let me look.\n\nRain tomorrow.");
        assert_eq!(resp.text, streamed);
    }

    #[test]
    fn reads_stream_json() {
        let out = concat!(
            "{\"type\":\"system\",\"subtype\":\"init\"}\n",
            "{\"type\":\"stream_event\",\"parent_tool_use_id\":null,\"event\":{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hi \"}}}\n",
            "{\"type\":\"stream_event\",\"parent_tool_use_id\":null,\"event\":{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Rick\"}}}\n",
            "{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"Hi Rick\"}\n",
        );
        let mut streamed = String::new();
        let resp = read_stream(out.as_bytes(), &mut |t| streamed.push_str(t)).unwrap();
        assert_eq!(
            (streamed.as_str(), resp.text.as_str()),
            ("Hi Rick", "Hi Rick")
        );

        let with_usage = concat!(
            "{\"type\":\"rate_limit_event\",\"rate_limit_info\":{\"status\":\"allowed\",\"rateLimitType\":\"five_hour\",\"unifiedWindows\":{\"five_hour\":{\"utilization\":0.21,\"resetsAt\":1796004000,\"status\":\"allowed\"},\"seven_day\":{\"utilization\":0.89,\"resetsAt\":1796007600,\"status\":\"allowed_warning\"}}}}\n",
            "{\"type\":\"result\",\"is_error\":false,\"result\":\"Hi\",\"total_cost_usd\":0.17,\"usage\":{\"input_tokens\":2,\"output_tokens\":52,\"cache_read_input_tokens\":27268,\"cache_creation_input_tokens\":10129},\"modelUsage\":{\"claude-opus-5-5\":{}}}\n",
        );
        let mut limits = None;
        let resp = read_stream_with(with_usage.as_bytes(), &mut |_| {}, &mut |l| {
            limits = Some(l)
        })
        .unwrap();
        let u = resp.usage.unwrap();
        assert_eq!(
            (u.input_tokens, u.output_tokens, u.cache_read_tokens),
            (2, 52, 27268)
        );
        assert_eq!(u.cost_usd, Some(0.17));
        assert_eq!(u.model.as_deref(), Some("claude-opus-5-5"));
        let limits = limits.unwrap();
        let week = limits
            .windows
            .iter()
            .find(|w| w.kind == "seven_day")
            .unwrap();
        assert_eq!(
            (week.utilization, week.resets_at),
            (Some(0.89), Some(1796007600))
        );
        assert_eq!(week.status, "allowed_warning");

        let err = "{\"type\":\"result\",\"is_error\":true,\"result\":\"Not logged in\"}\n";
        assert!(read_stream(err.as_bytes(), &mut |_| {}).is_err());
        assert!(read_stream("".as_bytes(), &mut |_| {}).is_err());
    }

    /// Runs the real CLI: `cargo test -p clanky-agent -- --ignored claude_cli_live`.
    #[test]
    #[ignore]
    fn claude_cli_live() {
        let p = ClaudeCliProvider::new(ClaudeCliConfig::default());
        let req = ModelRequest {
            system: "You are Clanky. Answer in at most five words.".into(),
            messages: vec![Message::user("Say hello.")],
            tools: vec![],
            max_tokens: 100,
            mcp: None,
        };
        let mut streamed = String::new();
        let resp = p.complete(&req, &mut |t| streamed.push_str(t)).unwrap();
        assert!(!resp.text.is_empty());
        assert_eq!(streamed, resp.text);
    }

    #[test]
    fn missing_program_is_a_clear_error() {
        let p = ClaudeCliProvider::new(ClaudeCliConfig {
            program: "clanky-test-no-such-program".into(),
            ..ClaudeCliConfig::default()
        });
        let req = ModelRequest {
            system: String::new(),
            messages: vec![Message::user("hi")],
            tools: vec![],
            max_tokens: 10,
            mcp: None,
        };
        assert!(p
            .complete(&req, &mut |_| {})
            .unwrap_err()
            .0
            .contains("cannot start Claude Code"));
    }
}

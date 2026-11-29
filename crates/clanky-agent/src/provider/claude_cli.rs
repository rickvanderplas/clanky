//! Runs the user's own Claude Code CLI (`claude -p`) as a model, with their own login.
//!
//! Claude Code runs its own agent loop, so this provider is text-only for now: built-in
//! tools are switched off and Clanky's tools are not offered. They will reach it through
//! Clanky's MCP server (ADR 0002). The user's Claude Code settings, hooks and MCP servers
//! are not loaded, so Clanky's brain calls do not trigger them.

use super::{ModelProvider, ModelRequest, ModelResponse, ProviderError};
use crate::message::Message;
use crate::module::background_command;
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::Stdio;

pub const ID: &str = "claude-cli";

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
}

impl ClaudeCliProvider {
    pub fn new(config: ClaudeCliConfig) -> Self {
        Self { config }
    }

    pub fn args(&self, system: &str) -> Vec<String> {
        let mut args: Vec<String> = [
            "-p",
            "--output-format",
            "stream-json",
            "--verbose",
            "--include-partial-messages",
            "--tools",
            "",
            "--no-session-persistence",
            "--strict-mcp-config",
            "--setting-sources",
            "",
        ]
        .map(String::from)
        .into();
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
/// latest user message.
pub fn prompt(messages: &[Message]) -> String {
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
        out.push_str(text);
    }
    out
}

/// Reads Claude Code's `stream-json` output.
pub fn read_stream(
    reader: impl BufRead,
    on_text: &mut dyn FnMut(&str),
) -> Result<ModelResponse, ProviderError> {
    let mut streamed = String::new();
    for line in reader.lines() {
        let line = line.map_err(|e| ProviderError(format!("claude output interrupted: {e}")))?;
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        match v["type"].as_str() {
            Some("stream_event") => {
                let ev = &v["event"];
                // Only top-level text; nested agents carry a parent tool use id.
                if v["parent_tool_use_id"].is_null()
                    && ev["type"] == "content_block_delta"
                    && ev["delta"]["type"] == "text_delta"
                {
                    let t = ev["delta"]["text"].as_str().unwrap_or_default();
                    streamed.push_str(t);
                    on_text(t);
                }
            }
            Some("result") => {
                let text = v["result"].as_str().unwrap_or_default().to_string();
                if v["is_error"].as_bool().unwrap_or(false) {
                    return Err(ProviderError(format!("Claude Code: {text}")));
                }
                return Ok(ModelResponse {
                    text: if text.is_empty() { streamed } else { text },
                    ..ModelResponse::default()
                });
            }
            _ => {}
        }
    }
    Err(ProviderError("Claude Code ended without a result".into()))
}

impl ModelProvider for ClaudeCliProvider {
    fn id(&self) -> &str {
        ID
    }

    fn supports_tools(&self) -> bool {
        false
    }

    fn complete(
        &self,
        req: &ModelRequest,
        on_text: &mut dyn FnMut(&str),
    ) -> Result<ModelResponse, ProviderError> {
        let mut child = background_command(&self.config.program)
            .args(self.args(&req.system))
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
        let input = prompt(&req.messages);
        // Write on a thread so a large prompt cannot deadlock against unread output.
        let mut stdin = child.stdin.take().expect("piped stdin");
        let writer = std::thread::spawn(move || stdin.write_all(input.as_bytes()));
        let stdout = child.stdout.take().expect("piped stdout");
        let result = read_stream(BufReader::new(stdout), on_text);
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
        let p = prompt(&messages);
        assert!(p.starts_with("<conversation_so_far>\n[User]\nHi\n\n[Clanky]\nHello!"));
        assert!(p.ends_with("Saved memories: oat milk\n\nWhat milk?"));
        assert_eq!(prompt(&[Message::user("Solo")]), "Solo");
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
        };
        assert!(p
            .complete(&req, &mut |_| {})
            .unwrap_err()
            .0
            .contains("cannot start Claude Code"));
    }
}

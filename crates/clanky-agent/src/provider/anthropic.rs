//! Claude API (Messages API) over HTTP with streaming.
//!
//! Assistant turns are replayed with their original content blocks (including thinking
//! blocks and their signatures), so the model keeps its reasoning across tool calls.

use super::sse::for_each_event;
use super::{ModelProvider, ModelRequest, ModelResponse, ProviderError};
use crate::message::{Message, RawBlocks, ToolCall};
use crate::usage::{api_cost, Usage};
use serde_json::{json, Map, Value};
use std::io::{BufRead, BufReader};
use std::time::Duration;

pub const ID: &str = "anthropic";
pub const DEFAULT_MODEL: &str = "claude-opus-5-5";
const API_VERSION: &str = "2023-06-01";
const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";

#[derive(Debug, Clone)]
pub struct AnthropicConfig {
    pub api_key: String,
    pub model: String,
    pub base_url: String,
    /// `output_config.effort`: low, medium, high, xhigh or max. `None` uses the model default.
    pub effort: Option<String>,
    /// Let the API retry a declined request on a fallback model (`fallbacks: "default"`).
    pub fallbacks: bool,
}

impl AnthropicConfig {
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            model: DEFAULT_MODEL.into(),
            base_url: "https://api.anthropic.com".into(),
            effort: Some("medium".into()),
            fallbacks: true,
        }
    }
}

pub struct AnthropicProvider {
    config: AnthropicConfig,
    http: ureq::Agent,
}

impl AnthropicProvider {
    pub fn new(config: AnthropicConfig) -> Self {
        Self {
            config,
            http: ureq::AgentBuilder::new()
                .timeout_connect(Duration::from_secs(15))
                .timeout_read(Duration::from_secs(300))
                .build(),
        }
    }

    pub fn body(&self, req: &ModelRequest, replay_raw: bool) -> Value {
        let mut body = json!({
            "model": self.config.model,
            "max_tokens": req.max_tokens,
            "stream": true,
            "messages": messages(&req.messages, replay_raw),
        });
        let obj = body.as_object_mut().unwrap();
        if !req.system.is_empty() {
            obj.insert("system".into(), json!(req.system));
        }
        if !req.tools.is_empty() {
            let tools: Vec<Value> = req
                .tools
                .iter()
                .map(|t| {
                    json!({
                        "name": t.name,
                        "description": t.description,
                        "input_schema": t.input_schema,
                    })
                })
                .collect();
            obj.insert("tools".into(), Value::Array(tools));
        }
        if let Some(effort) = &self.config.effort {
            obj.insert("output_config".into(), json!({ "effort": effort }));
        }
        if self.config.fallbacks {
            obj.insert("fallbacks".into(), json!("default"));
        }
        body
    }

    fn send(
        &self,
        req: &ModelRequest,
        replay_raw: bool,
        on_text: &mut dyn FnMut(&str),
    ) -> Result<ModelResponse, ProviderError> {
        let url = format!("{}/v1/messages", self.config.base_url.trim_end_matches('/'));
        let mut call = self
            .http
            .post(&url)
            .set("x-api-key", &self.config.api_key)
            .set("anthropic-version", API_VERSION)
            .set("content-type", "application/json");
        if self.config.fallbacks {
            call = call.set("anthropic-beta", FALLBACK_BETA);
        }
        match call.send_string(&self.body(req, replay_raw).to_string()) {
            Ok(resp) => read_stream(BufReader::new(resp.into_reader()), on_text),
            Err(ureq::Error::Status(code, resp)) => {
                let body = resp.into_string().unwrap_or_default();
                Err(ProviderError(format!(
                    "Claude API {code}: {}",
                    error_message(&body)
                )))
            }
            Err(e) => Err(ProviderError(format!("cannot reach the Claude API: {e}"))),
        }
    }
}

impl ModelProvider for AnthropicProvider {
    fn id(&self) -> &str {
        ID
    }

    fn complete(
        &self,
        req: &ModelRequest,
        on_text: &mut dyn FnMut(&str),
    ) -> Result<ModelResponse, ProviderError> {
        match self.send(req, true, on_text) {
            // Replayed reasoning no longer matches the conversation: answer without it.
            Err(e) if e.0.contains("signature") && has_raw(&req.messages) => {
                self.send(req, false, on_text)
            }
            other => other,
        }
    }
}

fn has_raw(messages: &[Message]) -> bool {
    messages
        .iter()
        .any(|m| matches!(m, Message::Assistant { raw: Some(_), .. }))
}

fn error_message(body: &str) -> String {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v["error"]["message"].as_str().map(str::to_string))
        .unwrap_or_else(|| body.chars().take(300).collect())
}

/// Converts neutral messages to Messages API turns, merging consecutive turns of one role.
pub fn messages(history: &[Message], replay_raw: bool) -> Vec<Value> {
    let mut out: Vec<(&str, Vec<Value>)> = Vec::new();
    for m in history {
        let (role, blocks) = match m {
            Message::User { text, context } => {
                let mut blocks = Vec::new();
                if let Some(c) = context {
                    blocks.push(json!({"type": "text", "text": c}));
                }
                blocks.push(json!({"type": "text", "text": text}));
                ("user", blocks)
            }
            Message::Assistant {
                text,
                tool_calls,
                raw,
            } => {
                let replay = raw
                    .as_ref()
                    .filter(|r| replay_raw && r.provider == ID)
                    .and_then(|r| r.blocks.as_array());
                let blocks = match replay {
                    Some(blocks) => blocks.clone(),
                    None => {
                        let mut blocks = Vec::new();
                        if !text.is_empty() {
                            blocks.push(json!({"type": "text", "text": text}));
                        }
                        blocks.extend(tool_calls.iter().map(|c| {
                            json!({"type": "tool_use", "id": c.id, "name": c.name, "input": c.input})
                        }));
                        blocks
                    }
                };
                ("assistant", blocks)
            }
            Message::ToolResult {
                call_id,
                content,
                is_error,
            } => (
                "user",
                vec![json!({
                    "type": "tool_result",
                    "tool_use_id": call_id,
                    "content": content,
                    "is_error": is_error,
                })],
            ),
        };
        if blocks.is_empty() {
            continue;
        }
        match out.last_mut() {
            Some((r, existing)) if *r == role => existing.extend(blocks),
            _ => out.push((role, blocks)),
        }
    }
    out.into_iter()
        .map(|(role, content)| json!({"role": role, "content": content}))
        .collect()
}

/// Reads a streamed Messages API response.
pub fn read_stream(
    reader: impl BufRead,
    on_text: &mut dyn FnMut(&str),
) -> Result<ModelResponse, ProviderError> {
    let mut blocks: Vec<Value> = Vec::new();
    let mut partial_json: Vec<String> = Vec::new();
    let mut stop_reason: Option<String> = None;
    let mut usage = Usage::default();

    for_each_event(reader, |ev| {
        let data: Value = match serde_json::from_str(&ev.data) {
            Ok(v) => v,
            Err(_) => return Ok(true),
        };
        let index = data["index"].as_u64().unwrap_or(0) as usize;
        match data["type"].as_str().unwrap_or_default() {
            "content_block_start" => {
                while blocks.len() <= index {
                    blocks.push(Value::Null);
                    partial_json.push(String::new());
                }
                blocks[index] = data["content_block"].clone();
            }
            "content_block_delta" => {
                let Some(block) = blocks.get_mut(index) else {
                    return Ok(true);
                };
                let delta = &data["delta"];
                match delta["type"].as_str().unwrap_or_default() {
                    "text_delta" => {
                        let t = delta["text"].as_str().unwrap_or_default();
                        append(block, "text", t);
                        on_text(t);
                    }
                    "thinking_delta" => append(
                        block,
                        "thinking",
                        delta["thinking"].as_str().unwrap_or_default(),
                    ),
                    "signature_delta" => append(
                        block,
                        "signature",
                        delta["signature"].as_str().unwrap_or_default(),
                    ),
                    "input_json_delta" => partial_json[index]
                        .push_str(delta["partial_json"].as_str().unwrap_or_default()),
                    _ => {}
                }
            }
            "content_block_stop" => {
                if let (Some(block), Some(json)) = (blocks.get_mut(index), partial_json.get(index))
                {
                    if block["type"] == "tool_use" && !json.is_empty() {
                        block["input"] = serde_json::from_str(json).map_err(|_| {
                            ProviderError("the model sent an incomplete tool call".into())
                        })?;
                    }
                }
            }
            "message_start" => {
                let m = &data["message"];
                usage.model = m["model"].as_str().map(str::to_string);
                add_usage(&mut usage, &m["usage"]);
            }
            "message_delta" => {
                if let Some(r) = data["delta"]["stop_reason"].as_str() {
                    stop_reason = Some(r.to_string());
                }
                add_usage(&mut usage, &data["usage"]);
            }
            "message_stop" => return Ok(false),
            "error" => {
                return Err(ProviderError(format!(
                    "Claude API: {}",
                    data["error"]["message"].as_str().unwrap_or("stream error")
                )))
            }
            _ => {}
        }
        Ok(true)
    })?;

    blocks.retain(|b| !b.is_null());
    let mut text = String::new();
    let mut tool_calls = Vec::new();
    for b in &blocks {
        match b["type"].as_str() {
            Some("text") => text.push_str(b["text"].as_str().unwrap_or_default()),
            Some("tool_use") => tool_calls.push(ToolCall {
                id: b["id"].as_str().unwrap_or_default().to_string(),
                name: b["name"].as_str().unwrap_or_default().to_string(),
                input: if b["input"].is_object() {
                    b["input"].clone()
                } else {
                    Value::Object(Map::new())
                },
            }),
            _ => {}
        }
    }
    match stop_reason.as_deref() {
        Some("refusal") => {
            tool_calls.clear();
            if text.is_empty() {
                text = "I can't help with that one.".into();
            }
        }
        Some("max_tokens") if !tool_calls.is_empty() => {
            return Err(ProviderError("the reply was cut off mid tool call".into()))
        }
        _ => {}
    }
    usage.cost_usd = api_cost(&usage);
    Ok(ModelResponse {
        text,
        tool_calls,
        raw: Some(RawBlocks {
            provider: ID.into(),
            blocks: Value::Array(blocks),
        }),
        usage: Some(usage),
    })
}

/// Usage counts arrive in `message_start` and again, cumulatively, in `message_delta`.
fn add_usage(usage: &mut Usage, u: &Value) {
    let set = |field: &mut u64, key: &str| {
        if let Some(n) = u[key].as_u64() {
            *field = (*field).max(n);
        }
    };
    set(&mut usage.input_tokens, "input_tokens");
    set(&mut usage.output_tokens, "output_tokens");
    set(&mut usage.cache_read_tokens, "cache_read_input_tokens");
    set(&mut usage.cache_write_tokens, "cache_creation_input_tokens");
}

fn append(block: &mut Value, field: &str, s: &str) {
    let current = block[field].as_str().unwrap_or_default().to_string();
    block[field] = Value::String(current + s);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tool::{Effect, ToolSpec};

    const STREAM: &str = r#"event: message_start
data: {"type":"message_start","message":{"id":"m1","model":"claude-opus-5-5","usage":{"input_tokens":1000000,"cache_read_input_tokens":0,"output_tokens":1}}}

event: content_block_start
data: {"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":""}}

event: content_block_delta
data: {"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"Need the weather."}}

event: content_block_delta
data: {"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"sig"}}

event: content_block_stop
data: {"type":"content_block_stop","index":0}

event: content_block_start
data: {"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}

event: content_block_delta
data: {"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Let me "}}

event: content_block_delta
data: {"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"check."}}

event: content_block_stop
data: {"type":"content_block_stop","index":1}

event: content_block_start
data: {"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"tu1","name":"weather_today","input":{}}}

event: content_block_delta
data: {"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{\"city\":"}}

event: content_block_delta
data: {"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"\"Utrecht\"}"}}

event: content_block_stop
data: {"type":"content_block_stop","index":2}

event: message_delta
data: {"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":100000}}

event: message_stop
data: {"type":"message_stop"}

"#;

    #[test]
    fn reads_text_thinking_and_tool_calls() {
        let mut streamed = String::new();
        let resp = read_stream(STREAM.as_bytes(), &mut |t| streamed.push_str(t)).unwrap();
        assert_eq!(streamed, "Let me check.");
        assert_eq!(resp.text, "Let me check.");
        assert_eq!(resp.tool_calls[0].name, "weather_today");
        assert_eq!(resp.tool_calls[0].input, json!({"city": "Utrecht"}));
        let raw = resp.raw.unwrap();
        assert_eq!(raw.blocks[0]["thinking"], "Need the weather.");
        assert_eq!(raw.blocks[0]["signature"], "sig");
        assert_eq!(raw.blocks[2]["input"], json!({"city": "Utrecht"}));
        let usage = resp.usage.unwrap();
        assert_eq!(
            (usage.input_tokens, usage.output_tokens),
            (1_000_000, 100_000)
        );
        assert!((usage.cost_usd.unwrap() - 6.0).abs() < 1e-9);
    }

    #[test]
    fn stream_errors_and_refusals() {
        let err =
            "event: error\ndata: {\"type\":\"error\",\"error\":{\"message\":\"Overloaded\"}}\n\n";
        assert_eq!(
            read_stream(err.as_bytes(), &mut |_| {}).unwrap_err(),
            ProviderError("Claude API: Overloaded".into())
        );
        let refusal =
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"refusal\"}}\n\n";
        let resp = read_stream(refusal.as_bytes(), &mut |_| {}).unwrap();
        assert!(!resp.text.is_empty());
    }

    #[test]
    fn builds_requests_and_replays_raw_blocks() {
        let resp = read_stream(STREAM.as_bytes(), &mut |_| {}).unwrap();
        let history = vec![
            Message::User {
                text: "Weather?".into(),
                context: Some("Saved memories: lives in Utrecht".into()),
            },
            Message::Assistant {
                text: resp.text.clone(),
                tool_calls: resp.tool_calls.clone(),
                raw: resp.raw.clone(),
            },
            Message::ToolResult {
                call_id: "tu1".into(),
                content: "Sunny".into(),
                is_error: false,
            },
        ];
        let provider = AnthropicProvider::new(AnthropicConfig::new("key"));
        let req = ModelRequest {
            system: "You are Clanky.".into(),
            messages: history,
            tools: vec![ToolSpec {
                name: "weather_today".into(),
                description: "Weather".into(),
                input_schema: json!({"type": "object"}),
                effect: Effect::Read,
            }],
            max_tokens: 1000,
            mcp: None,
        };
        let body = provider.body(&req, true);
        assert_eq!(body["model"], DEFAULT_MODEL);
        assert_eq!(body["system"], "You are Clanky.");
        assert_eq!(body["fallbacks"], "default");
        assert_eq!(body["tools"][0]["name"], "weather_today");
        let msgs = body["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), 3);
        assert_eq!(msgs[0]["content"].as_array().unwrap().len(), 2);
        assert_eq!(msgs[1]["content"][0]["type"], "thinking");
        assert_eq!(msgs[2]["content"][0]["tool_use_id"], "tu1");

        // Without replay only text and tool calls remain.
        let plain = provider.body(&req, false);
        let blocks = plain["messages"][1]["content"].as_array().unwrap();
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0]["type"], "text");
        assert_eq!(blocks[1]["type"], "tool_use");
    }
}

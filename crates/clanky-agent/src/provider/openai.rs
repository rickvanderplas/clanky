//! OpenAI-compatible chat completions with streaming. Covers local runtimes such as
//! Ollama, LM Studio and llama.cpp server, and hosted services that speak this protocol.

use super::sse::for_each_event;
use super::{ModelProvider, ModelRequest, ModelResponse, ProviderError};
use crate::message::{Message, ToolCall};
use crate::usage::Usage;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader};
use std::time::Duration;

pub const ID: &str = "openai-compatible";
/// Ollama's OpenAI-compatible endpoint.
pub const DEFAULT_BASE_URL: &str = "http://localhost:11434/v1";

#[derive(Debug, Clone)]
pub struct OpenAiConfig {
    /// Base URL including the version path, e.g. `http://localhost:11434/v1`.
    pub base_url: String,
    pub model: String,
    /// Sent as a bearer token when set; local runtimes usually need none.
    pub api_key: Option<String>,
}

pub struct OpenAiCompatibleProvider {
    config: OpenAiConfig,
    http: ureq::Agent,
}

impl OpenAiCompatibleProvider {
    pub fn new(config: OpenAiConfig) -> Self {
        Self {
            config,
            http: ureq::AgentBuilder::new()
                .timeout_connect(Duration::from_secs(10))
                .timeout_read(Duration::from_secs(600))
                .build(),
        }
    }

    pub fn body(&self, req: &ModelRequest) -> Value {
        let mut messages = Vec::new();
        if !req.system.is_empty() {
            messages.push(json!({"role": "system", "content": req.system}));
        }
        messages.extend(req.messages.iter().map(message));
        let mut body = json!({
            "model": self.config.model,
            "messages": messages,
            "max_tokens": req.max_tokens,
            "stream": true,
            "stream_options": {"include_usage": true},
        });
        if !req.tools.is_empty() {
            body["tools"] = req
                .tools
                .iter()
                .map(|t| {
                    json!({
                        "type": "function",
                        "function": {
                            "name": t.name,
                            "description": t.description,
                            "parameters": t.input_schema,
                        }
                    })
                })
                .collect();
        }
        body
    }
}

fn message(m: &Message) -> Value {
    match m {
        Message::User { text, context } => {
            let content = match context {
                Some(c) => format!("{c}\n\n{text}"),
                None => text.clone(),
            };
            json!({"role": "user", "content": content})
        }
        Message::Assistant {
            text, tool_calls, ..
        } => {
            let mut m = json!({"role": "assistant", "content": text});
            if !tool_calls.is_empty() {
                m["tool_calls"] = tool_calls
                    .iter()
                    .map(|c| {
                        json!({
                            "id": c.id,
                            "type": "function",
                            "function": {"name": c.name, "arguments": c.input.to_string()},
                        })
                    })
                    .collect();
            }
            m
        }
        Message::ToolResult {
            call_id,
            content,
            is_error,
        } => json!({
            "role": "tool",
            "tool_call_id": call_id,
            "content": if *is_error { format!("Error: {content}") } else { content.clone() },
        }),
    }
}

impl ModelProvider for OpenAiCompatibleProvider {
    fn id(&self) -> &str {
        ID
    }

    fn complete(
        &self,
        req: &ModelRequest,
        on_text: &mut dyn FnMut(&str),
    ) -> Result<ModelResponse, ProviderError> {
        let url = format!(
            "{}/chat/completions",
            self.config.base_url.trim_end_matches('/')
        );
        let mut call = self.http.post(&url).set("content-type", "application/json");
        if let Some(key) = &self.config.api_key {
            call = call.set("authorization", &format!("Bearer {key}"));
        }
        match call.send_string(&self.body(req).to_string()) {
            Ok(resp) => read_stream(BufReader::new(resp.into_reader()), on_text),
            Err(ureq::Error::Status(code, resp)) => {
                let body = resp.into_string().unwrap_or_default();
                let msg = serde_json::from_str::<Value>(&body)
                    .ok()
                    .and_then(|v| v["error"]["message"].as_str().map(str::to_string))
                    .unwrap_or_else(|| body.chars().take(300).collect());
                Err(ProviderError(format!("model server {code}: {msg}")))
            }
            Err(e) => Err(ProviderError(format!(
                "cannot reach the model server at {}: {e}",
                self.config.base_url
            ))),
        }
    }
}

#[derive(Default)]
struct PartialCall {
    id: String,
    name: String,
    arguments: String,
}

/// Reads a streamed chat completions response.
pub fn read_stream(
    reader: impl BufRead,
    on_text: &mut dyn FnMut(&str),
) -> Result<ModelResponse, ProviderError> {
    let mut text = String::new();
    let mut calls: Vec<PartialCall> = Vec::new();
    let mut usage: Option<Usage> = None;
    for_each_event(reader, |ev| {
        if ev.data.trim() == "[DONE]" {
            return Ok(false);
        }
        let Ok(data) = serde_json::from_str::<Value>(&ev.data) else {
            return Ok(true);
        };
        if let Some(msg) = data["error"]["message"].as_str() {
            return Err(ProviderError(format!("model server: {msg}")));
        }
        // With `include_usage` the last chunk carries the counts and no choices.
        if let Some(u) = data["usage"].as_object() {
            let n = |k: &str| u.get(k).and_then(Value::as_u64).unwrap_or(0);
            usage = Some(Usage {
                model: data["model"].as_str().map(str::to_string),
                input_tokens: n("prompt_tokens"),
                output_tokens: n("completion_tokens"),
                ..Usage::default()
            });
        }
        let delta = &data["choices"][0]["delta"];
        if let Some(t) = delta["content"].as_str() {
            if !t.is_empty() {
                text.push_str(t);
                on_text(t);
            }
        }
        for tc in delta["tool_calls"].as_array().into_iter().flatten() {
            let i = tc["index"].as_u64().unwrap_or(calls.len() as u64) as usize;
            while calls.len() <= i {
                calls.push(PartialCall::default());
            }
            let call = &mut calls[i];
            if let Some(id) = tc["id"].as_str() {
                call.id = id.to_string();
            }
            if let Some(name) = tc["function"]["name"].as_str() {
                call.name.push_str(name);
            }
            if let Some(args) = tc["function"]["arguments"].as_str() {
                call.arguments.push_str(args);
            }
        }
        Ok(true)
    })?;

    let tool_calls = calls
        .into_iter()
        .enumerate()
        .filter(|(_, c)| !c.name.is_empty())
        .map(|(i, c)| ToolCall {
            id: if c.id.is_empty() {
                format!("call_{i}")
            } else {
                c.id
            },
            name: c.name,
            // Local models sometimes send broken JSON; the tool then reports what is missing.
            input: match c.arguments.trim() {
                "" => json!({}),
                args => serde_json::from_str(args).unwrap_or_else(|_| json!({ "_raw": args })),
            },
        })
        .collect();
    Ok(ModelResponse {
        text,
        tool_calls,
        raw: None,
        usage,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    const STREAM: &str = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"Hi \"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"there\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"c1\",\"function\":{\"name\":\"memory_recall\",\"arguments\":\"{\\\"query\\\":\"}}]}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"milk\\\"}\"}}]}}]}\n\n",
        "data: {\"model\":\"llama\",\"choices\":[],\"usage\":{\"prompt_tokens\":7,\"completion_tokens\":4}}\n\n",
        "data: [DONE]\n\n",
    );

    #[test]
    fn reads_text_and_tool_calls() {
        let mut streamed = String::new();
        let resp = read_stream(STREAM.as_bytes(), &mut |t| streamed.push_str(t)).unwrap();
        assert_eq!(
            (streamed.as_str(), resp.text.as_str()),
            ("Hi there", "Hi there")
        );
        assert_eq!(resp.tool_calls[0].id, "c1");
        assert_eq!(resp.tool_calls[0].input, json!({"query": "milk"}));
        let usage = resp.usage.unwrap();
        assert_eq!((usage.input_tokens, usage.output_tokens), (7, 4));
        assert_eq!(usage.cost_usd, None);
    }

    #[test]
    fn talks_http_to_a_local_server() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut buf = vec![0u8; 65536];
            let mut request = Vec::new();
            // Read until the JSON body is complete.
            loop {
                let n = sock.read(&mut buf).unwrap();
                request.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&request);
                if let Some((head, body)) = text.split_once("\r\n\r\n") {
                    let len: usize = head
                        .lines()
                        .find_map(|l| {
                            l.to_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse().unwrap())
                        })
                        .unwrap_or(0);
                    if body.len() >= len {
                        break;
                    }
                }
            }
            let reply = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\n\r\n{}",
                STREAM.len(),
                STREAM
            );
            sock.write_all(reply.as_bytes()).unwrap();
            String::from_utf8_lossy(&request).to_string()
        });

        let provider = OpenAiCompatibleProvider::new(OpenAiConfig {
            base_url: format!("http://{addr}/v1"),
            model: "llama".into(),
            api_key: None,
        });
        let req = ModelRequest {
            system: "sys".into(),
            messages: vec![Message::user("hello")],
            tools: vec![],
            max_tokens: 100,
            mcp: None,
        };
        let resp = provider.complete(&req, &mut |_| {}).unwrap();
        assert_eq!(resp.text, "Hi there");
        let request = server.join().unwrap();
        assert!(request.starts_with("POST /v1/chat/completions"));
        assert!(request.contains("\"model\":\"llama\""));
        assert!(request.contains("\"role\":\"system\""));
    }

    #[test]
    fn unreachable_server_is_a_clear_error() {
        let provider = OpenAiCompatibleProvider::new(OpenAiConfig {
            base_url: "http://127.0.0.1:9/v1".into(),
            model: "x".into(),
            api_key: None,
        });
        let req = ModelRequest {
            system: String::new(),
            messages: vec![Message::user("hi")],
            tools: vec![],
            max_tokens: 10,
            mcp: None,
        };
        let err = provider.complete(&req, &mut |_| {}).unwrap_err();
        assert!(err.0.contains("cannot reach the model server"));
    }
}

//! `web_fetch` reads a page as plain text; `web_search` asks the search service picked in
//! Settings.

use crate::common::{number, page, text, FnTool};
use crate::State;
use clanky_agent::{Effect, ToolError};
use serde_json::{json, Value};
use std::io::Read;
use std::sync::Arc;
use std::time::Duration;

/// Bytes read from a page at most.
const MAX_BYTES: u64 = 5 * 1024 * 1024;

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(25))
        .user_agent(concat!("Clanky/", env!("CARGO_PKG_VERSION")))
        .redirects(8)
        .build()
}

fn http_error(e: ureq::Error) -> ToolError {
    match e {
        ureq::Error::Status(code, response) => {
            let mut body = response.into_string().unwrap_or_default();
            body.truncate(300);
            ToolError(format!("the server answered {code}: {}", body.trim()))
        }
        ureq::Error::Transport(t) => ToolError(format!("could not reach it: {t}")),
    }
}

/// Turns a response body into readable text: HTML is rendered, text passes through.
pub fn readable(content_type: &str, body: &[u8]) -> Result<String, ToolError> {
    let ct = content_type.to_ascii_lowercase();
    let is_html = ct.contains("html")
        || (ct.is_empty() && {
            let head = String::from_utf8_lossy(&body[..body.len().min(512)]).to_lowercase();
            head.contains("<html") || head.contains("<!doctype html")
        });
    if is_html {
        let text = html2text::config::plain()
            .string_from_read(body, 100)
            .map_err(|e| ToolError(format!("could not read the page: {e}")))?;
        Ok(squeeze(&text))
    } else if ct.starts_with("text/")
        || ct.contains("json")
        || ct.contains("xml")
        || ct.contains("javascript")
        || ct.is_empty()
    {
        Ok(String::from_utf8_lossy(body).into_owned())
    } else {
        Err(ToolError(format!(
            "this is a {content_type} file of {} bytes, not a page I can read",
            body.len()
        )))
    }
}

/// Drops trailing spaces and runs of blank lines.
fn squeeze(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut blank = 0;
    for line in s.lines() {
        let line = line.trim_end();
        if line.is_empty() {
            blank += 1;
            if blank > 1 {
                continue;
            }
        } else {
            blank = 0;
        }
        out.push_str(line);
        out.push('\n');
    }
    out.trim().to_string()
}

fn fetch(input: Value) -> Result<String, ToolError> {
    let url = text(&input, "url")?.trim();
    let url = if url.contains("://") {
        url.to_string()
    } else {
        format!("https://{url}")
    };
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("only http and https addresses can be fetched".into());
    }
    let response = agent().get(&url).call().map_err(http_error)?;
    let final_url = response.get_url().to_string();
    let content_type = response.content_type().to_string();
    let mut body = Vec::new();
    response
        .into_reader()
        .take(MAX_BYTES)
        .read_to_end(&mut body)
        .map_err(|e| ToolError(format!("the download broke off: {e}")))?;
    let text = readable(&content_type, &body)?;
    let offset = number(&input, "offset", 0, 0, u64::MAX) as usize;
    let max = number(&input, "max_chars", 12_000, 500, 60_000) as usize;
    Ok(format!("{final_url}\n\n{}", page(&text, offset, max)))
}

/// One search result.
#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

pub fn format_hits(hits: &[Hit]) -> String {
    if hits.is_empty() {
        return "No results.".into();
    }
    hits.iter()
        .enumerate()
        .map(|(i, h)| {
            format!(
                "{}. {}\n   {}\n   {}",
                i + 1,
                h.title.trim(),
                h.url,
                h.snippet.trim()
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Reads `results` in the shape Brave (`web.results`, `description`), Tavily and SearXNG
/// (`results`, `content`) use.
pub fn parse_hits(v: &Value) -> Vec<Hit> {
    let list = v["web"]["results"]
        .as_array()
        .or_else(|| v["results"].as_array());
    list.map(|items| {
        items
            .iter()
            .filter_map(|r| {
                Some(Hit {
                    title: r["title"].as_str().unwrap_or_default().to_string(),
                    url: r["url"].as_str()?.to_string(),
                    snippet: r["description"]
                        .as_str()
                        .or_else(|| r["content"].as_str())
                        .unwrap_or_default()
                        .to_string(),
                })
            })
            .collect()
    })
    .unwrap_or_default()
}

/// Search services Clanky can use.
pub const PROVIDERS: &[&str] = &["brave", "tavily", "searxng"];

/// Keychain entry of a search service's API key; SearXNG has none.
pub fn key_name(provider: &str) -> Option<&'static str> {
    match provider {
        "brave" => Some("brave-search-api-key"),
        "tavily" => Some("tavily-api-key"),
        _ => None,
    }
}

fn search(state: &State, input: Value) -> Result<String, ToolError> {
    let query = text(&input, "query")?;
    let count = number(&input, "count", 5, 1, 10);
    let provider: String = state.settings.get("search_provider", String::new());
    let key = || {
        key_name(&provider)
            .and_then(|k| state.secrets.get(k))
            .ok_or_else(|| {
                ToolError(format!(
                    "web search needs an API key for {provider}; add it in Settings, under Tools"
                ))
            })
    };
    let agent = agent();
    let v: Value = match provider.as_str() {
        "brave" => agent
            .get("https://api.search.brave.com/res/v1/web/search")
            .set("Accept", "application/json")
            .set("X-Subscription-Token", &key()?)
            .query("q", query)
            .query("count", &count.to_string())
            .call()
            .map_err(http_error)?
            .into_json()
            .map_err(|e| ToolError(e.to_string()))?,
        "tavily" => agent
            .post("https://api.tavily.com/search")
            .set("Authorization", &format!("Bearer {}", key()?))
            .send_json(json!({"query": query, "max_results": count}))
            .map_err(http_error)?
            .into_json()
            .map_err(|e| ToolError(e.to_string()))?,
        "searxng" => {
            let base: String = state.settings.get("searxng_url", String::new());
            let base = base.trim().trim_end_matches('/');
            if base.is_empty() {
                return Err(
                    "set the address of your SearXNG server in Settings, under Tools".into(),
                );
            }
            agent
                .get(&format!("{base}/search"))
                .query("q", query)
                .query("format", "json")
                .call()
                .map_err(http_error)?
                .into_json()
                .map_err(|e| ToolError(e.to_string()))?
        }
        _ => {
            return Err(
                "no search service is set up; pick one in Settings, under Tools. Until then, \
                 web_fetch can read a search page directly"
                    .into(),
            )
        }
    };
    let mut hits = parse_hits(&v);
    hits.truncate(count as usize);
    Ok(format_hits(&hits))
}

pub fn fetch_tool() -> FnTool {
    FnTool::new(
        "web_fetch",
        "Read a web page as plain text. Long pages come in parts: pass the offset the \
         previous call gave to read on.",
        json!({
            "type": "object",
            "properties": {
                "url": {"type": "string", "description": "http(s) address"},
                "offset": {"type": "integer", "description": "Character to start from"},
                "max_chars": {"type": "integer", "description": "At most this many characters (default 12000)"}
            },
            "required": ["url"]
        }),
        Effect::Read,
        |_, input| fetch(input),
    )
}

pub fn search_tool(state: Arc<State>) -> FnTool {
    FnTool::new(
        "web_search",
        "Search the web. Returns titles, addresses and snippets; read a result with web_fetch.",
        json!({
            "type": "object",
            "properties": {
                "query": {"type": "string"},
                "count": {"type": "integer", "description": "Results, 1 to 10 (default 5)"}
            },
            "required": ["query"]
        }),
        Effect::Read,
        move |_, input| search(&state, input),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_html_and_passes_text() {
        let html = b"<html><head><title>T</title><style>p{}</style></head><body>\
            <h1>Hello</h1><p>World of <b>brass</b>.</p><p></p><p></p><p>End</p></body></html>";
        let out = readable("text/html; charset=utf-8", html).unwrap();
        assert!(out.contains("Hello"));
        assert!(out.contains("World of brass."));
        assert!(!out.contains("<p>"));
        assert!(!out.contains("\n\n\n"));
        assert_eq!(
            readable("application/json", b"{\"a\":1}").unwrap(),
            "{\"a\":1}"
        );
        assert!(readable("", b"<!DOCTYPE html><p>x</p>")
            .unwrap()
            .contains('x'));
        assert!(readable("image/png", &[0, 1, 2]).is_err());
    }

    #[test]
    fn parses_every_provider_shape() {
        let brave = json!({"web": {"results": [
            {"title": "Rust", "url": "https://rust-lang.org", "description": "A language"}
        ]}});
        let tavily = json!({"results": [
            {"title": "Rust", "url": "https://rust-lang.org", "content": "A language"},
            {"title": "No url"}
        ]});
        let want = vec![Hit {
            title: "Rust".into(),
            url: "https://rust-lang.org".into(),
            snippet: "A language".into(),
        }];
        assert_eq!(parse_hits(&brave), want);
        assert_eq!(parse_hits(&tavily), want);
        assert_eq!(
            format_hits(&want),
            "1. Rust\n   https://rust-lang.org\n   A language"
        );
        assert_eq!(format_hits(&[]), "No results.");
    }
}

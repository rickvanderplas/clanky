//! Small helpers shared by the tools.

use clanky_agent::{Effect, Role, Tool, ToolContext, ToolError, ToolSpec};
use serde_json::Value;

type Handler = dyn Fn(&ToolContext, Value) -> Result<String, ToolError> + Send + Sync;

/// A tool made from a spec and a closure.
pub struct FnTool {
    spec: ToolSpec,
    handler: Box<Handler>,
    harmless: Option<fn(&Value) -> bool>,
}

impl FnTool {
    pub fn new(
        name: &str,
        description: &str,
        input_schema: Value,
        effect: Effect,
        handler: impl Fn(&ToolContext, Value) -> Result<String, ToolError> + Send + Sync + 'static,
    ) -> Self {
        Self {
            spec: ToolSpec {
                name: name.into(),
                description: description.into(),
                input_schema,
                effect,
            },
            handler: Box::new(handler),
            harmless: None,
        }
    }

    /// Calls for which `check` is true only read, so they need no yes.
    pub fn harmless_when(mut self, check: fn(&Value) -> bool) -> Self {
        self.harmless = Some(check);
        self
    }
}

impl Tool for FnTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn call(&self, ctx: &ToolContext, input: Value) -> Result<String, ToolError> {
        (self.handler)(ctx, input)
    }

    fn harmless(&self, input: &Value) -> bool {
        self.harmless.is_some_and(|check| check(input))
    }
}

/// A required string field of the input.
pub fn text<'a>(input: &'a Value, key: &str) -> Result<&'a str, ToolError> {
    input
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| ToolError(format!("\"{key}\" is required")))
}

/// An optional string field of the input.
pub fn opt_text<'a>(input: &'a Value, key: &str) -> Option<&'a str> {
    input
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
}

/// An optional whole number, clamped to `min..=max`.
pub fn number(input: &Value, key: &str, default: u64, min: u64, max: u64) -> u64 {
    input
        .get(key)
        .and_then(Value::as_u64)
        .unwrap_or(default)
        .clamp(min, max)
}

/// Things on this computer (files, clipboard, the shell) are for the verified adults of
/// the household only; guests and children never reach them, whatever the policy says.
pub fn household(ctx: &ToolContext) -> Result<(), ToolError> {
    let p = ctx.principal;
    if p.is_verified() && matches!(p.role, Role::Owner | Role::Member) {
        Ok(())
    } else {
        Err("only verified adults of the household can use this on this computer".into())
    }
}

/// Cuts `s` to at most `max` characters from `offset`, saying how much is left.
pub fn page(s: &str, offset: usize, max: usize) -> String {
    let total = s.chars().count();
    if offset >= total && total > 0 {
        return format!("[offset {offset} is past the end; the text has {total} characters]");
    }
    let out: String = s.chars().skip(offset).take(max).collect();
    let end = offset + out.chars().count();
    if end < total {
        format!(
            "{out}\n\n[cut off: {} more characters. Call again with offset {end} for more.]",
            total - end
        )
    } else {
        out
    }
}

/// Keeps the last `max` characters of a command's output, which is where errors are.
pub fn tail(s: &str, max: usize) -> String {
    let total = s.chars().count();
    if total <= max {
        return s.to_string();
    }
    let kept: String = s.chars().skip(total - max).collect();
    format!("[first {} characters cut]\n{kept}", total - max)
}

/// `~` and `~/...` point at the home folder.
pub fn home() -> Option<std::path::PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(std::path::PathBuf::from)
}

pub fn expand_home(path: &str) -> std::path::PathBuf {
    let path = path.trim();
    if path == "~" {
        if let Some(h) = home() {
            return h;
        }
    }
    if let Some(rest) = path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")) {
        if let Some(h) = home() {
            return h.join(rest);
        }
    }
    std::path::PathBuf::from(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_and_tails_text() {
        assert_eq!(page("abcdef", 0, 10), "abcdef");
        assert!(page("abcdef", 0, 4).starts_with("abcd\n\n[cut off: 2 more"));
        assert!(page("abcdef", 0, 4).contains("offset 4"));
        assert_eq!(page("abcdef", 4, 4), "ef");
        assert!(page("abc", 9, 4).contains("past the end"));
        assert_eq!(tail("abcdef", 10), "abcdef");
        assert_eq!(tail("abcdef", 2), "[first 4 characters cut]\nef");
    }
}

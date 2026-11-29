//! Opening things on this computer and the clipboard.

use crate::common::{expand_home, household, text, FnTool};
use clanky_agent::module::background_command;
use clanky_agent::{Effect, ToolError};
use serde_json::{json, Value};
use std::process::Stdio;

/// True for `https://…`, `mailto:…`, `spotify:…` and other addresses with a scheme. A
/// Windows drive letter (`C:\…`) is a path, not a scheme.
pub fn is_address(target: &str) -> bool {
    match target.split_once(':') {
        Some((scheme, _)) => {
            scheme.len() > 1
                && scheme
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
                && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        }
        None => false,
    }
}

fn open_target(input: Value) -> Result<String, ToolError> {
    let target = text(&input, "target")?.trim();
    if is_address(target) {
        open::that_detached(target).map_err(|e| ToolError(format!("could not open it: {e}")))?;
        return Ok(format!("Opened {target}."));
    }
    let path = expand_home(target);
    if !path.exists() {
        return Err(format!("{} does not exist", path.display()).into());
    }
    open::that_detached(&path).map_err(|e| ToolError(format!("could not open it: {e}")))?;
    Ok(format!("Opened {}.", path.display()))
}

fn launch(input: Value) -> Result<String, ToolError> {
    let name = text(&input, "name")?.trim();
    let result = if cfg!(target_os = "macos") {
        background_command("open")
            .args(["-a", name])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| e.to_string())
            .and_then(|out| {
                if out.status.success() {
                    Ok(())
                } else {
                    Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
                }
            })
    } else if cfg!(windows) {
        // The shell finds registered apps by name ("notepad", "spotify", "code").
        open::that_detached(name).map_err(|e| e.to_string())
    } else {
        background_command(name)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    };
    result
        .map(|_| format!("Started {name}."))
        .map_err(|e| ToolError(format!("could not start {name}: {e}")))
}

fn clipboard() -> Result<arboard::Clipboard, ToolError> {
    arboard::Clipboard::new().map_err(|e| ToolError(format!("no clipboard: {e}")))
}

pub fn tools() -> Vec<FnTool> {
    vec![
        FnTool::new(
            "os_open",
            "Open a web address, file or folder on this computer with its default app.",
            json!({
                "type": "object",
                "properties": {
                    "target": {"type": "string", "description": "A URL (https://..., mailto:...) or a path; ~ is the home folder"}
                },
                "required": ["target"]
            }),
            Effect::Write,
            |_, input| open_target(input),
        ),
        FnTool::new(
            "app_launch",
            "Start an app on this computer by name, such as Spotify or Visual Studio Code.",
            json!({
                "type": "object",
                "properties": {"name": {"type": "string"}},
                "required": ["name"]
            }),
            Effect::Write,
            |_, input| launch(input),
        ),
    ]
}

pub fn clipboard_tools() -> Vec<FnTool> {
    vec![
        FnTool::new(
            "clipboard_read",
            "Read the text on the clipboard.",
            json!({"type": "object", "properties": {}}),
            Effect::Read,
            |ctx, _| {
                household(ctx)?;
                let text = clipboard()?
                    .get_text()
                    .map_err(|e| ToolError(format!("no text on the clipboard: {e}")))?;
                Ok(if text.is_empty() {
                    "The clipboard is empty.".into()
                } else {
                    text
                })
            },
        ),
        FnTool::new(
            "clipboard_write",
            "Put text on the clipboard.",
            json!({
                "type": "object",
                "properties": {"text": {"type": "string"}},
                "required": ["text"]
            }),
            Effect::Write,
            |ctx, input| {
                household(ctx)?;
                let value = input
                    .get("text")
                    .and_then(Value::as_str)
                    .ok_or("\"text\" is required")?;
                clipboard()?
                    .set_text(value.to_string())
                    .map_err(|e| ToolError(format!("could not set the clipboard: {e}")))?;
                Ok("On the clipboard.".into())
            },
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_addresses_from_paths() {
        for a in [
            "https://example.com",
            "mailto:a@b.c",
            "spotify:track:1",
            "vscode://file",
        ] {
            assert!(is_address(a), "{a}");
        }
        for p in [r"C:\Users\x", "~/notes.txt", "/tmp/a:b", "notes.txt", ":x"] {
            assert!(!is_address(p), "{p}");
        }
    }
}

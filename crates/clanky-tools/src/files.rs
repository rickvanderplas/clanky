//! Files inside the folders allowed in Settings. Reading, listing and adding are free;
//! replacing, moving and deleting are `External` so the person is asked first. Deleted
//! files go to the bin, not into oblivion.

use crate::common::{expand_home, household, number, page, text, FnTool};
use crate::State;
use clanky_agent::{Effect, ToolError};
use serde_json::{json, Value};
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

/// Entries listed at most.
const MAX_ENTRIES: usize = 400;
/// Bytes of a file read at most.
const MAX_READ: u64 = 8 * 1024 * 1024;

/// The allowed folders that exist, resolved.
pub fn roots(state: &State) -> Vec<PathBuf> {
    state
        .file_roots()
        .iter()
        .filter_map(|r| fs::canonicalize(expand_home(r)).ok())
        .collect()
}

/// Resolves `path` (absolute, `~/…`, or relative to the first allowed folder) and checks
/// that it lies inside an allowed folder. The path itself need not exist yet.
pub fn resolve(roots: &[PathBuf], path: &str) -> Result<PathBuf, ToolError> {
    let first = roots
        .first()
        .ok_or("no folders are allowed; add one in Settings, under Tools")?;
    let given = expand_home(path);
    let full = if given.is_absolute() {
        given
    } else {
        first.join(given)
    };
    // Canonicalise the part that exists, then add the rest without `..` tricks.
    let mut existing = full.clone();
    let mut rest: Vec<std::ffi::OsString> = Vec::new();
    while !existing.exists() {
        let name = existing
            .file_name()
            .ok_or_else(|| ToolError(format!("{path} is not a valid path")))?
            .to_os_string();
        rest.push(name);
        if !existing.pop() {
            break;
        }
    }
    let mut resolved = fs::canonicalize(&existing)
        .map_err(|e| ToolError(format!("cannot resolve {path}: {e}")))?;
    for part in rest.iter().rev() {
        if Path::new(part)
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
        {
            return Err(format!("{path} is not a valid path").into());
        }
        resolved.push(part);
    }
    if roots.iter().any(|r| resolved.starts_with(r)) {
        Ok(resolved)
    } else {
        Err(ToolError(format!(
            "{} is outside the folders I may use ({})",
            resolved.display(),
            roots
                .iter()
                .map(|r| r.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        )))
    }
}

fn place(state: &State, input: &Value, key: &str) -> Result<PathBuf, ToolError> {
    resolve(&roots(state), text(input, key)?)
}

fn read(state: &State, input: Value) -> Result<String, ToolError> {
    let path = place(state, &input, "path")?;
    let meta = fs::metadata(&path).map_err(|e| ToolError(format!("cannot read it: {e}")))?;
    if meta.is_dir() {
        return Err("that is a folder; use file_list".into());
    }
    if meta.len() > MAX_READ {
        return Err(format!("the file is {} MB, too big to read", meta.len() / 1_048_576).into());
    }
    let bytes = fs::read(&path).map_err(|e| ToolError(format!("cannot read it: {e}")))?;
    let Ok(content) = String::from_utf8(bytes) else {
        return Err(format!(
            "{} is a binary file of {} bytes",
            path.display(),
            meta.len()
        )
        .into());
    };
    let offset = number(&input, "offset", 0, 0, u64::MAX) as usize;
    let max = number(&input, "max_chars", 20_000, 500, 100_000) as usize;
    Ok(page(&content, offset, max))
}

fn size(bytes: u64) -> String {
    match bytes {
        b if b >= 1 << 30 => format!("{:.1} GB", b as f64 / (1u64 << 30) as f64),
        b if b >= 1 << 20 => format!("{:.1} MB", b as f64 / (1u64 << 20) as f64),
        b if b >= 1 << 10 => format!("{:.1} KB", b as f64 / 1024.0),
        b => format!("{b} B"),
    }
}

fn list(state: &State, input: Value) -> Result<String, ToolError> {
    let roots = roots(state);
    let Some(p) = input
        .get("path")
        .and_then(Value::as_str)
        .filter(|p| !p.is_empty())
    else {
        if roots.is_empty() {
            return Ok("No folders are allowed; add one in Settings, under Tools.".into());
        }
        let names: Vec<String> = roots.iter().map(|r| r.display().to_string()).collect();
        return Ok(format!("Allowed folders:\n{}", names.join("\n")));
    };
    let dir = resolve(&roots, p)?;
    let recursive = input
        .get("recursive")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut lines = Vec::new();
    let mut stack = vec![dir.clone()];
    while let Some(d) = stack.pop() {
        let mut entries: Vec<_> = fs::read_dir(&d)
            .map_err(|e| ToolError(format!("cannot list {}: {e}", d.display())))?
            .filter_map(Result::ok)
            .collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            if lines.len() >= MAX_ENTRIES {
                lines.push(format!("[stopped after {MAX_ENTRIES} entries]"));
                return Ok(lines.join("\n"));
            }
            let path = e.path();
            let rel = path
                .strip_prefix(&dir)
                .unwrap_or(&path)
                .display()
                .to_string();
            match e.metadata() {
                Ok(m) if m.is_dir() => {
                    lines.push(format!("{rel}/"));
                    if recursive && !e.file_type().is_ok_and(|t| t.is_symlink()) {
                        stack.push(path);
                    }
                }
                Ok(m) => lines.push(format!("{rel}  {}", size(m.len()))),
                Err(_) => lines.push(rel),
            }
        }
    }
    Ok(if lines.is_empty() {
        "The folder is empty.".into()
    } else {
        lines.join("\n")
    })
}

fn content(input: &Value) -> Result<&str, ToolError> {
    input
        .get("content")
        .and_then(Value::as_str)
        .ok_or_else(|| "\"content\" is required".into())
}

fn write(state: &State, input: Value, replace: bool) -> Result<String, ToolError> {
    let path = place(state, &input, "path")?;
    let body = content(&input)?;
    let append = !replace
        && input
            .get("append")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    if path.is_dir() {
        return Err("that is a folder".into());
    }
    if path.exists() && !append && !replace {
        return Err(format!(
            "{} already exists; use file_replace to overwrite it or set append",
            path.display()
        )
        .into());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| ToolError(format!("cannot make the folder: {e}")))?;
    }
    let mut file = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .append(append)
        .truncate(!append)
        .open(&path)
        .map_err(|e| ToolError(format!("cannot write it: {e}")))?;
    file.write_all(body.as_bytes())
        .map_err(|e| ToolError(format!("cannot write it: {e}")))?;
    let verb = if append { "Added to" } else { "Wrote" };
    Ok(format!("{verb} {}.", path.display()))
}

fn rename(state: &State, input: Value) -> Result<String, ToolError> {
    let from = place(state, &input, "from")?;
    let to = place(state, &input, "to")?;
    if !from.exists() {
        return Err(format!("{} does not exist", from.display()).into());
    }
    if to.exists() {
        return Err(format!("{} already exists", to.display()).into());
    }
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| ToolError(format!("cannot make the folder: {e}")))?;
    }
    fs::rename(&from, &to).map_err(|e| ToolError(format!("cannot move it: {e}")))?;
    Ok(format!("Moved {} to {}.", from.display(), to.display()))
}

fn delete(state: &State, input: Value) -> Result<String, ToolError> {
    let path = place(state, &input, "path")?;
    if !path.exists() {
        return Err(format!("{} does not exist", path.display()).into());
    }
    if roots(state).contains(&path) {
        return Err("I won't bin an allowed folder itself".into());
    }
    trash::delete(&path).map_err(|e| ToolError(format!("cannot delete it: {e}")))?;
    Ok(format!("Moved {} to the bin.", path.display()))
}

pub fn tools(state: Arc<State>) -> Vec<FnTool> {
    let path = json!({"type": "string", "description": "Absolute, ~/..., or relative to the first allowed folder"});
    let s = [(); 6].map(|_| state.clone());
    let [s1, s2, s3, s4, s5, s6] = s;
    vec![
        FnTool::new(
            "file_read",
            "Read a text file in the allowed folders. Long files come in parts: pass the \
             offset the previous call gave.",
            json!({
                "type": "object",
                "properties": {
                    "path": path,
                    "offset": {"type": "integer"},
                    "max_chars": {"type": "integer", "description": "Default 20000"}
                },
                "required": ["path"]
            }),
            Effect::Read,
            move |ctx, input| {
                household(ctx)?;
                read(&s1, input)
            },
        ),
        FnTool::new(
            "file_list",
            "List a folder. Without a path, lists the folders I may use.",
            json!({
                "type": "object",
                "properties": {
                    "path": path,
                    "recursive": {"type": "boolean"}
                }
            }),
            Effect::Read,
            move |ctx, input| {
                household(ctx)?;
                list(&s2, input)
            },
        ),
        FnTool::new(
            "file_write",
            "Create a text file, or add to the end of one with append. Never overwrites; \
             use file_replace for that.",
            json!({
                "type": "object",
                "properties": {
                    "path": path,
                    "content": {"type": "string"},
                    "append": {"type": "boolean"}
                },
                "required": ["path", "content"]
            }),
            Effect::Write,
            move |ctx, input| {
                household(ctx)?;
                write(&s3, input, false)
            },
        ),
        FnTool::new(
            "file_replace",
            "Overwrite a file with new content. Asks first.",
            json!({
                "type": "object",
                "properties": {"path": path, "content": {"type": "string"}},
                "required": ["path", "content"]
            }),
            Effect::External,
            move |ctx, input| {
                household(ctx)?;
                write(&s4, input, true)
            },
        ),
        FnTool::new(
            "file_move",
            "Move or rename a file or folder. Asks first.",
            json!({
                "type": "object",
                "properties": {"from": path, "to": path},
                "required": ["from", "to"]
            }),
            Effect::External,
            move |ctx, input| {
                household(ctx)?;
                rename(&s5, input)
            },
        ),
        FnTool::new(
            "file_delete",
            "Move a file or folder to the bin. Asks first.",
            json!({
                "type": "object",
                "properties": {"path": path},
                "required": ["path"]
            }),
            Effect::External,
            move |ctx, input| {
                household(ctx)?;
                delete(&s6, input)
            },
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("clanky-files-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::canonicalize(dir).unwrap()
    }

    #[test]
    fn resolves_inside_roots_only() {
        let root = temp("resolve");
        fs::create_dir_all(root.join("notes")).unwrap();
        let roots = vec![root.clone()];
        assert_eq!(resolve(&roots, "notes").unwrap(), root.join("notes"));
        assert_eq!(
            resolve(&roots, "notes/new/today.md").unwrap(),
            root.join("notes").join("new").join("today.md")
        );
        let abs = root.join("notes").display().to_string();
        assert_eq!(resolve(&roots, &abs).unwrap(), root.join("notes"));
        assert!(resolve(&roots, "../outside.txt").is_err());
        assert!(resolve(&roots, "notes/../../outside.txt").is_err());
        assert!(resolve(&roots, &std::env::temp_dir().display().to_string()).is_err());
        assert!(resolve(&[], "x").is_err());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn writes_appends_reads_lists_and_moves() {
        let root = temp("rw");
        let state = State::for_tests(vec![root.display().to_string()]);
        let w = |v: Value| write(&state, v, false);
        assert!(w(json!({"path": "a/b.txt", "content": "one"})).is_ok());
        assert!(w(json!({"path": "a/b.txt", "content": "two"})).is_err());
        assert!(w(json!({"path": "a/b.txt", "content": "+", "append": true})).is_ok());
        assert_eq!(read(&state, json!({"path": "a/b.txt"})).unwrap(), "one+");
        write(&state, json!({"path": "a/b.txt", "content": "new"}), true).unwrap();
        assert_eq!(read(&state, json!({"path": "a/b.txt"})).unwrap(), "new");
        let listing = list(&state, json!({"path": ".", "recursive": true})).unwrap();
        assert!(listing.contains("a/"), "{listing}");
        assert!(listing.contains("b.txt  3 B"), "{listing}");
        assert!(list(&state, json!({})).unwrap().contains("Allowed folders"));
        rename(&state, json!({"from": "a/b.txt", "to": "c.txt"})).unwrap();
        assert!(root.join("c.txt").exists());
        assert!(read(&state, json!({"path": "a"})).is_err());
        let _ = fs::remove_dir_all(root);
    }
}

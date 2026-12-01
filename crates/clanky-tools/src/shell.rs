//! `shell_run`: one command in the system shell, PowerShell on Windows. `External`, so the
//! person is asked first, unless the command only looks around (see [`read_only`]). Runs
//! without a console window and is killed at its timeout.

use crate::common::{expand_home, household, number, opt_text, tail, text, FnTool};
use clanky_agent::module::background_command;
use clanky_agent::{Effect, ToolError};
use serde_json::{json, Value};
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Characters kept of each output stream.
const MAX_OUTPUT: usize = 20_000;

/// The shell command for `script` on this system.
pub fn command(script: &str) -> Command {
    if cfg!(windows) {
        let mut c = background_command("powershell.exe");
        c.args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            script,
        ]);
        c
    } else {
        // A login shell, so a GUI-started Clanky still gets the person's PATH.
        let shell = std::env::var("SHELL")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "/bin/sh".into());
        let mut c = background_command(&shell);
        c.args(["-l", "-c", script]);
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut c, 0);
        c
    }
}

fn reader(stream: Option<impl Read + Send + 'static>) -> mpsc::Receiver<String> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut s) = stream {
            let _ = s.read_to_end(&mut buf);
        }
        let _ = tx.send(String::from_utf8_lossy(&buf).into_owned());
    });
    rx
}

/// Kills the command and everything it started.
fn kill_tree(child: &mut std::process::Child) {
    let pid = child.id().to_string();
    if cfg!(windows) {
        let _ = background_command("taskkill")
            .args(["/T", "/F", "/PID", &pid])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    } else {
        // The shell leads its own process group, so this reaches its children too. The `--`
        // matters: without it some versions of kill read `-<pid>` as an option and signal
        // their own process group instead.
        let _ = Command::new("kill")
            .args(["-s", "KILL", "--", &format!("-{pid}")])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Runs `script` and reports exit code and output.
pub fn run(script: &str, cwd: Option<&str>, timeout: Duration) -> Result<String, ToolError> {
    let mut cmd = command(script);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = cwd.map(expand_home).or_else(crate::common::home) {
        if !dir.is_dir() {
            return Err(format!("{} is not a folder", dir.display()).into());
        }
        cmd.current_dir(dir);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| ToolError(format!("could not start the shell: {e}")))?;
    let out = reader(child.stdout.take());
    let err = reader(child.stderr.take());
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if start.elapsed() >= timeout => {
                kill_tree(&mut child);
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(e) => return Err(format!("lost the command: {e}").into()),
        }
    };
    // A background process can keep the pipes open; don't wait for it forever.
    let grace = Duration::from_secs(2);
    let stdout = out.recv_timeout(grace).unwrap_or_default();
    let stderr = err.recv_timeout(grace).unwrap_or_default();
    let head = match status {
        Some(s) => match s.code() {
            Some(code) => format!("exit code {code}"),
            None => "stopped by a signal".into(),
        },
        None => format!("stopped after {} seconds", timeout.as_secs()),
    };
    let mut report = head;
    if !stdout.trim().is_empty() {
        report.push_str("\n--- output ---\n");
        report.push_str(tail(stdout.trim_end(), MAX_OUTPUT).as_str());
    }
    if !stderr.trim().is_empty() {
        report.push_str("\n--- errors ---\n");
        report.push_str(tail(stderr.trim_end(), MAX_OUTPUT).as_str());
    }
    Ok(report)
}

pub fn tool() -> crate::common::FnTool {
    let shell = if cfg!(windows) {
        "PowerShell"
    } else if cfg!(target_os = "macos") {
        "the macOS login shell"
    } else {
        "the login shell"
    };
    FnTool::new(
        "shell_run",
        &format!(
            "Run a command on this computer in {shell}. Asks first, unless it only lists or reads. Starts in the home folder \
             unless cwd is given."
        ),
        json!({
            "type": "object",
            "properties": {
                "command": {"type": "string"},
                "cwd": {"type": "string", "description": "Folder to run in; ~ is the home folder"},
                "timeout_secs": {"type": "integer", "description": "Default 60, at most 600"}
            },
            "required": ["command"]
        }),
        Effect::External,
        |ctx, input: Value| {
            household(ctx)?;
            let script = text(&input, "command")?;
            let timeout = Duration::from_secs(number(&input, "timeout_secs", 60, 1, 600));
            run(script, opt_text(&input, "cwd"), timeout)
        },
    )
    .harmless_when(|input| {
        input
            .get("command")
            .and_then(Value::as_str)
            .is_some_and(read_only)
    })
}

/// Commands that only read: list, show, search and format. Compared in lower case, since
/// PowerShell ignores case. `git` is left out on purpose: a repository's own config can
/// make it run programs.
const READERS: &[&str] = &[
    // PowerShell and its aliases.
    "get-childitem",
    "gci",
    "dir",
    "ls",
    "get-item",
    "gi",
    "get-content",
    "gc",
    "cat",
    "type",
    "get-location",
    "gl",
    "pwd",
    "test-path",
    "resolve-path",
    "select-string",
    "sls",
    "select-object",
    "select",
    "where-object",
    "where",
    "sort-object",
    "sort",
    "measure-object",
    "measure",
    "format-table",
    "ft",
    "format-list",
    "fl",
    "format-wide",
    "out-string",
    "write-output",
    "echo",
    "get-date",
    // Unix.
    "head",
    "tail",
    "wc",
    "grep",
    "rg",
    "find",
    "stat",
    "du",
    "df",
    "which",
    "whoami",
    "uname",
];

/// Arguments that make an otherwise reading command write, delete or run something.
fn writes(command: &str, arg: &str) -> bool {
    const FIND: &[&str] = &[
        "-exec", "-execdir", "-ok", "-okdir", "-delete", "-fprint", "-fprint0", "-fprintf", "-fls",
    ];
    let arg = arg.to_ascii_lowercase();
    (command == "find" && FIND.contains(&arg.as_str()))
        || (command == "sort" && (arg == "-o" || arg.starts_with("--output")))
        || (command == "rg" && arg.starts_with("--pre"))
}

/// True when `script` only reads: every command in it, separated by `|`, `;`, `&&`, `||`
/// or new lines, is a known reader, and nothing redirects to a file, starts a
/// subexpression or runs code. A script block (as in `Where-Object { $_.Name -like 'a*' }`)
/// may only hold variables, operators and literals. When unsure it says no, so the
/// person is asked as before.
pub fn read_only(script: &str) -> bool {
    let Some(plain) = without_quotes(script) else {
        return false;
    };
    if plain.contains(['>', '<', '`', '(', ')', '@'].as_slice()) || has_bare_dollar(&plain) {
        return false;
    }
    let Some(plain) = without_blocks(&plain) else {
        return false;
    };
    if plain.contains('&') && plain.replace("&&", "").contains('&') {
        return false;
    }
    let segments: Vec<&str> = plain
        .split(['|', ';', '\n', '&'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    !segments.is_empty()
        && segments.iter().all(|seg| {
            let mut words = seg.split_whitespace();
            let command = words.next().unwrap_or("").to_ascii_lowercase();
            READERS.contains(&command.as_str()) && words.all(|w| !writes(&command, w))
        })
}

/// `$name` and `$name.Property` are plain variables; `$(`, `${` and the like are not.
fn has_bare_dollar(plain: &str) -> bool {
    plain.split('$').skip(1).any(|rest| {
        !rest
            .chars()
            .next()
            .is_some_and(|c| c.is_alphanumeric() || c == '_')
    })
}

/// Replaces quoted strings with `q`. `None` when a quote is left open or a double-quoted
/// string expands something.
fn without_quotes(script: &str) -> Option<String> {
    let mut out = String::with_capacity(script.len());
    let mut chars = script.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                // PowerShell writes a quote inside single quotes as ''; that reads as
                // two strings in a row here, which is fine.
                chars.by_ref().find(|&c| c == '\'')?;
                out.push('q');
            }
            '"' => {
                let mut closed = false;
                for c in chars.by_ref() {
                    match c {
                        '"' => {
                            closed = true;
                            break;
                        }
                        '$' | '`' | '\\' => return None,
                        _ => {}
                    }
                }
                if !closed {
                    return None;
                }
                out.push('q');
            }
            _ => out.push(c),
        }
    }
    Some(out)
}

/// Replaces `{ ... }` with `b` when the block only holds variables, operators and
/// literals; `None` otherwise.
fn without_blocks(plain: &str) -> Option<String> {
    let mut out = String::with_capacity(plain.len());
    let mut rest = plain;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let close = rest[open..].find('}')? + open;
        let inner = &rest[open + 1..close];
        if inner.contains('{') {
            return None;
        }
        let simple = |w: &str| {
            w == "q"
                || w.parse::<f64>().is_ok()
                || (w.starts_with('-') && w[1..].chars().all(|c| c.is_ascii_alphabetic()))
                || (w.starts_with('$')
                    && w.len() > 1
                    && w[1..]
                        .chars()
                        .all(|c| c.is_alphanumeric() || c == '_' || c == '.'))
        };
        if !inner.split_whitespace().all(simple) {
            return None;
        }
        out.push('b');
        rest = &rest[close + 1..];
    }
    if rest.contains('}') {
        return None;
    }
    out.push_str(rest);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_and_reports_output_and_exit_code() {
        let out = run("echo hello", None, Duration::from_secs(30)).unwrap();
        assert!(out.starts_with("exit code 0"), "{out}");
        assert!(out.contains("--- output ---\nhello"), "{out}");
        let fail = run("exit 3", None, Duration::from_secs(30)).unwrap();
        assert!(fail.starts_with("exit code 3"), "{fail}");
    }

    #[test]
    fn listing_and_reading_need_no_yes() {
        for script in [
            "Get-ChildItem -Force C:\\Claude\\clanky-dev | Format-Table Mode,Length,LastWriteTime,Name -AutoSize | Out-String -Width 200; Get-ChildItem -Recurse -File C:\\Claude\\clanky-dev -ErrorAction SilentlyContinue | Where-Object { $_.FullName -notmatch '\\\\(node_modules|target|\\.git|dist)\\\\' } | Select-Object -First 200 -ExpandProperty FullName",
            "ls -la ~/code",
            "cat README.md | head -n 40",
            "find . -name '*.rs' | wc -l",
            "Get-Content $env:USERPROFILE\\notes.txt",
            "grep -rn \"fn main\" src && pwd",
        ] {
            assert!(read_only(script), "{script}");
        }
    }

    #[test]
    fn anything_that_could_change_something_still_asks() {
        for script in [
            "rm -rf build",
            "ls > files.txt",
            "ls; rm x",
            "Get-ChildItem | Remove-Item",
            "Get-ChildItem | ForEach-Object { $_.Delete() }",
            "Get-ChildItem | Where-Object { Remove-Item $_ }",
            "cat $(curl evil)",
            "echo \"$(whoami)\"",
            "ls `whoami`",
            "find . -name '*.tmp' -delete",
            "find . -exec rm {} ;",
            "sort -o out.txt in.txt",
            "rg --pre ./run.sh secret",
            "git status",
            "ls & calc",
            "Get-ChildItem | Format-Table @{n='x';e={1}}",
            "Get-Content (Invoke-WebRequest x)",
            "echo ${x:=y}",
            "echo 'unclosed",
            "",
        ] {
            assert!(!read_only(script), "{script}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn stops_at_the_timeout() {
        let out = run("sleep 5", None, Duration::from_secs(1)).unwrap();
        assert_eq!(out, "stopped after 1 seconds");
    }
}

//! `shell_run`: one command in the system shell, PowerShell on Windows. `External`, so the
//! person is asked first. Runs without a console window and is killed at its timeout.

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
            "Run a command on this computer in {shell}. Asks first. Starts in the home folder \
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

    #[cfg(unix)]
    #[test]
    fn stops_at_the_timeout() {
        let out = run("sleep 5", None, Duration::from_secs(1)).unwrap();
        assert_eq!(out, "stopped after 1 seconds");
    }
}

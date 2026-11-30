//! Git over HTTPS with the GitHub token, and reading GitHub repository names.
//!
//! The token goes to git through `GIT_CONFIG_*` environment variables as an
//! `http.extraHeader` for github.com only. It never appears on a command line (where other
//! processes could read it) and is never written to a git config file.

use clanky_agent::module::background_command;
use std::path::Path;
use std::process::Command;

/// `owner/name` from `owner/name`, `github.com/owner/name`, `https://github.com/owner/name(.git)`
/// or `git@github.com:owner/name.git`.
pub fn parse_repo(text: &str) -> Option<(String, String)> {
    let t = text.trim().trim_end_matches('/');
    let t = t.strip_suffix(".git").unwrap_or(t);
    let rest = [
        "https://github.com/",
        "http://github.com/",
        "git@github.com:",
        "ssh://git@github.com/",
        "github.com/",
    ]
    .iter()
    .find_map(|p| t.strip_prefix(p))
    .unwrap_or(if t.contains("://") || t.contains('@') {
        ""
    } else {
        t
    });
    let mut parts = rest.split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    if parts.next().is_some() || !valid(owner) || !valid(name) {
        return None;
    }
    Some((owner.to_string(), name.to_string()))
}

fn valid(part: &str) -> bool {
    !part.is_empty()
        && part != "."
        && part != ".."
        && part
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// `origin`'s GitHub repository, if it is on GitHub.
pub fn origin_repo(repo: &Path) -> Option<(String, String)> {
    let out = background_command("git")
        .args(["remote", "get-url", "origin"])
        .current_dir(repo)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    parse_repo(String::from_utf8_lossy(&out.stdout).trim())
}

fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | (*b as u32) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ABC[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// The environment that lets git authenticate to github.com with `token`.
pub fn auth_env(token: &str) -> Vec<(String, String)> {
    let basic = base64(format!("x-access-token:{token}").as_bytes());
    vec![
        ("GIT_TERMINAL_PROMPT".into(), "0".into()),
        ("GIT_CONFIG_COUNT".into(), "1".into()),
        (
            "GIT_CONFIG_KEY_0".into(),
            "http.https://github.com/.extraheader".into(),
        ),
        (
            "GIT_CONFIG_VALUE_0".into(),
            format!("AUTHORIZATION: basic {basic}"),
        ),
    ]
}

fn git(token: Option<&str>) -> Command {
    let mut cmd = background_command("git");
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    if let Some(t) = token {
        cmd.envs(auth_env(t));
    }
    cmd
}

fn run(mut cmd: Command, what: &str) -> Result<(), String> {
    let out = cmd
        .output()
        .map_err(|e| format!("could not run git: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let text = String::from_utf8_lossy(&out.stderr).trim().to_string();
    Err(if text.is_empty() {
        format!("{what} failed")
    } else {
        text
    })
}

/// Clones `owner/name` from GitHub into `dest`.
pub fn clone(token: Option<&str>, owner: &str, name: &str, dest: &Path) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let mut cmd = git(token);
    cmd.arg("clone")
        .arg(format!("https://github.com/{owner}/{name}.git"))
        .arg(dest);
    run(cmd, "git clone")
}

/// Pushes `branch` to `origin` and sets it as the upstream.
pub fn push(token: Option<&str>, repo: &Path, branch: &str) -> Result<(), String> {
    let mut cmd = git(token);
    cmd.args(["push", "-u", "origin"])
        .arg(format!("refs/heads/{branch}:refs/heads/{branch}"))
        .current_dir(repo);
    run(cmd, "git push")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_repository_names() {
        let want = Some(("rickvanderplas".to_string(), "clanky".to_string()));
        for text in [
            "rickvanderplas/clanky",
            " github.com/rickvanderplas/clanky ",
            "https://github.com/rickvanderplas/clanky",
            "https://github.com/rickvanderplas/clanky.git",
            "https://github.com/rickvanderplas/clanky/",
            "git@github.com:rickvanderplas/clanky.git",
        ] {
            assert_eq!(parse_repo(text), want, "{text}");
        }
        for text in [
            "clanky",
            "a/b/c",
            "https://gitlab.com/a/b",
            "../x",
            "a/..",
            "owner/na me",
            "",
        ] {
            assert_eq!(parse_repo(text), None, "{text}");
        }
    }

    #[test]
    fn encodes_base64() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"x-access-token:abc"), "eC1hY2Nlc3MtdG9rZW46YWJj");
    }

    #[test]
    fn token_goes_in_env_not_args() {
        let env = auth_env("secret");
        assert!(env
            .iter()
            .any(|(k, v)| k == "GIT_CONFIG_VALUE_0" && v.starts_with("AUTHORIZATION: basic ")));
        assert!(env.iter().all(|(_, v)| !v.contains("secret")));
    }
}

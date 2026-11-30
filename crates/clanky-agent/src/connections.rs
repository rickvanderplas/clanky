//! How Clanky connects to a model, as shown and changed in the settings window.
//!
//! Secrets (the Claude API key) live in the OS keychain through [`SecretStore`], never in
//! settings files. Claude Code keeps its own login: Clanky only checks its status and can
//! open the official `claude auth login` in a terminal.

use crate::module::{background_command, find_program, main_provider, on_path, ANTHROPIC_KEY};
use crate::provider::anthropic::DEFAULT_MODEL;
use crate::provider::openai::DEFAULT_BASE_URL;
use crate::provider::ModelProvider;
use clanky_core::Settings;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

/// Stores secrets by name.
pub trait SecretStore: Send + Sync {
    fn get(&self, name: &str) -> Option<String>;
    /// Stores `value`, or deletes the secret when it is `None`.
    fn set(&self, name: &str, value: Option<&str>) -> Result<(), String>;
}

/// The OS keychain: Keychain on macOS, Credential Manager on Windows, Secret Service on Linux.
pub struct Keychain;

const KEYCHAIN_SERVICE: &str = "clanky";

impl SecretStore for Keychain {
    fn get(&self, name: &str) -> Option<String> {
        keyring::Entry::new(KEYCHAIN_SERVICE, name)
            .ok()?
            .get_password()
            .ok()
    }

    fn set(&self, name: &str, value: Option<&str>) -> Result<(), String> {
        let entry = keyring::Entry::new(KEYCHAIN_SERVICE, name).map_err(|e| e.to_string())?;
        match value {
            Some(v) => entry.set_password(v).map_err(|e| e.to_string()),
            None => match entry.delete_credential() {
                Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
                Err(e) => Err(e.to_string()),
            },
        }
    }
}

/// In-memory secrets for tests and headless use.
#[derive(Default)]
pub struct MemorySecrets(Mutex<HashMap<String, String>>);

impl SecretStore for MemorySecrets {
    fn get(&self, name: &str) -> Option<String> {
        self.0.lock().unwrap().get(name).cloned()
    }

    fn set(&self, name: &str, value: Option<&str>) -> Result<(), String> {
        let mut map = self.0.lock().unwrap();
        match value {
            Some(v) => map.insert(name.to_string(), v.to_string()),
            None => map.remove(name),
        };
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ClaudeCliStatus {
    /// The `claude` executable was found.
    pub installed: bool,
    /// From `claude auth status`; `None` when it could not be checked.
    pub logged_in: Option<bool>,
    /// `--model`: an alias such as `opus` or a full model id; empty uses the CLI default.
    pub model: String,
    /// `--effort`: one of [`CLI_EFFORTS`]; empty uses the CLI default.
    pub effort: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AnthropicStatus {
    /// A key is stored in the keychain.
    pub key_saved: bool,
    /// A key comes from the `ANTHROPIC_API_KEY` environment variable instead.
    pub key_from_env: bool,
    pub model: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LocalStatus {
    pub base_url: String,
    pub model: String,
}

/// Everything the Connections section shows.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ConnectionsView {
    /// `auto`, `claude-cli`, `anthropic` or `openai-compatible`.
    pub provider: String,
    /// The provider in use, if any.
    pub active: Option<String>,
    /// Why no provider is in use.
    pub problem: Option<String>,
    pub claude_cli: ClaudeCliStatus,
    pub anthropic: AnthropicStatus,
    pub local: LocalStatus,
}

/// A change from the settings window; missing fields stay as they are.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ConnectionsUpdate {
    pub provider: Option<String>,
    pub anthropic_model: Option<String>,
    pub local_base_url: Option<String>,
    pub local_model: Option<String>,
    pub claude_cli_model: Option<String>,
    pub claude_cli_effort: Option<String>,
}

/// Effort levels `claude --effort` accepts.
pub const CLI_EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];

pub const PROVIDERS: &[&str] = &["auto", "claude-cli", "anthropic", "openai-compatible"];

type Install = dyn Fn(Result<Arc<dyn ModelProvider>, String>) + Send + Sync;

/// Reads and changes the connection settings and swaps the agent's model when they change.
pub struct ConnectionsService {
    settings: Settings,
    secrets: Arc<dyn SecretStore>,
    install: Box<Install>,
    active: Mutex<Result<String, String>>,
}

impl ConnectionsService {
    /// `install` receives the new main provider (or why there is none) after every change.
    pub fn new(
        settings: Settings,
        secrets: Arc<dyn SecretStore>,
        install: impl Fn(Result<Arc<dyn ModelProvider>, String>) + Send + Sync + 'static,
    ) -> Self {
        let service = Self {
            settings,
            secrets,
            install: Box::new(install),
            active: Mutex::new(Err(String::new())),
        };
        service.apply();
        service
    }

    /// The Claude API key: keychain first, then the environment.
    pub fn api_key(&self) -> Option<String> {
        self.secrets.get(ANTHROPIC_KEY).or_else(env_key)
    }

    /// Rebuilds the provider from the current settings and installs it.
    fn apply(&self) {
        let provider = main_provider(&self.settings, self.api_key());
        *self.active.lock().unwrap() = provider
            .as_ref()
            .map(|p| p.id().to_string())
            .map_err(Clone::clone);
        (self.install)(provider);
    }

    pub fn view(&self) -> ConnectionsView {
        let program = find_program(&self.cli_program());
        let installed = program.is_some();
        let provider = match self.settings.get("provider", String::new()).as_str() {
            "" => "auto".to_string(),
            p => p.to_string(),
        };
        let (active, problem) = match &*self.active.lock().unwrap() {
            Ok(id) => (Some(id.clone()), None),
            Err(why) => (None, Some(why.clone())),
        };
        ConnectionsView {
            provider,
            active,
            problem,
            claude_cli: ClaudeCliStatus {
                installed,
                logged_in: program.as_deref().and_then(cli_logged_in),
                model: self.settings.get("claude_cli_model", String::new()),
                effort: self.settings.get("claude_cli_effort", String::new()),
            },
            anthropic: AnthropicStatus {
                key_saved: self.secrets.get(ANTHROPIC_KEY).is_some(),
                key_from_env: env_key().is_some(),
                model: self
                    .settings
                    .get("anthropic_model", DEFAULT_MODEL.to_string()),
            },
            local: LocalStatus {
                base_url: self
                    .settings
                    .get("local_base_url", DEFAULT_BASE_URL.to_string()),
                model: self.settings.get("local_model", String::new()),
            },
        }
    }

    pub fn update(&self, change: ConnectionsUpdate) -> Result<ConnectionsView, String> {
        let mut data = self.settings.snapshot();
        if let Some(p) = change.provider {
            if !PROVIDERS.contains(&p.as_str()) {
                return Err(format!("unknown provider \"{p}\""));
            }
            let stored = if p == "auto" { String::new() } else { p };
            data.insert("provider".into(), Value::String(stored));
        }
        if let Some(e) = &change.claude_cli_effort {
            if !e.is_empty() && !CLI_EFFORTS.contains(&e.as_str()) {
                return Err(format!("unknown effort \"{e}\""));
            }
        }
        for (key, value) in [
            ("anthropic_model", change.anthropic_model),
            ("local_base_url", change.local_base_url),
            ("local_model", change.local_model),
            ("claude_cli_model", change.claude_cli_model),
            ("claude_cli_effort", change.claude_cli_effort),
        ] {
            if let Some(v) = value {
                data.insert(key.into(), Value::String(v.trim().to_string()));
            }
        }
        self.settings.replace(data).map_err(|e| e.to_string())?;
        self.apply();
        Ok(self.view())
    }

    /// Saves the Claude API key in the keychain; an empty key removes it.
    pub fn set_api_key(&self, key: &str) -> Result<ConnectionsView, String> {
        let key = key.trim();
        self.secrets
            .set(ANTHROPIC_KEY, (!key.is_empty()).then_some(key))?;
        self.apply();
        Ok(self.view())
    }

    /// Opens a terminal running the official `claude auth login`.
    pub fn claude_login(&self) -> Result<(), String> {
        let program = find_program(&self.cli_program())
            .ok_or_else(|| "Claude Code is not installed.".to_string())?;
        open_terminal(&program, &["auth", "login"])
    }

    /// Re-checks everything, e.g. after a login in the terminal.
    pub fn refresh(&self) -> ConnectionsView {
        self.apply();
        self.view()
    }

    fn cli_program(&self) -> String {
        self.settings.get("claude_cli_path", "claude".to_string())
    }
}

fn env_key() -> Option<String> {
    std::env::var("ANTHROPIC_API_KEY")
        .ok()
        .filter(|k| !k.trim().is_empty())
}

fn cli_logged_in(program: &str) -> Option<bool> {
    let out = background_command(program)
        .args(["auth", "status", "--json"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let v: Value = serde_json::from_slice(&out.stdout).ok()?;
    v["loggedIn"].as_bool()
}

fn open_terminal(program: &str, args: &[&str]) -> Result<(), String> {
    let rest = args.join(" ");
    let command = format!("{program} {rest}");
    let result = if cfg!(windows) {
        windows_terminal(program, &rest)
    } else if cfg!(target_os = "macos") {
        // The path may hold spaces; quote it for the shell inside the AppleScript string.
        let shell = format!("'{}' {rest}", program.replace('\'', "'\\\\''"));
        Command::new("osascript")
            .args([
                "-e",
                &format!("tell application \"Terminal\" to do script \"{shell}\""),
                "-e",
                "tell application \"Terminal\" to activate",
            ])
            .spawn()
    } else {
        ["x-terminal-emulator", "gnome-terminal", "konsole", "xterm"]
            .iter()
            .find(|t| on_path(t))
            .map(|t| {
                let mut c = Command::new(t);
                if *t == "gnome-terminal" {
                    c.arg("--");
                } else {
                    c.arg("-e");
                }
                c.arg(program).args(args).spawn()
            })
            .unwrap_or_else(|| {
                Err(std::io::Error::other(format!(
                    "no terminal found; run `{command}` yourself"
                )))
            })
    };
    result
        .map(|_| ())
        .map_err(|e| format!("could not open a terminal: {e}"))
}

/// `start` a new console running the program; raw arguments, because cmd.exe does not
/// understand the escaping Rust uses for quotes.
#[cfg(windows)]
fn windows_terminal(program: &str, rest: &str) -> std::io::Result<std::process::Child> {
    use std::os::windows::process::CommandExt;
    Command::new("cmd")
        .raw_arg(format!(
            "/C start \"Claude Code login\" cmd /K \"\"{program}\" {rest}\""
        ))
        .spawn()
}

#[cfg(not(windows))]
fn windows_terminal(_: &str, _: &str) -> std::io::Result<std::process::Child> {
    unreachable!("only called on Windows")
}

#[cfg(test)]
mod tests {
    use super::*;
    use clanky_core::MemoryStore;

    fn service() -> (ConnectionsService, Arc<Mutex<Vec<Option<String>>>>) {
        let settings = Settings::load("agent", Arc::new(MemoryStore::default())).unwrap();
        settings
            .set("claude_cli_path", "clanky-test-no-such-claude")
            .unwrap();
        let installed = Arc::new(Mutex::new(Vec::new()));
        let log = installed.clone();
        let s = ConnectionsService::new(settings, Arc::new(MemorySecrets::default()), move |p| {
            log.lock().unwrap().push(p.ok().map(|p| p.id().to_string()))
        });
        (s, installed)
    }

    #[test]
    fn switching_providers_reinstalls_the_model() {
        let (s, installed) = service();
        let v = s.view();
        assert_eq!(v.provider, "auto");
        assert!(!v.claude_cli.installed);
        if env_key().is_none() {
            assert_eq!(v.active, None);
            assert!(v.problem.is_some());
        }

        let v = s
            .update(ConnectionsUpdate {
                provider: Some("openai-compatible".into()),
                local_model: Some(" llama3 ".into()),
                ..ConnectionsUpdate::default()
            })
            .unwrap();
        assert_eq!(v.active.as_deref(), Some("openai-compatible"));
        assert_eq!(v.local.model, "llama3");
        assert_eq!(
            installed.lock().unwrap().last().unwrap().as_deref(),
            Some("openai-compatible")
        );
        assert!(s
            .update(ConnectionsUpdate {
                provider: Some("nope".into()),
                ..ConnectionsUpdate::default()
            })
            .is_err());
    }

    #[test]
    fn claude_code_model_and_effort_are_saved_and_checked() {
        let (s, _) = service();
        let v = s
            .update(ConnectionsUpdate {
                claude_cli_model: Some(" opus ".into()),
                claude_cli_effort: Some("high".into()),
                ..ConnectionsUpdate::default()
            })
            .unwrap();
        assert_eq!(
            (v.claude_cli.model.as_str(), v.claude_cli.effort.as_str()),
            ("opus", "high")
        );
        assert!(s
            .update(ConnectionsUpdate {
                claude_cli_effort: Some("extreme".into()),
                ..ConnectionsUpdate::default()
            })
            .is_err());
    }

    #[test]
    fn api_key_goes_to_the_secret_store() {
        let (s, _) = service();
        s.update(ConnectionsUpdate {
            provider: Some("anthropic".into()),
            ..ConnectionsUpdate::default()
        })
        .unwrap();
        let v = s.set_api_key("  sk-test  ").unwrap();
        assert!(v.anthropic.key_saved);
        assert_eq!(v.active.as_deref(), Some("anthropic"));
        assert_eq!(s.api_key().as_deref(), Some("sk-test"));
        let v = s.set_api_key("").unwrap();
        assert!(!v.anthropic.key_saved);
        // The key is never part of what the UI sees.
        assert!(!serde_json::to_string(&v).unwrap().contains("sk-test"));
    }

    #[test]
    fn login_needs_claude_code() {
        let (s, _) = service();
        assert!(s.claude_login().is_err());
    }
}

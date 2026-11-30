//! Clanky's assistant tools, registered in the agent's [`ToolRegistry`] so every model
//! provider gets them: reading the web, web search, opening things, the clipboard, files
//! in allowed folders, notifications and reminders, and the shell.
//!
//! Tools come in groups that can be switched off in Settings, under Tools. What a tool may
//! do follows its [`Effect`](clanky_agent::Effect) and the agent's policy: running a shell
//! command, overwriting, moving or deleting a file are `External`, so Clanky asks first.
//! Files, the clipboard and the shell are for the household's verified adults only.
//!
//! Settings (`tools.json`):
//!
//! | Key | Scope | Meaning |
//! |---|---|---|
//! | `disabled` | shared | Group ids that are switched off |
//! | `search_provider` | shared | `brave`, `tavily`, `searxng`, or empty for none; API keys are in the OS keychain |
//! | `searxng_url` | shared | Address of a SearXNG server |
//! | `file_roots` | device | Folders the file tools may use; default the home folder |
//! | `reminders` | device | Upcoming reminders |

mod common;
pub mod desktop;
pub mod files;
pub mod reminders;
pub mod shell;
pub mod terminal;
pub mod web;

use clanky_agent::{Keychain, SecretStore, ToolRegistry};
use clanky_core::chat::{ChatService, Reply};
use clanky_core::{Context, Module, ModuleError, Settings};
use common::FnTool;
use reminders::Scheduler;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex, RwLock};
use terminal::Terminals;

/// Owner of the tools in the registry.
const OWNER: &str = "tools";

const SHARED_SETTINGS: &[&str] = &["disabled", "search_provider", "searxng_url"];

/// Shows notifications on this computer. The app shell provides one.
pub trait Notifier: Send + Sync {
    fn notify(&self, title: &str, body: &str) -> Result<(), String>;
}

/// What the tools share: settings, secrets and ways to reach the person.
pub struct State {
    settings: Settings,
    secrets: Arc<dyn SecretStore>,
    notifier: RwLock<Option<Arc<dyn Notifier>>>,
    chat: Option<Arc<ChatService>>,
    /// Everything announced, for tests.
    log: Mutex<Vec<String>>,
}

impl State {
    fn new(
        settings: Settings,
        secrets: Arc<dyn SecretStore>,
        chat: Option<Arc<ChatService>>,
    ) -> Self {
        Self {
            settings,
            secrets,
            notifier: RwLock::default(),
            chat,
            log: Mutex::default(),
        }
    }

    #[cfg(test)]
    fn for_tests(roots: Vec<String>) -> Self {
        let store = Arc::new(clanky_core::MemoryStore::default());
        let settings = Settings::load("tools", store).unwrap();
        settings.set("file_roots", roots).unwrap();
        Self::new(
            settings,
            Arc::new(clanky_agent::MemorySecrets::default()),
            None,
        )
    }

    #[cfg(test)]
    fn announced(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }

    /// Allowed folders as set; the home folder until the person picks others.
    pub fn file_roots(&self) -> Vec<String> {
        self.settings
            .get::<Option<Vec<String>>>("file_roots", None)
            .unwrap_or_else(|| {
                common::home()
                    .map(|h| vec![h.display().to_string()])
                    .unwrap_or_default()
            })
    }

    fn notify(&self, title: &str, body: &str) -> Result<(), clanky_agent::ToolError> {
        let notifier = self.notifier.read().unwrap().clone();
        match notifier {
            Some(n) => n.notify(title, body).map_err(clanky_agent::ToolError),
            None => match &self.chat {
                // No notifications here: Clanky says it instead.
                Some(chat) => {
                    chat.say(Reply::text(body.to_string()));
                    Ok(())
                }
                None => Err("notifications are not available here".into()),
            },
        }
    }

    /// Tells the person something unprompted: a notification and a word from Clanky.
    fn announce(&self, text: &str) {
        self.log.lock().unwrap().push(text.to_string());
        if let Some(n) = self.notifier.read().unwrap().clone() {
            let _ = n.notify("Clanky", text);
        }
        if let Some(chat) = &self.chat {
            chat.say(Reply::text(text.to_string()));
        }
    }
}

/// A group of tools that is switched on or off together.
struct Group {
    id: &'static str,
    label: &'static str,
    description: &'static str,
    asks_first: &'static str,
}

const GROUPS: &[Group] = &[
    Group {
        id: "web",
        label: "Read web pages",
        description: "Fetches a page and reads it as plain text.",
        asks_first: "",
    },
    Group {
        id: "search",
        label: "Web search",
        description: "Searches with the service you pick below.",
        asks_first: "",
    },
    Group {
        id: "open",
        label: "Open things",
        description: "Opens links, files and folders, and starts apps.",
        asks_first: "",
    },
    Group {
        id: "clipboard",
        label: "Clipboard",
        description: "Reads and fills your clipboard.",
        asks_first: "",
    },
    Group {
        id: "files",
        label: "Files",
        description: "Reads, lists and writes files in the folders below.",
        asks_first: "Asks before overwriting, moving or deleting. Deleted files go to the bin.",
    },
    Group {
        id: "reminders",
        label: "Notifications and reminders",
        description: "Shows notifications and reminds you later.",
        asks_first: "",
    },
    Group {
        id: "shell",
        label: "Shell commands",
        description: if cfg!(windows) {
            "Runs commands in PowerShell, without a window."
        } else {
            "Runs commands in your shell."
        },
        asks_first: "Asks before every command.",
    },
    Group {
        id: "terminal",
        label: "Shared terminal",
        description: "Types and reads in the tabs of the terminal window, where you see it all.",
        asks_first: "Asks before every command. Never types in a tab you closed to him.",
    },
];

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GroupView {
    pub id: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    /// When Clanky asks first, in words; empty when he never does.
    pub asks_first: &'static str,
    pub enabled: bool,
    /// Tool names in the group.
    pub tools: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SearchView {
    /// `brave`, `tavily`, `searxng`, or empty.
    pub provider: String,
    pub searxng_url: String,
    /// The chosen service needs an API key.
    pub needs_key: bool,
    pub key_saved: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ToolsView {
    pub groups: Vec<GroupView>,
    pub search: SearchView,
    pub file_roots: Vec<String>,
}

/// A change from the settings window; missing fields stay as they are.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ToolsUpdate {
    /// Switches a group on or off; needs `enabled`.
    pub group: Option<String>,
    pub enabled: Option<bool>,
    pub search_provider: Option<String>,
    pub searxng_url: Option<String>,
    pub file_roots: Option<Vec<String>>,
}

/// Shows and changes the tools; provided by the `tools` module.
pub struct ToolsService {
    state: Arc<State>,
    registry: Arc<ToolRegistry>,
    scheduler: Arc<Scheduler>,
    terminals: Arc<Terminals>,
}

impl ToolsService {
    fn new(
        state: Arc<State>,
        registry: Arc<ToolRegistry>,
        scheduler: Arc<Scheduler>,
        terminals: Arc<Terminals>,
    ) -> Self {
        Self {
            state,
            registry,
            scheduler,
            terminals,
        }
    }

    fn disabled(&self) -> Vec<String> {
        self.state.settings.get("disabled", Vec::new())
    }

    fn group_tools(&self, id: &str) -> Vec<FnTool> {
        let state = self.state.clone();
        match id {
            "web" => vec![web::fetch_tool()],
            "search" => vec![web::search_tool(state)],
            "open" => desktop::tools(),
            "clipboard" => desktop::clipboard_tools(),
            "files" => files::tools(state),
            "reminders" => reminders::tools(state, self.scheduler.clone()),
            "shell" => vec![shell::tool()],
            "terminal" => terminal::tools(self.terminals.clone()),
            _ => Vec::new(),
        }
    }

    /// Registers the tools of every enabled group, and the clock.
    fn apply(&self) -> Result<(), String> {
        self.registry.remove_owned_by(OWNER);
        self.registry.register(OWNER, reminders::clock_tool())?;
        let disabled = self.disabled();
        for g in GROUPS
            .iter()
            .filter(|g| !disabled.iter().any(|d| d == g.id))
        {
            for tool in self.group_tools(g.id) {
                self.registry.register(OWNER, tool)?;
            }
        }
        Ok(())
    }

    /// Re-reads the settings, e.g. after another device changed them.
    pub fn reload(&self) -> Result<ToolsView, String> {
        self.apply()?;
        Ok(self.view())
    }

    pub fn view(&self) -> ToolsView {
        use clanky_agent::Tool;
        let disabled = self.disabled();
        let provider: String = self.state.settings.get("search_provider", String::new());
        let key = web::key_name(&provider);
        ToolsView {
            groups: GROUPS
                .iter()
                .map(|g| GroupView {
                    id: g.id,
                    label: g.label,
                    description: g.description,
                    asks_first: g.asks_first,
                    enabled: !disabled.iter().any(|d| d == g.id),
                    tools: self
                        .group_tools(g.id)
                        .iter()
                        .map(|t| t.spec().name.clone())
                        .collect(),
                })
                .collect(),
            search: SearchView {
                needs_key: key.is_some(),
                key_saved: key.is_some_and(|k| self.state.secrets.get(k).is_some()),
                searxng_url: self.state.settings.get("searxng_url", String::new()),
                provider,
            },
            file_roots: self.state.file_roots(),
        }
    }

    pub fn update(&self, change: ToolsUpdate) -> Result<ToolsView, String> {
        let s = &self.state.settings;
        let io = |e: std::io::Error| e.to_string();
        if let (Some(group), Some(on)) = (&change.group, change.enabled) {
            if !GROUPS.iter().any(|g| g.id == group) {
                return Err(format!("unknown tool group \"{group}\""));
            }
            let mut disabled = self.disabled();
            disabled.retain(|d| d != group);
            if !on {
                disabled.push(group.clone());
            }
            s.set("disabled", disabled).map_err(io)?;
        }
        if let Some(p) = change.search_provider {
            let p = p.trim().to_string();
            if !p.is_empty() && !web::PROVIDERS.contains(&p.as_str()) {
                return Err(format!("unknown search service \"{p}\""));
            }
            s.set("search_provider", p).map_err(io)?;
        }
        if let Some(url) = change.searxng_url {
            s.set("searxng_url", url.trim()).map_err(io)?;
        }
        if let Some(roots) = change.file_roots {
            let mut clean: Vec<String> = Vec::new();
            for r in roots.iter().map(|r| r.trim()).filter(|r| !r.is_empty()) {
                if !common::expand_home(r).is_dir() {
                    return Err(format!("{r} is not a folder"));
                }
                if !clean.iter().any(|c| c == r) {
                    clean.push(r.to_string());
                }
            }
            s.set("file_roots", clean).map_err(io)?;
        }
        self.reload()
    }

    /// Saves the API key of the chosen search service in the keychain; empty removes it.
    pub fn set_search_key(&self, key: &str) -> Result<ToolsView, String> {
        let provider: String = self.state.settings.get("search_provider", String::new());
        let name = web::key_name(&provider)
            .ok_or_else(|| "pick a search service that uses a key first".to_string())?;
        let key = key.trim();
        self.state
            .secrets
            .set(name, (!key.is_empty()).then_some(key))?;
        Ok(self.view())
    }

    /// Installs how notifications are shown; without one, Clanky says them in the chat.
    pub fn set_notifier(&self, notifier: Option<Arc<dyn Notifier>>) {
        *self.state.notifier.write().unwrap() = notifier;
    }
}

pub struct ToolsModule {
    secrets: Arc<dyn SecretStore>,
    scheduler: Arc<Scheduler>,
    terminals: Arc<Terminals>,
}

impl ToolsModule {
    /// Keeps search API keys in the OS keychain.
    pub fn new() -> Self {
        Self::with_secrets(Arc::new(Keychain))
    }

    pub fn with_secrets(secrets: Arc<dyn SecretStore>) -> Self {
        Self {
            secrets,
            scheduler: Arc::default(),
            terminals: Arc::default(),
        }
    }
}

impl Default for ToolsModule {
    fn default() -> Self {
        Self::new()
    }
}

impl Module for ToolsModule {
    fn id(&self) -> &'static str {
        OWNER
    }

    fn name(&self) -> &'static str {
        "Tools"
    }

    fn depends_on(&self) -> &'static [&'static str] {
        &["agent", "chat"]
    }

    fn setup(&mut self, ctx: &Context) -> Result<(), ModuleError> {
        ctx.settings.share(SHARED_SETTINGS);
        let registry = ctx.require::<ToolRegistry>()?;
        let chat = ctx.services.get::<ChatService>();
        let state = Arc::new(State::new(ctx.settings.clone(), self.secrets.clone(), chat));
        self.scheduler = Arc::default();
        let service = ToolsService::new(
            state.clone(),
            registry,
            self.scheduler.clone(),
            self.terminals.clone(),
        );
        service.apply().map_err(ModuleError)?;
        ctx.provide(self.terminals.clone())?;
        let scheduler = self.scheduler.clone();
        std::thread::Builder::new()
            .name("clanky-reminders".into())
            .spawn(move || scheduler.run(&state))?;
        ctx.provide(Arc::new(service))
    }

    fn teardown(&mut self, ctx: &Context) {
        self.scheduler.stop();
        self.terminals.close_all();
        if let Some(registry) = ctx.services.get::<ToolRegistry>() {
            registry.remove_owned_by(OWNER);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn service() -> ToolsService {
        let state = Arc::new(State::for_tests(vec![]));
        ToolsService::new(
            state,
            Arc::new(ToolRegistry::new()),
            Arc::default(),
            Arc::default(),
        )
    }

    fn names(s: &ToolsService) -> Vec<String> {
        s.registry.specs().into_iter().map(|t| t.name).collect()
    }

    #[test]
    fn registers_every_group_and_switches_them_off() {
        let s = service();
        s.apply().unwrap();
        let all = names(&s);
        for t in [
            "clock_now",
            "web_fetch",
            "web_search",
            "os_open",
            "clipboard_read",
            "file_delete",
            "reminder_set",
            "shell_run",
            "terminal_run",
            "terminal_read",
        ] {
            assert!(all.iter().any(|n| n == t), "{t} missing from {all:?}");
        }
        let view = s
            .update(ToolsUpdate {
                group: Some("shell".into()),
                enabled: Some(false),
                ..Default::default()
            })
            .unwrap();
        assert!(!names(&s).contains(&"shell_run".to_string()));
        let shell = view.groups.iter().find(|g| g.id == "shell").unwrap();
        assert!(!shell.enabled);
        assert_eq!(shell.tools, ["shell_run"]);
        s.update(ToolsUpdate {
            group: Some("shell".into()),
            enabled: Some(true),
            ..Default::default()
        })
        .unwrap();
        assert!(names(&s).contains(&"shell_run".to_string()));
        assert!(s
            .update(ToolsUpdate {
                group: Some("nope".into()),
                enabled: Some(true),
                ..Default::default()
            })
            .is_err());
    }

    #[test]
    fn search_settings_and_keys() {
        let s = service();
        assert!(s.set_search_key("k").is_err());
        let v = s
            .update(ToolsUpdate {
                search_provider: Some("brave".into()),
                ..Default::default()
            })
            .unwrap();
        assert!(v.search.needs_key && !v.search.key_saved);
        assert!(s.set_search_key("secret").unwrap().search.key_saved);
        assert!(!s.set_search_key("").unwrap().search.key_saved);
        let v = s
            .update(ToolsUpdate {
                search_provider: Some("searxng".into()),
                searxng_url: Some(" https://search.local ".into()),
                ..Default::default()
            })
            .unwrap();
        assert!(!v.search.needs_key);
        assert_eq!(v.search.searxng_url, "https://search.local");
        assert!(s
            .update(ToolsUpdate {
                search_provider: Some("bing".into()),
                ..Default::default()
            })
            .is_err());
    }

    #[test]
    fn file_roots_must_be_folders() {
        let s = service();
        let dir = std::env::temp_dir().display().to_string();
        let v = s
            .update(ToolsUpdate {
                file_roots: Some(vec![dir.clone(), dir.clone(), " ".into()]),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(v.file_roots, [dir]);
        assert!(s
            .update(ToolsUpdate {
                file_roots: Some(vec!["/no/such/folder/clanky".into()]),
                ..Default::default()
            })
            .is_err());
    }
}

//! The `agent` module: provides the shared [`ToolRegistry`], [`Directory`] and
//! [`MemoryStore`] services, registers the built-in memory tools, and installs the agent
//! as the chat's [`Brain`].
//!
//! Settings (`agent.json`):
//!
//! | Key | Default | Meaning |
//! |---|---|---|
//! | `provider` | auto | `anthropic`, `openai-compatible`, `claude-cli`, or empty to pick the first that is configured, in that order |
//! | `anthropic_model` | `claude-opus-5-5` | Claude API model; the key is in the OS keychain, or `ANTHROPIC_API_KEY` |
//! | `effort` | `medium` | Claude API effort |
//! | `local_base_url` | `http://localhost:11434/v1` | OpenAI-compatible server (Ollama default) |
//! | `local_model` | empty | Model name on that server; empty disables the local provider |
//! | `claude_cli_path` | `claude` | Claude Code executable for the `claude-cli` provider |
//! | `claude_cli_model` | empty | `--model` for Claude Code: an alias such as `opus` or a full model id |
//! | `claude_cli_effort` | empty | `--effort` for Claude Code: `low` to `max`; empty uses the CLI default |
//! | `owner_name` | empty | The owner's name; empty means Clanky doesn't know it |
//! | `owner_address` | empty | What Clanky calls the owner, e.g. a nickname or "sir"; empty uses the name |
//! | `owner_formality` | `informal` | `informal` (je, du, tu) or `formal` (u, Sie, vous) |
//! | `persona` | butler, see [`crate::agent::PERSONA`] | Clanky's character (kept short on purpose) |

use crate::agent::{Agent, AgentConfig, StatusSink, Turn, PERSONA};
use crate::artifact::{self, ArtifactService, ArtifactStore, InMemoryArtifacts};
use crate::bridge::ToolBridges;
use crate::confirm::{CardConfirmer, Confirmations};
use crate::connections::{ConnectionsService, Keychain, SecretStore};
use crate::identity::{Directory, Principal, UserId};
use crate::memory::{InMemoryStore, MemoryStore, RecallTool, RememberTool};
use crate::message::Message;
use crate::profile::{self, ProfileService};
use crate::project::ProjectId;
use crate::project::{InMemoryProjects, ProjectService, ProjectStore};
use crate::provider::anthropic::AnthropicConfig;
use crate::provider::claude_cli::ClaudeCliConfig;
use crate::provider::openai::{OpenAiConfig, DEFAULT_BASE_URL};
use crate::provider::{
    AnthropicProvider, ClaudeCliProvider, ModelProvider, OpenAiCompatibleProvider,
};
use crate::sqlite::{ChatHistoryStore, SqliteStore};
use crate::thread::{
    self, Limits, Runner, Thread, ThreadId, ThreadManager, ThreadRunner, ThreadStore,
};
use crate::tool::ToolRegistry;
use crate::usage::{InMemoryUsage, UsageNames, UsageService, UsageStore};
use clanky_core::chat::{Author, Brain, BrainRequest, ChatService, Inbound, Reply, ReplyStream};
use clanky_core::status::StatusService;
use clanky_core::{Context, Module, ModuleError, Settings};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

/// Settings that are the same on every device (ADR 0004). The local model server and
/// the Claude Code path stay per device, because they point at this machine.
const SHARED_SETTINGS: &[&str] = &[
    "provider",
    "anthropic_model",
    "effort",
    "claude_cli_model",
    "claude_cli_effort",
    "owner_name",
    "owner_address",
    "owner_formality",
    "persona",
    "threads_per_project",
    "threads_total",
];

/// Channels that run on this machine; a message without a speaker there is the local user.
pub const LOCAL_CHANNELS: &[&str] = &["desktop"];

/// Answers chat messages with the agent. `/project` picks the project a conversation
/// runs in until the project UI exists.
pub struct AgentBrain {
    agent: Arc<Agent>,
    projects: Option<Arc<ProjectService>>,
    threads: Option<Arc<ThreadManager>>,
    /// Open project per (conversation, user).
    open: Mutex<HashMap<(String, UserId), ProjectId>>,
}

impl AgentBrain {
    pub fn new(agent: Arc<Agent>) -> Self {
        Self {
            agent,
            projects: None,
            threads: None,
            open: Mutex::default(),
        }
    }

    pub fn with_projects(mut self, projects: Arc<ProjectService>) -> Self {
        self.projects = Some(projects);
        self
    }

    /// Lets Clanky orchestrate threads in project chats and see their updates.
    pub fn with_threads(mut self, threads: Arc<ThreadManager>) -> Self {
        self.threads = Some(threads);
        self
    }

    /// Handles `/project`, `/project new <name>`, `/project off` and `/project <name>`.
    fn project_command(&self, inbound: &Inbound, args: &str) -> String {
        let Some(projects) = &self.projects else {
            return "Projects are not available here.".into();
        };
        let who = self
            .agent
            .principal(&inbound.channel, inbound.speaker.as_deref());
        let key = (inbound.conversation_id.clone(), who.user.clone());
        let mut open = self.open.lock().unwrap();
        let args = args.trim();
        if let Some(name) = args.strip_prefix("new ") {
            return match projects.create(&who, name) {
                Ok(p) => {
                    open.insert(key, p.id);
                    format!("Created \"{}\". We're in it now.", p.name)
                }
                Err(e) => format!("Couldn't create it: {e}."),
            };
        }
        if args == "off" {
            open.remove(&key);
            return "Left the project.".into();
        }
        let list = projects.list(&who, false);
        if args.is_empty() {
            if list.is_empty() {
                return "No projects yet. Start one with /project new <name>.".into();
            }
            let names: Vec<&str> = list.iter().map(|p| p.name.as_str()).collect();
            let current = open
                .get(&key)
                .and_then(|id| list.iter().find(|p| p.id == *id))
                .map(|p| format!(" Now in \"{}\".", p.name))
                .unwrap_or_default();
            return format!("Projects: {}.{current}", names.join(", "));
        }
        match list.iter().find(|p| p.name.eq_ignore_ascii_case(args)) {
            Some(p) => {
                open.insert(key, p.id);
                format!("Now in \"{}\".", p.name)
            }
            None => format!("No project called \"{args}\"."),
        }
    }
}

impl Brain for AgentBrain {
    fn reply(
        &self,
        request: BrainRequest<'_>,
        stream: &mut dyn ReplyStream,
    ) -> Result<Reply, String> {
        let inbound = request.inbound;
        let text = inbound.text.trim();
        if let Some(args) = text
            .strip_prefix("/project")
            .filter(|rest| rest.is_empty() || rest.starts_with(' '))
        {
            return Ok(Reply::text(self.project_command(inbound, args)));
        }
        let who = self
            .agent
            .principal(&inbound.channel, inbound.speaker.as_deref());
        let project = self
            .open
            .lock()
            .unwrap()
            .get(&(inbound.conversation_id.clone(), who.user.clone()))
            .copied();
        // Thread updates since the last message in this project, for the orchestrator.
        let updates = match (&self.threads, project) {
            (Some(threads), Some(p)) => {
                let lines: Vec<String> = threads
                    .take_updates(p)
                    .into_iter()
                    .map(|u| format!("- thread {}: {}", u.thread, u.text))
                    .collect();
                (!lines.is_empty()).then(|| {
                    format!(
                        "Thread updates since the last message:\n{}",
                        lines.join("\n")
                    )
                })
            }
            _ => None,
        };
        // A conversation picked up again from the chat history, e.g. after a restart:
        // the agent hasn't seen it yet, so it starts from what the bubble shows.
        if project.is_none() && request.history.len() > 1 {
            let earlier = &request.history[..request.history.len() - 1];
            self.agent.seed(
                &who.user,
                &inbound.conversation_id,
                earlier
                    .iter()
                    .map(|m| match m.author {
                        Author::You => Message::user(m.text.clone()),
                        Author::Clanky => Message::Assistant {
                            text: m.text.clone(),
                            tool_calls: Vec::new(),
                            raw: None,
                        },
                    })
                    .collect(),
            );
        }
        let turn = Turn {
            project,
            thread: None,
            context: updates.as_deref(),
            conversation_id: &inbound.conversation_id,
            channel: &inbound.channel,
            speaker: inbound.speaker.as_deref(),
            text: &inbound.text,
        };
        self.agent
            .run_turn(turn, &mut |t| stream.delta(t))
            .map(|outcome| Reply::text(outcome.text))
            .map_err(|e| e.to_string())
    }
}

/// Runs thread steps with Clanky's own agent loop, as the person who started the thread.
pub struct ClankyRunner {
    agent: Arc<Agent>,
}

impl ClankyRunner {
    pub fn new(agent: Arc<Agent>) -> Self {
        Self { agent }
    }
}

impl ThreadRunner for ClankyRunner {
    fn run(&self, thread: &Thread, input: &str) -> Result<String, String> {
        let conversation = format!("thread-{}", thread.id);
        let turn = Turn {
            conversation_id: &conversation,
            channel: "thread",
            speaker: None,
            text: input,
            project: Some(thread.project),
            thread: Some(thread.id),
            context: Some(&format!(
                "You are working in the thread \"{}\". Do the work and end with a short \
                 result. Keep your checklist with thread_progress: post it when you start \
                 and update it as each step completes. Use thread_ask when the person must \
                 decide. The person may write to you directly in this thread.",
                thread.title
            )),
        };
        self.agent
            .run_turn_as(&thread.started_by, turn, &mut |_| {})
            .map(|o| o.text)
            .map_err(|e| e.to_string())
    }
}

/// One line in a project chat.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ProjectChatLine {
    /// "you", "clanky" or "update" (a thread report).
    pub author: &'static str,
    pub text: String,
    /// The thread an update, or Clanky's summary of one, is about.
    pub thread: Option<u64>,
}

/// What Clanky reads in place of a message when he speaks up on his own.
const AUTO_TURN: &str = "[No message from the person: threads reported, see the context. \
    Tell the person what matters in one or two short sentences: what finished, failed or \
    needs them, and what they should do, if anything. Don't repeat what you said before. \
    Fix what you can yourself, such as resuming a thread that failed for a passing reason.]";

/// Turns Clanky may take on his own in a row before he waits for the person; keeps a
/// thread and the orchestrator from nudging each other forever.
const MAX_AUTO_TURNS: u32 = 3;

/// The project chat in the projects window: the person talks to Clanky as orchestrator.
pub struct ProjectChat {
    agent: RwLock<Option<Arc<Agent>>>,
    threads: Arc<ThreadManager>,
    lines: Mutex<HashMap<ProjectId, Vec<ProjectChatLine>>>,
    log: Option<Arc<dyn ThreadStore>>,
    /// One turn at a time per project, the person's or Clanky's own.
    turns: Mutex<HashMap<ProjectId, Arc<Mutex<()>>>>,
    /// Turns Clanky took on his own since the person last wrote, per project.
    streak: Mutex<HashMap<ProjectId, u32>>,
}

impl ProjectChat {
    pub fn new(threads: Arc<ThreadManager>) -> Self {
        Self {
            agent: RwLock::default(),
            threads,
            lines: Mutex::default(),
            log: None,
            turns: Mutex::default(),
            streak: Mutex::default(),
        }
    }

    fn turn_lock(&self, project: ProjectId) -> Arc<Mutex<()>> {
        self.turns
            .lock()
            .unwrap()
            .entry(project)
            .or_default()
            .clone()
    }

    /// The updates the orchestrator has not seen, as context for its next turn.
    fn pending_updates(&self, project: ProjectId) -> Option<(String, Vec<u64>)> {
        let updates = self.threads.take_updates(project);
        if updates.is_empty() {
            return None;
        }
        let lines: Vec<String> = updates
            .iter()
            .map(|u| format!("- thread {}: {}", u.thread, u.text))
            .collect();
        let mut threads: Vec<u64> = updates.iter().map(|u| u.thread.0).collect();
        threads.dedup();
        Some((
            format!(
                "Thread updates since the last message:\n{}",
                lines.join("\n")
            ),
            threads,
        ))
    }

    /// Keeps the chat lines in `log`, so they survive a restart and can sync.
    pub fn with_log(mut self, log: Arc<dyn ThreadStore>) -> Self {
        self.log = Some(log);
        self
    }

    /// The lines of a project, read from the log the first time.
    fn loaded<'a>(
        &self,
        lines: &'a mut HashMap<ProjectId, Vec<ProjectChatLine>>,
        project: ProjectId,
    ) -> &'a mut Vec<ProjectChatLine> {
        lines.entry(project).or_insert_with(|| {
            let Some(log) = &self.log else {
                return Vec::new();
            };
            log.chat_lines(project)
                .into_iter()
                .filter_map(|v| {
                    let author = match v["author"].as_str()? {
                        "you" => "you",
                        "clanky" => "clanky",
                        "update" => "update",
                        _ => return None,
                    };
                    Some(ProjectChatLine {
                        author,
                        text: v["text"].as_str()?.to_string(),
                        thread: v["thread"].as_u64(),
                    })
                })
                .collect()
        })
    }

    fn set_agent(&self, agent: Option<Arc<Agent>>) {
        *self.agent.write().unwrap() = agent;
    }

    pub fn lines(&self, project: ProjectId) -> Vec<ProjectChatLine> {
        let mut lines = self.lines.lock().unwrap();
        self.loaded(&mut lines, project).clone()
    }

    fn push(&self, project: ProjectId, line: ProjectChatLine) {
        if let Some(log) = &self.log {
            log.add_chat_line(project, &serde_json::json!(line));
        }
        let mut lines = self.lines.lock().unwrap();
        self.loaded(&mut lines, project).push(line);
    }

    /// Records a thread update as a plain line in the project chat.
    pub fn report(&self, update: &crate::thread::ThreadUpdate) {
        self.push(
            update.project,
            ProjectChatLine {
                author: "update",
                text: update.text.clone(),
                thread: Some(update.thread.0),
            },
        );
    }

    /// A thread finished, failed or needs the person: Clanky reads the update and tells
    /// the person what matters, in the background. Without a model, or after
    /// [`MAX_AUTO_TURNS`] turns of his own in a row, the update shows as a plain line.
    pub fn react(self: &Arc<Self>, update: &crate::thread::ThreadUpdate) {
        let agent = self.agent.read().unwrap().clone();
        let streak = {
            let mut s = self.streak.lock().unwrap();
            let n = s.entry(update.project).or_default();
            *n += 1;
            *n
        };
        let (Some(agent), true) = (agent, streak <= MAX_AUTO_TURNS) else {
            // The update stays unseen, so the person's next turn still reads it.
            self.report(update);
            return;
        };
        let Some(thread) = self.threads.get(update.thread) else {
            self.report(update);
            return;
        };
        let (me, update) = (self.clone(), update.clone());
        std::thread::spawn(move || {
            let project = update.project;
            let lock = me.turn_lock(project);
            let _turn = lock.lock().unwrap();
            // A turn that ran meanwhile may have read the update already.
            let Some((context, threads)) = me.pending_updates(project) else {
                return;
            };
            let conversation = format!("project-{project}");
            let turn = Turn {
                conversation_id: &conversation,
                channel: "projects",
                speaker: None,
                text: AUTO_TURN,
                project: Some(project),
                thread: None,
                context: Some(&context),
            };
            match agent.run_turn_as(&thread.started_by, turn, &mut |_| {}) {
                Ok(o) if !o.text.trim().is_empty() => me.push(
                    project,
                    ProjectChatLine {
                        author: "clanky",
                        text: o.text,
                        thread: (threads.len() == 1).then(|| threads[0]),
                    },
                ),
                _ => me.report(&update),
            }
        });
    }

    /// Sends the person's message and returns Clanky's answer. Blocks for the whole turn.
    pub fn send(&self, who: &Principal, project: ProjectId, text: &str) -> Result<String, String> {
        let agent = self
            .agent
            .read()
            .unwrap()
            .clone()
            .ok_or("no model is connected yet")?;
        let text = text.trim();
        if text.is_empty() {
            return Err("the message is empty".into());
        }
        let lock = self.turn_lock(project);
        let _turn = lock.lock().unwrap();
        self.streak.lock().unwrap().insert(project, 0);
        self.push(
            project,
            ProjectChatLine {
                author: "you",
                text: text.to_string(),
                thread: None,
            },
        );
        let updates = self.pending_updates(project).map(|(context, _)| context);
        let conversation = format!("project-{project}");
        let turn = Turn {
            conversation_id: &conversation,
            channel: "projects",
            speaker: None,
            text,
            project: Some(project),
            thread: None,
            context: updates.as_deref(),
        };
        // The thread tools may pass this message on word for word, as the person's.
        self.threads.set_citable(project, Some((who, text)));
        let reply = agent
            .run_turn_as(who, turn, &mut |_| {})
            .map(|o| o.text)
            .map_err(|e| e.to_string());
        self.threads.set_citable(project, None);
        let reply = reply?;
        self.push(
            project,
            ProjectChatLine {
                author: "clanky",
                text: reply.clone(),
                thread: None,
            },
        );
        Ok(reply)
    }
}

/// Explains how to connect a model while none is configured.
struct SetupBrain(String);

impl Brain for SetupBrain {
    fn reply(&self, _: BrainRequest<'_>, _: &mut dyn ReplyStream) -> Result<Reply, String> {
        Ok(Reply::text(format!(
            "I don't have a brain yet: {} Connect one in Settings, under Connections.",
            self.0
        )))
    }
}

struct StatusAdapter(Arc<StatusService>);

impl StatusSink for StatusAdapter {
    fn set(&self, status: clanky_core::status::Status) {
        self.0.set(status);
    }
}

fn non_empty(s: String) -> Option<String> {
    let s = s.trim().to_string();
    (!s.is_empty()).then_some(s)
}

fn local_provider(settings: &Settings) -> Option<Arc<dyn ModelProvider>> {
    let model = non_empty(settings.get("local_model", String::new()))?;
    Some(Arc::new(OpenAiCompatibleProvider::new(OpenAiConfig {
        base_url: settings.get("local_base_url", DEFAULT_BASE_URL.to_string()),
        model,
        api_key: None,
    })))
}

/// Keychain name of the Claude API key.
pub const ANTHROPIC_KEY: &str = "anthropic-api-key";

/// A command for a background process. On Windows it gets no console window: without this,
/// every check of Claude Code flashes a terminal on screen.
pub fn background_command(program: &str) -> std::process::Command {
    #[allow(unused_mut)]
    let mut command = std::process::Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// True if `program` is an existing path or can be found on `PATH`.
pub fn on_path(program: &str) -> bool {
    find_in_path(program).is_some()
}

const EXTS: &[&str] = if cfg!(windows) {
    &[".exe", ".cmd", ".bat"]
} else {
    &[""]
};

fn find_in_path(program: &str) -> Option<PathBuf> {
    if program.contains(['/', '\\']) {
        let path = PathBuf::from(program);
        return path.is_file().then_some(path);
    }
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths).find_map(|dir| in_dir(&dir, program))
}

fn in_dir(dir: &Path, program: &str) -> Option<PathBuf> {
    EXTS.iter()
        .map(|e| dir.join(format!("{program}{e}")))
        .find(|p| p.is_file())
}

/// Where installers put programs without always adding the folder to `PATH`: the native
/// Claude Code installer (`~/.local/bin`), its older local install, npm globals and Homebrew.
fn known_dirs() -> Vec<PathBuf> {
    let home =
        std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    let mut dirs = Vec::new();
    if let Some(home) = &home {
        dirs.push(home.join(".local").join("bin"));
        dirs.push(home.join(".claude").join("local"));
    }
    if cfg!(windows) {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            dirs.push(PathBuf::from(appdata).join("npm"));
        }
    } else {
        if let Some(home) = &home {
            dirs.push(home.join(".npm-global").join("bin"));
        }
        dirs.push("/opt/homebrew/bin".into());
        dirs.push("/usr/local/bin".into());
    }
    dirs
}

/// Finds `program` as given, on `PATH`, or in the usual install folders. Checked on every
/// call, so a fresh install is found without restarting Clanky.
pub fn find_program(program: &str) -> Option<String> {
    find_in_path(program)
        .or_else(|| {
            (!program.contains(['/', '\\']))
                .then(|| known_dirs().iter().find_map(|d| in_dir(d, program)))
                .flatten()
        })
        .map(|p| p.to_string_lossy().into_owned())
}

/// Picks the main provider from the settings and the Claude API key, if any.
pub fn main_provider(
    settings: &Settings,
    api_key: Option<String>,
) -> Result<Arc<dyn ModelProvider>, String> {
    let choice = settings.get("provider", String::new());
    let api_key = api_key.and_then(non_empty);
    let cli_path = settings.get("claude_cli_path", "claude".to_string());

    let anthropic = |key: String| -> Arc<dyn ModelProvider> {
        let mut config = AnthropicConfig::new(key);
        config.model = settings.get("anthropic_model", config.model.clone());
        config.effort = non_empty(settings.get("effort", "medium".to_string()));
        Arc::new(AnthropicProvider::new(config))
    };
    let found_cli = find_program(&cli_path);
    let claude_cli = || -> Arc<dyn ModelProvider> {
        Arc::new(ClaudeCliProvider::new(ClaudeCliConfig {
            program: found_cli.clone().unwrap_or_else(|| cli_path.clone()),
            model: non_empty(settings.get("claude_cli_model", String::new())),
            effort: non_empty(settings.get("claude_cli_effort", String::new())),
        }))
    };

    match choice.as_str() {
        "anthropic" => api_key
            .map(anthropic)
            .ok_or_else(|| "the Claude API needs an API key.".to_string()),
        "openai-compatible" => {
            local_provider(settings).ok_or_else(|| "no local model is set.".to_string())
        }
        "claude-cli" => Ok(claude_cli()),
        "" | "auto" => api_key
            .map(anthropic)
            .or_else(|| local_provider(settings))
            .or_else(|| found_cli.is_some().then(claude_cli))
            .ok_or_else(|| "no model is configured.".to_string()),
        other => Err(format!("unknown provider \"{other}\".")),
    }
}

/// Memories, projects, artifacts, usage and, with a database, threads.
type Stores = (
    Arc<dyn MemoryStore>,
    Arc<dyn ProjectStore>,
    Arc<dyn ArtifactStore>,
    Arc<dyn UsageStore>,
    Option<Arc<dyn ThreadStore>>,
    Option<Arc<SqliteStore>>,
);

/// Project and thread names for the usage breakdown.
struct Names {
    projects: Arc<dyn ProjectStore>,
    threads: Arc<ThreadManager>,
}

impl UsageNames for Names {
    fn project(&self, id: ProjectId) -> Option<String> {
        self.projects.get(id).map(|p| p.name)
    }

    fn thread(&self, id: ThreadId) -> Option<(String, String)> {
        let t = self.threads.get(id)?;
        let agent = match t.runner {
            Runner::Clanky => "Clanky".to_string(),
            Runner::Coding { backend } => match backend.as_str() {
                "claude" | "claude-code" => "Claude Code".to_string(),
                "codex" => "Codex".to_string(),
                other => other.to_string(),
            },
        };
        Some((t.title, agent))
    }
}

pub struct AgentModule {
    tools: Arc<ToolRegistry>,
    secrets: Arc<dyn SecretStore>,
    /// SQLite file for memories and projects; `None` keeps them in memory only.
    database: Option<PathBuf>,
}

impl AgentModule {
    /// Keeps secrets in the OS keychain.
    pub fn new() -> Self {
        Self::with_secrets(Arc::new(Keychain))
    }

    pub fn with_secrets(secrets: Arc<dyn SecretStore>) -> Self {
        Self {
            tools: Arc::new(ToolRegistry::new()),
            secrets,
            database: None,
        }
    }

    /// Stores memories and projects in the SQLite file at `path`.
    pub fn with_database(mut self, path: PathBuf) -> Self {
        self.database = Some(path);
        self
    }

    /// The SQLite store, or in-memory stores when there is no database or it fails to open.
    fn stores(&self) -> Stores {
        if let Some(path) = &self.database {
            match SqliteStore::open(path) {
                Ok(db) => {
                    let db = Arc::new(db);
                    return (
                        db.clone(),
                        db.clone(),
                        db.clone(),
                        db.clone(),
                        Some(db.clone()),
                        Some(db),
                    );
                }
                Err(e) => eprintln!(
                    "[clanky] agent: cannot open {}: {e}; memories are not saved",
                    path.display()
                ),
            }
        }
        (
            Arc::new(InMemoryStore::new()),
            Arc::new(InMemoryProjects::new()),
            Arc::new(InMemoryArtifacts::new()),
            Arc::new(InMemoryUsage::default()),
            None,
            None,
        )
    }
}

impl Default for AgentModule {
    fn default() -> Self {
        Self::new()
    }
}

impl Module for AgentModule {
    fn id(&self) -> &'static str {
        "agent"
    }

    fn name(&self) -> &'static str {
        "Agent"
    }

    fn depends_on(&self) -> &'static [&'static str] {
        &["status", "chat"]
    }

    fn setup(&mut self, ctx: &Context) -> Result<(), ModuleError> {
        ctx.settings.share(SHARED_SETTINGS);
        let directory = Arc::new(Directory::with_owner(
            profile::owner(&ctx.settings),
            LOCAL_CHANNELS,
        ));
        let profiles = ProfileService::new(ctx.settings.clone(), directory.clone());
        let (memory, project_store, artifact_store, usage_store, thread_store, database) =
            self.stores();
        // The database itself, for sync (ADR 0004).
        if let Some(db) = &database {
            ctx.provide(db.clone())?;
        }
        let usage = Arc::new(UsageService::new(usage_store));
        let project_names = project_store.clone();
        self.tools
            .register(ctx.id, RememberTool::new(memory.clone()))?;
        self.tools
            .register(ctx.id, RecallTool::new(memory.clone()))?;
        let projects = Arc::new(
            ProjectService::new(project_store, memory.clone())
                .with_artifacts(artifact_store.clone()),
        );
        let artifacts = Arc::new(ArtifactService::new(artifact_store, projects.clone()));
        for tool in artifact::tools(artifacts.clone()) {
            self.tools.register(ctx.id, tool)?;
        }

        let limits = Limits {
            per_project: ctx.settings.get("threads_per_project", 3),
            total: ctx.settings.get("threads_total", 4),
        };
        let threads = match &thread_store {
            Some(store) => ThreadManager::with_store(projects.clone(), limits, store.clone()),
            None => ThreadManager::new(projects.clone(), limits),
        };
        for tool in thread::tools(threads.clone()) {
            self.tools.register(ctx.id, tool)?;
        }
        usage.set_names(Arc::new(Names {
            projects: project_names,
            threads: threads.clone(),
        }));

        let chat = ctx.require::<ChatService>()?;
        // The bubble's conversations go into the database too, so they sync.
        if let Some(db) = database {
            let owner = directory.resolve(LOCAL_CHANNELS[0], None).user;
            chat.set_archive(Arc::new(ChatHistoryStore::new(db, owner)));
        }
        let status = ctx.require::<StatusService>()?;
        let mut project_chat = ProjectChat::new(threads.clone());
        if let Some(store) = thread_store {
            project_chat = project_chat.with_log(store);
        }
        let project_chat = Arc::new(project_chat);
        {
            // Tell the person when a thread finishes, fails or needs them.
            let (chat, pc) = (chat.clone(), project_chat.clone());
            threads.on_update(move |u| {
                pc.react(u);
                chat.say(Reply::text(u.text.clone()));
            });
        }
        // Tools that need a yes from the person ask through this; the shell installs the
        // prompt.
        let confirmations = Arc::new(Confirmations::new());
        // Inside a project Clanky asks with a card in the thread or project chat.
        confirmations.set_in_projects(Some(Arc::new(CardConfirmer::new(&threads))));
        // The `code` module installs its MCP server here, so Claude Code gets the tools.
        let bridges = Arc::new(ToolBridges::default());
        let bridge = bridges.clone();
        let settings = ctx.settings.clone();
        let confirm = confirmations.clone();
        let (tools, dir, mem, projs, thr, use_, pc) = (
            self.tools.clone(),
            directory.clone(),
            memory.clone(),
            projects.clone(),
            threads.clone(),
            usage.clone(),
            project_chat.clone(),
        );
        let install = move |provider: Result<Arc<dyn ModelProvider>, String>| match provider {
            Ok(provider) => {
                let make = || {
                    let mut agent =
                        Agent::new(provider.clone(), tools.clone(), dir.clone(), mem.clone())
                            .with_projects(projs.clone())
                            .with_confirmer(confirm.clone())
                            .with_bridge(bridge.clone())
                            .with_usage(use_.clone())
                            .with_config(AgentConfig {
                                persona: non_empty(settings.get("persona", String::new()))
                                    .unwrap_or_else(|| PERSONA.to_string()),
                                ..AgentConfig::default()
                            });
                    if let Some(local) = local_provider(&settings) {
                        agent = agent.with_local_provider(local);
                    }
                    agent
                };
                // Threads run in the background and leave the avatar's status alone.
                thr.set_runner("clanky", Arc::new(ClankyRunner::new(Arc::new(make()))));
                pc.set_agent(Some(Arc::new(make())));
                let agent = make().with_status(Arc::new(StatusAdapter(status.clone())));
                chat.set_brain(Arc::new(
                    AgentBrain::new(Arc::new(agent))
                        .with_projects(projs.clone())
                        .with_threads(thr.clone()),
                ));
            }
            Err(why) => {
                pc.set_agent(None);
                chat.set_brain(Arc::new(SetupBrain(why)));
            }
        };
        let connections =
            ConnectionsService::new(ctx.settings.clone(), self.secrets.clone(), install);
        ctx.provide(Arc::new(connections))?;

        ctx.provide(self.tools.clone())?;
        ctx.provide(confirmations)?;
        ctx.provide(bridges)?;
        ctx.provide(directory)?;
        ctx.provide(Arc::new(profiles))?;
        ctx.provide(projects)?;
        ctx.provide(artifacts)?;
        ctx.provide(threads)?;
        ctx.provide(usage)?;
        ctx.provide(project_chat)?;
        ctx.provide(Arc::new(memory))
    }

    fn teardown(&mut self, ctx: &Context) {
        self.tools.remove_owned_by(ctx.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::{Formality, Role, User};
    use clanky_core::MemoryStore as SettingsMemory;

    fn settings(pairs: &[(&str, &str)]) -> Settings {
        let s = Settings::load("agent", Arc::new(SettingsMemory::default())).unwrap();
        for (k, v) in pairs {
            s.set(k, v.to_string()).unwrap();
        }
        s
    }

    #[test]
    fn picks_explicit_providers() {
        let api = settings(&[("provider", "anthropic")]);
        assert!(main_provider(&api, None).is_err());
        assert_eq!(
            main_provider(&api, Some("key".into())).unwrap().id(),
            "anthropic"
        );
        let local = settings(&[("provider", "openai-compatible"), ("local_model", "llama")]);
        assert_eq!(
            main_provider(&local, None).unwrap().id(),
            "openai-compatible"
        );
        let cli = settings(&[("provider", "claude-cli")]);
        assert_eq!(main_provider(&cli, None).unwrap().id(), "claude-cli");
        assert!(main_provider(&settings(&[("provider", "openai-compatible")]), None).is_err());
        assert!(main_provider(&settings(&[("provider", "nope")]), None).is_err());
    }

    #[test]
    fn finds_programs_in_known_folders() {
        let home = std::env::temp_dir().join(format!("clanky-home-{}", std::process::id()));
        let bin = home.join(".local").join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let name = "clanky-test-claude";
        let file = bin.join(format!("{name}{}", EXTS[0]));
        std::fs::write(&file, "").unwrap();
        let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        let old = std::env::var_os(var);
        std::env::set_var(var, &home);
        let found = find_program(name);
        match old {
            Some(v) => std::env::set_var(var, v),
            None => std::env::remove_var(var),
        }
        let _ = std::fs::remove_dir_all(&home);
        assert_eq!(found, Some(file.to_string_lossy().into_owned()));
        assert_eq!(find_program("clanky-test-no-such-program"), None);
    }

    struct Sink;

    impl ReplyStream for Sink {
        fn delta(&mut self, _: &str) {}
    }

    #[test]
    fn project_command_creates_switches_and_scopes_turns() {
        use crate::memory::InMemoryStore;
        use crate::provider::{MockProvider, ModelResponse};
        let directory = Arc::new(Directory::with_owner(
            User {
                id: UserId::new("owner"),
                display_name: "Sam".into(),
                role: Role::Owner,
                local_only: false,
                address: String::new(),
                formality: Formality::Informal,
            },
            LOCAL_CHANNELS,
        ));
        let memory: Arc<dyn MemoryStore> = Arc::new(InMemoryStore::new());
        let projects = Arc::new(ProjectService::new(
            Arc::new(InMemoryProjects::new()),
            memory.clone(),
        ));
        let provider = Arc::new(MockProvider::new([ModelResponse {
            text: "Hi.".into(),
            ..ModelResponse::default()
        }]));
        let agent = Agent::new(
            provider.clone(),
            Arc::new(ToolRegistry::new()),
            directory,
            memory,
        )
        .with_projects(projects.clone());
        let brain = AgentBrain::new(Arc::new(agent)).with_projects(projects);
        let say = |text: &str| {
            let inbound = Inbound {
                conversation_id: "c1".into(),
                channel: "desktop".into(),
                speaker: None,
                text: text.into(),
            };
            let request = BrainRequest {
                inbound: &inbound,
                history: &[],
            };
            brain.reply(request, &mut Sink).unwrap().text
        };

        assert!(say("/project").starts_with("No projects yet"));
        assert_eq!(
            say("/project new Clanky"),
            "Created \"Clanky\". We're in it now."
        );
        assert_eq!(say("/project"), "Projects: Clanky. Now in \"Clanky\".");
        assert_eq!(say("hello"), "Hi.");
        assert!(provider.requests()[0].system.contains("project \"Clanky\""));
        assert_eq!(say("/project off"), "Left the project.");
        assert_eq!(say("/project clanky"), "Now in \"Clanky\".");
        assert_eq!(say("/project Nope"), "No project called \"Nope\".");
    }

    #[test]
    fn a_resumed_chat_starts_from_its_history() {
        use crate::memory::InMemoryStore;
        use crate::provider::{MockProvider, ModelResponse};
        use clanky_core::chat::ChatMessage;
        let directory = Arc::new(Directory::with_owner(
            User {
                id: UserId::new("owner"),
                display_name: "Sam".into(),
                role: Role::Owner,
                local_only: false,
                address: String::new(),
                formality: Formality::Informal,
            },
            LOCAL_CHANNELS,
        ));
        let reply = || ModelResponse {
            text: "Sure.".into(),
            ..ModelResponse::default()
        };
        let provider = Arc::new(MockProvider::new([reply(), reply()]));
        let agent = Agent::new(
            provider.clone(),
            Arc::new(ToolRegistry::new()),
            directory,
            Arc::new(InMemoryStore::new()),
        );
        let brain = AgentBrain::new(Arc::new(agent));
        let line = |id, author, text: &str| ChatMessage {
            id,
            author,
            text: text.into(),
        };
        let history = [
            line(1, Author::Clanky, "Morning."),
            line(2, Author::You, "Remember the garage"),
            line(3, Author::Clanky, "Noted."),
            line(4, Author::You, "What did I say?"),
        ];
        let inbound = Inbound {
            conversation_id: "desktop-7".into(),
            channel: "desktop".into(),
            speaker: None,
            text: "What did I say?".into(),
        };
        let ask = |history: &[ChatMessage]| {
            brain
                .reply(
                    BrainRequest {
                        inbound: &inbound,
                        history,
                    },
                    &mut Sink,
                )
                .unwrap();
        };
        ask(&history);
        let sent = &provider.requests()[0].messages;
        // The greeting is dropped: a conversation starts with you.
        assert_eq!(sent.len(), 3);
        assert!(matches!(&sent[0], Message::User { text, .. } if text == "Remember the garage"));
        // Seeding happens once; the agent keeps its own history after that.
        ask(&history);
        assert_eq!(provider.requests()[1].messages.len(), 5);
    }

    #[test]
    fn clanky_sums_up_thread_reports_and_then_waits_for_the_person() {
        use crate::memory::InMemoryStore;
        use crate::project::{InMemoryProjects, ProjectService};
        use crate::provider::{MockProvider, ModelResponse};
        use crate::thread::{Limits, Runner, ThreadState};
        use crate::tool::ToolRegistry;
        use std::time::{Duration, Instant};

        let directory = Arc::new(Directory::with_owner(
            User {
                id: UserId::new("owner"),
                display_name: "Sam".into(),
                role: Role::Owner,
                local_only: false,
                address: String::new(),
                formality: Formality::Informal,
            },
            &["desktop"],
        ));
        let owner = directory.resolve("desktop", None);
        let memory: Arc<dyn MemoryStore> = Arc::new(InMemoryStore::new());
        let projects = Arc::new(ProjectService::new(
            Arc::new(InMemoryProjects::new()),
            memory.clone(),
        ));
        let project = projects.create(&owner, "Clanky").unwrap().id;
        let threads = ThreadManager::new(projects.clone(), Limits::default());
        struct Done;
        impl ThreadRunner for Done {
            fn run(&self, _: &Thread, _: &str) -> Result<String, String> {
                Ok("All done.".into())
            }
        }
        threads.set_runner("clanky", Arc::new(Done));
        let provider = Arc::new(MockProvider::default());
        let agent = Agent::new(
            provider.clone(),
            Arc::new(ToolRegistry::new()),
            directory,
            memory,
        )
        .with_projects(projects);
        let chat = Arc::new(ProjectChat::new(threads.clone()));
        chat.set_agent(Some(Arc::new(agent)));
        let pc = chat.clone();
        threads.on_update(move |u| pc.react(u));

        let wait_for = |n: usize| {
            let start = Instant::now();
            while chat.lines(project).len() < n {
                assert!(start.elapsed() < Duration::from_secs(5), "no line came");
                std::thread::sleep(Duration::from_millis(5));
            }
            chat.lines(project)
        };
        let run = |title: &str| {
            threads
                .spawn(&owner, project, title, "do it", Runner::Clanky)
                .unwrap();
        };

        provider.push(Ok(ModelResponse {
            text: "Notes is done; nothing needed from you.".into(),
            ..ModelResponse::default()
        }));
        run("Notes");
        let lines = wait_for(1);
        assert_eq!(lines[0].author, "clanky");
        assert!(lines[0].thread.is_some());
        let asked = &provider.requests()[0];
        assert!(format!("{asked:?}").contains("Thread updates since"));

        // A failing model leaves the plain update.
        run("Dates");
        let lines = wait_for(2);
        assert_eq!(lines[1].author, "update");

        // After a few turns of his own he waits for the person.
        for i in 0..3 {
            provider.push(Ok(ModelResponse {
                text: format!("Turn {i}."),
                ..ModelResponse::default()
            }));
        }
        run("One");
        wait_for(3);
        run("Two");
        let lines = wait_for(4);
        assert_eq!(lines[3].author, "update");
        assert!(threads
            .list(&owner, project)
            .iter()
            .all(|t| t.state == ThreadState::Done));
    }
}

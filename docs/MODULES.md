# Modules

Everything Clanky can do lives in a Rust module. The kernel (`clanky-core`) starts modules in dependency order, gives them shared services and cleans them up. Modules never reference each other; they communicate through **services** (requests and commands) and **events** (notifications).

## Adding a module

1. Write the module in `crates/clanky-core/src/<name>.rs` (or in its own crate under `crates/`):

   ```rust
   use clanky_core::{Context, Module, ModuleError};
   use clanky_core::status::{StatusChanged, StatusService};
   use std::sync::Arc;

   pub struct WeatherService { /* ... */ }

   pub struct WeatherModule;

   impl Module for WeatherModule {
       fn id(&self) -> &'static str { "weather" }          // kebab-case; also the settings file name
       fn name(&self) -> &'static str { "Weather" }
       fn depends_on(&self) -> &'static [&'static str] { &["status"] }
       fn setup(&mut self, ctx: &Context) -> Result<(), ModuleError> {
           let _status = ctx.require::<StatusService>()?;
           ctx.events.subscribe::<StatusChanged>(|e| { /* ... */ });
           let city: String = ctx.settings.get("city", "Amsterdam".to_string());
           ctx.provide(Arc::new(WeatherService { /* ... */ }))
       }
   }
   ```

2. Register it in `build_kernel` in `src-tauri/src/lib.rs`. Order does not matter.
3. Does the UI need it? Add commands in `src-tauri/src/bridge.rs` (and to `generate_handler!`), plus the matching function in `src/bridge.ts`.

## What a module gets (`Context`)

| Field | Purpose |
|---|---|
| `events` | `subscribe::<E>()` and `publish(e)`; any type can be an event. |
| `services` / `provide` / `require` | Offer and use services, by type. |
| `settings` | Module-scoped settings (`get`, `set`), stored as `<config>/settings/<id>.json`. |

## Error handling

- If `setup` fails (or panics), only that module and the modules depending on it are skipped. Everything else keeps running.
- A panic in an event handler does not stop other handlers.
- `Kernel::list()` (in the UI: command `modules_list`) shows `running`, `failed`, `skipped` or `stopped` per module, with a reason.

## Exposing a module to the AI

Modules can offer tools to the agent harness through the `ToolRegistry` service. See [ADR 0001](adr/0001-agent-harness.md).

## Current modules

| Module | Does |
|---|---|
| `preferences` | What you set in the settings window (`preferences.json`). Service `PreferencesService` (`get`, `set`, `update`); event `PreferencesChanged` (UI: `prefs:changed`). Values are validated in Rust; the shell applies window and login settings, the UI applies size, fps and chat options. |
| `status` | Tracks the status (`idle`, `thinking`, `needs_you`, ...; see `overlay/STATUSES.md`). `done` and `error` revert after 3 s. Service `StatusService`, event `StatusChanged`. |
| `avatar` | Picks the animation for each status from the sprite manifest. Service `AvatarService`; the UI receives an `AvatarView` through the `avatar:view` event. |
| `presence` | Plays `greeting` when the overlay starts and when Clanky wakes up; switches to `sleeping` after the idle time set in preferences (5 min by default). Clicks and typing in the overlay, and any work status, count as activity. Service `PresenceService`. |
| `chat` | The conversation in the chat bubble. Service `ChatService` (`send`, `say`, `acknowledge`, `set_brain`); events `ChatChanged` (UI: `chat:view`) and `ChatNudge` (UI: `chat:nudge`). Replies come from a `Brain`; until the AI backend exists, `EchoBrain` repeats what you said. |
| `agent` | Multi-user agent harness (crate `clanky-agent`). Services `ToolRegistry`, `Directory` (users and identities), `MemoryStore` and `ProjectService` (projects with instructions, sources, members and their own memory; see [ADR 0003](adr/0003-projects-and-artifacts.md)), `ArtifactService` (versioned HTML, Markdown, SVG, Mermaid and code outputs), `ThreadManager` (background threads in a project, steered by Clanky; at most `threads_per_project` (3) and `threads_total` (4) work at once); built-in tools `memory_remember`, `memory_recall` and `artifact_create`, `artifact_update`, `artifact_read`, `artifact_list`, and `thread_spawn`, `thread_message`, `thread_list`, `thread_read`, `thread_stop`, `thread_ask`. Memories, projects and artifacts are stored in `clanky.db` (SQLite) in the app data folder. In the chat, `/project` lists projects, `/project new <name>` creates one, `/project <name>` opens one and `/project off` leaves it. Installs the agent as the chat's brain, using the Claude API (`ANTHROPIC_API_KEY`), a local OpenAI-compatible model or Claude Code (`claude -p`); settings in `agent.json`, see `crates/clanky-agent/src/module.rs`. Service `Confirmations`: the shell installs the prompt for tools that ask first (a native dialog on desktop); without one, they are declined. See [ADR 0001](adr/0001-agent-harness.md). |
| `tools` | Assistant tools for every model (crate `clanky-tools`), in groups that can be switched off in Settings → Tools: `web_fetch` (page as plain text), `web_search` (Brave, Tavily or SearXNG; keys in the OS keychain), `os_open` and `app_launch`, `clipboard_read`/`clipboard_write`, `file_read`/`file_list`/`file_write` and, asking first, `file_replace`/`file_move`/`file_delete` (to the bin) inside allowed folders, `notify` and `reminder_set`/`reminder_list`/`reminder_cancel`, and `shell_run` (PowerShell on Windows, login shell elsewhere; always asks first, no console window). `clock_now` is always on. Files, the clipboard and the shell are for verified adults only. Service `ToolsService`; settings in `tools.json`, see `crates/clanky-tools/src/lib.rs`. |
| `code` | Coding harness (crate `clanky-code`, [ADR 0002](adr/0002-coding-harness-and-github.md)). Service `CodeService` runs external coding agents (Claude Code via `claude -p`, Codex and goose over ACP) in one git worktree and branch per task, asks Clanky's policy about every action they take, and ends each run with a summary checked against the diff and the tests. Serves Clanky's tools to the agents over a local MCP server. Tools `code_task`, `code_status`, `code_cancel`; the UI is the Code tab of each project in the Workspace window (tray menu). Settings in `code.json`, see `crates/clanky-code/src/module.rs`. |
| `github` | The GitHub account (crate `clanky-github`, [ADR 0002](adr/0002-coding-harness-and-github.md)). Sign in with the Clanky GitHub App through the device flow, or with a fine-grained token, in Settings → Connections; the token lives in the OS keychain and is never synced or handed to a model or coding agent. Service `GitHubService`: clones a GitHub repository added as a project source into `~/code/<name>`, and pushes an accepted coding task's branch and opens its pull request (workspace: Open pull request). Git gets the token through `GIT_CONFIG_*` environment variables, never on a command line. The app's client ID is built in (`CLANKY_GITHUB_CLIENT_ID`), and `client_id`/`app_slug` in `github.json` override it. |

## Plugging in a brain

The AI backend connects through one trait in `clanky_core::chat`:

```rust
pub trait Brain: Send + Sync {
    fn reply(&self, request: BrainRequest<'_>, stream: &mut dyn ReplyStream)
        -> Result<Reply, String>;
}
```

- `request.inbound` says who is speaking (`speaker`, `None` for the local owner), in which conversation and over which channel. `request.history` is the conversation so far.
- `reply` runs on its own background thread, so it may block. An async brain drives its future to completion here.
- Call `stream.delta(text)` to show the reply while it is written. The returned `Reply` text is final and replaces the streamed text; its `suggestions` become reply chips.
- An `Err` or a panic shows up in the chat as an error message; Clanky's status turns to `error`.

Install it from a module that depends on `chat`: `ctx.require::<ChatService>()?.set_brain(Arc::new(MyBrain))`.

# ADR 0001: Multi-user agent harness

- Status: accepted
- Date: 2026-11-29

## Context

Clanky should become an AI agent harness: an agent loop that can call tools (the modules), remember things and act on the user's behalf. More than one person will talk to Clanky. Behaviour, memory, permissions and context must depend on **who** is speaking. No AI model or service has been chosen yet, so the design must be provider-agnostic. The core must stay UI-free so it can also back the iOS app later.

The chat pop-up adds the `Brain` trait in `clanky-core` (`chat.rs`). The harness implements `Brain` and installs itself with `ChatService::set_brain` from its module setup (depends on `chat`). `Inbound` already carries `conversation_id`, `channel` and `speaker` (`None` = local owner), which feed the identity resolver below. The harness keeps its own per-user history; the `history` passed by the chat UI is only a fallback.

## Decision overview

```
 channel (chat pop-up, voice, iOS, ...)
      │  Inbound { channel, session, speaker claim, text }
      ▼
 identity resolver ──► Principal { user, role, assurance }
      ▼
 session (per user + channel) ──► context builder
      │                             persona + memory + history + allowed tools
      ▼
 agent loop ◄──► ModelProvider (Claude API, OpenAI-compatible / local, ...)
      │  tool call
      ▼
 policy check (allow / confirm / deny) ──► Tool (from a module) ──► audit log
```

### 1. Crate layout

A new crate `crates/clanky-agent` holds the harness and depends on `clanky-core`. `clanky-core` stays small; the agent crate brings HTTP and storage dependencies. The harness is started as a regular `Module` (`id: "agent"`), so it follows the existing kernel lifecycle.

The harness API is synchronous: one turn runs on its own thread (the chat `Brain::reply` already runs off the UI thread), providers use a blocking HTTP client and report streamed text through a callback. This keeps the crate free of an async runtime. The headless server (see 11) can run turns on a thread pool.

### 2. Agent loop

One turn:

1. Resolve the speaker to a `Principal` (see 5).
2. Load the session and build the context: base persona, the user's profile and preferences, relevant memories, recent history, and only the tools this principal may use.
3. Call the provider (streaming). Text is streamed to the channel.
4. On tool calls: check policy, run allowed tools, append the results, go to 3.
5. Stop on a final answer, on the step limit (default 8) or on the token/time budget. A user can cancel a turn at any time.

The loop publishes `StatusChanged` events (`thinking`, `working`, `needs_you` when a confirmation is pending, `error`), so the avatar follows what the agent does without extra wiring.

### 3. Model providers

```rust
pub trait ModelProvider: Send + Sync {
    fn id(&self) -> &str;
    fn complete(
        &self,
        req: &ModelRequest,
        on_text: &mut dyn FnMut(&str), // streamed text deltas
    ) -> Result<ModelResponse, ProviderError>;
}
```

`ModelRequest` uses our own neutral types (messages, tool specs, tool calls), so no provider type leaks into the loop. Planned adapters:

- `anthropic`: Claude API.
- `openai-compatible`: covers local runtimes (Ollama, LM Studio, llama.cpp server) and other hosted APIs with one adapter.
- `claude-cli`: the user's own Claude Code CLI (`claude -p --output-format stream-json`) with their own login. Claude Code runs its own loop, so it cannot call Clanky's tools; it gets its own read-only `WebFetch` and `WebSearch` when `web_fetch` and `web_search` are on, and the rest waits for Clanky's MCP server (ADR 0002). The user's Claude Code settings, hooks and MCP servers are not loaded for these calls.
- `mock`: scripted responses for tests.

Assistant turns keep the provider's own content blocks (for Claude: thinking blocks and their signatures) and replay them verbatim to the same provider. The system prompt is stable per user; per-turn context such as recalled memories is attached to the user message and stored with it, so the history stays append-only. When old turns are dropped, replayed blocks are stripped.

Model choice is a setting with a per-user override, so for example a guest can be routed to a local model.

### 4. Tools on top of the module system

```rust
pub struct ToolSpec {
    pub name: String,          // "<module>_<action>", e.g. "status_set"
    pub description: String,
    pub input_schema: Value,   // JSON Schema
    pub effect: Effect,        // Read | Write | External | Sensitive
}

pub trait Tool: Send + Sync {
    fn spec(&self) -> &ToolSpec;
    fn call(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput, ToolError>;
}
```

The agent module provides a `ToolRegistry` service. Any module that wants to be usable by the AI registers its tools in `setup`:

```rust
ctx.require::<ToolRegistry>()?.register(ctx.id, MyTool::new())?;
```

Tool names use only `a-z0-9_-` (at most 64 characters) so every provider accepts them. A module removes its tools with `remove_owned_by` in `teardown`. `ToolContext` carries the `Principal`, so a tool always knows on whose behalf it runs. External tool servers (MCP) can later be added as an adapter that turns remote tools into `Tool`s.

### 5. Who is speaking

Every inbound message carries a `channel` and an optional identity claim. The resolver maps it to a `Principal`:

```rust
pub struct Principal {
    pub user: UserId,          // or the built-in guest user
    pub role: Role,            // Owner | Member | Child | Guest
    pub assurance: Assurance,  // Verified | Claimed | Unknown
}
```

- `Identity` records link `(channel, external id)` to a user, e.g. the desktop owner, a paired device, later a chat or voice id.
- **Paired devices** (decided for v1): the owner creates a one-time pairing code in settings and picks the user it belongs to. The device exchanges it for a device token, kept in the device keychain; the server keeps only a hash. A request with a valid device token is `Verified` for that user. Tokens can be revoked per device.
- **Assurance** says how sure Clanky is. A desktop session of the device owner or a PIN/biometric unlock is `Verified`. "Hi, it's Rick" in a shared voice channel is only `Claimed`.
- Unknown speakers become the guest user with no private memory and read-only tools.
- Switching users within a conversation is explicit and starts a new session, so context never carries over between people.

### 6. Profiles

A user profile holds display name, role, language, tone/persona overrides, model preference and enabled modules. The owner manages profiles in settings.

### 7. Permissions

Effective rights are `role ∩ assurance ∩ tool effect`, evaluated on every tool call:

| Effect | Owner (verified) | Member (verified) | Child | Guest / claimed |
|---|---|---|---|---|
| Read | allow | allow | allow | allow (non-personal only) |
| Write | allow | allow | confirm | deny |
| External (send, buy, post) | confirm | confirm | deny | deny |
| Sensitive (secrets, other users, settings) | confirm | deny | deny | deny |

The owner can override per user and per tool (allow / confirm / deny), everywhere or limited to one project (for example a repository, so a confirmation can be answered with "always in this project"). A `Claimed` identity never gets more than guest rights for Write and above. Confirmations surface in the chat pop-up (`needs_you`).

### 8. Memory

Three scopes: **private** (one user), **household** (shared by all members) and **system** (Clanky's own notes, no personal data).

- Facts: short statements the agent saves through a `memory.remember` tool, or the user asks to save. Each has a scope, source and timestamp.
- Conversation history per session, summarised when it grows.
- Retrieval: full-text search (SQLite FTS5) first. Embeddings can be added later behind the same interface without changing callers.
- Users can view, edit and delete their memories; deleting a user removes all of their private data.

Isolation is enforced in the storage layer: every memory and history query takes a `UserScope` value derived from the `Principal`, so code cannot read another user's private data by accident. Household writes require a verified member or owner.

### 9. Storage

- One SQLite database in the app data directory (`rusqlite`, bundled): users, identities, sessions, messages, memories (+ FTS5), permission overrides, audit log.
- API keys and PINs go to the OS keychain (`keyring`), never to settings JSON or the database. PINs are stored hashed.
- Encryption at rest (SQLCipher) is an option for later; it adds a key-management question, so it is not part of the first version.
- Usage: every model call is stored in `usage` (time, provider, model, user, project, thread, conversation, duration, input/output/cache tokens, cost). Each provider reports its own numbers: the Claude API gives tokens and Clanky prices them at list price; Claude Code (`claude -p`) gives tokens and the API-equivalent cost in its `result` line; a local model gives tokens only. Claude Code also reports the plan's 5-hour and weekly windows (`rate_limit_event`: utilization, reset time, status); Clanky keeps the last one in `usage_limits`. Clanky only reads what the official CLI prints: no unofficial endpoints and no reuse of its credentials.

### 10. Privacy and safety

Clanky adds as little as possible on top of the connected model or agent: a short persona, who is speaking, and recalled memories. Safety comes from the permission model in code (sections 5 to 8), not from extra prompt instructions.


- Nothing personal is committed to the repo; profiles and memories exist only on the user's device.
- With a cloud provider the current context is sent to that provider. A per-user "local only" setting forces a local model.
- Tool output and fetched content are passed to the model as data, never as instructions. Write and External actions in a turn that read untrusted content always need confirmation.
- Every tool call is written to the audit log (who, what, result), visible to the owner.

### 11. Where it runs

`clanky-agent` is a library without transport. Two hosts use it:

- **Embedded**: the desktop app runs the harness in-process (default, works offline with a local model).
- **Headless service** (`clanky-server`, later): the same harness behind an authenticated API (HTTPS + WebSocket for streaming) on an always-on machine, for example a home server. Desktop and iOS connect to it, so all users and devices share one set of profiles and memories.

The desktop app can switch between "this device" and "connect to server". Storage and identity code is identical in both hosts.

## Decisions taken

1. **Model providers**: `anthropic` (Claude API) and `openai-compatible` (local runtimes) from the start, plus `claude-cli` (Claude Code with the user's own login). Users marked local-only always use the local model.
2. **Speaker identification v1**: desktop owner, explicit profile switch with a PIN, and paired devices.
3. **Runtime**: embedded in the desktop app and as a headless service.

## Plan

1. Skeleton of `clanky-agent`: neutral message/tool types, `ModelProvider` with a mock, `ToolRegistry`, identity resolution, permission policy, scoped memory interface, agent loop with step limit and status events. In-memory stores. Fully unit-tested.
2. `anthropic` and `openai-compatible` providers, `Brain` implementation for the chat pop-up, SQLite storage, private memory.
3. Profiles UI, PIN switching, confirmations in the chat pop-up, audit log.
4. `clanky-server` with device pairing, household memory, desktop "connect to server" mode.

## Consequences

- Modules become AI-usable by registering tools; nothing else changes in the module contract.
- HTTP, storage and other heavier dependencies stay out of `clanky-core`.
- Per-user isolation is a storage-level rule, which makes the store API stricter than a plain key/value store.

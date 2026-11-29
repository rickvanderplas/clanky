# ADR 0002: Coding harness, dev module and GitHub integration

- Status: accepted
- Date: 2026-11-29
- Builds on: [ADR 0001](0001-agent-harness.md) (multi-user agent harness, `clanky-agent`)

## Context

Clanky should be a development partner, not only an assistant: read a repository, change code, run builds and tests, and open pull requests. ADR 0001 gives us an agent loop, a `ModelProvider` trait, a `ToolRegistry` with effects (`Read | Write | External | Sensitive`), per-user permissions and an audit log. The overlay plan (`docs/overlay/`) already watches Claude Code sessions.

Two questions:

1. **Coding harness**: who runs the edit/run/test loop? Build it ourselves, or drive an existing coding agent?
2. **GitHub**: how does Clanky authenticate and act on GitHub, and how does it learn about events (CI, reviews)?

Criteria: fit with Rust and `clanky-agent`, multi-user rights, sandboxing and safety, provider independence (Claude API and local models), license (Clanky is AGPL-3.0-only), maturity, cost. Rick works on Windows, so native Windows support matters.

## Options: coding harness

| Option | Language / license | Integration | Sandbox | Providers | Notes |
|---|---|---|---|---|---|
| **Codex CLI** (OpenAI) | Rust, Apache-2.0 | `codex app-server` (JSON-RPC over stdio: threads, turns, approvals, sandbox per thread), `codex exec --json`, ACP adapter `codex-acp`, MCP server mode | Native: Seatbelt (macOS), Landlock/seccomp (Linux), native Windows sandbox | OpenAI by default; configurable providers incl. OpenAI-compatible/local | Most complete open-source harness; Rust, so its internals are readable and reusable |
| **Claude Code / Claude Agent SDK** (Anthropic) | Closed binary; SDKs for TypeScript and Python | `claude -p --output-format stream-json`, Agent SDK, ACP adapter `claude-agent-acp`, hooks | OS sandbox on macOS/Linux; not native on Windows | Claude only (API, Bedrock, Vertex) | Strongest coding results in practice. Terms: third-party products must use API keys; an end user may run the **unmodified** binary with their own subscription. Must not be bundled or modified without commercial terms |
| **goose** (Linux Foundation, ex-Block) | Rust, Apache-2.0 | Native ACP agent, MCP for all tools | No OS sandbox of its own | Many, incl. Ollama | Open governance; general agent, less tuned for coding |
| **OpenHands** | Python, MIT (core) | Agent SDK, REST/WebSocket server, native ACP agent | Docker/remote runtime per session | Any via LiteLLM | Strong isolation, but heavy (Python + Docker) for a desktop app |
| **Aider** | Python, Apache-2.0 | CLI / Python scripting only, no ACP | None (git is the safety net) | Many | Mature for edit-commit loops, weakest to embed |
| **Own Rust implementation** | ours, AGPL | Native `Tool`s in `clanky-agent` | We build it | All via `ModelProvider` | Full control, but edit formats, context management and sandboxing are years of work to get right |

Protocols:

- **ACP (Agent Client Protocol)**: JSON-RPC over stdio between a client (editor, Clanky) and a coding agent. Sessions, prompts, streamed updates, tool-call permission requests, file and terminal access through the client. Official Rust crate `agent-client-protocol` (Apache-2.0). Supported by Codex and Claude Code (via adapters), goose, OpenHands, Gemini CLI and others; not by Aider.
- **MCP**: how agents get tools. Already planned in ADR 0001 as a `Tool` adapter.

## Decision: coding harness

**Clanky orchestrates; existing coding agents do the coding, over ACP.**

1. `clanky-agent` gets an **ACP client** (crate `agent-client-protocol`) and a `coding` module. A coding agent runs as a child process; Clanky is its client. Because it is a separate process behind a protocol, no proprietary or differently licensed code is linked into Clanky (AGPL stays clean; Apache-2.0 crates are compatible).
2. **Backends**, selectable per user and per task:
   - **Codex** (default): open source, Rust, native sandbox on all three desktop OSes including Windows, works with local models. Via `codex-acp`; `codex app-server` is the fallback if ACP misses something we need.
   - **Claude Code** (opt-in): driven directly through its own headless CLI, using the user's own installed, unmodified Claude Code and the user's own login (subscription or API key). Clanky never ships or patches the binary. See "Claude Code via the CLI" below. `claude-agent-acp` is a secondary route if we want one ACP code path for everything.
   - **goose**: fully open fallback, and the route for local-only users.
3. The Clanky agent loop exposes one high-level tool (tool names follow ADR 0001: `<module>_<action>`, `[a-z0-9_-]`), `code_task { repo, goal, backend? }` (effect `Write`), plus `code_status` / `code_cancel`. The coding agent gets the detailed work; Clanky keeps the conversation, memory and permissions.
4. **ACP permission requests map onto ADR 0001 policy.** Every request from the coding agent (write file, run command, network) is checked with the `Principal` who started the task. `confirm` surfaces as `needs_you` in the chat pop-up. A guest or `Claimed` identity cannot start coding tasks.
5. **Workspace isolation**: each task runs in its own `git worktree` on a fresh branch under a Clanky-owned work directory. The agent never touches the user's checkout or `main`. Sandbox mode is `workspace-write` with network off by default; network is a per-task grant.
6. **No own coding loop in v1.** Native Rust tools stay small and read-only (`repo_search`, `repo_read`, `git_status`, `git_diff`) for quick questions. We revisit a native loop only if ACP backends block a requirement.

### Claude Code via the CLI

Claude Code is a first-class route, driven the same way a person would use it from a terminal, only headless:

```
claude -p --input-format stream-json --output-format stream-json \
  --permission-prompt-tool mcp__clanky__approve \
  --mcp-config <clanky-mcp.json> [--resume <session-id>]
```

- The backend is a small Rust adapter (`ClaudeCliBackend`) behind the same `CodingBackend` trait as the ACP client, so `code_task` does not care which route runs.
- **Streaming**: `stream-json` output is parsed into the same task events (text, tool use, result, cost) that ACP produces. With `stream-json` input, Clanky can send follow-up messages into a running session; `--resume` continues an earlier one.
- **Permissions**: `--permission-prompt-tool` points at an approval tool served by Clanky over MCP. That MCP server is generic over the `ToolRegistry`, so it can also expose Clanky's own tools to any MCP client. Every tool request Claude Code cannot settle from its own settings is decided by the ADR 0001 policy for the `Principal` who started the task (allow, deny, or `needs_you` in the chat pop-up). Claude Code's `--allowedTools` / `--disallowedTools` and project settings add a static floor.
- **Hooks**: Claude Code hooks (already planned for the overlay) report status to Clanky, so the avatar follows CLI sessions that Rick starts himself as well as ones Clanky starts.
- **Login**: the CLI uses whatever the user signed in with. Anthropic allows end users to run the unmodified binary with their own subscription; Clanky must not offer a claude.ai login itself or route other users' requests through one person's subscription. So each linked user who wants this backend uses their own Claude Code login on their own device, or an API key.
  - Clanky never runs its own Anthropic OAuth flow and never reads or reuses Claude Code's stored credentials. Anthropic's terms (clarified February 2026) do not permit OAuth tokens from Free, Pro or Max accounts in any other product, including the Agent SDK. Some agents (for example Hermes Agent) offer such a login or reuse Claude Code's credentials; we do not follow that. Launching the official `claude` binary, which handles its own login, is the supported pattern.
- **Workspace**: same worktree isolation as other backends (`--cwd` per task). On macOS/Linux Claude Code's own sandbox is enabled; on Windows the worktree, permission tool and confirmation flow are the guard rails.

Why not the others as primary: Claude Code is closed, not sandboxed on Windows and Claude-only, so it cannot be the default for a provider-agnostic, AGPL project, but it is the best opt-in. OpenHands needs Docker and Python. Aider has no protocol to embed. Writing our own harness would cost the most and be the least safe.

## Options: GitHub

| Option | Identity | Scope | Fit |
|---|---|---|---|
| **GitHub App** (own app, e.g. "Clanky") | Bot (`app[bot]`), or user-to-server token on behalf of a user | Per installation and per repository, fine-grained permissions; installation tokens expire after 1 hour | Best for automation and webhooks |
| **OAuth device flow** (user-to-server via the same App) | The user | Intersection of App permissions and user rights | Best when actions must appear as the user |
| **Fine-grained PAT** | The user | Per repo, long-lived | Simplest; fine for a first prototype, weak for multi-user |
| **Classic PAT** | The user | Broad | Rejected |

Building blocks:

- **octocrab** (Rust, MIT/Apache-2.0): REST client with GitHub App and installation-token support. Used for Clanky's own GitHub tools.
- **GitHub MCP server** (official, MIT, Go; local binary or hosted remote): many tools with toolset filtering. Useful to hand to coding agents, too broad to give the Clanky loop directly.
- **Webhooks**: need a public HTTPS endpoint, so they belong to the headless service (ADR 0001, section 11). The desktop-only mode polls (check runs, reviews) with ETags instead.
- **GitHub Actions**: CI stays in Actions (already set up). Clanky reads check runs and logs; it does not run CI itself.

## Decision: GitHub

1. **A Clanky GitHub App**, created by the owner and installed only on chosen repositories. Minimal permissions: contents, pull requests, checks (read), actions (read), issues. The App private key lives in the OS keychain (desktop) or the server's secret store, never in settings, the database or the repo.
2. **Two token kinds**:
   - *Installation token* (bot): for reading, branches, PRs and comments made by Clanky itself.
   - *User-to-server token* via device flow: when a linked user wants work attributed to themselves. Stored per user in the keychain, refreshed automatically.
   A fine-grained PAT is accepted as a stopgap during development only.
3. **Tools** (octocrab), each with an effect:
   - `Read`: `github_repo_read`, `github_pr_read`, `github_checks_read`, `github_issues_read`.
   - `External`: `github_branch_push`, `github_pr_create`, `github_comment` (confirm by default, per ADR 0001).
   - `Sensitive`: `github_pr_merge`, repository settings (owner only, always confirm).
   Only users linked to a GitHub identity get GitHub tools; guests get none.
4. **Tokens never reach a model.** Coding agents get a short-lived installation token scoped to the one repository, injected into the child process environment (`GH_TOKEN`) or into their GitHub MCP server config, and revoked when the task ends.
5. **Guard rails** independent of the model: Clanky only pushes to branches it created (named per the repo's convention, e.g. `feat/...`), never force-pushes to branches it did not create, never pushes to `main`. Branch protection on `main` remains the final check.
6. **Events**: headless service receives webhooks (signature-verified); desktop polls. Both feed the same `GitHubEvent` stream, so "CI failed on your PR" can wake the agent.

## Dev module and the chat/IDE workspace

### Positioning against Hermes Agent

Hermes Agent (Nous Research, MIT, Python, Electron desktop app) is the closest reference: a self-improving personal agent with skills, memory, cron, a 20+ platform messaging gateway, six terminal backends and an ACP server for editors. It has no built-in IDE; coding happens through ACP in VS Code or Zed.

What Clanky takes over: self-written and self-improving skills, scheduled tasks, git worktrees per parallel agent, checkpoints with rollback (shadow git), approvals with "once / this session / always / deny", and an ACP server so editors can use Clanky too.

Where Clanky aims to be better:

- **Development first**: a dedicated `dev` module with its own workspace in the app, not a general agent with coding bolted on.
- **People and rights**: per-speaker permissions (ADR 0001) also govern coding agents. Hermes documents paths where ACP approvals are auto-approved and where a shared channel hands shell access to everyone in it.
- **Native and light**: Rust core and Tauri instead of Python and Electron; native Windows sandbox through Codex.
- **Best-of-breed agents**: Codex, Claude Code (`claude -p`) and goose as backends, instead of one built-in loop.
- **GitHub built in**: App, PR flow and CI events (see below) instead of a generic tool.

### The `dev` module

A regular module (`id: "dev"`) on top of `clanky-agent`:

- **Projects**: a registry of local repositories (path, remote, default backend, test and build commands, linked GitHub installation).
- **Tasks**: `code_task` runs with a backend in a worktree; each task has a timeline (messages, tool calls, approvals), a diff, checkpoints and a final state (PR opened, discarded, merged).
- **Tools**: `code_*`, `repo_*`, `git_*`, `github_*` from this ADR, registered in the `ToolRegistry`.
- **ACP server** (later): exposes Clanky as an agent to Zed, VS Code and JetBrains, reusing the same task engine.

### Chat/IDE workspace

A second window (or a mode of the main window), separate from the avatar overlay. Decided: **review-first cockpit**, not a full IDE and not chat-only. The agent writes the code; the person steers, reviews and approves.

```
┌ projects / tasks ┬──────────── editor / diff ────────────┬── chat ──┐
│ repo tree        │ CodeMirror 6, merge view per file      │ agent    │
│ task list        │                                        │ timeline │
│                  ├──────────── terminal ──────────────────┤ approvals│
└──────────────────┴ xterm.js ↔ PTY in Rust (portable-pty) ┴──────────┘
```

- **Editor**: CodeMirror 6 (MIT, modular, small) with its merge view for diffs. Monaco (VS Code's editor) is the heavier alternative with more built-in IDE features.
- **Diff review**: per-hunk accept/reject, comment back to the agent, then commit or open a PR.
- **Terminal**: xterm.js in the frontend, PTY owned by Rust; agents' commands are shown live and the person can type too.
- **Language intelligence** (later): LSP servers (rust-analyzer, typescript-language-server) run by the Rust side and bridged to the editor.
- **Hand-off**: "open in my editor" for anything beyond quick edits, so the workspace never has to replace VS Code or Zed.
- The frontend stays thin (ADR 0001 rule): it renders; files, PTYs, LSP and agents live in Rust.

### Run summary (review without reading code)

The review opens on a summary; the diff is a secondary tab. Fields: **What changed** (one paragraph), **Why** (linked to the user's request), **Impact** (files touched, public API or signature changes, callers that need updates), **Risk** (Low / Medium / High, one line, "watch for" items), **Tests** (not run / running / passed / failed, live), **Not done** (explicit out of scope), plus follow-up actions ("Ask the agent to fix X").

The agent's own account is never trusted on its own. Clanky builds the summary in three steps after the run:

1. **Facts, computed by Clanky** from the worktree, independent of any model:
   - Diff stats per file (`git diff --numstat` against the task's base).
   - Public signature changes: changed files parsed with tree-sitter; added, removed or changed public items (`pub fn`, exported functions, types) are listed.
   - Callers at risk: each changed public symbol is searched in files the run did not touch; hits become "watch for" items.
   - Tests: Clanky runs the project's test command itself in the worktree and streams the result into the summary. A test claim by the agent counts only as a claim.
2. **Narrative, structured**: a separate summary call through Clanky's own `ModelProvider` fills a fixed JSON schema (what changed, why, not done, risk line, follow-ups). Input: the user's request, the facts from step 1, the diff and the coding agent's final message (marked as the agent's claim).
3. **Cross-check** before showing it:
   - Every file and symbol named in the summary must appear in the computed facts; anything else is dropped and flagged.
   - Impact lists come from the facts, not from the model.
   - Risk floor rules: failed or not-run tests, a public API change or callers at risk mean at least Medium; changes to build, CI, dependencies or security-relevant code mean at least Medium; the model may raise risk, never lower it below the floor.
   - Disagreement between the agent's claim and the facts (for example "all tests pass" vs. a failing run) is shown at the top of the summary.

Accept / Reject / Undo act on the worktree (commit or open a PR, discard, roll back to a checkpoint).

## Plan

1. `CodingBackend` trait, ACP client in `clanky-agent`, `code_task` with the Codex backend, worktree isolation, permission mapping. Tests with a mock ACP agent.
2. GitHub App + octocrab tools (read first), keychain storage, installation tokens per task.
3. PR flow: coding task ends in a branch push and PR (confirmed), CI status polling, follow-up fix turn.
4. Claude Code backend via `claude -p` (stream-json + permission-prompt tool), then goose; per-user backend preference.
5. Headless service: webhooks, device-flow user tokens for linked users.
6. `dev` module workspace: task list, run summary with fact checks, diff review (CodeMirror 6 merge view), terminal (xterm.js + Rust PTY).
7. Editor with file tree, checkpoints and rollback, ACP server for external editors, LSP bridge.

## Implementation notes

Steps 1, 4 and the first part of 6 are built in the crate `clanky-code`:

- No ACP or MCP SDK: a small JSON-RPC client over stdio (`acp.rs`) and a Streamable HTTP MCP server on `127.0.0.1` with one bearer token per run (`mcp.rs`). Both are synchronous, like the rest of the workspace.
- Claude Code runs one `claude -p` process per turn and continues with `--resume`; its permission prompts go to the MCP tool `approve`.
- Every agent action maps onto a pseudo tool (`code_agent_read`, `code_agent_edit`, `code_agent_execute`, `code_agent_network`, `code_agent_other`) in the ADR 0001 policy, so "Always in this project" is an ordinary per-project override.
- Checkpoints are `git stash create` snapshots in the task worktree; Undo restores the previous one.
- Handing a task to another agent starts a new session in the same worktree with a summary of the conversation, since sessions do not carry across agents.
- Tasks live in memory; they do not survive a restart yet.
- The review UI uses plain DOM for the diff and the test output; CodeMirror and xterm.js follow with the editor in step 7.

## Consequences

- Clanky gets strong coding ability quickly, without maintaining its own edit/sandbox stack.
- Coding quality and sandboxing depend on third-party agents; ACP keeps them swappable.
- Users must install the backend agent (Codex, Claude Code or goose) themselves; Clanky detects and guides this.
- Cost follows the backend: API usage for Codex/Claude, free for local models (with lower coding quality).
- The ACP adapters for Codex and Claude Code are young, and the `claude -p` stream-json format can change between releases; we pin versions and keep `codex app-server` as a fallback path.

## To verify during step 1

- Codex and `codex-acp` behaviour with local OpenAI-compatible providers on Windows.
- Whether Claude Code's sandbox is available on native Windows by then.
- License field of the `agent-client-protocol` crate (expected Apache-2.0).

# ADR 0003: Projects, project memory and artifacts

- Status: proposed
- Date: 2026-11-29
- Builds on: [ADR 0001](0001-agent-harness.md) (agent harness, memory, permissions), [ADR 0002](0002-coding-harness-and-github.md) (coding agents, `dev` module)

## Context

Work rarely fits in one conversation. A person returns to the same goal for weeks: a repository, a renovation, a trip. Each goal needs its own standing instructions, its own sources and its own memory, separate from everything else Clanky knows about that person. Clanky should also produce things to look at, not only text: an HTML preview, a document, a diagram.

The concrete first use is Clanky working on its own repository: a "Clanky" project that holds the repo, the rules for working on it, what was decided so far, and the previews and documents produced along the way.

ADR 0001 has per-user memory scopes (`Private`, `Household`) enforced by `UserScope` in the store. ADR 0002 mentions a project registry inside the `dev` module. This ADR makes projects a harness-level concept, so every module and every conversation can use them, and the `dev` registry becomes a view on it.

## Decision overview

```
 Project
  ├─ instructions        standing rules, short text
  ├─ sources             repos, folders, files (linked, not copied)
  ├─ members             who may use it, with a project role
  ├─ memory              facts scoped to this project
  ├─ conversations       chats that run "in" the project
  └─ artifacts           versioned outputs (HTML, Markdown, SVG, ...)

 turn in a project ──► context = persona + speaker + project instructions
                                 + recalled project memory + recalled private memory
```

### 1. Project model

```rust
pub struct Project {
    pub id: ProjectId,
    pub name: String,
    pub owner: UserId,
    pub instructions: String,       // short; shown and edited as plain text
    pub sources: Vec<Source>,
    pub members: Vec<(UserId, ProjectRole)>,
    pub archived: bool,
}

pub enum Source {
    Repo { path: PathBuf, remote: Option<String> }, // local checkout; ADR 0002 uses this
    Folder { path: PathBuf },
    File { artifact_or_upload: FileId },            // stored copy (uploads)
}

pub enum ProjectRole { Owner, Editor, Viewer }
```

- Projects live in `clanky-agent` (new `project.rs`), exposed as a `ProjectService`. The `dev` module reads repos from it instead of keeping its own registry.
- A conversation has an optional `project`. Without one, Clanky behaves as today. Switching project starts a new session, like switching speaker (ADR 0001, section 5).
- Linked folders and repos are read in place. Clanky does not index or copy them; tools (`repo_read`, `repo_search`, file tools) and coding agents read them on demand.

### 2. Rights

Project access is the intersection of the ADR 0001 permission matrix and the project role:

| Project role | Read project, memory, artifacts | Write memory, artifacts, instructions | Change members, sources, delete |
|---|---|---|---|
| Owner | yes | yes | yes |
| Editor | yes | yes | no |
| Viewer | yes | no | no |

- Only verified principals get project access; `Claimed` and guests see no projects.
- Tool effects keep their meaning. A `Write` tool inside a project still follows the user's matrix; project role can only narrow it.
- Per-project tool overrides already exist in ADR 0001 (section 7); they attach to `ProjectId`.

### 3. Project memory

A new memory scope next to `Private` and `Household`:

```rust
pub enum Scope { Private, Household, Project(ProjectId) }
```

- `UserScope::of(principal)` gains the set of projects the principal may read and write, resolved from membership. The store checks it like the other scopes, so a query can never return memories of a project the speaker is not in.
- Recall inside a project searches project memory first, then the speaker's private memory. Household memory is included only when the project owner enables it. Outside a project, project memories are not recalled.
- Clanky writes project memory with the existing `memory_remember` tool, passing `scope: project`. What it saves: decisions, conventions, open questions, pointers ("design canvas is X"). It does not save what the sources already hold (code, git history).
- Every memory is visible and editable in the project view; deleting a project deletes its memory.
- Storage: same SQLite tables and FTS5 index as ADR 0001, with a nullable `project_id` column.

### 4. Context for each turn

Clanky keeps its own prompt thin (ADR 0001, section 10). In a project, a turn adds exactly:

1. The project name and instructions, verbatim, after the persona.
2. Recalled project memories, attached to the user message (same rule as private memories, so history stays append-only and cache-friendly).
3. A one-line list of sources (name and kind), so the model knows what exists. Contents are read through tools, never pasted wholesale.

Instructions are text the owner wrote, so they are treated as the owner's standing rules. Source contents and uploaded files are data, never instructions (ADR 0001, section 10).

### 5. Projects and coding agents

When a `code_task` runs in a project (ADR 0002):

| Backend | Instructions | Project memory | Sources |
|---|---|---|---|
| `claude -p` | `--append-system-prompt` with the project instructions | Clanky MCP server: `memory_recall`, `memory_remember` scoped to the project and the starting principal | Worktree of the linked repo as cwd; extra folders via `--add-dir` |
| ACP (Codex, goose) | Prefixed to the first prompt of the session | Same tools via the session's `mcpServers` | Worktree as `cwd` |

- The repository's own agent files (`AGENTS.md`, `CLAUDE.md`) are read by the agents themselves. Clanky does not merge them into its own instructions.
- The agent's MCP session is bound to one project and one principal, so it cannot read other projects or other users' memory.
- When a task ends, Clanky asks the backend for a short list of decisions worth keeping and offers them as project memories (written directly when the project's memory mode allows it, see "Open decisions").

### 6. Artifacts

An artifact is a versioned output Clanky makes and shows: a document, an HTML preview, a diagram.

```rust
pub struct Artifact {
    pub id: ArtifactId,
    pub project: Option<ProjectId>,
    pub owner: UserId,
    pub title: String,
    pub kind: ArtifactKind,         // Html | Markdown | Svg | Mermaid | Code { lang }
    pub versions: Vec<VersionMeta>, // numbered, append-only
}
```

- **Tools**: `artifact_create { title, kind, content }`, `artifact_update { id, content | edits }`, `artifact_read`, `artifact_list` (effect `Write` for create/update, `Read` otherwise). Coding agents reach them over the same MCP server.
- **Storage**: content as files under `<app data>/artifacts/<id>/v<n>.<ext>`, metadata in SQLite. Every update is a new version; rollback picks an older one. Artifacts are on the user's device only (or on the headless service when that hosts the user).
- **Rendering**: Markdown, SVG, Mermaid and code render in Clanky's own UI. HTML renders in an isolated view:
  - Served from a custom protocol (`clanky-artifact://<id>/<version>/`) in a separate webview or a sandboxed iframe (`sandbox="allow-scripts"`, no `allow-same-origin`), so the page has an opaque origin.
  - No Tauri IPC: the artifact webview gets no capabilities, so page scripts cannot call Rust commands.
  - Content Security Policy blocks all network access by default (see "Open decisions").
  - No access to cookies, storage or files of the app; `localStorage` is per artifact and may be empty.
- **Export**: save as file (HTML, Markdown, PDF via the webview's print). Publishing a link to others belongs to the headless service and is out of scope here.

### 7. UI

New UI is designed first (repository rule), following `docs/BRAND.md`. Needed screens: project list and switcher, project view (instructions, sources, memory, artifacts, conversations), artifact viewer with version history. Until the design exists, projects and artifacts are usable through chat and tools only.

## Open decisions

1. **How project memory is written**: Clanky saves memories itself and shows them in the project view (recommended), or every new memory needs a confirmation.
2. **Network access for HTML artifacts**: off by default with a per-artifact switch to allow a fixed list of CDNs (recommended), or never.

## Plan

1. `project.rs` in `clanky-agent`: model, `ProjectService`, membership checks, in-memory store, tests. `Scope::Project` and project-aware `UserScope`.
2. SQLite tables for projects, project memory and artifacts.
3. Turn context: project instructions, project recall, sources line. Project selection in the chat (`/project <name>` until the UI exists).
4. Artifact tools and storage; Markdown and HTML rendering in an isolated webview.
5. Coding agents: project context for `claude -p` and ACP, project-bound MCP session.
6. Project and artifact UI after the design.

## Consequences

- One project concept for chat, memory, coding and artifacts; the `dev` module loses its own registry.
- Memory gets a third scope, so the store API and its tests grow, but isolation stays a storage-level rule.
- HTML artifacts run untrusted scripts; safety depends on the isolated webview and CSP, which need tests on each platform (Windows WebView2 first).

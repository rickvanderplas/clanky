/**
 * The only place that talks to Rust. Types mirror the serde output of `clanky-core`.
 */
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type Status =
  | "needs_you" | "error" | "done" | "subagents" | "running"
  | "writing" | "reading" | "thinking" | "compacting" | "greeting" | "idle" | "sleeping";

/** Same order as `Status::ALL` in Rust (priority, high to low). */
export const STATUSES: Status[] = [
  "needs_you", "error", "done", "subagents", "running",
  "writing", "reading", "thinking", "compacting", "greeting", "idle", "sleeping",
];

export interface SpriteView {
  src: string;
  frameWidth: number;
  frameHeight: number;
  frames: number;
  fps: number;
  loop: boolean;
  columns: number | null;
}

export interface AvatarView {
  status: Status;
  label: string;
  sprite: SpriteView | null;
}

export interface ModuleStatus {
  id: string;
  name: string;
  state: "registered" | "running" | "failed" | "skipped" | "stopped";
  reason: string | null;
}

export interface AppInfo {
  name: string;
  version: string;
  os: string;
}

export interface ChatMessage {
  id: number;
  author: "clanky" | "you";
  text: string;
}

/** A line in the chat history list. */
export interface ChatSummary {
  id: number;
  title: string;
  /** Unix seconds. */
  started: number;
  updated: number;
  preview: string;
  count: number;
  /** The conversation in the bubble right now. */
  current: boolean;
}

/** A conversation from the chat history. */
export interface SavedChat {
  id: number;
  title: string;
  started: number;
  updated: number;
  messages: { author: "clanky" | "you"; text: string }[];
}

export interface ChatView {
  messages: ChatMessage[];
  suggestions: string[];
  /** Working on a reply, nothing written yet. */
  thinking: boolean;
  /** Working on a reply (thinking or streaming). */
  answering: boolean;
  wants_to_talk: boolean;
}

export type Placement = "bottom_left" | "bottom_right" | "free";

/** Mirrors `clanky_core::preferences::Preferences`. */
export interface Preferences {
  start_at_login: boolean;
  stay_on_top: boolean;
  /** Off: Clanky runs from the tray and his windows, not on the desktop. */
  show_on_desktop: boolean;
  /** Global shortcut that shows or hides Clanky. null is the default, "" is off. */
  overlay_shortcut: string | null;
  placement: Placement;
  anchor: { x: number; y: number } | null;
  /** Percent, 75 to 150. */
  size: number;
  /** 60 or 30. */
  fps: number;
  auto_open_chat: boolean;
  suggested_replies: boolean;
  /** 8, 15 or 0 (never). */
  auto_close_secs: number;
  /** 5, 15 or 0 (never). */
  sleep_after_mins: number;
}

export type ProviderChoice = "auto" | "claude-cli" | "anthropic" | "openai-compatible";

/** How Clanky addresses the owner. Synced to the owner's other devices. */
export interface Profile {
  /** Empty when not set: Clanky then does without a name. */
  name: string;
  /** A nickname or title such as "sir"; empty uses the name. */
  address: string;
  formality: "informal" | "formal";
}

export interface UsageTotals {
  calls: number;
  input_tokens: number;
  output_tokens: number;
  cache_read_tokens: number;
  cache_write_tokens: number;
  /** For Claude Code: what the calls would cost on the API. */
  cost_usd: number;
  duration_ms: number;
}

export interface UsagePeriod {
  total: UsageTotals;
  by_provider: Record<string, UsageTotals>;
}

export interface LimitWindow {
  /** "five_hour", "seven_day", ... */
  kind: string;
  /** 0 to 1. */
  utilization: number | null;
  /** Unix seconds. */
  resets_at: number | null;
  status: "allowed" | "allowed_warning" | "rejected" | string;
}

export interface UsageSummary {
  today: UsagePeriod;
  week: UsagePeriod;
  month: UsagePeriod;
  limits: { provider: string; windows: LimitWindow[]; updated: number } | null;
}

export interface UsageRow {
  label: string;
  detail: string;
  provider: string | null;
  totals: UsageTotals;
}

export interface UsageReport {
  days: number;
  totals: UsageTotals;
  /** Oldest first; `start` is local midnight in unix seconds. */
  daily: { start: number; totals: UsageTotals }[];
  by_model: UsageRow[];
  by_project: UsageRow[];
  by_thread: UsageRow[];
  limits: UsageSummary["limits"];
}

/** Mirrors `clanky_agent::ConnectionsView`. The API key itself never reaches the UI. */
export interface ConnectionsView {
  provider: ProviderChoice;
  /** Provider in use, if any. */
  active: Exclude<ProviderChoice, "auto"> | null;
  /** Why no provider is in use. */
  problem: string | null;
  claude_cli: {
    installed: boolean;
    logged_in: boolean | null;
    /** `--model`: an alias such as "opus" or a full model id; empty uses the CLI default. */
    model: string;
    /** `--effort`; empty uses the CLI default. */
    effort: "" | "low" | "medium" | "high" | "xhigh" | "max";
  };
  anthropic: { key_saved: boolean; key_from_env: boolean; model: string };
  local: { base_url: string; model: string };
}

export interface ConnectionsUpdate {
  provider?: ProviderChoice;
  anthropic_model?: string;
  local_base_url?: string;
  local_model?: string;
  claude_cli_model?: string;
  claude_cli_effort?: ConnectionsView["claude_cli"]["effort"];
}

// --- coding workspace (crates/clanky-code) ---

export type ActionKind = "read" | "edit" | "execute" | "network" | "other";
export type TaskState =
  | "starting" | "running" | "needs_you" | "review" | "accepted" | "rejected" | "failed" | "cancelled";
export type PermissionAnswer = "allow_once" | "always_in_project" | "deny";
export type TestState = "not_run" | "running" | "passed" | "failed";
export type Risk = "low" | "medium" | "high";

export interface PermissionRequest {
  id: string;
  tool: string;
  kind: ActionKind;
  title: string;
  input: unknown;
}

export interface PlanStep {
  text: string;
  status: "pending" | "in_progress" | "done";
}

export interface TestRun {
  command: string | null;
  state: TestState;
  output_tail: string;
  seconds: number;
}

export interface FileChange {
  path: string;
  added: number;
  removed: number;
}

export interface Facts {
  files: FileChange[];
  public_changes: { file: string; symbol: string; change: "added" | "removed" | "changed" }[];
  callers_at_risk: { symbol: string; file: string }[];
  sensitive_files: string[];
  tests: TestRun;
}

export interface RunSummary {
  what_changed: string;
  request: string;
  why: string;
  facts: Facts;
  risk: Risk;
  risk_line: string;
  watch_for: string[];
  not_done: string[];
  follow_ups: string[];
  warnings: string[];
  unchecked_narrative: boolean;
}

export type TaskEvent =
  | { type: "state"; state: TaskState }
  | { type: "text"; text: string }
  | { type: "plan"; steps: PlanStep[] }
  | { type: "tool_use"; id: string; tool: string; kind: ActionKind; title: string }
  | { type: "permission"; request: PermissionRequest }
  | { type: "permission_answered"; id: string; answer: PermissionAnswer; automatic: boolean }
  | { type: "agent"; backend: string }
  | { type: "user_message"; text: string }
  | { type: "session"; id: string }
  | { type: "test"; run: TestRun }
  | { type: "finished"; summary: RunSummary }
  | { type: "failed"; error: string };

export interface TaskInfo {
  id: number;
  goal: string;
  backend: string;
  /** Project ids are strings: they do not fit a JavaScript number. */
  project: string;
  project_name: string;
  state: TaskState;
  branch: string | null;
  worktree: string | null;
  session: string | null;
  waiting: PermissionRequest[];
  /** The pull request opened for an accepted task. */
  pull_request: string | null;
}

export interface GitHubView {
  /** A GitHub App is set up, so "Sign in with GitHub" works. */
  app_ready: boolean;
  account: { login: string; via: "app" | "token" } | null;
  sign_in: { user_code: string; verification_uri: string; expires_in: number } | null;
  error: string | null;
  install_url: string | null;
}

export interface CodeOverview {
  projects: { id: string; name: string; repo: string | null; remote: string | null; can_manage: boolean }[];
  tasks: TaskInfo[];
  agents: { id: string; name: string; available: boolean }[];
}

export type SyncStatus =
  | { state: "not_connected" }
  | { state: "syncing" }
  | { state: "up_to_date"; at: number }
  | { state: "offline"; since: number }
  | { state: "error"; why: string }
  | { state: "revoked" };

export interface SyncView {
  connected: boolean;
  address: string;
  server_name: string;
  device_name: string;
  status: SyncStatus;
}

export interface SyncDevice {
  id: string;
  name: string;
  last_seen: number;
  this_device: boolean;
}

/** A tab of the shared terminal; mirrors `clanky_tools::terminal::TabView`. */
export interface TerminalTab {
  id: number;
  title: string;
  shell: string;
  cwd: string;
  clanky_allowed: boolean;
  clanky_used: boolean;
  clanky_running: string | null;
  exited: boolean;
}

export const api = {
  syncView: () => invoke<SyncView>("sync_view"),
  syncConnect: (address: string, code: string) => invoke<SyncView>("sync_connect", { address, code }),
  syncNow: () => invoke<void>("sync_now"),
  syncDisconnect: () => invoke<void>("sync_disconnect"),
  syncDevices: () => invoke<SyncDevice[]>("sync_devices"),
  /** A one-time code for pairing another device. */
  syncNewCode: () => invoke<string>("sync_new_code"),
  syncRevoke: (device: string) => invoke<void>("sync_revoke", { device }),
  syncRename: (name: string) => invoke<void>("sync_rename", { name }),
  onSyncStatus: (cb: (view: SyncView) => void): Promise<UnlistenFn> => listen<SyncView>("sync-status", (e) => cb(e.payload)),
  /** Changes arrived from another device. */
  onSyncChanged: (cb: () => void): Promise<UnlistenFn> => listen<number>("sync-changed", () => cb()),
  appInfo: () => invoke<AppInfo>("app_info"),
  /** Opens an http, https or mailto link in the system's default app. */
  openLink: (url: string) => invoke<void>("open_link", { url }),
  modules: () => invoke<ModuleStatus[]>("modules_list"),
  setStatus: (status: Status) => invoke<void>("status_set", { status }),
  avatarView: () => invoke<AvatarView>("avatar_view"),
  avatarViewFor: (status: Status) => invoke<AvatarView>("avatar_view_for", { status }),
  onAvatarView: (cb: (view: AvatarView) => void): Promise<UnlistenFn> =>
    listen<AvatarView>("avatar:view", (e) => cb(e.payload)),

  chatView: () => invoke<ChatView>("chat_view"),
  chatSend: (text: string) => invoke<boolean>("chat_send", { text }),
  chatAcknowledge: () => invoke<void>("chat_acknowledge"),
  /** Empties the bubble and starts over; the old conversation stays in the history. */
  chatNew: () => invoke<void>("chat_new"),
  chatHistory: (query = "") => invoke<ChatSummary[]>("chat_history", { query }),
  chatSaved: (id: number) => invoke<SavedChat | null>("chat_saved", { id }),
  chatDelete: (id: number) => invoke<void>("chat_delete", { id }),
  /** Picks a conversation up again in the bubble and opens it. */
  chatResume: (id: number) => invoke<void>("chat_resume", { id }),
  openHistory: () => invoke<void>("history_open"),
  onChatHistory: (cb: () => void): Promise<UnlistenFn> => listen("chat:history", () => cb()),
  onChatView: (cb: (view: ChatView) => void): Promise<UnlistenFn> =>
    listen<ChatView>("chat:view", (e) => cb(e.payload)),
  /** Clanky wants to talk: nudge, then open the bubble. */
  onChatNudge: (cb: () => void): Promise<UnlistenFn> => listen("chat:nudge", () => cb()),
  /** The tray menu asks to open the bubble. */
  onChatOpen: (cb: () => void): Promise<UnlistenFn> => listen("chat:open", () => cb()),
  /** The cursor moved onto (`true`) or off (`false`) Clanky and the bubble. */
  onOverlayHover: (cb: (over: boolean) => void): Promise<UnlistenFn> => listen<boolean>("overlay:hover", (e) => cb(e.payload)),

  /** Sets the overlay window's height; nothing on screen moves. */
  /** Clanky is shown (`visible`) or about to be hidden; `generation` goes back to `overlayHidden`. */
  onOverlayVisibility: (cb: (v: OverlayVisibility) => void): Promise<UnlistenFn> =>
    listen<OverlayVisibility>("overlay:visibility", (e) => cb(e.payload)),
  /** The exit animation for `generation` has finished: hide the window now. */
  overlayHidden: (generation: number) => invoke<void>("overlay_hidden", { generation }),
  overlayFit: (height: number) => invoke<void>("overlay_fit", { height }),
  /** Runs an item of Clanky's tray menu: "talk", "say", "workspace", "terminal", "settings", "quit". */
  menuAction: (id: string) => invoke<void>("menu_action", { id }),
  clipboardRead: () => invoke<string>("clipboard_read"),
  clipboardWrite: (text: string) => invoke<void>("clipboard_write", { text }),
  /** The parts of the overlay that take clicks, in px from the window's top-left. */
  overlayHitRegions: (regions: { x: number; y: number; width: number; height: number }[]) =>
    invoke<void>("overlay_hit_regions", { regions }),

  prefs: () => invoke<Preferences>("prefs_get"),
  /** Saves and returns what was stored (out-of-range values corrected). */
  setPrefs: (prefs: Preferences) => invoke<Preferences>("prefs_set", { prefs }),
  shortcut: () => invoke<{ current: string; default: string }>("shortcut_view"),
  /** null restores the default, "" turns the shortcut off. */
  setShortcut: (shortcut: string | null) => invoke<Preferences>("shortcut_set", { shortcut }),
  onPrefs: (cb: (prefs: Preferences) => void): Promise<UnlistenFn> =>
    listen<Preferences>("prefs:changed", (e) => cb(e.payload)),
  openSettings: () => invoke<void>("settings_open"),
  /** "native" when the OS draws glass behind the settings window. */
  /** You interacted with Clanky: wakes him and resets his sleep timer. */
  activity: () => invoke<void>("presence_activity"),
  greet: () => invoke<void>("presence_greet"),
  settingsGlass: () => invoke<"native" | "solid">("settings_glass"),

  profile: () => invoke<Profile>("profile_view"),
  setProfile: (change: Partial<Profile>) => invoke<Profile>("profile_set", { change }),
  connections: () => invoke<ConnectionsView>("connections_view"),
  setConnections: (change: ConnectionsUpdate) => invoke<ConnectionsView>("connections_set", { change }),
  /** Stored in the OS keychain; an empty key removes it. */
  setApiKey: (key: string) => invoke<ConnectionsView>("connections_set_api_key", { key }),
  /** Opens a terminal with the official `claude auth login`. */
  claudeLogin: () => invoke<void>("connections_claude_login"),
  refreshConnections: () => invoke<ConnectionsView>("connections_refresh"),
  github: () => invoke<GitHubView>("github_view"),
  githubSignIn: () => invoke<GitHubView>("github_sign_in"),
  githubCancel: () => invoke<GitHubView>("github_cancel"),
  githubSetToken: (token: string) => invoke<GitHubView>("github_set_token", { token }),
  githubSignOut: () => invoke<GitHubView>("github_sign_out"),
  /** Opens a github.com page in the browser. */
  githubOpen: (url: string) => invoke<void>("github_open", { url }),
  usage: () => invoke<UsageSummary>("usage_summary"),
  usageReport: (days: number) => invoke<UsageReport>("usage_report", { days, utcOffset: -new Date().getTimezoneOffset() * 60 }),

  openProjects: () => invoke<void>("projects_open"),
  projects: () => invoke<ProjectSummary[]>("projects_list"),
  createProject: (name: string) => invoke<number>("project_create", { name }),
  project: (id: number) => invoke<ProjectView>("project_view", { id }),
  projectSettings: (id: number) => invoke<ProjectSettings>("project_settings", { id }),
  /** Puts a source at `index`, replacing the one there or (undo) before it. */
  putSource: (id: number, index: number, kind: SourceKind, path: string, replace: boolean) =>
    invoke<void>("project_put_source", { id, index, kind, path, replace }),
  /** `role` null removes the member. */
  setMember: (id: number, user: string, role: "editor" | "viewer" | null) => invoke<void>("project_set_member", { id, user, role }),
  updateProject: (id: number, change: { name?: string; description?: string; instructions?: string; archived?: boolean }) =>
    invoke<void>("project_update", { id, ...change }),
  /** Deletes a project with its memory, artifacts, threads and chat. */
  deleteProject: (id: number) => invoke<void>("project_delete", { id }),
  addSource: (id: number, kind: "repo" | "folder" | "file" | "github", path: string) =>
    invoke<void>("project_add_source", { id, kind, path }),
  removeSource: (id: number, index: number) => invoke<void>("project_remove_source", { id, index }),
  editMemory: (id: number, memory: number, text: string) => invoke<void>("project_memory_edit", { id, memory, text }),
  deleteMemory: (id: number, memory: number) => invoke<void>("project_memory_delete", { id, memory }),
  artifact: (id: number, version?: number) => invoke<ArtifactView>("artifact_view", { id, version }),
  restoreArtifact: (id: number, version: number) => invoke<number>("artifact_restore", { id, version }),
  setArtifactNetwork: (id: number, on: boolean) => invoke<void>("artifact_set_network", { id, on }),
  /** Adds a file to the project library. `data` is base64. Returns the new item's id. */
  uploadToLibrary: (id: number, name: string, data: string) => invoke<number>("library_upload", { id, name, data }),
  thread: (id: number) => invoke<ThreadView>("thread_view", { id }),
  stopThread: (id: number) => invoke<void>("thread_stop", { id }),
  sendToThread: (id: number, text: string) => invoke<void>("thread_send", { id, text }),
  renameThread: (id: number, title: string) => invoke<void>("thread_rename", { id, title }),
  answerDecision: (id: number, option: number) => invoke<void>("decision_answer", { id, option }),
  projectChat: (id: number) => invoke<ProjectChatLine[]>("project_chat_lines", { id }),
  sendProjectChat: (id: number, text: string) => invoke<string>("project_chat_send", { id, text }),

  openWorkspace: () => invoke<void>("workspace_open"),
  openTerminal: () => invoke<void>("terminal_open"),
  terminalTabs: () => invoke<TerminalTab[]>("terminal_tabs"),
  terminalNew: (cwd: string | null, cols: number, rows: number) => invoke<TerminalTab>("terminal_new", { cwd, cols, rows }),
  terminalInput: (id: number, data: string) => invoke<void>("terminal_input", { id, data }),
  terminalResize: (id: number, cols: number, rows: number) => invoke<void>("terminal_resize", { id, cols, rows }),
  terminalSnapshot: (id: number) => invoke<string>("terminal_snapshot", { id }),
  terminalRename: (id: number, title: string) => invoke<void>("terminal_rename", { id, title }),
  terminalSetClanky: (id: number, allowed: boolean) => invoke<void>("terminal_set_clanky", { id, allowed }),
  terminalInterrupt: (id: number) => invoke<void>("terminal_interrupt", { id }),
  terminalClose: (id: number) => invoke<void>("terminal_close", { id }),
  onTerminalOutput: (cb: (id: number, data: string) => void): Promise<UnlistenFn> =>
    listen<{ id: number; data: string }>("terminal:output", (e) => cb(e.payload.id, e.payload.data)),
  onTerminalTabs: (cb: (tabs: TerminalTab[]) => void): Promise<UnlistenFn> =>
    listen<TerminalTab[]>("terminal:tabs", (e) => cb(e.payload)),
  codeOverview: () => invoke<CodeOverview>("code_overview"),
  codeEvents: (task: number) => invoke<TaskEvent[]>("code_events", { task }),
  codeDiff: (task: number) => invoke<string>("code_diff", { task }),
  codeAddRepo: (path: string) => invoke<string>("code_add_repo", { path }),
  /** Links another repository to a project; an empty path unlinks it. */
  codeSetRepo: (project: string, path: string) => invoke<void>("code_set_repo", { project, path }),
  codeRenameProject: (project: string, name: string) => invoke<void>("code_rename_project", { project, name }),
  /** Deletes a project, cancelling its coding tasks; repositories on disk stay. */
  codeDeleteProject: (project: string) => invoke<void>("code_delete_project", { project }),
  codeOpenFolder: (project: string) => invoke<void>("code_open_folder", { project }),
  /** Runs git fetch; resolves to a short line on what happened. */
  codeFetch: (project: string) => invoke<string>("code_fetch", { project }),
  codeStart: (project: string, goal: string, agent: string | null) =>
    invoke<number>("code_start", { project, goal, agent }),
  /** With `agent` set to another agent than the task's, that agent takes over. */
  codeSend: (task: number, text: string, agent: string | null) => invoke<void>("code_send", { task, text, agent }),
  codeAnswer: (task: number, request: string, answer: PermissionAnswer) =>
    invoke<void>("code_answer", { task, request, answer }),
  codeCancel: (task: number) => invoke<void>("code_cancel", { task }),
  codeAccept: (task: number) => invoke<string>("code_accept", { task }),
  /** Pushes the accepted task's branch and opens a pull request. */
  codeOpenPr: (task: number) => invoke<{ number: number; html_url: string }>("code_open_pr", { task }),
  codeReject: (task: number) => invoke<void>("code_reject", { task }),
  codeUndo: (task: number) => invoke<void>("code_undo", { task }),
  onCodeEvent: (cb: (task: number, event: TaskEvent) => void): Promise<UnlistenFn> =>
    listen<{ task: number; event: TaskEvent }>("code:event", (e) => cb(e.payload.task, e.payload.event)),
};

// --- projects (ADR 0003) ---

export interface ProjectSummary {
  id: number;
  name: string;
  archived: boolean;
  meta: string;
}

export type ThreadState = "queued" | "working" | "blocked" | "review_ready" | "done" | "failed" | "stopped";

export interface ThreadSummary {
  id: number;
  title: string;
  state: ThreadState;
  runner: string;
  updated: number;
  /** Checklist lines done and in total; 0 of 0 when the thread keeps none. */
  steps_done: number;
  steps_total: number;
}

export type StepState = "todo" | "now" | "done";

export interface ProjectView {
  id: number;
  name: string;
  instructions: string;
  archived: boolean;
  members: string;
  can_write: boolean;
  can_manage: boolean;
  sources: { kind: string; name: string; path: string }[];
  memory: { id: number; text: string; origin: "clanky" | "coding_run" | "person"; created: number }[];
  /** `group` is "artifact", "file" (written by Clanky or a thread) or "upload". */
  artifacts: { id: number; title: string; kind: string; versions: number; group: LibraryGroup; from: string }[];
  threads: ThreadSummary[];
  decisions: DecisionView[];
  working: number;
  queued: number;
  limit: number;
}

export type SourceKind = "local" | "repo" | "folder" | "file" | "web" | "github";

export interface MemberView {
  id: string;
  name: string;
  role: "owner" | "editor" | "viewer";
  you: boolean;
}

export interface ProjectSettings {
  id: number;
  name: string;
  description: string;
  instructions: string;
  archived: boolean;
  can_write: boolean;
  can_manage: boolean;
  sources: { kind: string; name: string; path: string }[];
  members: MemberView[];
  candidates: MemberView[];
  delete: { memories: number; artifacts: number; versions: number; threads: number; running: number };
}

export interface DecisionView {
  id: number;
  /** null when Clanky asks in the project chat himself. */
  thread: number | null;
  thread_title: string;
  question: string;
  /** [label, consequence] */
  options: [string, string][];
  recommended: number;
  reason: string;
  /** Clanky waits on this mid-step: a yes for something he wants to do. */
  waiting: boolean;
  /** The exact thing asked about, such as a command; may be empty. */
  detail: string;
}

export type LibraryGroup = "artifact" | "file" | "upload";

export interface ArtifactView {
  id: number;
  title: string;
  kind: string;
  /** `binary` content arrives as base64; `mime` says what it is. */
  render: "html" | "markdown" | "svg" | "mermaid" | "code" | "text" | "binary";
  mime: string;
  extension: string;
  version: number;
  versions: number;
  network: boolean;
  can_write: boolean;
  can_manage: boolean;
  content: string;
}

export interface ThreadView {
  id: number;
  title: string;
  state: ThreadState;
  runner: string;
  updated: number;
  /** `clanky` is a note from the project chat. `at` is Unix seconds, 0 when unknown. */
  history: { who: "you" | "clanky" | "thread"; text: string; at: number }[];
  steps: { text: string; state: StepState }[];
}

export interface ProjectChatLine {
  author: "you" | "clanky" | "update";
  text: string;
  thread: number | null;
}

/** True for a name that only repeats "Clanky", which the title bar already shows. */
export function isAppName(name: string): boolean {
  return name.trim().toLowerCase() === "clanky";
}

export interface OverlayVisibility {
  visible: boolean;
  generation: number;
}

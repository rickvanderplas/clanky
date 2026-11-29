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

/** Mirrors `clanky_agent::ConnectionsView`. The API key itself never reaches the UI. */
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

export interface ConnectionsView {
  provider: ProviderChoice;
  /** Provider in use, if any. */
  active: Exclude<ProviderChoice, "auto"> | null;
  /** Why no provider is in use. */
  problem: string | null;
  claude_cli: { installed: boolean; logged_in: boolean | null };
  anthropic: { key_saved: boolean; key_from_env: boolean; model: string };
  local: { base_url: string; model: string };
}

export interface ConnectionsUpdate {
  provider?: ProviderChoice;
  anthropic_model?: string;
  local_base_url?: string;
  local_model?: string;
}

export const api = {
  appInfo: () => invoke<AppInfo>("app_info"),
  modules: () => invoke<ModuleStatus[]>("modules_list"),
  setStatus: (status: Status) => invoke<void>("status_set", { status }),
  avatarView: () => invoke<AvatarView>("avatar_view"),
  avatarViewFor: (status: Status) => invoke<AvatarView>("avatar_view_for", { status }),
  onAvatarView: (cb: (view: AvatarView) => void): Promise<UnlistenFn> =>
    listen<AvatarView>("avatar:view", (e) => cb(e.payload)),

  chatView: () => invoke<ChatView>("chat_view"),
  chatSend: (text: string) => invoke<boolean>("chat_send", { text }),
  chatAcknowledge: () => invoke<void>("chat_acknowledge"),
  onChatView: (cb: (view: ChatView) => void): Promise<UnlistenFn> =>
    listen<ChatView>("chat:view", (e) => cb(e.payload)),
  /** Clanky wants to talk: nudge, then open the bubble. */
  onChatNudge: (cb: () => void): Promise<UnlistenFn> => listen("chat:nudge", () => cb()),
  /** The tray menu asks to open the bubble. */
  onChatOpen: (cb: () => void): Promise<UnlistenFn> => listen("chat:open", () => cb()),

  /** Sets the overlay window's height; nothing on screen moves. */
  overlayFit: (height: number) => invoke<void>("overlay_fit", { height }),
  /** Shows Clanky's menu (same as the tray menu) at the cursor. */
  overlayMenu: () => invoke<void>("overlay_menu"),
  /** The parts of the overlay that take clicks, in px from the window's top-left. */
  overlayHitRegions: (regions: { x: number; y: number; width: number; height: number }[]) =>
    invoke<void>("overlay_hit_regions", { regions }),

  prefs: () => invoke<Preferences>("prefs_get"),
  /** Saves and returns what was stored (out-of-range values corrected). */
  setPrefs: (prefs: Preferences) => invoke<Preferences>("prefs_set", { prefs }),
  onPrefs: (cb: (prefs: Preferences) => void): Promise<UnlistenFn> =>
    listen<Preferences>("prefs:changed", (e) => cb(e.payload)),
  openSettings: () => invoke<void>("settings_open"),
  /** "native" when the OS draws glass behind the settings window. */
  /** You interacted with Clanky: wakes him and resets his sleep timer. */
  activity: () => invoke<void>("presence_activity"),
  greet: () => invoke<void>("presence_greet"),
  settingsGlass: () => invoke<"native" | "solid">("settings_glass"),

  connections: () => invoke<ConnectionsView>("connections_view"),
  setConnections: (change: ConnectionsUpdate) => invoke<ConnectionsView>("connections_set", { change }),
  /** Stored in the OS keychain; an empty key removes it. */
  setApiKey: (key: string) => invoke<ConnectionsView>("connections_set_api_key", { key }),
  /** Opens a terminal with the official `claude auth login`. */
  claudeLogin: () => invoke<void>("connections_claude_login"),
  refreshConnections: () => invoke<ConnectionsView>("connections_refresh"),
  usage: () => invoke<UsageSummary>("usage_summary"),
  usageReport: (days: number) => invoke<UsageReport>("usage_report", { days, utcOffset: -new Date().getTimezoneOffset() * 60 }),
};

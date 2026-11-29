/**
 * The only place that talks to Rust. Types mirror the serde output of `clanky-core`.
 */
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type Status =
  | "needs_you" | "error" | "done" | "subagents" | "running"
  | "writing" | "reading" | "thinking" | "compacting" | "idle";

/** Same order as `Status::ALL` in Rust (priority, high to low). */
export const STATUSES: Status[] = [
  "needs_you", "error", "done", "subagents", "running",
  "writing", "reading", "thinking", "compacting", "idle",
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

export const api = {
  appInfo: () => invoke<AppInfo>("app_info"),
  modules: () => invoke<ModuleStatus[]>("modules_list"),
  setStatus: (status: Status) => invoke<void>("status_set", { status }),
  avatarView: () => invoke<AvatarView>("avatar_view"),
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

  /** Resizes the overlay window around its content; Clanky stays in place. */
  overlayFit: (width: number, height: number) => invoke<void>("overlay_fit", { width, height }),
};

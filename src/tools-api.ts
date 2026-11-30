/** Commands of Settings → Tools; mirrors `clanky_tools::ToolsView`. Keys never reach the UI. */
import { invoke } from "@tauri-apps/api/core";

export type SearchProvider = "" | "brave" | "tavily" | "searxng";

export interface ToolGroup {
  id: string;
  label: string;
  description: string;
  /** When Clanky asks first, in words; empty when he never does. */
  asks_first: string;
  enabled: boolean;
  tools: string[];
}

export interface ToolsView {
  groups: ToolGroup[];
  search: { provider: SearchProvider; searxng_url: string; needs_key: boolean; key_saved: boolean };
  file_roots: string[];
}

export interface ToolsUpdate {
  group?: string;
  enabled?: boolean;
  search_provider?: SearchProvider;
  searxng_url?: string;
  file_roots?: string[];
}

export const toolsApi = {
  view: () => invoke<ToolsView>("tools_view"),
  set: (change: ToolsUpdate) => invoke<ToolsView>("tools_set", { change }),
  /** Stored in the OS keychain; an empty key removes it. */
  setSearchKey: (key: string) => invoke<ToolsView>("tools_set_search_key", { key }),
  /** Opens a folder picker and adds the folder. */
  addFolder: () => invoke<ToolsView>("tools_add_folder"),
};

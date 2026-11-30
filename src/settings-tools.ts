/** Settings → Tools: what Clanky may do on this computer and on the web. */
import { toolsApi, type SearchProvider, type ToolsView } from "./tools-api";

/** The building blocks of the settings page, passed in so every section looks the same. */
export interface Kit {
  el: <K extends keyof HTMLElementTagNameMap>(tag: K, props?: Partial<HTMLElementTagNameMap[K]> & { class?: string }, ...children: (Node | string)[]) => HTMLElementTagNameMap[K];
  row: (title: string, desc: string, control: HTMLElement, labelFor?: string) => HTMLElement;
  toggle: (label: string, on: boolean, change: (on: boolean) => void) => HTMLButtonElement;
  segmented: <T>(label: string, options: [T, string][], current: T, pick: (value: T) => void) => HTMLElement;
  textField: (id: string, value: string, placeholder: string, commit: (value: string) => void, type?: string) => HTMLInputElement;
  button: (text: string, onClick: () => void, quiet?: boolean) => HTMLButtonElement;
}

const SEARCH_HELP: Record<SearchProvider, string> = {
  "": "Without a service, Clanky can still read pages you name.",
  brave: "Brave Search API. Get a key at api-dashboard.search.brave.com.",
  tavily: "Tavily, made for assistants. Get a key at app.tavily.com.",
  searxng: "Your own SearXNG server, with JSON output switched on. No key needed.",
};

/**
 * Draws the section. `change` runs a call and redraws with its result, or shows its error.
 */
export function toolsSection(kit: Kit, v: ToolsView, error: string, change: (call: () => Promise<ToolsView>) => void): HTMLElement[] {
  const { el, row, toggle, segmented, textField, button } = kit;

  const groups = v.groups.map((g) => {
    const desc = g.asks_first ? `${g.description} ${g.asks_first}` : g.description;
    return row(g.label, desc, toggle(g.label, g.enabled, (on) => change(() => toolsApi.set({ group: g.id, enabled: on }))));
  });

  const s = v.search;
  const searchRows: HTMLElement[] = [
    row(
      "Service",
      SEARCH_HELP[s.provider],
      segmented<SearchProvider>("Search service", [["", "None"], ["brave", "Brave"], ["tavily", "Tavily"], ["searxng", "SearXNG"]], s.provider, (search_provider) =>
        change(() => toolsApi.set({ search_provider })),
      ),
    ),
  ];
  if (s.needs_key) {
    const controls = el("div", { class: "controls" });
    if (s.key_saved) {
      controls.append(el("span", { class: "state on" }, "Saved"), button("Remove", () => change(() => toolsApi.setSearchKey("")), true));
    } else {
      const input = textField("search-key", "", "API key", () => {}, "password");
      controls.append(input, button("Save", () => change(() => toolsApi.setSearchKey(input.value))));
    }
    searchRows.push(row("API key", "Kept in your system keychain, never in a settings file.", controls, s.key_saved ? undefined : "search-key"));
  }
  if (s.provider === "searxng") {
    searchRows.push(
      row("Server", "For example https://search.example.org.", textField("searxng-url", s.searxng_url, "https://", (searxng_url) => change(() => toolsApi.set({ searxng_url }))), "searxng-url"),
    );
  }

  const folderRows = v.file_roots.map((root) =>
    row(root, "Clanky may read and write here.", button("Remove", () => change(() => toolsApi.set({ file_roots: v.file_roots.filter((r) => r !== root) })), true)),
  );
  if (folderRows.length === 0) folderRows.push(row("No folders", "The file tools can't touch anything until you add one.", el("span", { class: "state" }, "None")));
  folderRows.push(row("Add a folder", "Includes everything inside it.", button("Choose…", () => change(toolsApi.addFolder))));

  if (error) groups.unshift(row("That didn't work", error, el("span", { class: "state" }, "Error")));

  return [
    el("div", { class: "rows" }, ...groups),
    el("h2", { class: "group" }, "Web search"),
    el("div", { class: "rows" }, ...searchRows),
    el("h2", { class: "group" }, "Folders"),
    el("div", { class: "rows" }, ...folderRows),
  ];
}

/**
 * The shared terminal window: tabs with a real shell that the person and Clanky both type
 * in. The shells run in Rust (`clanky_tools::terminal`); this page draws them with xterm.js
 * and sends keys back. Lines Clanky typed get a "Clanky" label, and his tab shows a copper
 * gear that turns while he runs something.
 */
import "./fonts";
import { Terminal, type ITheme } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { api, type TerminalTab } from "./bridge";
import { contextMenu, copyText, shortcut, type MenuEntry } from "./contextmenu";

const THEME: ITheme = {
  background: "rgba(0, 0, 0, 0)",
  foreground: "#e6dccb",
  cursor: "#e3a27a",
  cursorAccent: "#22140c",
  selectionBackground: "rgba(198, 123, 75, 0.38)",
  black: "#2e2826",
  red: "#e3826f",
  green: "#a8d3a0",
  yellow: "#e9c46a",
  blue: "#8fb3d9",
  magenta: "#d4a0c8",
  cyan: "#8fcfc4",
  white: "#d6c9bc",
  brightBlack: "#8e8073",
  brightRed: "#f0b3a3",
  brightGreen: "#c4e5bd",
  brightYellow: "#f2d898",
  brightBlue: "#b5cfea",
  brightMagenta: "#e6c2dd",
  brightCyan: "#b4e3db",
  brightWhite: "#efe6d2",
};

const GEAR =
  '<circle cx="12" cy="12" r="3.2"/><path d="M12 2.5v3M12 18.5v3M2.5 12h3M18.5 12h3M5.3 5.3l2.1 2.1M16.6 16.6l2.1 2.1M5.3 18.7l2.1-2.1M16.6 7.4l2.1-2.1"/>';
const LOCK = '<rect x="5" y="11" width="14" height="10" rx="2"/><path d="M8 11V8a4 4 0 0 1 8 0v3"/>';
const CLOSE = '<path d="M2 2l8 8M10 2l-8 8"/>';

interface View {
  tab: TerminalTab;
  term: Terminal;
  fit: FitAddon;
  el: HTMLDivElement;
  /** Output that arrived before the tab's history was drawn. */
  queue: string[] | null;
}

const views = new Map<number, View>();
let order: number[] = [];
let active: number | null = null;
let renaming: number | null = null;
/** When the person last typed, so Clanky doesn't pull a tab away from under their hands. */
let lastTyped = 0;
const busyTyping = () => Date.now() - lastTyped < 3000;
let noteTimer = 0;

const $ = <T extends HTMLElement = HTMLElement>(sel: string) => document.querySelector(sel) as T;

function svg(paths: string, cls: string, label?: string): SVGSVGElement {
  const s = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  s.setAttribute("viewBox", "0 0 24 24");
  s.setAttribute("width", cls === "lock" ? "13" : "14");
  s.setAttribute("height", cls === "lock" ? "13" : "14");
  s.setAttribute("fill", "none");
  s.setAttribute("stroke", "currentColor");
  s.setAttribute("stroke-width", "2");
  s.setAttribute("stroke-linecap", "round");
  s.setAttribute("class", cls);
  if (label) {
    s.setAttribute("role", "img");
    s.setAttribute("aria-label", label);
  } else s.setAttribute("aria-hidden", "true");
  s.innerHTML = paths;
  return s;
}

function note(text: string): void {
  const el = $(".status-note");
  el.textContent = text;
  window.clearTimeout(noteTimer);
  if (text) noteTimer = window.setTimeout(() => (el.textContent = ""), 4000);
}

function fail(err: unknown): void {
  note(String(err instanceof Error ? err.message : err));
}

// --- terminals ---

function makeView(tab: TerminalTab): View {
  const el = document.createElement("div");
  el.className = "screen";
  el.hidden = true;
  $(".screens").append(el);
  const term = new Terminal({
    allowTransparency: true,
    // Decorations (the "Clanky" label) are still marked as proposed API.
    allowProposedApi: true,
    theme: THEME,
    fontFamily: 'ui-monospace, "SF Mono", Menlo, Consolas, "Cascadia Mono", monospace',
    fontSize: 13,
    lineHeight: 1.25,
    cursorBlink: true,
    scrollback: 5000,
    macOptionIsMeta: true,
  });
  const fit = new FitAddon();
  term.loadAddon(fit);
  term.open(el);
  const view: View = { tab, term, fit, el, queue: [] };
  term.onData((data) => {
    lastTyped = Date.now();
    void api.terminalInput(tab.id, data).catch(fail);
  });
  term.onResize(({ cols, rows }) => void api.terminalResize(tab.id, cols, rows).catch(() => {}));
  term.attachCustomKeyEventHandler((e) => keys(e, view));
  contextMenu(el, () => screenMenu(view));
  views.set(tab.id, view);
  return view;
}

/** Draws what the tab printed before this window opened. */
async function load(view: View): Promise<void> {
  const history = await api.terminalSnapshot(view.tab.id).catch(() => "");
  if (history) view.term.write(history);
  for (const chunk of view.queue ?? []) view.term.write(chunk);
  view.queue = null;
}

function fitActive(): void {
  const v = active != null ? views.get(active) : undefined;
  if (!v) return;
  try {
    v.fit.fit();
  } catch {
    // Not laid out yet.
  }
}

function select(id: number): void {
  active = id;
  for (const [vid, v] of views) v.el.hidden = vid !== id;
  render();
  fitActive();
  views.get(id)?.term.focus();
}

async function newTab(cwd?: string): Promise<void> {
  // Measure with a throwaway size; the new view fits itself once shown.
  const size = active != null ? views.get(active)?.term : undefined;
  const tab = await api.terminalNew(cwd ?? null, size?.cols ?? 100, size?.rows ?? 30);
  if (!views.has(tab.id)) void load(makeView(tab));
  if (!order.includes(tab.id)) order.push(tab.id);
  select(tab.id);
}

async function closeTab(id: number): Promise<void> {
  await api.terminalClose(id).catch(fail);
  dropView(id);
}

function dropView(id: number): void {
  const v = views.get(id);
  if (!v) return;
  v.term.dispose();
  v.el.remove();
  views.delete(id);
  order = order.filter((o) => o !== id);
  if (active === id) {
    const next = order[order.length - 1];
    if (next != null) select(next);
    else {
      active = null;
      render();
    }
  } else render();
}

/** A label beside the line where Clanky is about to type. */
function markClanky(view: View): void {
  const marker = view.term.registerMarker(0);
  const deco = view.term.registerDecoration({ marker, anchor: "right", width: 8 });
  deco?.onRender((el) => {
    if (el.dataset.ready) return;
    el.dataset.ready = "1";
    el.className += " by-clanky";
    el.textContent = "Clanky";
  });
}

// --- tabs from Rust ---

function applyTabs(tabs: TerminalTab[]): void {
  const seen = new Set<number>();
  for (const tab of tabs) {
    seen.add(tab.id);
    let view = views.get(tab.id);
    if (!view) {
      view = makeView(tab);
      order.push(tab.id);
      void load(view);
      if (active == null) select(tab.id);
    }
    const starts = !!tab.clanky_running && !view.tab.clanky_running;
    view.tab = tab;
    if (starts) {
      markClanky(view);
      // Show where Clanky works, unless the person is typing elsewhere right now.
      if (active !== tab.id && !busyTyping()) select(tab.id);
    }
  }
  for (const id of [...views.keys()]) if (!seen.has(id)) dropView(id);
  render();
}

// --- drawing ---

function render(): void {
  const strip = $(".tabs");
  strip.replaceChildren(
    ...order.map((id) => {
      const v = views.get(id)!;
      const t = v.tab;
      const on = id === active;
      const box = document.createElement("div");
      box.className = `ttab${on ? " on" : ""}${t.exited ? " exited" : ""}`;
      if (t.clanky_allowed && (t.clanky_used || t.clanky_running)) {
        box.append(
          svg(GEAR, t.clanky_running ? "gear turn" : "gear", t.clanky_running ? "Clanky is running a command here" : "Clanky has worked here"),
        );
      }
      if (!t.clanky_allowed) box.append(svg(LOCK, "lock", "Clanky can't use this tab"));
      if (renaming === id) {
        const input = document.createElement("input");
        input.className = "ttab-rename";
        input.value = t.title;
        input.setAttribute("aria-label", "Tab name");
        const done = (save: boolean) => {
          if (renaming !== id) return;
          renaming = null;
          if (save && input.value.trim() && input.value.trim() !== t.title) {
            void api.terminalRename(id, input.value).catch(fail);
          }
          render();
          v.term.focus();
        };
        input.addEventListener("keydown", (e) => {
          if (e.key === "Enter") done(true);
          else if (e.key === "Escape") done(false);
        });
        input.addEventListener("blur", () => done(true));
        box.append(input);
        queueMicrotask(() => {
          input.focus();
          input.select();
        });
      } else {
        const name = document.createElement("button");
        name.type = "button";
        name.className = "ttab-name";
        name.setAttribute("role", "tab");
        name.setAttribute("aria-selected", String(on));
        name.textContent = t.exited ? `${t.title} (exited)` : t.title;
        name.addEventListener("dblclick", () => startRename(id));
        box.append(name);
      }
      const x = document.createElement("button");
      x.type = "button";
      x.className = "ttab-x";
      x.setAttribute("aria-label", `Close ${t.title}`);
      x.append(svg(CLOSE, "x"));
      x.querySelector("svg")!.setAttribute("viewBox", "0 0 12 12");
      x.querySelector("svg")!.setAttribute("width", "10");
      x.querySelector("svg")!.setAttribute("height", "10");
      x.addEventListener("click", (e) => {
        e.stopPropagation();
        void closeTab(id);
      });
      box.append(x);
      box.addEventListener("click", () => {
        if (active !== id) select(id);
      });
      box.addEventListener("auxclick", (e) => {
        if (e.button === 1) void closeTab(id);
      });
      contextMenu(box, () => tabMenu(id));
      return box;
    }),
  );

  const v = active != null ? views.get(active) : undefined;
  $(".status-shell").textContent = v?.tab.shell ?? "";
  $(".status-cwd").textContent = v?.tab.cwd ?? "";
  const running = v?.tab.clanky_running ?? null;
  $(".status-run").hidden = !running;
  $(".stop").hidden = !running;
  $(".run-cmd").textContent = running ?? "";
  let empty = document.querySelector<HTMLDivElement>(".empty");
  if (!order.length && !empty) {
    empty = document.createElement("div");
    empty.className = "empty";
    empty.textContent = "No tabs open. Press the plus to start a shell.";
    $(".screens").append(empty);
  } else if (order.length && empty) empty.remove();
}

function startRename(id: number): void {
  renaming = id;
  render();
}

// --- menus and keys ---

function tabMenu(id: number): MenuEntry[] {
  const t = views.get(id)?.tab;
  if (!t) return [];
  return [
    { label: "Rename tab", run: () => startRename(id) },
    { label: "Duplicate tab", run: () => newTab(t.cwd).catch(fail) },
    "-",
    {
      label: "Clanky may use this tab",
      checked: t.clanky_allowed,
      run: () =>
        api
          .terminalSetClanky(id, !t.clanky_allowed)
          .then(() => note(t.clanky_allowed ? "Clanky can no longer see or type in this tab." : "Clanky can see and type in this tab again."))
          .catch(fail),
    },
    "-",
    {
      label: "Close other tabs",
      disabled: order.length < 2,
      run: () => Promise.all(order.filter((o) => o !== id).map((o) => closeTab(o))),
    },
    { label: "Close tab", key: shortcut("Ctrl+Shift+W"), danger: true, run: () => closeTab(id) },
  ];
}

async function paste(view: View): Promise<void> {
  const text = await api.clipboardRead().catch(() => navigator.clipboard?.readText() ?? "");
  if (text) view.term.paste(text);
}

function screenMenu(view: View): MenuEntry[] {
  const selected = view.term.getSelection();
  return [
    { label: "Copy", key: shortcut("Ctrl+Shift+C"), disabled: !selected, run: () => copyText(selected) },
    { label: "Paste", key: shortcut("Ctrl+Shift+V"), run: () => paste(view) },
    { label: "Select all", run: () => view.term.selectAll() },
    "-",
    {
      label: "Ask Clanky about the selection",
      disabled: !selected.trim(),
      run: () =>
        api
          .chatSend(`About this in my terminal (${view.tab.title}):\n\n\`\`\`\n${selected.trim()}\n\`\`\``)
          .then(() => note("Sent the selection to Clanky."))
          .catch(fail),
    },
    "-",
    { label: "Clear", key: shortcut("Ctrl+Shift+K"), run: () => view.term.clear() },
  ];
}

/** Window shortcuts; everything else goes to the shell. */
function keys(e: KeyboardEvent, view: View): boolean {
  if (e.type !== "keydown") return true;
  const mod = e.ctrlKey || e.metaKey;
  if (mod && e.key === "Tab") {
    const i = order.indexOf(view.tab.id);
    const next = order[(i + (e.shiftKey ? order.length - 1 : 1)) % order.length];
    if (next != null) select(next);
    return false;
  }
  if (!(mod && e.shiftKey)) return true;
  switch (e.key.toLowerCase()) {
    case "c":
      if (view.term.hasSelection()) copyText(view.term.getSelection());
      return false;
    case "v":
      void paste(view);
      return false;
    case "t":
      void newTab().catch(fail);
      return false;
    case "w":
      void closeTab(view.tab.id);
      return false;
    case "k":
      view.term.clear();
      return false;
    default:
      return true;
  }
}

// --- start ---

async function boot(): Promise<void> {
  const glass = await api.settingsGlass().catch(() => "solid" as const);
  document.documentElement.dataset.glass = glass;
  const win = getCurrentWindow();
  void win.show();
  for (const b of document.querySelectorAll<HTMLButtonElement>(".win-btn")) {
    b.addEventListener("click", () => {
      const action = b.dataset.action;
      if (action === "minimize") void win.minimize();
      else if (action === "maximize") void win.toggleMaximize();
      else void win.close();
    });
  }
  $(".add-tab").addEventListener("click", () => void newTab().catch(fail));
  $(".stop").addEventListener("click", () => {
    if (active != null) void api.terminalInterrupt(active).catch(fail);
  });
  new ResizeObserver(() => fitActive()).observe($(".screens"));

  await api.onTerminalOutput((id, data) => {
    const v = views.get(id);
    if (!v) return;
    if (v.queue) v.queue.push(data);
    else v.term.write(data);
  });
  await api.onTerminalTabs(applyTabs);

  const tabs = await api.terminalTabs();
  if (tabs.length) {
    applyTabs(tabs);
    if (active == null && order.length) select(order[0]);
  } else {
    render();
    await newTab().catch(fail);
  }
}

boot().catch((err) => console.error("[clanky] terminal failed", err));

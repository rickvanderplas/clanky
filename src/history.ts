/**
 * The chat history window: every conversation with Clanky, newest first. Read one again,
 * copy it, delete it, or pick it up in the bubble. The conversations live in Rust
 * (`ChatService`); this page only draws them.
 */
import "./fonts";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { api, type ChatSummary, type SavedChat } from "./bridge";
import { contextMenu, copyText, selectionIn, shortcut, type MenuEntry } from "./contextmenu";
import { renderMarkdown } from "./markdown";

const $ = <T extends HTMLElement>(sel: string) => document.querySelector<T>(sel)!;
const DAY = 86_400_000;
/** How long the Delete button waits for the second click. */
const CONFIRM_MS = 3000;

let chats: ChatSummary[] = [];
let picked: number | null = null;
let open: SavedChat | null = null;
let query = "";
let armedDelete = 0;

function startOfDay(d: Date): number {
  return new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
}

/** "Today", "Yesterday", or the date. */
function dayLabel(secs: number): string {
  const day = startOfDay(new Date(secs * 1000));
  const today = startOfDay(new Date());
  if (day === today) return "Today";
  if (day === today - DAY) return "Yesterday";
  return "Earlier";
}

function time(secs: number): string {
  return new Date(secs * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
}

function date(secs: number): string {
  const d = new Date(secs * 1000);
  const sameYear = d.getFullYear() === new Date().getFullYear();
  return d.toLocaleDateString([], { day: "numeric", month: "short", ...(sameYear ? {} : { year: "numeric" }) });
}

/** The time for today, otherwise the date. */
function when(secs: number): string {
  return dayLabel(secs) === "Today" ? time(secs) : date(secs);
}

function plural(n: number, one: string): string {
  return `${n} ${one}${n === 1 ? "" : "s"}`;
}

function transcript(chat: SavedChat): string {
  return chat.messages.map((m) => `${m.author === "you" ? "You" : "Clanky"}: ${m.text}`).join("\n\n");
}

async function load(): Promise<void> {
  chats = await api.chatHistory(query).catch(() => []);
  if (picked !== null && !chats.some((c) => c.id === picked)) {
    picked = query ? null : (chats[0]?.id ?? null);
  }
  if (picked === null && !query) picked = chats[0]?.id ?? null;
  open = picked === null ? null : await api.chatSaved(picked).catch(() => null);
  render();
}

async function pick(id: number): Promise<void> {
  picked = id;
  armedDelete = 0;
  open = await api.chatSaved(id).catch(() => null);
  render();
  $("main .transcript")?.scrollTo({ top: 0 });
}

async function remove(id: number): Promise<void> {
  armedDelete = 0;
  await api.chatDelete(id);
  if (picked === id) picked = null;
  await load();
}

function resume(id: number): void {
  // Fails only when the chat was deleted meanwhile; the list then catches up.
  void api.chatResume(id).catch(() => void load());
}

function rowMenu(c: ChatSummary): MenuEntry[] {
  return [
    { label: "Continue in Clanky", run: () => resume(c.id) },
    {
      label: "Copy chat",
      run: async () => {
        const chat = await api.chatSaved(c.id);
        if (chat) copyText(transcript(chat));
      },
    },
    "-",
    { label: "Delete", danger: true, run: () => remove(c.id) },
  ];
}

function renderList(): void {
  const list = $(".list");
  const groups = new Map<string, ChatSummary[]>();
  for (const c of chats) {
    const label = dayLabel(c.updated);
    groups.set(label, [...(groups.get(label) ?? []), c]);
  }
  const nodes: HTMLElement[] = [];
  for (const [label, items] of groups) {
    const group = document.createElement("section");
    group.className = "group";
    const h = document.createElement("h2");
    h.textContent = label;
    group.append(h);
    for (const c of items) {
      const b = document.createElement("button");
      b.type = "button";
      b.className = "row" + (c.id === picked ? " on" : "");
      if (c.id === picked) b.setAttribute("aria-current", "true");
      const title = document.createElement("span");
      title.className = "row-title";
      title.textContent = c.title || "Untitled chat";
      const t = document.createElement("span");
      t.className = "row-time";
      t.textContent = when(c.updated);
      const preview = document.createElement("span");
      preview.className = "row-preview";
      preview.textContent = c.current ? `In the bubble now. ${c.preview}` : c.preview;
      b.append(title, t, preview);
      b.addEventListener("click", () => void pick(c.id));
      contextMenu(b, () => rowMenu(c));
      group.append(b);
    }
    nodes.push(group);
  }
  if (chats.length === 0) {
    const p = document.createElement("p");
    p.className = "none";
    p.textContent = query ? "No chat mentions that." : "No chats yet.";
    nodes.push(p);
  }
  list.replaceChildren(...nodes);
}

function messageMenu(el: HTMLElement, text: string): MenuEntry[] {
  return [{ label: "Copy", key: shortcut("Ctrl+C"), run: () => copyText(selectionIn(el) || text) }];
}

function renderMain(): void {
  const main = $("main");
  if (!open) {
    const empty = document.createElement("div");
    empty.className = "empty";
    const p = document.createElement("p");
    p.textContent =
      chats.length === 0 && !query
        ? "Chats land here as soon as you talk to Clanky, on any of your devices. Click him to start one."
        : "Pick a chat on the left.";
    empty.append(p);
    main.replaceChildren(empty, footer());
    return;
  }
  const chat = open;
  const head = document.createElement("div");
  head.className = "head";
  const titles = document.createElement("div");
  titles.className = "titles";
  const h1 = document.createElement("h1");
  h1.textContent = chat.title || "Untitled chat";
  const meta = document.createElement("span");
  meta.className = "meta";
  const day = dayLabel(chat.started || chat.updated);
  const started = chat.started || chat.updated;
  meta.textContent = `${day === "Earlier" ? date(started) : day} at ${time(started)}, ${plural(chat.messages.length, "message")}`;
  titles.append(h1, meta);

  const actions = document.createElement("div");
  actions.className = "actions";
  const resumeBtn = document.createElement("button");
  resumeBtn.type = "button";
  resumeBtn.className = "btn-copper";
  resumeBtn.textContent = "Continue in Clanky";
  resumeBtn.addEventListener("click", () => resume(chat.id));
  const copyBtn = document.createElement("button");
  copyBtn.type = "button";
  copyBtn.className = "btn-outline";
  copyBtn.textContent = "Copy";
  copyBtn.addEventListener("click", () => {
    copyText(transcript(chat));
    copyBtn.textContent = "Copied";
    setTimeout(() => (copyBtn.textContent = "Copy"), 1500);
  });
  const deleteBtn = document.createElement("button");
  deleteBtn.type = "button";
  deleteBtn.className = "btn-outline btn-danger";
  const armed = armedDelete > Date.now();
  deleteBtn.textContent = armed ? "Delete for good" : "Delete";
  deleteBtn.addEventListener("click", () => {
    if (armedDelete > Date.now()) return void remove(chat.id);
    armedDelete = Date.now() + CONFIRM_MS;
    renderMain();
    setTimeout(() => armedDelete <= Date.now() && renderMain(), CONFIRM_MS + 50);
  });
  actions.append(resumeBtn, copyBtn, deleteBtn);
  head.append(titles, actions);

  const scroll = document.createElement("div");
  scroll.className = "transcript";
  const log = document.createElement("div");
  log.className = "messages";
  for (const m of chat.messages) {
    let el: HTMLElement;
    if (m.author === "you") {
      el = document.createElement("div");
      el.className = "msg you";
      el.textContent = m.text;
    } else {
      el = renderMarkdown(m.text);
      el.classList.add("msg", "clanky");
    }
    contextMenu(el, () => messageMenu(el, m.text));
    log.append(el);
  }
  scroll.append(log);
  main.replaceChildren(head, scroll, footer());
}

function footer(): HTMLElement {
  const p = document.createElement("p");
  p.className = "footer";
  p.textContent = query
    ? `${plural(chats.length, "chat")} mention “${query}”.`
    : `${plural(chats.length, "chat")}, synced with your Clanky server when sync is on.`;
  return p;
}

function render(): void {
  renderList();
  renderMain();
}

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

  const search = $<HTMLInputElement>("#search");
  let searchTimer = 0;
  search.addEventListener("input", () => {
    clearTimeout(searchTimer);
    searchTimer = window.setTimeout(() => {
      query = search.value.trim();
      void load();
    }, 150);
  });
  document.addEventListener("keydown", (e) => {
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "f") {
      e.preventDefault();
      search.focus();
      search.select();
    } else if (e.key === "Escape" && document.activeElement === search && search.value) {
      search.value = "";
      query = "";
      void load();
    }
  });

  await api.onChatHistory(() => void load());
  await api.onSyncChanged(() => void load());
  await load();
}

boot().catch((err) => console.error("[clanky] history failed to start", err));

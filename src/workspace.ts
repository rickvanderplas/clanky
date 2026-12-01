/**
 * The workspace: one window for every project. The project switcher sits at the top of
 * the side column; each project has the same tabs: Overview, Chat, Code, Artifacts and
 * Settings. The project views live in `projects.ts`, the Code tab in `code.ts`; this file
 * owns the window, the switcher and the tabs.
 */
import "./fonts";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { api, type ProjectSummary, type ProjectView } from "./bridge";
import { setCodeActive, setCodeProject, startCode } from "./code";
import { contextMenu, copyText, type MenuEntry } from "./contextmenu";
import { startProjects, type ProjectViews, type View } from "./projects";

type Tab = "overview" | "chat" | "code" | "artifacts" | "settings";

const TABS: [Tab, string][] = [
  ["overview", "Overview"],
  ["chat", "Chat"],
  ["code", "Code"],
  ["artifacts", "Artifacts"],
  ["settings", "Settings"],
];

const TAB_VIEW: Record<Exclude<Tab, "code">, View> = {
  overview: { kind: "project" },
  chat: { kind: "chat" },
  artifacts: { kind: "artifacts" },
  settings: { kind: "settings", section: "general" },
};

const STORE_KEY = "clanky.workspace";

function tabOf(view: View): Exclude<Tab, "code"> {
  switch (view.kind) {
    case "chat":
    case "thread":
      return "chat";
    case "artifacts":
    case "artifact":
      return "artifacts";
    case "settings":
      return "settings";
    default:
      return "overview";
  }
}

function el<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  props: Record<string, unknown> = {},
  ...children: (Node | string | null | false | undefined)[]
): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  for (const [k, v] of Object.entries(props)) {
    if (k === "class") node.className = String(v);
    else (node as unknown as Record<string, unknown>)[k] = v;
  }
  for (const c of children) if (c) node.append(c);
  return node;
}

/** Remembers the last project and tab on this device; storage may be unavailable. */
function remembered(): { project?: number; tab?: Tab } {
  try {
    return JSON.parse(localStorage.getItem(STORE_KEY) ?? "{}");
  } catch {
    return {};
  }
}

function remember(project: number | undefined, tab: Tab): void {
  try {
    localStorage.setItem(STORE_KEY, JSON.stringify({ project, tab }));
  } catch {
    /* not essential */
  }
}

const ICON_UPDOWN =
  '<svg aria-hidden="true" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M7 10l5-5 5 5M7 14l5 5 5-5"/></svg>';
const ICON_GEAR =
  '<svg aria-hidden="true" width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.8-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.8 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.8.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.8V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1z"/></svg>';

function icon(svg: string): HTMLElement {
  const span = el("span", { class: "icon" });
  span.innerHTML = svg;
  return span;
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

  const switcher = document.querySelector<HTMLElement>(".switcher")!;
  const tablist = document.querySelector<HTMLElement>(".ws-tabs")!;
  const sideProject = document.querySelector<HTMLElement>(".side-project")!;
  const sideCode = document.querySelector<HTMLElement>(".side-code")!;
  const paneProject = document.querySelector<HTMLElement>(".pane-project")!;
  const codeView = document.querySelector<HTMLElement>(".code-view")!;
  const titleSub = document.querySelector<HTMLElement>(".title-sub")!;

  let projects: ProjectSummary[] = [];
  let current: ProjectView | null = null;
  let tab: Tab = "overview";
  let open = false; // the switcher's list
  let showArchived = false;
  let creating = false;
  let search = "";
  let createError = "";
  let views: ProjectViews;

  const loadProjects = async () => {
    projects = await api.projects().catch(() => projects);
  };

  // --- Tabs ---

  const tabButtons = new Map<Tab, HTMLButtonElement>();
  for (const [key, label] of TABS) {
    const b = el("button", { type: "button", class: `ws-tab${key === "settings" ? " end" : ""}` });
    b.setAttribute("role", "tab");
    b.id = `tab-${key}`;
    if (key === "settings") b.append(icon(ICON_GEAR));
    b.append(el("span", {}, label));
    if (key === "chat") b.append(el("span", { class: "count", hidden: true, title: "Threads that need you" }));
    b.addEventListener("click", () => void show(key));
    tabButtons.set(key, b);
    if (key === "settings") tablist.append(el("span", { class: "ws-tabs-space" }));
    tablist.append(b);
  }
  // Arrow keys move between tabs, as in any tab list.
  tablist.addEventListener("keydown", (e) => {
    if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
    const keys = TABS.map(([k]) => k);
    const next = keys[(keys.indexOf(tab) + (e.key === "ArrowRight" ? 1 : keys.length - 1)) % keys.length];
    e.preventDefault();
    void show(next).then(() => tabButtons.get(next)?.focus());
  });

  function drawTabs() {
    for (const [key, b] of tabButtons) {
      const on = key === tab;
      b.classList.toggle("on", on);
      b.setAttribute("aria-selected", String(on));
      b.tabIndex = on ? 0 : -1;
      b.disabled = !current;
    }
    // Threads that wait on the person, and questions Clanky asks in the chat himself.
    const needs = (current?.threads.filter((t) => t.state === "blocked").length ?? 0) + (current?.decisions.filter((d) => d.thread === null).length ?? 0);
    const count = tabButtons.get("chat")!.querySelector<HTMLElement>(".count")!;
    count.hidden = needs === 0;
    count.textContent = String(needs);
  }

  /** Switches tab for the open project. */
  async function show(next: Tab) {
    if (!current) return;
    tab = next;
    remember(current.id, tab);
    const code = next === "code";
    paneProject.hidden = code;
    sideProject.hidden = code;
    codeView.hidden = !code;
    sideCode.hidden = !code;
    if (code) {
      views.pause();
      titleSub.textContent = "Code";
      await setCodeProject(String(current.id));
      setCodeActive(true);
    } else {
      setCodeActive(false);
      await views.go(TAB_VIEW[next]);
    }
    drawTabs();
  }

  // --- Project switcher ---

  async function pick(id: number) {
    open = false;
    search = "";
    const keep = tab;
    await views.open(id, keep === "code" ? TAB_VIEW.overview : TAB_VIEW[keep]);
    if (keep === "code") await show("code");
    drawSwitcher();
  }

  function projectMenu(p: ProjectSummary): MenuEntry[] {
    return [
      { label: "Open", key: "Enter", run: () => pick(p.id) },
      { label: "Open chat", run: () => views.open(p.id, TAB_VIEW.chat) },
      "-",
      { label: "Copy name", run: () => copyText(p.name) },
      "-",
      {
        label: p.archived ? "Restore" : "Archive",
        run: async () => {
          await api.updateProject(p.id, { archived: !p.archived }).catch(() => {});
          await loadProjects();
          await views.open(p.id, TAB_VIEW.overview);
        },
      },
    ];
  }

  function drawSwitcher() {
    const name = current?.name ?? "No project";
    const summary = projects.find((p) => p.id === current?.id);
    const head = el(
      "button",
      { type: "button", class: "switch-btn" },
      el("span", { class: "mark", ariaHidden: "true" }, (current?.name ?? "?").trim().charAt(0).toUpperCase() || "?"),
      el(
        "span",
        { class: "switch-text" },
        el("span", { class: "switch-name" }, name),
        el("span", { class: "switch-meta" }, summary?.archived ? "Archived" : summary?.meta || "Pick or make a project"),
      ),
      icon(ICON_UPDOWN),
    );
    head.setAttribute("aria-haspopup", "listbox");
    head.setAttribute("aria-expanded", String(open));
    head.setAttribute("aria-label", `Project: ${name}. Switch project`);
    head.addEventListener("click", () => {
      open = !open;
      creating = false;
      createError = "";
      if (open) void loadProjects().then(drawSwitcher);
      drawSwitcher();
    });
    if (summary) contextMenu(head, () => projectMenu(summary));
    if (!open) {
      switcher.replaceChildren(head);
      return;
    }

    const find = el("input", { class: "field", id: "find-project", placeholder: "Find a project", value: search, autocomplete: "off", spellcheck: false });
    const list = el("div", { class: "switch-list" });
    list.setAttribute("role", "listbox");
    list.setAttribute("aria-label", "Projects");
    const fill = () => {
      const q = search.trim().toLowerCase();
      const shown = projects.filter((p) => p.archived === showArchived && p.name.toLowerCase().includes(q));
      list.replaceChildren(
        ...shown.map((p) => {
          const b = el(
            "button",
            { type: "button", class: "switch-item" },
            el("span", { class: "mark", ariaHidden: "true" }, p.name.trim().charAt(0).toUpperCase() || "?"),
            el("span", { class: "switch-text" }, el("span", { class: "switch-name" }, p.name), el("span", { class: "switch-meta" }, p.meta)),
          );
          b.setAttribute("role", "option");
          b.setAttribute("aria-selected", String(p.id === current?.id));
          b.addEventListener("click", () => void pick(p.id));
          contextMenu(b, () => projectMenu(p));
          return b;
        }),
      );
      if (shown.length === 0)
        list.append(el("p", { class: "switch-empty" }, showArchived ? "No archived projects." : q ? "No project matches." : "No projects yet."));
    };
    find.addEventListener("input", () => {
      search = find.value;
      fill();
    });
    find.addEventListener("keydown", (e) => {
      if (e.key === "Enter") list.querySelector<HTMLButtonElement>(".switch-item")?.click();
    });
    fill();

    const archivedCount = projects.filter((p) => p.archived).length;
    let foot: HTMLElement;
    if (creating) {
      const input = el("input", { class: "field", id: "new-project", placeholder: "Project name", autocomplete: "off" });
      const create = async () => {
        const value = input.value.trim();
        if (!value) return;
        try {
          const id = await api.createProject(value);
          creating = false;
          await loadProjects();
          await pick(id);
        } catch (e) {
          createError = String(e);
          drawSwitcher();
        }
      };
      input.addEventListener("keydown", (e) => {
        if (e.key === "Enter") void create();
        if (e.key === "Escape") {
          e.stopPropagation();
          creating = false;
          drawSwitcher();
        }
      });
      const make = el("button", { type: "button", class: "btn" }, "Create");
      make.addEventListener("click", () => void create());
      const cancel = el("button", { type: "button", class: "link-btn" }, "Cancel");
      cancel.addEventListener("click", () => {
        creating = false;
        drawSwitcher();
      });
      foot = el(
        "div",
        { class: "switch-new" },
        el("label", { class: "sr-only", htmlFor: "new-project" }, "Project name"),
        input,
        createError && el("p", { class: "error", role: "alert" }, createError),
        el("div", { class: "actions" }, make, cancel),
      );
      setTimeout(() => input.focus());
    } else {
      const add = el("button", { type: "button", class: "link-btn" }, "New project");
      add.addEventListener("click", () => {
        creating = true;
        createError = "";
        drawSwitcher();
      });
      const archived = el("button", { type: "button", class: "link-btn" }, showArchived ? "Back to projects" : `Archived (${archivedCount})`);
      archived.hidden = archivedCount === 0 && !showArchived;
      archived.addEventListener("click", () => {
        showArchived = !showArchived;
        drawSwitcher();
      });
      foot = el("div", { class: "switch-foot" }, add, archived);
    }

    const pop = el(
      "div",
      { class: "switch-pop" },
      el("label", { class: "sr-only", htmlFor: "find-project" }, "Find a project"),
      find,
      list,
      foot,
    );
    switcher.replaceChildren(head, pop);
    if (!creating) setTimeout(() => find.focus());
  }

  // Pointer down, not click: a click inside redraws the switcher before it reaches here.
  document.addEventListener("pointerdown", (e) => {
    if (open && !(e.target as Element).closest(".switcher") && !(e.target as Element).closest(".cm")) {
      open = false;
      drawSwitcher();
    }
  });
  document.addEventListener(
    "keydown",
    (e) => {
      if (e.key === "Escape" && open) {
        e.stopPropagation();
        open = false;
        drawSwitcher();
        switcher.querySelector<HTMLButtonElement>(".switch-btn")?.focus();
      }
    },
    true,
  );

  // --- Start ---

  views = await startProjects({
    onView(project, view) {
      const changed = project?.id !== current?.id || project?.name !== current?.name || project?.archived !== current?.archived;
      current = project;
      // A button in a project view can change tab, for example "Ask Clanky".
      if (tab !== "code") tab = tabOf(view);
      if (current) remember(current.id, tab);
      if (changed) void loadProjects().then(drawSwitcher);
      drawTabs();
      drawSwitcher();
    },
    showCode: () => void show("code"),
  });
  await startCode();
  await loadProjects();

  const last = remembered();
  const start = projects.find((p) => p.id === last.project && !p.archived) ?? projects.find((p) => !p.archived);
  const startTab: Tab = last.tab && TABS.some(([k]) => k === last.tab) ? last.tab : "overview";
  if (start) {
    await views.open(start.id, startTab === "code" ? TAB_VIEW.overview : TAB_VIEW[startTab]);
    if (startTab === "code") await show("code");
  } else {
    await views.go(TAB_VIEW.overview);
  }
  drawSwitcher();
  drawTabs();
}

boot().catch((err) => console.error("[clanky] workspace failed", err));

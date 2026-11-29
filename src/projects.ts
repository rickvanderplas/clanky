/**
 * The projects window (ADR 0003): a project's instructions, memory, sources and
 * artifacts, the project chat with the threads Clanky runs, and the artifact viewer.
 * Rust checks every right; this page only draws what comes back.
 */
import "./fonts";
import { convertFileSrc } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { Avatar } from "./avatar";
import { contextMenu, copyText, selectionIn, shortcut, type MenuEntry } from "./contextmenu";
import { renderMarkdown } from "./markdown";
import {
  api,
  type ArtifactView,
  type DecisionView,
  type ProjectChatLine,
  type ProjectSummary,
  type ProjectView,
  type ThreadState,
  type ThreadView,
} from "./bridge";

type View =
  | { kind: "project" }
  | { kind: "chat" }
  | { kind: "thread"; id: number }
  | { kind: "artifact"; id: number; version?: number; source?: boolean };

const STATE_LABEL: Record<ThreadState, string> = {
  queued: "Queued",
  working: "Working",
  blocked: "Needs you",
  review_ready: "Review ready",
  done: "Done",
  failed: "Failed",
  stopped: "Stopped",
};

const ORIGIN_LABEL = {
  clanky: "Saved by Clanky",
  coding_run: "Saved from a coding run",
  person: "Edited by you",
} as const;

const SOURCE_KINDS: ["repo" | "folder" | "file", string][] = [
  ["repo", "Repository"],
  ["folder", "Folder"],
  ["file", "File"],
];

/** How long a deleted memory can still be brought back. */
const UNDO_MS = 6000;
/** How often the threads and the project chat refresh while they are open. */
const POLL_MS = 2000;

type Child = Node | string | null | undefined | false;

type ElProps<K extends keyof HTMLElementTagNameMap> = Omit<Partial<HTMLElementTagNameMap[K]>, "style"> & { class?: string; style?: string };

function el<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  props: ElProps<K> = {} as ElProps<K>,
  ...children: Child[]
): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  const { class: cls, style, ...rest } = props;
  if (cls) node.className = cls;
  if (style) node.setAttribute("style", style);
  Object.assign(node, rest);
  for (const c of children) if (c) node.append(c);
  return node;
}

function button(text: string, onClick: () => void, cls = "btn"): HTMLButtonElement {
  const b = el("button", { type: "button", class: cls }, text);
  b.addEventListener("click", onClick);
  return b;
}

function ago(secs: number): string {
  const d = Math.max(0, Date.now() / 1000 - secs);
  if (d < 60) return "just now";
  if (d < 3600) return `${Math.floor(d / 60)} min ago`;
  if (d < 86400) return `${Math.floor(d / 3600)} h ago`;
  return new Date(secs * 1000).toLocaleDateString(undefined, {
    day: "numeric",
    month: "short",
  });
}

function stateTag(state: ThreadState): HTMLElement {
  return el("span", { class: `st st-${state}` }, STATE_LABEL[state]);
}

function sectionHead(id: string, title: string, note?: string): HTMLElement {
  return el("div", { class: "section-head" }, el("h2", { class: "section", id }, title), note && el("span", { class: "note" }, note));
}

/** A Markdown artifact: the shared renderer, laid out as a document. */
function markdown(src: string): HTMLElement {
  return el("article", { class: "markdown" }, renderMarkdown(src, { breaks: false }));
}

/** An SVG shown as an image: scripts and outside requests don't run there. */
function svgImage(svg: string, label: string): HTMLElement {
  const img = el("img", {
    alt: label,
    src: `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`,
  });
  return el("div", { class: "svg" }, img);
}

let mermaidCount = 0;
async function mermaidImage(src: string, label: string): Promise<HTMLElement> {
  const { default: mermaid } = await import("mermaid");
  mermaid.initialize({
    startOnLoad: false,
    securityLevel: "strict",
    theme: "base",
    themeVariables: {
      darkMode: true,
      background: "transparent",
      fontFamily: "Schibsted Grotesk, sans-serif",
      fontSize: "14px",
      primaryColor: "#2e2826",
      primaryTextColor: "#efe6d2",
      primaryBorderColor: "#c67b4b",
      lineColor: "#c2b3a6",
      secondaryColor: "#463a33",
      tertiaryColor: "#221e1c",
    },
    flowchart: { htmlLabels: false, useMaxWidth: false },
  });
  try {
    const { svg } = await mermaid.render(`mermaid-${++mermaidCount}`, src);
    return svgImage(svg, label);
  } catch (err) {
    return el("pre", {}, `This diagram doesn't parse.\n\n${String(err)}`);
  }
}

async function boot() {
  const glass = await api.projectsGlass().catch(() => "solid" as const);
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

  const nav = document.querySelector<HTMLElement>("nav")!;
  const main = document.querySelector<HTMLElement>("main")!;
  const titleSub = document.querySelector<HTMLElement>(".title-sub")!;
  const titlePage = document.querySelector<HTMLElement>(".title-page")!;

  let projects: ProjectSummary[] = [];
  let current: ProjectView | null = null;
  let view: View = { kind: "project" };
  let search = "";
  let error = "";
  let poll: number | undefined;

  // Memory deletes wait out the undo window before they reach Rust.
  let pendingDelete: { project: number; memory: number; timer: number } | null = null;
  const commitDelete = async () => {
    if (!pendingDelete) return;
    const { project, memory, timer } = pendingDelete;
    pendingDelete = null;
    clearTimeout(timer);
    await api.deleteMemory(project, memory).catch((e) => (error = String(e)));
  };

  // Project chat state that lives only in this window.
  // Lines seen per project, and where the "While you were away" divider goes this visit.
  const seen = new Map<number, number>();
  let dividerAt: number | undefined;
  const answered = new Map<number, { project: number; question: string; chosen: string }>();
  let spriteStatus = "";
  let sending = false;
  const composer = el("textarea", {
    rows: 2,
    placeholder: "Ask Clanky about the project or start new work",
    id: "composer",
  });
  composer.addEventListener("keydown", (e) => {
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      void send();
    }
  });

  const chatSprite = new Avatar();

  async function loadProjects() {
    projects = await api.projects();
  }

  async function open(id: number, next: View = { kind: "project" }) {
    await commitDelete();
    try {
      current = await api.project(id);
      error = "";
    } catch (e) {
      // Keep the list on screen, so one project that fails to open hides nothing else.
      current = null;
      error = `Couldn't open this project: ${String(e)}`;
    }
    dividerAt = seen.get(id);
    view = next;
    await render();
  }

  async function go(next: View) {
    await commitDelete();
    if (next.kind === "chat" && view.kind !== "chat" && current) dividerAt = seen.get(current.id);
    view = next;
    error = "";
    await render();
  }

  // --- Navigation column ---

  function projectNav(): Child[] {
    const find = el("input", {
      class: "field",
      id: "find",
      placeholder: "Find a project",
      value: search,
      autocomplete: "off",
    });
    find.addEventListener("input", () => {
      search = find.value;
      list.replaceChildren(...items());
    });
    const items = () =>
      projects
        .filter((p) => !p.archived && p.name.toLowerCase().includes(search.trim().toLowerCase()))
        .map((p) => {
          const b = el(
            "button",
            { type: "button", class: "item" },
            el("span", { class: "item-title" }, p.name),
            el("span", { class: "item-meta" }, p.meta),
          );
          if (current?.id === p.id) b.setAttribute("aria-current", "page");
          b.addEventListener("click", () => void open(p.id));
          contextMenu(b, () => projectMenu(p));
          return b;
        });
    const list = el("div", { class: "nav-group" }, ...items());

    const creating = el("div", { class: "stack" });
    const newButton = button(
      "New project",
      () => {
        const name = el("input", {
          class: "field",
          placeholder: "Project name",
          autocomplete: "off",
        });
        const create = async () => {
          if (!name.value.trim()) return;
          try {
            const id = await api.createProject(name.value.trim());
            await loadProjects();
            await open(id);
          } catch (e) {
            error = String(e);
            await render();
          }
        };
        name.addEventListener("keydown", (e) => {
          if (e.key === "Enter") void create();
          if (e.key === "Escape") creating.replaceChildren(newButton);
        });
        creating.replaceChildren(
          el("label", { class: "sr-only", htmlFor: "new-name" }, "Project name"),
          Object.assign(name, { id: "new-name" }),
          el(
            "div",
            { class: "actions" },
            button("Create", () => void create()),
            button("Cancel", () => creating.replaceChildren(newButton), "link-btn"),
          ),
        );
        name.focus();
      },
      "btn quiet",
    );
    newButton.style.alignSelf = "flex-start";
    creating.append(newButton);

    const archived = projects.filter((p) => p.archived);
    return [
      el("label", { class: "sr-only", htmlFor: "find" }, "Find a project"),
      find,
      list,
      creating,
      archived.length > 0 &&
        el(
          "div",
          { class: "nav-group bottom" },
          el("h2", {}, "Archived"),
          ...archived.map((p) => {
            const b = el("button", { type: "button", class: "item" }, el("span", { class: "item-meta" }, p.name));
            if (current?.id === p.id) b.setAttribute("aria-current", "page");
            b.addEventListener("click", () => void open(p.id));
            contextMenu(b, () => projectMenu(p));
            return b;
          }),
        ),
    ];
  }

  // --- Right-click menus ---

  function projectMenu(p: ProjectSummary): MenuEntry[] {
    return [
      { label: "Open", key: "Enter", run: () => open(p.id) },
      { label: "Open threads", run: () => open(p.id, { kind: "chat" }) },
      "-",
      { label: "Copy name", run: () => copyText(p.name) },
      "-",
      {
        label: p.archived ? "Restore" : "Archive",
        run: async () => {
          await api.updateProject(p.id, { archived: !p.archived }).catch((e) => (error = String(e)));
          await loadProjects();
          await open(p.id);
        },
      },
    ];
  }

  function threadMenu(p: ProjectView, t: { id: number; title: string; state: ThreadState }): MenuEntry[] {
    const running = ["working", "queued", "review_ready"].includes(t.state);
    return [
      { label: "Open", key: "Enter", run: () => go({ kind: "thread", id: t.id }) },
      { label: "Open project chat", run: () => go({ kind: "chat" }) },
      { label: "Copy title", run: () => copyText(t.title) },
      ...(p.can_write
        ? [
            "-" as const,
            {
              label: "Stop",
              disabled: !running,
              run: async () => {
                await api.stopThread(t.id).catch((e) => (error = String(e)));
                await refresh();
              },
            },
          ]
        : []),
    ];
  }

  function artifactMenu(a: { id: number; title: string }): MenuEntry[] {
    return [
      { label: "Open", key: "Enter", run: () => go({ kind: "artifact", id: a.id }) },
      { label: "View source", run: () => go({ kind: "artifact", id: a.id, source: true }) },
      { label: "Copy title", run: () => copyText(a.title) },
    ];
  }

  function back(): HTMLElement {
    return button(`← ${current!.name}`, () => void go({ kind: "project" }), "back");
  }

  function threadsNav(p: ProjectView): Child[] {
    const slots = el("div", { class: "slot-bar" });
    for (let i = 0; i < p.limit; i++) slots.append(el("span", { class: i < p.working ? "on" : "" }));
    const label = `${p.working} of ${p.limit} working${p.queued ? `, ${p.queued} queued` : ""}`;
    slots.setAttribute("role", "img");
    slots.setAttribute("aria-label", label);
    const chat = el(
      "button",
      { type: "button", class: "item" },
      el("span", { class: "item-title" }, "Project chat"),
      el("span", { class: "item-meta" }, "Talk to Clanky about all threads"),
    );
    if (view.kind === "chat") chat.setAttribute("aria-current", "page");
    chat.addEventListener("click", () => void go({ kind: "chat" }));
    return [
      back(),
      el("div", { class: "slots" }, slots, el("span", {}, label)),
      chat,
      p.threads.length > 0 &&
        el(
          "div",
          { class: "nav-group" },
          el("h2", {}, "Threads"),
          ...p.threads.map((t) => {
            const b = el(
              "button",
              { type: "button", class: "item thread" },
              el("span", { class: "item-title" }, t.title),
              stateTag(t.state),
              el("span", { class: "item-meta" }, `${t.runner}, ${ago(t.updated)}`),
            );
            if (view.kind === "thread" && view.id === t.id) b.setAttribute("aria-current", "page");
            b.addEventListener("click", () => void go({ kind: "thread", id: t.id }));
            contextMenu(b, () => threadMenu(p, t));
            return b;
          }),
        ),
    ];
  }

  function artifactNav(p: ProjectView, a: ArtifactView): Child[] {
    const versions: HTMLElement[] = [];
    for (let n = a.versions; n >= 1; n--) {
      const b = el(
        "button",
        { type: "button", class: "item version" },
        el("span", { class: "version-n" }, `v${n}`),
        el("span", { class: "item-meta" }, n === a.versions ? "Current" : "Earlier version"),
      );
      if (n === a.version) b.setAttribute("aria-current", "page");
      b.addEventListener("click", () => void go({ kind: "artifact", id: a.id, version: n }));
      contextMenu(b, () => [
        { label: "Open", key: "Enter", run: () => go({ kind: "artifact", id: a.id, version: n }) },
        { label: "View source", run: () => go({ kind: "artifact", id: a.id, version: n, source: true }) },
        ...(a.can_write && n < a.versions
          ? ["-" as const, { label: `Restore as version ${a.versions + 1}`, run: () => restoreVersion(a.id, n) }]
          : []),
      ]);
      versions.push(b);
    }
    return [
      back(),
      el(
        "div",
        { class: "nav-group" },
        el("h2", {}, "In this project"),
        ...p.artifacts.map((x) => {
          const b = el(
            "button",
            { type: "button", class: "item" },
            el("span", { class: "item-title" }, x.title),
            el("span", { class: "item-meta" }, x.kind),
          );
          if (x.id === a.id) b.setAttribute("aria-current", "page");
          b.addEventListener("click", () => void go({ kind: "artifact", id: x.id }));
          contextMenu(b, () => artifactMenu(x));
          return b;
        }),
      ),
      el("div", { class: "nav-group" }, el("h2", {}, "Versions"), ...versions),
    ];
  }

  // --- Project page ---

  function projectPage(p: ProjectView): HTMLElement {
    const instr = el("textarea", {
      class: "field",
      id: "instr",
      rows: 5,
      value: p.instructions,
      readOnly: !p.can_write,
    });
    const status = el("span", { class: "note" });
    const save = button("Save instructions", async () => {
      try {
        await api.updateProject(p.id, { instructions: instr.value });
        p.instructions = instr.value;
        save.disabled = true;
        status.textContent = "Saved. Applies from the next message.";
      } catch (e) {
        status.textContent = String(e);
      }
    });
    save.disabled = true;
    instr.addEventListener("input", () => {
      save.disabled = instr.value === p.instructions;
      status.textContent = "";
    });

    return el(
      "div",
      { class: "page" },
      el(
        "header",
        {},
        el("div", { class: "page-title" }, el("h1", {}, p.name), el("p", { class: "meta", style: "margin:0" }, p.members)),
        el(
          "div",
          { class: "actions" },
          p.can_manage && button(p.archived ? "Restore" : "Archive", () => void archive(p, !p.archived), "btn quiet"),
          button("Open threads", () => void go({ kind: "chat" })),
        ),
      ),
      el(
        "div",
        { class: "page-col" },
        el(
          "section",
          { class: "stack" },
          sectionHead("h-instr", "Instructions", "Clanky follows these in every conversation in this project."),
          el("label", { class: "sr-only", htmlFor: "instr" }, "Project instructions"),
          instr,
          p.can_write && el("div", { class: "actions" }, save, status),
        ),
        memorySection(p),
      ),
      el("aside", { class: "page-side" }, sourcesSection(p), conversations(p), artifactsSection(p)),
    );
  }

  async function archive(p: ProjectView, on: boolean) {
    await api.updateProject(p.id, { archived: on }).catch((e) => (error = String(e)));
    await loadProjects();
    await open(p.id);
  }

  function memorySection(p: ProjectView): HTMLElement {
    const undo = el("div", { class: "banner msg-in", role: "status" });
    undo.hidden = true;
    const rows = el("div", { class: "list" });
    const visible = () => p.memory.filter((m) => !(pendingDelete && pendingDelete.memory === m.id));

    const draw = () => {
      const items = visible();
      rows.replaceChildren(
        ...items.map((m) => {
          const text = el("span", {}, m.text);
          const meta = el("span", { class: "note" }, `${ORIGIN_LABEL[m.origin]}, ${ago(m.created)}`);
          const body = el("div", { class: "memory-text" }, text, meta);
          const actions = el("div", { class: "actions" });
          const row = el("div", { class: "memory-row" }, body, actions);
          contextMenu(row, () => [
            ...(p.can_write ? [{ label: "Edit", key: "Enter", run: editing }] : []),
            { label: "Copy", key: shortcut("Ctrl+C"), run: () => copyText(m.text) },
            ...(p.can_write ? ["-" as const, { label: "Delete", danger: true, run: () => remove(m.id) }] : []),
          ]);
          const viewing = () => {
            body.replaceChildren(text, meta);
            actions.replaceChildren(
              button("Edit", editing, "link-btn"),
              button("Delete", () => void remove(m.id), "link-btn"),
            );
          };
          const editing = () => {
            const input = el("input", {
              class: "field",
              value: m.text,
              ariaLabel: "Edit memory",
            });
            const commit = async () => {
              const next = input.value.trim();
              if (!next || next === m.text) return viewing();
              try {
                await api.editMemory(p.id, m.id, next);
                m.text = next;
                m.origin = "person";
                text.textContent = next;
                meta.textContent = `${ORIGIN_LABEL.person}, just now`;
              } catch (e) {
                meta.textContent = String(e);
              }
              viewing();
            };
            input.addEventListener("keydown", (e) => {
              if (e.key === "Enter") void commit();
              if (e.key === "Escape") viewing();
            });
            body.replaceChildren(input, meta);
            actions.replaceChildren(
              button("Save", () => void commit()),
              button("Cancel", viewing, "link-btn"),
            );
            input.focus();
          };
          if (p.can_write) viewing();
          return row;
        }),
      );
      empty.hidden = items.length > 0;
      rows.hidden = items.length === 0;
    };

    const remove = async (memory: number) => {
      await commitDelete();
      pendingDelete = {
        project: p.id,
        memory,
        timer: window.setTimeout(() => void commitDelete().then(() => (undo.hidden = true)), UNDO_MS),
      };
      undo.replaceChildren(
        el("span", {}, "Memory deleted."),
        button(
          "Undo",
          () => {
            if (pendingDelete) clearTimeout(pendingDelete.timer);
            pendingDelete = null;
            undo.hidden = true;
            draw();
          },
          "link-btn",
        ),
      );
      undo.hidden = false;
      draw();
    };

    const empty = el("p", { class: "empty" }, "Nothing saved yet. Clanky adds decisions and open questions here as you work.");
    draw();
    return el(
      "section",
      { class: "stack" },
      sectionHead("h-mem", "Memory", "What Clanky remembers about this project. Only members can see it."),
      undo,
      empty,
      rows,
    );
  }

  function sourcesSection(p: ProjectView): HTMLElement {
    const removeSource = async (i: number) => {
      await api.removeSource(p.id, i).catch((e) => (error = String(e)));
      await open(p.id);
    };
    const rows = p.sources.map((s, i) => {
      const row = el(
        "div",
        { class: "source-row" },
        el(
          "div",
          { class: "source-text" },
          el("span", {}, s.name),
          el("span", { class: "item-meta", title: s.path }, `${s.kind}, ${s.path}`),
        ),
        p.can_write &&
          Object.assign(
            button("Remove", () => void removeSource(i), "link-btn"),
            { ariaLabel: `Remove ${s.name}` },
          ),
      );
      contextMenu(row, () => [
        { label: "Copy path", run: () => copyText(s.path) },
        { label: "Copy name", run: () => copyText(s.name) },
        ...(p.can_write ? ["-" as const, { label: "Remove from project", danger: true, run: () => removeSource(i) }] : []),
      ]);
      return row;
    });
    const add = el("div", { class: "stack" });
    const addButton = button(
      "Add a source",
      () => {
        const kind = el(
          "select",
          { class: "field", ariaLabel: "Kind of source" },
          ...SOURCE_KINDS.map(([v, t]) => el("option", { value: v }, t)),
        );
        const path = el("input", {
          class: "field",
          type: "text",
          placeholder: "Path on this computer",
          ariaLabel: "Path",
          autocomplete: "off",
          spellcheck: false,
        });
        const note = el("span", { class: "error" });
        const commit = async () => {
          if (!path.value.trim()) return;
          try {
            await api.addSource(p.id, kind.value as "repo" | "folder" | "file", path.value.trim());
            await open(p.id);
          } catch (e) {
            note.textContent = String(e);
          }
        };
        path.addEventListener("keydown", (e) => {
          if (e.key === "Enter") void commit();
          if (e.key === "Escape") add.replaceChildren(addButton);
        });
        add.replaceChildren(
          el("div", { class: "add-source" }, kind, path),
          el(
            "div",
            { class: "actions" },
            button("Add", () => void commit()),
            button("Cancel", () => add.replaceChildren(addButton), "link-btn"),
            note,
          ),
        );
        path.focus();
      },
      "btn quiet",
    );
    addButton.style.alignSelf = "flex-start";
    if (p.can_write) add.append(addButton);
    return el(
      "section",
      { class: "stack", style: "gap:6px" },
      sectionHead("h-src", "Sources"),
      p.sources.length > 0 && el("div", { class: "list" }, ...rows),
      add,
      el("p", { class: "note" }, "Repositories and folders are read where they are. Clanky doesn't copy them."),
    );
  }

  function conversations(p: ProjectView): HTMLElement {
    return el(
      "section",
      { class: "stack", style: "gap:0" },
      sectionHead("h-conv", "Threads"),
      p.threads.length === 0 && el("p", { class: "empty" }, "No threads yet. Ask Clanky in the project chat to start one."),
      ...p.threads.slice(0, 6).map((t) => {
        const b = el(
          "button",
          { type: "button", class: "row-link" },
          el("span", {}, t.title),
          el("span", { class: "item-meta" }, `${STATE_LABEL[t.state]}, ${ago(t.updated)}`),
        );
        b.addEventListener("click", () => void go({ kind: "thread", id: t.id }));
        contextMenu(b, () => threadMenu(p, t));
        return b;
      }),
    );
  }

  function artifactsSection(p: ProjectView): HTMLElement {
    return el(
      "section",
      { class: "stack", style: "gap:0" },
      sectionHead("h-art", "Artifacts"),
      p.artifacts.length === 0 &&
        el("p", { class: "empty" }, "No artifacts yet. Clanky makes them when you ask for a page, a diagram or a document."),
      ...p.artifacts.map((a) => {
        const b = el(
          "button",
          { type: "button", class: "row-link" },
          el("span", {}, a.title),
          el("span", { class: "item-meta" }, `${a.kind}, v${a.versions}`),
        );
        b.addEventListener("click", () => void go({ kind: "artifact", id: a.id }));
        contextMenu(b, () => artifactMenu(a));
        return b;
      }),
    );
  }

  // --- Project chat and threads ---

  function decisionCard(d: DecisionView, compact = false): HTMLElement {
    const options = el(
      "div",
      { class: "options" },
      ...d.options.map(([label, consequence], i) => {
        const b = el(
          "button",
          { type: "button", class: i === d.recommended ? "opt rec" : "opt" },
          el("span", { class: "opt-text" }, el("span", { class: "opt-label" }, label), el("span", { class: "opt-why" }, consequence)),
          i === d.recommended && el("span", { class: "opt-rec" }, "Recommended"),
        );
        b.addEventListener("click", async () => {
          try {
            await api.answerDecision(d.id, i);
            answered.set(d.id, {
              project: current!.id,
              question: d.question,
              chosen: label,
            });
          } catch (e) {
            error = String(e);
          }
          await refresh();
        });
        return b;
      }),
    );
    if (compact) return options;
    return el(
      "section",
      { class: "decision msg-in", ariaLabel: d.question },
      el("span", { class: "note" }, `${d.thread_title} needs you`),
      el("h2", {}, d.question),
      options,
      d.reason && el("span", { class: "note" }, `Why the recommendation: ${d.reason}`),
    );
  }

  function chatLine(line: ProjectChatLine, p: ProjectView): HTMLElement {
    const node = chatLineNode(line, p);
    const copy: MenuEntry = { label: "Copy", key: shortcut("Ctrl+C"), run: () => copyText(selectionIn(node) || line.text) };
    const thread = line.thread !== null ? p.threads.find((t) => t.id === line.thread) : undefined;
    contextMenu(node, () =>
      line.author === "you"
        ? [{ label: "Edit and resend", disabled: !p.can_write, run: () => draft(line.text) }, copy]
        : line.author === "clanky"
          ? [{ label: "Reply", disabled: !p.can_write, run: () => draft("") }, copy]
          : [...(thread ? [{ label: "Open thread", key: "Enter", run: () => go({ kind: "thread", id: thread.id }) }] : []), copy],
    );
    return node;
  }

  /** Puts text in the composer (empty keeps what is there) and moves the cursor to it. */
  function draft(text: string) {
    if (text) composer.value = text;
    composer.focus();
    composer.setSelectionRange(composer.value.length, composer.value.length);
  }

  function chatLineNode(line: ProjectChatLine, p: ProjectView): HTMLElement {
    if (line.author === "you") return el("div", { class: "from-you" }, line.text);
    if (line.author === "clanky") return renderMarkdown(line.text);
    const thread = p.threads.find((t) => t.id === line.thread);
    if (!thread) return el("p", { class: "update" }, line.text);
    const link = el("a", { href: "#" }, thread.title);
    link.addEventListener("click", (e) => {
      e.preventDefault();
      void go({ kind: "thread", id: thread.id });
    });
    const text = line.text.startsWith(thread.title) ? line.text.slice(thread.title.length) : `: ${line.text}`;
    return el("p", { class: "update" }, link, text);
  }

  async function chatPane(p: ProjectView): Promise<HTMLElement> {
    const lines = await api.projectChat(p.id);
    seen.set(p.id, lines.length);
    const items: Child[] = [];
    lines.forEach((line, i) => {
      if (i === dividerAt && i > 0 && lines.slice(i).some((l) => l.author === "update"))
        items.push(el("div", { class: "divider" }, "While you were away"));
      items.push(chatLine(line, p));
    });
    for (const a of answered.values())
      if (a.project === p.id)
        items.push(
          el(
            "div",
            { class: "decision done" },
            el("span", { class: "note" }, a.question),
            el("span", {}, "You chose: ", el("strong", {}, a.chosen)),
          ),
        );
    for (const d of p.decisions) items.push(decisionCard(d));
    if (sending) items.push(el("span", { class: "thinking", role: "status" }, "Clanky is thinking…"));
    if (lines.length === 0 && p.decisions.length === 0 && !sending)
      items.push(
        el("p", { class: "note" }, "Ask for work and Clanky splits it into threads. He reports when one finishes, fails or needs you."),
      );

    const status = p.decisions.length > 0 ? "needs_you" : "idle";
    if (status !== spriteStatus) {
      spriteStatus = status;
      void api.avatarViewFor(status).then((v) => chatSprite.show(v));
    }
    const sendButton = button("Send", () => void send());
    sendButton.disabled = sending || !p.can_write;
    composer.disabled = !p.can_write;
    return el(
      "div",
      { class: "pane" },
      el(
        "div",
        { class: "pane-head" },
        el("div", { class: "chat-sprite" }, chatSprite.element),
        el(
          "div",
          { class: "grow" },
          el("h1", {}, "Project chat"),
          el("span", { class: "note" }, "Clanky runs the threads and only reports when something finishes, fails or needs you."),
        ),
      ),
      el("div", { class: "chat-scroll" }, el("div", { class: "chat-lines", role: "log" }, ...items)),
      el("div", { class: "composer" }, el("label", { class: "sr-only", htmlFor: "composer" }, "Message Clanky"), composer, sendButton),
    );
  }

  async function send() {
    const p = current;
    const text = composer.value.trim();
    if (!p || !text || sending) return;
    sending = true;
    composer.value = "";
    await refresh();
    try {
      await api.sendProjectChat(p.id, text);
    } catch (e) {
      error = String(e);
    }
    sending = false;
    await refresh();
    composer.focus();
  }

  function threadPane(p: ProjectView, t: ThreadView): HTMLElement {
    const decision = p.decisions.find((d) => d.thread === t.id);
    const nudge = (text: string) => async () => {
      await api.sendToThread(t.id, text).catch((e) => (error = String(e)));
      await refresh();
    };
    const actions = el("div", { class: "actions" });
    if (p.can_write) {
      if (["working", "queued", "review_ready"].includes(t.state))
        actions.append(
          button(
            "Stop",
            async () => {
              await api.stopThread(t.id).catch((e) => (error = String(e)));
              await refresh();
            },
            "btn quiet",
          ),
        );
      if (t.state === "stopped" || t.state === "failed") actions.append(button("Resume", nudge("Resume where you left off.")));
      if (t.state === "done") actions.append(button("Reopen", nudge("Reopen this thread and continue."), "btn quiet"));
    }
    const chatLink = el("a", { href: "#" }, "Answer it in the project chat");
    chatLink.addEventListener("click", (e) => {
      e.preventDefault();
      void go({ kind: "chat" });
    });
    return el(
      "div",
      { class: "pane" },
      el(
        "div",
        { class: "pane-head thread-head" },
        el(
          "div",
          { class: "grow" },
          el("div", { class: "thread-title" }, el("h1", {}, t.title), stateTag(t.state)),
          el(
            "dl",
            { class: "facts" },
            el("dt", {}, "Runner"),
            el("dd", {}, t.runner),
            el("dt", {}, "Last activity"),
            el("dd", {}, ago(t.updated)),
          ),
        ),
        actions,
      ),
      el(
        "div",
        { class: "thread-body" },
        t.history.length === 0
          ? el("p", { class: "note" }, "Nothing has happened in this thread yet.")
          : el("ol", { class: "history" }, ...t.history.map((h) => el("li", {}, el("strong", {}, h.who), " ", h.text))),
        decision && el("p", {}, "This thread waits for one decision. ", chatLink, ", or here:"),
        decision && el("p", { style: "font-weight:600" }, decision.question),
        decision && decisionCard(decision, true),
      ),
    );
  }

  // --- Artifact viewer ---

  async function restoreVersion(id: number, version: number) {
    try {
      await api.restoreArtifact(id, version);
      current = await api.project(current!.id);
    } catch (e) {
      error = String(e);
    }
    await go({ kind: "artifact", id });
  }

  async function artifactPage(a: ArtifactView, source: boolean): Promise<HTMLElement> {
    const seg = (label: string, on: boolean, pick: () => void) => {
      const b = button(label, pick, "seg");
      b.setAttribute("aria-pressed", String(on));
      return b;
    };
    const toggle = el(
      "div",
      { class: "view-toggle", role: "group", ariaLabel: "View" },
      seg("Preview", !source, () => void go({ kind: "artifact", id: a.id, version: a.version })),
      seg(
        "Source",
        source,
        () =>
          void go({
            kind: "artifact",
            id: a.id,
            version: a.version,
            source: true,
          }),
      ),
    );
    const download = button(
      `Save as .${a.extension}`,
      () => {
        const url = URL.createObjectURL(new Blob([a.content], { type: "text/plain;charset=utf-8" }));
        const link = el("a", {
          href: url,
          download: `${a.title.replace(/[\\/:*?"<>|]+/g, "-")}.${a.extension}`,
        });
        link.click();
        setTimeout(() => URL.revokeObjectURL(url), 1000);
      },
      "btn quiet",
    );

    const old = a.version < a.versions;
    const restore =
      old &&
      a.can_write &&
      el(
        "div",
        { class: "banner copper msg-in", role: "status" },
        el("span", {}, `You're looking at version ${a.version}. Restoring it adds a new version; nothing is overwritten.`),
        button(`Restore as version ${a.versions + 1}`, () => void restoreVersion(a.id, a.version)),
      );

    let net: Child = null;
    if (a.render === "html") {
      const sw = el("button", { type: "button", class: "switch", id: "net" });
      sw.setAttribute("role", "switch");
      sw.setAttribute("aria-checked", String(a.network));
      sw.disabled = !a.can_manage;
      sw.addEventListener("click", async () => {
        await api.setArtifactNetwork(a.id, !a.network).catch((e) => (error = String(e)));
        await go({ kind: "artifact", id: a.id, version: a.version, source });
      });
      net = el(
        "div",
        { class: "stack", style: "gap:6px" },
        el(
          "div",
          { class: "banner net-row" },
          el("span", {}, "Isolated preview. Scripts run, but the page can't reach the app, your files or other artifacts."),
          el("label", { htmlFor: "net" }, a.network ? "Network on" : "Network off"),
          sw,
        ),
        a.network &&
          el(
            "p",
            { class: "note msg-in" },
            "Allowed for this artifact only: cdnjs.cloudflare.com, cdn.jsdelivr.net, unpkg.com. Everything else stays blocked.",
          ),
      );
    }

    let body: HTMLElement;
    if (source || a.render === "code") body = el("pre", {}, a.content);
    else if (a.render === "markdown") body = markdown(a.content);
    else if (a.render === "svg") body = svgImage(a.content, a.title);
    else if (a.render === "mermaid") body = await mermaidImage(a.content, a.title);
    else {
      body = el("iframe", {
        title: a.title,
        src: convertFileSrc(`${a.id}-${a.version}`, "artifact"),
      });
      body.setAttribute("sandbox", "allow-scripts");
      body.setAttribute("referrerpolicy", "no-referrer");
    }

    return el(
      "div",
      { class: "artifact" },
      el(
        "header",
        { class: "actions", style: "align-items:flex-end;gap:12px 20px" },
        el(
          "div",
          { class: "page-title" },
          el("h1", {}, a.title),
          el("p", { class: "meta", style: "margin:0" }, `${a.kind}, version ${a.version} of ${a.versions}.`),
        ),
        el("div", { class: "actions" }, toggle, download),
      ),
      restore,
      net,
      el("div", { class: "frame" }, body),
    );
  }

  // --- Drawing ---

  function setTitle(section: string) {
    titlePage.textContent = current ? current.name : "Projects";
    titleSub.textContent = section;
  }

  async function render() {
    clearInterval(poll);
    poll = undefined;
    const p = current;
    if (!p) {
      setTitle("");
      nav.replaceChildren(...projectNav().filter((c): c is Node | string => !!c));
      main.replaceChildren(
        el(
          "div",
          { class: "page" },
          error && el("p", { class: "error", role: "alert" }, error),
          el(
            "div",
            { class: "page-title" },
            el("h1", {}, "Projects"),
            el(
              "p",
              { class: "meta" },
              projects.length
                ? "Pick a project on the left."
                : "No projects yet. A project keeps its own instructions, memory, sources and artifacts.",
            ),
          ),
        ),
      );
      return;
    }
    const errorLine = error ? el("p", { class: "error", role: "alert", style: "margin:12px 24px 0" }, error) : null;
    const put = (navItems: Child[], content: HTMLElement) => {
      nav.replaceChildren(...navItems.filter((c): c is Node | string => !!c));
      main.replaceChildren(...[errorLine, content].filter((c): c is HTMLElement => !!c));
    };

    if (view.kind === "project") {
      setTitle("");
      put(projectNav(), projectPage(p));
      return;
    }
    if (view.kind === "artifact") {
      const a = await api.artifact(view.id, view.version).catch((e) => {
        error = String(e);
        return null;
      });
      if (!a) {
        view = { kind: "project" };
        return render();
      }
      setTitle(a.title);
      put(artifactNav(p, a), await artifactPage(a, !!view.source));
      return;
    }
    if (view.kind === "chat") {
      setTitle("Project chat");
      const focused = document.activeElement === composer;
      put(threadsNav(p), await chatPane(p));
      if (focused) composer.focus();
    } else {
      const t = await api.thread(view.id).catch((e) => {
        error = String(e);
        return null;
      });
      if (!t) {
        view = { kind: "chat" };
        return render();
      }
      setTitle(t.title);
      put(threadsNav(p), threadPane(p, t));
    }
    poll = window.setInterval(() => void refresh(), POLL_MS);
  }

  /** Reloads the project and redraws the threads views, keeping the composer. */
  async function refresh() {
    if (!current) return;
    try {
      current = await api.project(current.id);
    } catch (e) {
      error = String(e);
    }
    if (view.kind === "chat" || view.kind === "thread") await render();
  }

  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && view.kind !== "project" && !(e.target instanceof HTMLTextAreaElement || e.target instanceof HTMLInputElement))
      void go(view.kind === "thread" ? { kind: "chat" } : { kind: "project" });
  });
  window.addEventListener("beforeunload", () => void commitDelete());

  await loadProjects().catch((e) => (error = `Couldn't load projects: ${String(e)}`));
  const first = projects.find((x) => !x.archived);
  if (first) await open(first.id);
  else await render();
}

boot().catch((err) => console.error("[clanky] projects failed", err));

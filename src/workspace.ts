/**
 * The workspace window: a coding agent works on its own branch, and the person reviews a
 * checked summary and the diff before anything lands. All work happens in
 * `crates/clanky-code`; this page draws its tasks and events.
 */
import "./fonts";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { Avatar } from "./avatar";
import {
  api,
  type ActionKind,
  type CodeOverview,
  type PermissionAnswer,
  type PermissionRequest,
  type PlanStep,
  type RunSummary,
  type TaskEvent,
  type TaskInfo,
  type TaskState,
  type TestRun,
} from "./bridge";
import { contextMenu, copyText, selectionIn, shortcut, type MenuEntry } from "./contextmenu";
import { renderMarkdown } from "./markdown";
import { isAppName } from "./bridge";

const STATE_LABEL: Record<TaskState, string> = {
  starting: "Starting",
  running: "Working",
  needs_you: "Needs you",
  review: "Ready for review",
  accepted: "Accepted",
  rejected: "Thrown away",
  failed: "Failed",
  cancelled: "Stopped",
};

const WANTS_TO: Record<ActionKind, string> = {
  read: "read files",
  edit: "change files",
  execute: "run a command",
  network: "use the network",
  other: "use a tool",
};

const ACTIVE: TaskState[] = ["starting", "running", "needs_you"];

function el<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  props: Partial<HTMLElementTagNameMap[K]> & { class?: string } = {},
  ...children: (Node | string)[]
): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  const { class: cls, ...rest } = props;
  if (cls) node.className = cls;
  Object.assign(node, rest);
  node.append(...children);
  return node;
}

function button(text: string, cls: string, click: () => void): HTMLButtonElement {
  const b = el("button", { type: "button", class: cls }, text);
  b.addEventListener("click", click);
  return b;
}

function svg(markup: string, label?: string): HTMLElement {
  const span = el("span", { class: "icon" });
  span.innerHTML = markup;
  if (label) {
    span.setAttribute("role", "img");
    span.setAttribute("aria-label", label);
  } else span.setAttribute("aria-hidden", "true");
  return span;
}

const ICON_DONE = '<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="#A8D3A0" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round"><path d="M5 12.5l4.5 4.5L19 7.5"/></svg>';
const ICON_ACTIVE = '<svg class="spin" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="#E3A27A" stroke-width="2.6" stroke-linecap="round"><path d="M12 3a9 9 0 1 1-9 9"/></svg>';
const ICON_TODO = '<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="#8E8073" stroke-width="2"><circle cx="12" cy="12" r="8"/></svg>';
const ICON_WARN = '<svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="#E3A27A" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3l10 18H2z"/><path d="M12 10v5M12 18h.01"/></svg>';

// --- diff parsing ---

interface DiffLine {
  kind: "ctx" | "add" | "del" | "hunk";
  n: number | null;
  text: string;
}

interface DiffFile {
  path: string;
  status: "added" | "deleted" | "modified";
  added: number;
  removed: number;
  lines: DiffLine[];
}

/** Splits a `git diff` patch into files with numbered lines. */
function parseDiff(patch: string): DiffFile[] {
  const files: DiffFile[] = [];
  let file: DiffFile | undefined;
  let oldN = 0;
  let newN = 0;
  for (const line of patch.split("\n")) {
    if (line.startsWith("diff --git ")) {
      const m = / b\/(.+)$/.exec(line);
      file = { path: m ? m[1] : line.slice(11), status: "modified", added: 0, removed: 0, lines: [] };
      files.push(file);
    } else if (!file) {
      continue;
    } else if (line.startsWith("new file mode")) {
      file.status = "added";
    } else if (line.startsWith("deleted file mode")) {
      file.status = "deleted";
    } else if (line.startsWith("@@")) {
      const m = /@@ -(\d+)(?:,\d+)? \+(\d+)/.exec(line);
      oldN = m ? Number(m[1]) : 0;
      newN = m ? Number(m[2]) : 0;
      const rest = line.replace(/^@@[^@]*@@ ?/, "");
      file.lines.push({ kind: "hunk", n: null, text: rest });
    } else if (line.startsWith("+++") || line.startsWith("---") || line.startsWith("index ") || line.startsWith("\\")) {
      continue;
    } else if (line.startsWith("+")) {
      file.added++;
      file.lines.push({ kind: "add", n: newN++, text: line.slice(1) });
    } else if (line.startsWith("-")) {
      file.removed++;
      file.lines.push({ kind: "del", n: oldN++, text: line.slice(1) });
    } else if (line.startsWith(" ")) {
      file.lines.push({ kind: "ctx", n: newN++, text: line.slice(1) });
      oldN++;
    }
  }
  return files;
}

function plural(n: number, word: string): string {
  return `${n} ${word}${n === 1 ? "" : "s"}`;
}

function baseName(path: string): string {
  return path.slice(path.lastIndexOf("/") + 1);
}

// --- page state ---

interface Page {
  overview: CodeOverview;
  project: string | null;
  task: number | null;
  view: string; // "summary" or a file path
  console: "terminal" | "log";
  agent: string | null;
  events: Map<number, TaskEvent[]>;
  diffs: Map<number, DiffFile[]>;
  error: string | null;
  busy: boolean;
  /** The repository menu is open. */
  menu: boolean;
  /** A repository panel in place of the review. */
  manage: "change" | "rename" | "remove" | null;
  /** A line after a repository change, with a way back. */
  note: { text: string; undo: (() => Promise<void>) | null } | null;
}

const page: Page = {
  overview: { projects: [], tasks: [], agents: [] },
  project: null,
  task: null,
  view: "summary",
  console: "terminal",
  agent: null,
  events: new Map(),
  diffs: new Map(),
  error: null,
  busy: false,
  menu: false,
  manage: null,
  note: null,
};

const $ = <T extends HTMLElement>(selector: string) => document.querySelector<T>(selector)!;

function currentTask(): TaskInfo | undefined {
  return page.overview.tasks.find((t) => t.id === page.task);
}

function agentName(id: string | undefined | null): string {
  return page.overview.agents.find((a) => a.id === id)?.name ?? id ?? "The agent";
}

function lastSummary(events: TaskEvent[]): RunSummary | undefined {
  for (let i = events.length - 1; i >= 0; i--) {
    const e = events[i];
    if (e.type === "finished") return e.summary;
  }
  return undefined;
}

/** Applies one live event; streamed text is merged like the service's own log. */
function addEvent(task: number, event: TaskEvent): void {
  const list = page.events.get(task);
  if (list) {
    const last = list[list.length - 1];
    if (event.type === "text" && last?.type === "text") last.text += event.text;
    else list.push(event);
  }
  const info = page.overview.tasks.find((t) => t.id === task);
  if (info) {
    if (event.type === "state") info.state = event.state;
    if (event.type === "agent") info.backend = event.backend;
    if (event.type === "permission") info.waiting.push(event.request);
    if (event.type === "permission_answered") info.waiting = info.waiting.filter((r) => r.id !== event.id);
  }
}

// --- rendering ---

let scheduled = false;
function render(): void {
  if (scheduled) return;
  scheduled = true;
  requestAnimationFrame(() => {
    scheduled = false;
    renderTitle();
    renderNav();
    renderRepo();
    renderManage();
    renderReview();
    renderConsole();
    renderChat();
    renderComposer();
  });
}

function renderTitle(): void {
  const project = page.overview.projects.find((p) => p.id === page.project);
  // The stylised "Clanky" already leads the title bar; a project called Clanky isn't repeated.
  $(".title-project").textContent = project && !isAppName(project.name) ? project.name : "";
  const branch = currentTask()?.branch;
  $(".title-branch").hidden = !branch;
  $(".branch-name").textContent = branch ?? "";
}

function currentProject() {
  return page.overview.projects.find((p) => p.id === page.project);
}

const ICON_MORE = '<svg width="16" height="16" viewBox="0 0 24 24" fill="currentColor"><circle cx="5" cy="12" r="1.8"/><circle cx="12" cy="12" r="1.8"/><circle cx="19" cy="12" r="1.8"/></svg>';

/** The project's repository under the project picker, with its menu. */
function renderRepo(): void {
  const row = $(".repo-row");
  const p = currentProject();
  row.hidden = !p;
  if (!p) return;
  const item = (text: string, click: () => void, danger = false) => {
    const b = button(text, `menu-item${danger ? " danger" : ""}`, () => {
      page.menu = false;
      click();
    });
    b.setAttribute("role", "menuitem");
    return b;
  };
  const panel = (kind: "change" | "rename" | "remove") => () => {
    page.manage = kind;
    page.note = null;
    render();
  };
  const more = button("", "btn-outline more", () => {
    page.menu = !page.menu;
    render();
  });
  more.append(svg(ICON_MORE));
  more.setAttribute("aria-label", `Manage ${p.name}`);
  more.setAttribute("aria-haspopup", "menu");
  more.setAttribute("aria-expanded", String(page.menu));
  more.disabled = !p.can_manage;
  const menu = el("div", { class: "menu" });
  menu.setAttribute("role", "menu");
  menu.hidden = !page.menu;
  menu.append(
    item(p.repo ? "Change repository…" : "Link a repository…", panel("change")),
    item("Rename in workspace", panel("rename")),
  );
  if (p.repo) {
    menu.append(
      item("Open folder", () => void act(() => api.codeOpenFolder(p.id))),
      item("Fetch from remote", () =>
        void act(async () => {
          page.note = { text: await api.codeFetch(p.id), undo: null };
        }),
      ),
      el("div", { class: "menu-rule" }),
      item("Remove from workspace…", panel("remove"), true),
    );
  }
  // The same actions on right-click, plus copying the path.
  contextMenu(row, () => [
    { label: p.repo ? "Change repository…" : "Link a repository…", disabled: !p.can_manage, run: panel("change") },
    { label: "Rename in workspace", disabled: !p.can_manage, run: panel("rename") },
    ...(p.repo
      ? [
          { label: "Open folder", disabled: !p.can_manage, run: () => act(() => api.codeOpenFolder(p.id)) },
          {
            label: "Fetch from remote",
            disabled: !p.can_manage,
            run: () =>
              act(async () => {
                page.note = { text: await api.codeFetch(p.id), undo: null };
              }),
          },
          { label: "Copy path", run: () => copyText(p.repo!) },
          "-" as const,
          { label: "Remove from workspace…", danger: true, disabled: !p.can_manage, run: panel("remove") },
        ]
      : []),
  ]);
  row.replaceChildren(
    el(
      "div",
      { class: "repo-text" },
      el("span", { class: "repo-name" }, p.repo ? baseName(p.repo) : "No repository"),
      el("span", { class: "sess-meta" }, p.remote ?? (p.repo ? "No remote" : "Link one to start coding")),
    ),
    more,
    menu,
  );
}

let drawnManage = "";

/** Change, rename or remove, in place of the review. */
function renderManage(): void {
  const box = $(".manage");
  const p = currentProject();
  const on = !!p && page.manage !== null;
  box.hidden = !on && !page.note;
  for (const part of [".tabs:not(.console-tabs)", ".review", ".console"]) $(part).hidden = on;
  if (!p) return;
  // Redraw only when something here changed, so typing survives live agent events.
  const key = JSON.stringify([p.id, p.name, p.repo, page.manage, page.note?.text]);
  if (key === drawnManage) return;
  drawnManage = key;
  const cancel = () => {
    page.manage = null;
    render();
  };
  const name = p.repo ? baseName(p.repo) : p.name;
  const running = page.overview.tasks.filter((t) => t.project === p.id && ACTIVE.includes(t.state)).length;
  const noteLine = page.note
    ? el(
        "div",
        { class: "manage-note" },
        el("span", {}, page.note.text),
        ...(page.note.undo
          ? [
              button("Undo", "btn-text", () => {
                const undo = page.note!.undo!;
                page.note = null;
                void act(undo);
              }),
            ]
          : []),
      )
    : null;
  if (!on) {
    box.replaceChildren(...(noteLine ? [noteLine] : []));
    return;
  }
  const parts: (Node | string)[] = [];
  if (page.manage === "change") {
    const value = el("input", { class: "field", id: "ch-path", placeholder: "~/code/other-repo", autocomplete: "off", spellcheck: false });
    const go = button("Switch repository", "btn-copper", () =>
      void act(async () => {
        const old = p.repo;
        await api.codeSetRepo(p.id, value.value);
        page.manage = null;
        page.note = {
          text: old ? `Switched to ${baseName(value.value.trim())}. The old folder is still on disk.` : `Linked ${baseName(value.value.trim())}.`,
          undo: async () => api.codeSetRepo(p.id, old ?? ""),
        };
      }),
    );
    go.disabled = true;
    value.addEventListener("input", () => (go.disabled = !value.value.trim()));
    const warn = el("div", { class: "warn" }, el("div", { class: "warn-title" }, "Before switching"));
    if (p.repo) warn.append(el("div", {}, "Changes that are not committed stay in the old folder on disk."));
    if (running) warn.append(el("div", {}, `${plural(running, "running task")} use${running === 1 ? "s" : ""} this repository. Clanky stops ${running === 1 ? "it" : "them"}; the log stays readable.`));
    parts.push(
      el("h3", {}, p.repo ? `Change repository for ${name}` : `Link a repository to ${p.name}`),
      el("p", { class: "hint" }, "Point this workspace at another repository. Chats, memory and artifacts stay with the project."),
      el("label", { class: "lbl", htmlFor: "ch-path" }, "Folder on this device"),
      value,
      ...(warn.childElementCount > 1 ? [warn] : []),
      el("div", { class: "buttons" }, go, button("Cancel", "btn-text", cancel)),
    );
    setTimeout(() => value.focus());
  } else if (page.manage === "rename") {
    const value = el("input", { class: "field", value: p.name, autocomplete: "off" });
    value.setAttribute("aria-label", "Label");
    const save = button("Save", "btn-copper", () =>
      void act(async () => {
        const old = p.name;
        await api.codeRenameProject(p.id, value.value.trim());
        page.manage = null;
        page.note = { text: "Renamed in this workspace.", undo: async () => api.codeRenameProject(p.id, old) };
      }),
    );
    value.addEventListener("input", () => (save.disabled = !value.value.trim()));
    parts.push(
      el("h3", {}, "Rename in workspace"),
      el("p", { class: "hint" }, "Only the label in Clanky changes. The folder and remote keep their names."),
      value,
      el("div", { class: "buttons" }, save, button("Cancel", "btn-text", cancel)),
    );
  } else {
    const path = p.repo ?? "";
    const list = el(
      "ul",
      {},
      el("li", {}, "The folder ", el("span", { class: "code" }, path), " and its git history stay on disk."),
      el("li", {}, "It is also removed from the project's sources. Memory about it stays."),
    );
    if (running) list.append(el("li", {}, `${plural(running, "running task")} in this repository ${running === 1 ? "is" : "are"} stopped. The log stays readable.`));
    parts.push(
      el("h3", {}, `Remove ${name} from the workspace?`),
      el(
        "div",
        { class: "danger-box" },
        list,
        el(
          "div",
          { class: "buttons" },
          button("Remove from workspace", "btn-danger", () =>
            void act(async () => {
              await api.codeSetRepo(p.id, "");
              page.manage = null;
              page.note = { text: `Removed ${name} from the workspace. Folder kept at ${path}.`, undo: async () => api.codeSetRepo(p.id, path) };
            }),
          ),
          button("Cancel", "btn-text", cancel),
        ),
      ),
    );
  }
  box.replaceChildren(...parts, ...(noteLine ? [noteLine] : []));
}

function renderNav(): void {
  const select = $<HTMLSelectElement>("#project");
  select.replaceChildren(
    ...page.overview.projects.map((p) => el("option", { value: p.id, selected: p.id === page.project }, p.repo ? p.name : `${p.name} (no repository)`)),
    el("option", { value: "add", selected: page.project === null }, "Add a repository"),
  );
  $(".add-repo").hidden = page.project !== null;

  const sessions = page.overview.tasks.filter((t) => t.project === page.project).sort((a, b) => b.id - a.id);
  $(".sessions").replaceChildren(
    ...sessions.map((t) => {
      const b = el(
        "button",
        { type: "button", class: `sess${t.id === page.task ? " on" : ""}` },
        el("span", { class: "sess-title" }, t.goal),
        el("span", { class: "sess-meta" }, `${agentName(t.backend)}, ${STATE_LABEL[t.state].toLowerCase()}`),
      );
      b.addEventListener("click", () => void selectTask(t.id));
      contextMenu(b, () => [
        { label: "Open", key: "Enter", run: () => selectTask(t.id) },
        { label: "Copy task", run: () => copyText(t.goal) },
        ...(t.branch ? [{ label: "Copy branch name", run: () => copyText(t.branch!) }] : []),
        ...taskActions(t),
      ]);
      return b;
    }),
  );
  if (sessions.length === 0) $(".sessions").append(el("p", { class: "hint" }, "No sessions yet."));

  const files = page.task === null ? [] : page.diffs.get(page.task) ?? [];
  $(".files").replaceChildren(
    ...files.map((f) => {
      const mark = f.status === "added" ? "A" : f.status === "deleted" ? "D" : "M";
      const b = el(
        "button",
        { type: "button", class: `file${page.view === f.path ? " on" : ""}`, title: f.path },
        el("span", { class: "file-name" }, f.path),
        el("span", { class: "file-mark", title: f.status === "modified" ? "Changed" : f.status === "added" ? "New file" : "Deleted" }, mark),
      );
      const show = () => {
        page.view = f.path;
        render();
      };
      b.addEventListener("click", show);
      contextMenu(b, () => [
        { label: "Show diff", key: "Enter", run: show },
        { label: "Ask the agent about this file", disabled: page.project === null, run: () => draft(`In ${f.path}: `) },
        "-",
        { label: "Copy path", run: () => copyText(f.path) },
        { label: "Copy file name", run: () => copyText(baseName(f.path)) },
      ]);
      return b;
    }),
  );
  if (files.length === 0) $(".files").append(el("p", { class: "hint" }, page.task === null ? "Nothing yet." : "No changes yet."));
}

/** What you can do with a task right now, as menu items after a separator. */
function taskActions(task: TaskInfo): MenuEntry[] {
  if (task.state === "review") {
    return [
      "-",
      { label: "Accept changes", run: () => act(() => api.codeAccept(task.id)) },
      { label: "Reject", danger: true, run: () => act(() => api.codeReject(task.id)) },
    ];
  }
  if (ACTIVE.includes(task.state)) return ["-", { label: "Stop", run: () => act(() => api.codeCancel(task.id)) }];
  return [];
}

/** Puts text in the composer and moves the cursor to its end. */
function draft(text: string): void {
  const box = $<HTMLTextAreaElement>("#composer");
  if (box.disabled) return;
  box.value = text;
  box.focus();
  box.setSelectionRange(text.length, text.length);
}

function renderReview(): void {
  const task = currentTask();
  const files = task ? page.diffs.get(task.id) ?? [] : [];
  if (page.view !== "summary" && !files.some((f) => f.path === page.view)) page.view = "summary";

  const tabs = $(".tabs");
  const tab = (label: string, view: string, title?: string) => {
    const b = button(label, `tab${page.view === view ? " on" : ""}`, () => {
      page.view = view;
      render();
    });
    b.setAttribute("role", "tab");
    b.setAttribute("aria-selected", String(page.view === view));
    if (title) b.title = title;
    return b;
  };
  tabs.replaceChildren(tab("Summary", "summary"), ...files.map((f) => tab(baseName(f.path), f.path, f.path)));

  const name = $(".review-name");
  const stats = $(".review-stats");
  const actions = $(".review-actions");
  const body = $(".review-body");
  const scroll = body.scrollTop;
  actions.replaceChildren();

  if (!task) {
    name.textContent = "New session";
    stats.textContent = "";
    body.replaceChildren(
      el(
        "div",
        { class: "empty" },
        el("p", {}, "Describe a task in the chat. A coding agent works on it in its own worktree and branch, so your checkout and main stay untouched."),
        el("p", {}, "When it is done, you read a summary that Clanky checked against the diff and the tests, and you decide what lands."),
      ),
    );
    return;
  }

  const added = files.reduce((n, f) => n + f.added, 0);
  const removed = files.reduce((n, f) => n + f.removed, 0);
  const file = files.find((f) => f.path === page.view);
  if (file) {
    name.textContent = file.path;
    stats.textContent = `${plural(file.added, "line")} added, ${file.removed} removed.${file.status === "added" ? " A new file." : file.status === "deleted" ? " The file is deleted." : ""}`;
  } else {
    name.textContent = task.goal;
    stats.textContent = files.length ? `${plural(added, "line")} added, ${removed} removed, in ${plural(files.length, "file")}.` : "No changes yet.";
  }

  if (task.state === "review") {
    const events = page.events.get(task.id) ?? [];
    if (events.filter((e) => e.type === "finished").length > 1) {
      actions.append(button("Undo last turn", "btn-text", () => void act(() => api.codeUndo(task.id))));
    }
    actions.append(
      button("Reject", "btn-outline", () => void act(() => api.codeReject(task.id))),
      button("Accept changes", "btn-copper", () => void act(() => api.codeAccept(task.id))),
    );
  } else if (ACTIVE.includes(task.state)) {
    actions.append(button("Stop", "btn-outline", () => void act(() => api.codeCancel(task.id))));
  } else if (task.state === "accepted") {
    actions.append(el("span", { class: "result" }, `Committed on ${task.branch ?? "its branch"}`));
    if (task.pull_request) {
      const url = task.pull_request;
      const number = url.split("/").pop();
      const link = el("a", { href: url, class: "result" }, `Pull request #${number}`);
      link.addEventListener("click", (e) => {
        e.preventDefault();
        void api.githubOpen(url).catch((err) => ((page.error = String(err)), render()));
      });
      actions.append(link);
    } else if (openingPr === task.id) {
      actions.append(el("span", { class: "result", role: "status" }, "Pushing and opening…"));
    } else {
      actions.append(
        button("Open pull request", "btn-copper", () => {
          openingPr = task.id;
          render();
          void act(() => api.codeOpenPr(task.id)).finally(() => {
            openingPr = null;
            render();
          });
        }),
      );
    }
  } else if (task.state === "rejected") {
    actions.append(el("span", { class: "result" }, "Thrown away"));
  }

  if (file) {
    body.replaceChildren(diffView(file));
  } else {
    body.replaceChildren(summaryView(task));
  }
  body.scrollTop = scroll;
}

function diffView(file: DiffFile): HTMLElement {
  const box = el("div", { class: "diff code" });
  const task = currentTask();
  contextMenu(box, (target) => {
    const row = target.closest(".ln");
    const index = row ? Array.from(box.children).indexOf(row) : -1;
    const line = file.lines[index];
    // The hunk a line belongs to: from its header to the next one.
    let start = index;
    while (start > 0 && file.lines[start].kind !== "hunk") start--;
    let end = start + 1;
    while (end < file.lines.length && file.lines[end].kind !== "hunk") end++;
    const hunk = file.lines.slice(start, end).filter((l) => l.kind !== "hunk");
    const asPatch = hunk.map((l) => (l.kind === "add" ? "+" : l.kind === "del" ? "-" : " ") + l.text).join("\n");
    const where = line?.n ? `${file.path}, line ${line.n}` : file.path;
    return [
      { label: "Ask the agent to change this", disabled: page.project === null, run: () => draft(`In ${where}: `) },
      "-",
      { label: "Copy", key: shortcut("Ctrl+C"), disabled: !selectionIn(box) && !line, run: () => copyText(selectionIn(box) || line?.text || "") },
      { label: "Copy hunk", disabled: hunk.length === 0, run: () => copyText(asPatch) },
      { label: "Copy path", run: () => copyText(file.path) },
      ...(task ? taskActions(task) : []),
    ];
  });
  for (const line of file.lines) {
    if (line.kind === "hunk") {
      box.append(el("div", { class: "ln ln-hunk" }, el("span", { class: "lnum" }), el("span", { class: "sign" }), el("span", {}, line.text)));
      continue;
    }
    const sign = line.kind === "add" ? "+" : line.kind === "del" ? "−" : "";
    box.append(el("div", { class: `ln ln-${line.kind}` }, el("span", { class: "lnum" }, String(line.n ?? "")), el("span", { class: "sign" }, sign), el("span", {}, line.text)));
  }
  return box;
}

function testsLine(run: TestRun): string {
  const cmd = run.command ? ` (${run.command})` : "";
  switch (run.state) {
    case "passed":
      return `Passed in ${run.seconds}s${cmd}.`;
    case "failed":
      return `Failed${cmd}. The output is in the terminal below.`;
    case "running":
      return `Running${cmd}.`;
    default:
      return "Not run. Clanky found no test command in this repository.";
  }
}

function summaryView(task: TaskInfo): HTMLElement {
  const events = page.events.get(task.id) ?? [];
  const summary = lastSummary(events);
  const box = el("div", { class: "summary" });
  if (!summary) {
    const text =
      task.state === "failed"
        ? "The run failed before it finished. The agent log below shows how far it got."
        : ACTIVE.includes(task.state)
          ? `${agentName(task.backend)} is working. The summary appears here when the run ends.`
          : "This run ended without a summary.";
    box.append(el("p", { class: "lead" }, text));
    return box;
  }

  for (const warning of summary.warnings) {
    box.append(el("div", { class: "note", role: "note" }, svg(ICON_WARN), el("span", {}, warning)));
  }
  if (summary.unchecked_narrative) {
    box.append(el("div", { class: "note", role: "note" }, svg(ICON_WARN), el("span", {}, "Clanky could not write a summary for this run. Below are only the facts it checked.")));
  }
  box.append(el("p", { class: "lead" }, summary.what_changed || summary.request));

  const dl = el("dl", { class: "facts" });
  const row = (term: string, ...detail: (Node | string)[]) => dl.append(el("dt", {}, term), el("dd", {}, ...detail));
  if (summary.why) row("Why", summary.why);

  const f = summary.facts;
  const impact: string[] = [];
  impact.push(`${plural(f.files.length, "file")} changed.`);
  for (const c of f.public_changes) impact.push(`${c.symbol} in ${c.file} is ${c.change}.`);
  if (f.callers_at_risk.length) impact.push(`Still called the old way: ${f.callers_at_risk.map((c) => `${c.symbol} in ${c.file}`).join(", ")}.`);
  if (f.sensitive_files.length) impact.push(`Touches sensitive files: ${f.sensitive_files.join(", ")}.`);
  row("Impact", impact.join(" "));

  const risk = el("div", { class: "risk" });
  risk.append(el("span", { class: "risk-line" }, el("span", { class: `badge badge-${summary.risk}` }, summary.risk[0].toUpperCase() + summary.risk.slice(1)), summary.risk_line));
  if (summary.watch_for.length) risk.append(el("span", { class: "muted" }, `Watch for: ${summary.watch_for.join(" ")}`));
  row("Risk", risk);
  row("Tests", testsLine(f.tests));
  if (summary.not_done.length) row("Not done", summary.not_done.join(" "));
  box.append(dl);

  const links = el("div", { class: "links" });
  const firstFile = page.diffs.get(task.id)?.[0];
  if (firstFile) {
    links.append(
      button("Read the diff", "btn-text flush", () => {
        page.view = firstFile.path;
        render();
      }),
    );
  }
  if (task.state === "review") {
    for (const follow of summary.follow_ups) {
      links.append(button(follow, "btn-text", () => void send(follow)));
    }
  }
  box.append(links);
  return box;
}

function renderConsole(): void {
  for (const b of document.querySelectorAll<HTMLButtonElement>("[data-console]")) {
    b.classList.toggle("on", b.dataset.console === page.console);
    b.setAttribute("aria-selected", String(b.dataset.console === page.console));
  }
  const out = $(".console-body");
  const stick = out.scrollTop + out.clientHeight >= out.scrollHeight - 8;
  const lines: [string, string][] = [];
  const events = page.task === null ? [] : page.events.get(page.task) ?? [];
  if (page.console === "terminal") {
    for (const e of events) {
      if (e.type !== "test") continue;
      if (e.run.state === "running") {
        lines.push(["t-dim", `$ ${e.run.command ?? "tests"}`]);
      } else {
        if (e.run.output_tail) lines.push(["t-txt", e.run.output_tail]);
        lines.push([e.run.state === "passed" ? "t-ok" : "t-bad", e.run.state === "passed" ? `Passed in ${e.run.seconds}s` : e.run.state === "failed" ? `Failed after ${e.run.seconds}s` : "Not run"]);
      }
    }
    if (!lines.length) lines.push(["t-dim", "Test output appears here after each run."]);
  } else {
    const titles = new Map<string, string>();
    for (const e of events) {
      if (e.type === "tool_use") {
        lines.push(["t-txt", `› ${e.title || e.tool}`]);
      } else if (e.type === "permission") {
        titles.set(e.request.id, e.request.title || e.request.tool);
      } else if (e.type === "permission_answered") {
        const what = titles.get(e.id) ?? e.id;
        const who = e.automatic ? "Policy" : "You";
        const verb = e.answer === "deny" ? "denied" : e.answer === "always_in_project" ? "allowed for this project" : "allowed";
        if (!e.automatic || e.answer === "deny") lines.push([e.answer === "deny" ? "t-bad" : "t-dim", `${who} ${verb}: ${what}`]);
      } else if (e.type === "agent") {
        lines.push(["t-dim", `${agentName(e.backend)} started`]);
      } else if (e.type === "failed") {
        lines.push(["t-bad", e.error]);
      }
    }
    if (!lines.length) lines.push(["t-dim", "What the agent reads, edits and runs appears here."]);
  }
  out.replaceChildren(...lines.map(([cls, text]) => el("div", { class: cls }, text)));
  if (stick) out.scrollTop = out.scrollHeight;
}

function permissionCard(task: TaskInfo, request: PermissionRequest): HTMLElement {
  const card = el("div", { class: "permission" });
  const tool = request.kind === "other" ? ` (${request.tool})` : "";
  card.append(el("span", { class: "card-title" }, `${agentName(task.backend)} wants to ${WANTS_TO[request.kind]}${tool}`));
  const input = request.input as Record<string, unknown> | null;
  const detail = typeof input?.command === "string" ? input.command : request.title;
  if (detail) card.append(el("code", { class: "code block" }, detail));
  const answer = (a: PermissionAnswer) => () => void act(() => api.codeAnswer(task.id, request.id, a));
  card.append(
    el(
      "div",
      { class: "buttons" },
      button("Allow once", "btn-copper", answer("allow_once")),
      button("Always in this project", "btn-outline", answer("always_in_project")),
      button("Deny", "btn-text", answer("deny")),
    ),
  );
  return card;
}

function runCard(name: string, task: TaskInfo, steps: PlanStep[], active: boolean): HTMLElement {
  const card = el("div", { class: "run" });
  card.append(el("div", { class: "run-head" }, el("span", { class: "run-name" }, name), el("span", { class: "muted" }, active ? STATE_LABEL[task.state] : "Done")));
  if (!steps.length && active) steps = [{ text: "Working on it", status: "in_progress" }];
  for (const step of steps) {
    const status = !active && step.status === "in_progress" ? "pending" : step.status;
    const icon = status === "done" ? svg(ICON_DONE, "Done") : status === "in_progress" ? svg(ICON_ACTIVE, "In progress") : svg(ICON_TODO, "Not started");
    card.append(el("div", { class: `step step-${status}` }, icon, el("span", {}, step.text)));
  }
  return card;
}

function renderChat(): void {
  const chat = $(".chat");
  const list = el("div", { class: "chat-list" });
  contextMenu(list, (target) => {
    const msg = target.closest<HTMLElement>(".me, .bot, .note-line");
    if (!msg) return [];
    const text = msg.innerText.trim();
    const copy: MenuEntry = { label: "Copy", key: shortcut("Ctrl+C"), run: () => copyText(selectionIn(msg) || text) };
    return msg.classList.contains("me") ? [{ label: "Edit and resend", run: () => draft(text) }, copy] : [copy];
  });
  const task = currentTask();
  const events = task ? page.events.get(task.id) ?? [] : [];
  if (!task) {
    list.append(el("p", { class: "bot" }, "What should we build? Pick an agent below, describe the task, and I'll start it on a fresh branch."));
  }
  const answered = new Map<string, PermissionAnswer>();
  for (const e of events) if (e.type === "permission_answered") answered.set(e.id, e.answer);

  let agents = 0;
  let run: { card: HTMLElement; name: string; steps: PlanStep[]; index: number } | undefined;
  const closeRun = (active: boolean) => {
    if (run && task) run.card.replaceWith(runCard(run.name, task, run.steps, active));
  };
  events.forEach((e, i) => {
    switch (e.type) {
      case "user_message":
        list.append(el("div", { class: "me" }, e.text));
        break;
      case "agent": {
        closeRun(false);
        const name = agentName(e.backend);
        if (agents++ === 0) {
          list.append(el("p", { class: "bot" }, `I'll hand this to ${name} on ${task?.branch ?? "a new branch"} and keep an eye on it. You review the diff before anything lands.`));
        } else {
          list.append(
            el("div", { class: "marker", role: "note" }, el("span", { class: "rule" }), el("span", { class: "marker-text" }, `Switched to ${name}. It starts its own session in this worktree with a summary of the conversation so far.`), el("span", { class: "rule" })),
          );
        }
        const card = el("div");
        list.append(card);
        run = { card, name, steps: [], index: i };
        break;
      }
      case "plan":
        if (run) run.steps = e.steps;
        break;
      case "text":
        {
          const reply = renderMarkdown(e.text.trim());
          reply.classList.add("bot", "agent-text");
          list.append(reply);
        }
        break;
      case "permission": {
        const a = answered.get(e.request.id);
        if (a === undefined) {
          if (task && task.waiting.some((r) => r.id === e.request.id)) list.append(permissionCard(task, e.request));
        } else if (!events.some((x) => x.type === "permission_answered" && x.id === e.request.id && x.automatic)) {
          const what = e.request.title || e.request.tool;
          const note = a === "deny" ? `You denied: ${what}` : a === "always_in_project" ? `Allowed for this project: ${what}` : `You allowed: ${what}`;
          list.append(el("p", { class: "note-line" }, note));
        }
        break;
      }
      case "finished": {
        const s = e.summary;
        const n = plural(s.facts.files.length, "file");
        const text =
          s.facts.tests.state === "passed"
            ? `The tests pass. The diff is ready for you: ${n}.`
            : s.facts.tests.state === "failed"
              ? `The diff is ready, but the tests fail. Look at the terminal before you accept: ${n}.`
              : `The diff is ready for you: ${n}. It hasn't been tested.`;
        list.append(el("p", { class: "bot" }, text));
        break;
      }
      case "failed":
        list.append(el("p", { class: "bot error" }, `The run failed: ${e.error}`));
        break;
      case "state":
        if (e.state === "accepted") list.append(el("p", { class: "bot" }, `Committed on ${task?.branch ?? "its branch"}. Open a pull request when you're ready.`));
        else if (e.state === "rejected") list.append(el("p", { class: "bot" }, "Thrown away. The worktree and the branch are gone."));
        else if (e.state === "cancelled") list.append(el("p", { class: "bot" }, "Stopped."));
        break;
    }
  });
  if (task) closeRun(ACTIVE.includes(task.state));
  if (page.error) list.append(el("p", { class: "bot error" }, page.error));
  chat.replaceChildren(list);

  const who = $(".who-state");
  who.textContent = !task ? "Ready" : task.state === "needs_you" ? "Needs you" : task.state === "review" ? "Waiting for your review" : ACTIVE.includes(task.state) ? `Watching ${agentName(task.backend)}` : "Ready";
}

function renderComposer(): void {
  const task = currentTask();
  if (!page.agent || !page.overview.agents.some((a) => a.id === page.agent)) {
    page.agent = task?.backend ?? page.overview.agents.find((a) => a.available)?.id ?? page.overview.agents[0]?.id ?? null;
  }
  $(".agents").replaceChildren(
    ...page.overview.agents.map((a) => {
      const b = button(a.name, `seg-btn${a.id === page.agent ? " on" : ""}`, () => {
        page.agent = a.id;
        render();
      });
      b.setAttribute("aria-pressed", String(a.id === page.agent));
      b.disabled = !a.available;
      if (!a.available) b.title = `${a.name} is not installed`;
      return b;
    }),
  );
  const box = $<HTMLTextAreaElement>("#composer");
  const continuing = task && !["accepted", "rejected", "failed", "cancelled"].includes(task.state);
  box.placeholder = page.project === null ? "Add a repository first" : continuing ? "Reply, or pick another agent to hand over" : "Give a coding agent a task";
  box.disabled = page.project === null;
  $<HTMLButtonElement>(".send").disabled = page.project === null || page.busy;
}

// --- actions ---

/** The task whose pull request is being opened. */
let openingPr: number | null = null;

async function act(fn: () => Promise<unknown>): Promise<void> {
  page.error = null;
  try {
    await fn();
    await refresh();
    if (page.task !== null) await loadDiff(page.task);
  } catch (err) {
    page.error = String(err);
  }
  render();
}

async function refresh(): Promise<void> {
  page.overview = await api.codeOverview();
  if (page.project !== null && !page.overview.projects.some((p) => p.id === page.project)) page.project = null;
  if (page.project === null) page.project = page.overview.projects.find((p) => p.repo)?.id ?? page.overview.projects[0]?.id ?? null;
  if (page.task !== null && !page.overview.tasks.some((t) => t.id === page.task)) page.task = null;
}

async function loadDiff(task: number): Promise<void> {
  try {
    page.diffs.set(task, parseDiff(await api.codeDiff(task)));
  } catch {
    // An accepted or thrown away task has no worktree any more; keep what was shown.
  }
}

async function selectTask(id: number | null): Promise<void> {
  page.task = id;
  page.view = "summary";
  page.error = null;
  if (id !== null) {
    page.events.set(id, await api.codeEvents(id));
    const info = currentTask();
    if (info) page.agent = info.backend;
    await loadDiff(id);
  }
  render();
}

async function send(text: string): Promise<void> {
  text = text.trim();
  if (!text || page.project === null || page.busy) return;
  const task = currentTask();
  const continuing = task && !["accepted", "rejected", "failed", "cancelled"].includes(task.state);
  page.busy = true;
  page.error = null;
  render();
  try {
    if (continuing) {
      await api.codeSend(task.id, text, page.agent !== task.backend ? page.agent : null);
    } else {
      const id = await api.codeStart(page.project, text, page.agent);
      await refresh();
      await selectTask(id);
    }
    $<HTMLTextAreaElement>("#composer").value = "";
  } catch (err) {
    page.error = String(err);
  } finally {
    page.busy = false;
    render();
  }
}

const diffTimers = new Map<number, number>();
function diffSoon(task: number): void {
  clearTimeout(diffTimers.get(task));
  diffTimers.set(
    task,
    window.setTimeout(() => void loadDiff(task).then(render), 700),
  );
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

  const who = new Avatar();
  $(".who-sprite").append(who.element);
  await api.onAvatarView((v) => void who.show(v));
  void api.avatarView().then((v) => who.show(v));

  $<HTMLSelectElement>("#project").addEventListener("change", (e) => {
    const value = (e.target as HTMLSelectElement).value;
    page.project = value === "add" ? null : value;
    page.manage = null;
    page.menu = false;
    page.note = null;
    void selectTask(null);
  });
  const addRepo = () =>
    void act(async () => {
      const path = $<HTMLInputElement>("#repo-path").value.trim();
      if (!path) throw new Error("Type the path of a local git repository.");
      page.project = await api.codeAddRepo(path);
      $<HTMLInputElement>("#repo-path").value = "";
    });
  $(".add-repo-btn").addEventListener("click", addRepo);
  $("#repo-path").addEventListener("keydown", (e) => {
    if (e.key === "Enter") addRepo();
  });
  $(".new-session").addEventListener("click", () => {
    void selectTask(null);
    $<HTMLTextAreaElement>("#composer").focus();
  });
  for (const b of document.querySelectorAll<HTMLButtonElement>("[data-console]")) {
    b.addEventListener("click", () => {
      page.console = b.dataset.console === "log" ? "log" : "terminal";
      render();
    });
  }
  document.addEventListener("click", (e) => {
    if (page.menu && !(e.target as Element).closest(".repo-row")) {
      page.menu = false;
      render();
    }
  });
  document.addEventListener("keydown", (e) => {
    if (e.key !== "Escape") return;
    if (page.menu) page.menu = false;
    else if (page.manage) page.manage = null;
    else return;
    render();
  });
  const composer = $<HTMLTextAreaElement>("#composer");
  composer.addEventListener("keydown", (e) => {
    if (e.key === "Enter" && !e.shiftKey && !e.isComposing) {
      e.preventDefault();
      void send(composer.value);
    }
  });
  $(".send").addEventListener("click", () => void send(composer.value));

  await api.onCodeEvent((task, event) => {
    if (!page.overview.tasks.some((t) => t.id === task)) {
      // Started elsewhere, for example by asking Clanky in the chat.
      void refresh().then(render);
      return;
    }
    addEvent(task, event);
    if (event.type === "tool_use" && event.kind === "edit") diffSoon(task);
    if (event.type === "finished" || (event.type === "state" && event.state === "review")) diffSoon(task);
    render();
  });

  await refresh();
  const latest = page.overview.tasks.filter((t) => t.project === page.project).sort((a, b) => b.id - a.id)[0];
  await selectTask(latest?.id ?? null);
}

boot().catch((err) => console.error("[clanky] workspace failed", err));

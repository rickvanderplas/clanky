/**
 * The settings window. Every control writes straight to the preferences in Rust, which
 * validates, saves and broadcasts them; this page redraws from what comes back.
 */
import "./fonts";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { Avatar } from "./avatar";
import { toolsSection } from "./settings-tools";
import { toolsApi, type ToolsView } from "./tools-api";
import { contextMenu, type MenuEntry } from "./contextmenu";
import { api, type AppInfo, type ConnectionsView, type GitHubView, type LimitWindow, type ModuleStatus, type Preferences, type Profile, type ProviderChoice, type Status, type SyncDevice, type SyncView, type UsageReport, type UsageRow, type UsageTotals } from "./bridge";

/** `claude --model` aliases; each picks the latest model of its kind. */
const CLI_MODELS: [string, string][] = [["", "Default"], ["fable", "Fable"], ["opus", "Opus"], ["sonnet", "Sonnet"], ["haiku", "Haiku"]];

type SectionId = "general" | "look" | "chat" | "connections" | "tools" | "sync" | "usage" | "modules" | "about";

const SECTIONS: { id: SectionId; label: string; subtitle: string }[] = [
  { id: "general", label: "General", subtitle: "How Clanky starts and behaves on your desktop." },
  { id: "look", label: "Appearance", subtitle: "How big Clanky is and how smoothly he moves." },
  { id: "chat", label: "Chat", subtitle: "When and how Clanky talks to you." },
  { id: "connections", label: "Connections", subtitle: "Which model Clanky thinks with, and the accounts it works in." },
  { id: "tools", label: "Tools", subtitle: "What Clanky may do on the web and on this computer." },
  { id: "sync", label: "Sync", subtitle: "Keep projects, memory, conversations, artifacts and settings the same on all your devices. Each device keeps its own copy and works offline." },
  { id: "usage", label: "Usage", subtitle: "What Clanky and its agents used, and how close you are to your Claude Code limits." },
  { id: "modules", label: "Modules", subtitle: "The skills Clanky has. More arrive as modules." },
  { id: "about", label: "About", subtitle: "Version and licence." },
];

const STATE_LABEL: Partial<Record<Status, string>> = {
  idle: "Idle and ready",
  thinking: "Thinking",
  needs_you: "Has something to say",
  error: "Hit a snag",
  done: "Done",
  greeting: "Saying hello",
  sleeping: "Asleep",
};

const MODULE_STATE: Record<ModuleStatus["state"], string> = {
  registered: "Not started",
  running: "Running",
  failed: "Failed",
  skipped: "Skipped",
  stopped: "Stopped",
};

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

/** A row: title and description on the left, a control on the right. */
function row(title: string, desc: string, control: HTMLElement, labelFor?: string): HTMLElement {
  const name = labelFor ? el("label", { class: "row-title", htmlFor: labelFor }, title) : el("span", { class: "row-title" }, title);
  const node = el("div", { class: "row" }, el("div", { class: "row-text" }, name, el("span", { class: "row-desc" }, desc)), control);
  // Text fields get their own menu; elsewhere the row's controls are in the menu too.
  contextMenu(node, (target) => (target.closest("input, textarea") ? [] : controlMenu(title, control)));
  return node;
}

/** The buttons, switches and choices of a row, as menu items. */
function controlMenu(title: string, control: HTMLElement): MenuEntry[] {
  const buttons = control instanceof HTMLButtonElement ? [control] : Array.from(control.querySelectorAll("button"));
  return buttons.map((b) => {
    const run = () => b.click();
    if (b.getAttribute("role") === "switch") return { label: title, checked: b.getAttribute("aria-checked") === "true", disabled: b.disabled, run };
    if (b.hasAttribute("aria-pressed")) return { label: b.textContent ?? "", checked: b.getAttribute("aria-pressed") === "true", disabled: b.disabled, run };
    return { label: b.textContent ?? "", disabled: b.disabled, run };
  });
}

function toggle(label: string, on: boolean, change: (on: boolean) => void): HTMLButtonElement {
  const b = el("button", { type: "button", class: "switch" });
  b.setAttribute("role", "switch");
  b.setAttribute("aria-checked", String(on));
  b.setAttribute("aria-label", label);
  b.addEventListener("click", () => change(!on));
  return b;
}

function segmented<T>(label: string, options: [T, string][], current: T, pick: (value: T) => void): HTMLElement {
  const group = el("div", { class: "segmented" });
  group.setAttribute("role", "group");
  group.setAttribute("aria-label", label);
  for (const [value, text] of options) {
    const b = el("button", { type: "button", class: "seg" }, text);
    b.setAttribute("aria-pressed", String(value === current));
    b.addEventListener("click", () => pick(value));
    group.append(b);
  }
  return group;
}

const PROVIDER_NAME: Record<Exclude<ProviderChoice, "auto">, string> = {
  "claude-cli": "Claude Code",
  anthropic: "Claude API",
  "openai-compatible": "Local model",
};

/** A text field that saves when you leave it or press Enter. */
function textField(id: string, value: string, placeholder: string, commit: (value: string) => void, type = "text"): HTMLInputElement {
  const input = el("input", { id, type, value, placeholder, class: "field", spellcheck: false });
  input.autocomplete = "off";
  const done = () => {
    if (input.value !== value) commit(input.value);
  };
  input.addEventListener("change", done);
  input.addEventListener("keydown", (e) => {
    if (e.key === "Enter") input.blur();
  });
  return input;
}

function button(text: string, onClick: () => void, quiet = false): HTMLButtonElement {
  const b = el("button", { type: "button", class: quiet ? "btn quiet" : "btn" }, text);
  b.addEventListener("click", onClick);
  return b;
}

// --- Usage ---

const SVG = "http://www.w3.org/2000/svg";

/** Check, warning or stop icon, drawn in the current text colour. */
function statusIcon(kind: "ok" | "warn" | "bad"): SVGSVGElement {
  const svg = document.createElementNS(SVG, "svg");
  svg.setAttribute("width", "14");
  svg.setAttribute("height", "14");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("fill", "none");
  svg.setAttribute("stroke", "currentColor");
  svg.setAttribute("stroke-linecap", "round");
  svg.setAttribute("stroke-linejoin", "round");
  svg.setAttribute("stroke-width", kind === "ok" ? "2.6" : "2.2");
  svg.setAttribute("aria-hidden", "true");
  const paths = kind === "ok" ? ["M5 12.5l4.5 4.5L19 7.5"] : kind === "warn" ? ["M12 3l10 18H2z", "M12 10v5M12 18h.01"] : ["M5.6 5.6l12.8 12.8"];
  if (kind === "bad") {
    const c = document.createElementNS(SVG, "circle");
    c.setAttribute("cx", "12");
    c.setAttribute("cy", "12");
    c.setAttribute("r", "9");
    svg.append(c);
  }
  for (const d of paths) {
    const p = document.createElementNS(SVG, "path");
    p.setAttribute("d", d);
    svg.append(p);
  }
  return svg;
}

const WINDOW_NAME: Record<string, string> = { five_hour: "5-hour window", seven_day: "This week" };

/** Allowed below 80%, close to the limit from 80%, reached at 100% or when Claude Code says so. */
function limitLevel(w: LimitWindow): "ok" | "warn" | "bad" {
  const pct = (w.utilization ?? 0) * 100;
  if (w.status === "rejected" || pct >= 100) return "bad";
  if (w.status === "allowed_warning" || pct >= 80) return "warn";
  return "ok";
}

function resetText(unix: number | null): string {
  if (!unix) return "";
  const d = new Date(unix * 1000);
  const time = d.toLocaleTimeString("en-GB", { hour: "2-digit", minute: "2-digit" });
  const now = new Date();
  if (d.toDateString() === now.toDateString()) return `at ${time}`;
  return `on ${d.toLocaleDateString("en-GB", { weekday: "long" })} at ${time}`;
}

const usd = (n: number) => `$${n.toFixed(2)}`;

function compact(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 1_000) return `${Math.round(n / 1_000)}K`;
  return String(n);
}

function duration(ms: number): string {
  const mins = Math.round(ms / 60_000);
  if (mins < 60) return `${mins} m`;
  return `${Math.floor(mins / 60)} h ${String(mins % 60).padStart(2, "0")} m`;
}

/** Cost, or "No cost" for local models, which only count tokens. */
function costOf(t: UsageTotals, provider: string | null): string {
  if (provider === "openai-compatible") return "No cost";
  return usd(t.cost_usd);
}

function modelDetail(r: UsageRow): string {
  const model = r.detail.replace(/^claude-/, "").replace(/-(\d+)-(\d+)$/, " $1.$2").replace(/-(\d+)$/, " $1");
  const nice = model ? model.charAt(0).toUpperCase() + model.slice(1) : "";
  if (r.provider === "claude-cli") return nice ? `${nice}, API equivalent` : "API equivalent";
  if (r.provider === "openai-compatible") return r.detail ? `${r.detail} on this device` : "On this device";
  return nice;
}

async function boot() {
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
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape") void win.close();
  });

  const who = new Avatar();
  document.querySelector(".who-sprite")!.append(who.element);
  const whoState = document.querySelector<HTMLElement>(".who-state")!;
  const nav = document.querySelector<HTMLElement>(".nav-list")!;
  const title = document.querySelector<HTMLElement>("h1")!;
  const subtitle = document.querySelector<HTMLElement>(".subtitle")!;
  const content = document.querySelector<HTMLElement>(".content")!;

  const info: AppInfo = await api.appInfo();
  let prefs = await api.prefs();
  let section: SectionId = "general";
  let previewStatus: Status = "idle";
  const preview = new Avatar();

  const save = async (change: Partial<Preferences>) => {
    prefs = await api.setPrefs({ ...prefs, ...change });
    render();
  };

  const shortcutDefault = (await api.shortcut()).default;
  let recording = false;
  let shortcutError = "";

  /** "Super+Alt+KeyC" as the keyboard shows it: "Win + Alt + C", or "Control + Option + C" on a Mac. */
  const keyName = (part: string) =>
    part === "Super" ? (info.os === "macos" ? "Cmd" : "Win")
    : part === "Alt" && info.os === "macos" ? "Option"
    : part.replace(/^(Key|Digit)/, "");
  const shortcutText = (s: string) => s.split("+").map(keyName).join(" + ");

  const setShortcut = async (shortcut: string | null) => {
    try {
      prefs = await api.setShortcut(shortcut);
      shortcutError = "";
    } catch (e) {
      shortcutError = String(e);
    }
    render();
  };

  /** Records the next key combination; Escape cancels. Needs a modifier and one other key. */
  const record = () => {
    recording = true;
    shortcutError = "";
    render();
    const onKey = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();
      if (e.key === "Escape") return finish(undefined);
      if (["Control", "Alt", "Shift", "Meta", "OS"].includes(e.key)) return;
      const mods = [e.ctrlKey && "Control", e.altKey && "Alt", e.shiftKey && "Shift", e.metaKey && "Super"].filter(Boolean);
      if (!mods.length) {
        shortcutError = "Hold Ctrl, Alt, Shift or the Windows/Cmd key as well.";
        return render();
      }
      finish([...mods, e.code].join("+"));
    };
    const finish = (shortcut: string | undefined) => {
      document.removeEventListener("keydown", onKey, true);
      removeEventListener("blur", cancel);
      recording = false;
      if (shortcut === undefined) render();
      else void setShortcut(shortcut);
    };
    const cancel = () => finish(undefined);
    document.addEventListener("keydown", onKey, true);
    addEventListener("blur", cancel);
  };

  function shortcutControl(): HTMLElement {
    const current = prefs.overlay_shortcut ?? shortcutDefault;
    const key = button(recording ? "Press keys…" : current ? shortcutText(current) : "Off", record, true);
    key.classList.add("keycap");
    key.setAttribute("aria-label", "Change shortcut");
    const links: HTMLElement[] = [];
    if (prefs.overlay_shortcut !== null) links.push(el("button", { type: "button", class: "link-btn", onclick: () => void setShortcut(null) }, "Default"));
    if (current) links.push(el("button", { type: "button", class: "link-btn", onclick: () => void setShortcut("") }, "Turn off"));
    return el("div", { class: "controls" }, key, ...links);
  }

  const loginLabel = info.os === "windows" ? "Start with Windows" : info.os === "macos" ? "Open at login" : "Start when you sign in";

  function general(): HTMLElement[] {
    return [
      el(
        "div",
        { class: "rows" },
        row(loginLabel, "Clanky is there as soon as you sign in.", toggle(loginLabel, prefs.start_at_login, (on) => save({ start_at_login: on }))),
        row(
          "Show Clanky on desktop",
          "Off, he keeps working from the tray and his windows. Bring him back from the tray menu or with the shortcut.",
          toggle("Show Clanky on desktop", prefs.show_on_desktop, (on) => save({ show_on_desktop: on })),
        ),
        row(
          "Show or hide shortcut",
          shortcutError || (recording ? "Press the new combination. Esc cancels." : "Works from any app. Click the keys to change them."),
          shortcutControl(),
        ),
        row("Stay on top", "Clanky floats above other windows.", toggle("Stay on top", prefs.stay_on_top, (on) => save({ stay_on_top: on }))),
        row(
          "Nap when nothing happens",
          "Clanky dozes off when he has been idle for a while. Any click wakes him.",
          segmented("Nap when nothing happens", [[5, "5 min"], [15, "15 min"], [0, "Never"]], prefs.sleep_after_mins, (sleep_after_mins) => save({ sleep_after_mins })),
        ),
        row(
          "Where Clanky sits",
          prefs.anchor ? "Drag him anywhere to pick your own spot." : "Drag him anywhere to pick your own spot. That spot then shows up here.",
          segmented<Preferences["placement"]>(
            "Where Clanky sits",
            prefs.anchor
              ? [["bottom_left", "Bottom left"], ["bottom_right", "Bottom right"], ["free", "Your spot"]]
              : [["bottom_left", "Bottom left"], ["bottom_right", "Bottom right"]],
            prefs.placement,
            (placement) => save({ placement }),
          ),
        ),
      ),
    ];
  }

  function look(): HTMLElement[] {
    const stage = el("div", { class: "preview" });
    const sprite = el("div", { class: "preview-sprite" }, preview.element);
    sprite.style.setProperty("--scale", String(prefs.size / 100));
    preview.setMaxFps(prefs.fps);
    stage.append(
      sprite,
      segmented<Status>(
        "Preview animation",
        [["idle", "Idle"], ["thinking", "Thinking"], ["needs_you", "Wants to talk"]],
        previewStatus,
        (s) => {
          previewStatus = s;
          render();
        },
      ),
    );
    void api.avatarViewFor(previewStatus).then((v) => preview.show(v));

    const value = el("span", { class: "value" }, `${prefs.size}%`);
    const slider = el("input", { type: "range", id: "size", min: "75", max: "150", step: "5", value: String(prefs.size) });
    slider.addEventListener("input", () => {
      value.textContent = `${slider.value}%`;
      sprite.style.setProperty("--scale", String(Number(slider.value) / 100));
    });
    slider.addEventListener("change", () => void save({ size: Number(slider.value) }));

    return [
      stage,
      el(
        "div",
        { class: "rows" },
        row("Size", "How big Clanky is on your desktop.", el("div", { class: "range" }, slider, value), "size"),
        row("Smoothness", "30 fps saves battery.", segmented("Smoothness", [[60, "60 fps"], [30, "30 fps"]], prefs.fps, (fps) => save({ fps }))),
      ),
    ];
  }

  let profile: Profile | null = null;
  const saveProfile = async (change: Partial<Profile>) => {
    profile = await api.setProfile(change);
    void render();
  };

  function chat(p: Profile): HTMLElement[] {
    return [
      el(
        "div",
        { class: "rows" },
        row("Your name", "So Clanky knows who he is talking to.", textField("profile-name", p.name, "Your name", (name) => void saveProfile({ name })), "profile-name"),
        row(
          "Clanky calls you",
          "A nickname or a title such as sir. Leave empty to use your name.",
          textField("profile-address", p.address, p.name || "Your name", (address) => void saveProfile({ address })),
          "profile-address",
        ),
        row(
          "Form of address",
          "Informal is je, du or tu. Formal is u, Sie or vous.",
          segmented<Profile["formality"]>("Form of address", [["informal", "Informal"], ["formal", "Formal"]], p.formality, (formality) => void saveProfile({ formality })),
        ),
      ),
      el("h2", { class: "group" }, "Bubble"),
      el(
        "div",
        { class: "rows" },
        row(
          "Pop up when Clanky has something to say",
          "The chat bubble opens under Clanky by itself. When this is off, he hops until you click him.",
          toggle("Pop up when Clanky has something to say", prefs.auto_open_chat, (on) => save({ auto_open_chat: on })),
        ),
        row("Suggested replies", "Show likely answers as buttons.", toggle("Suggested replies", prefs.suggested_replies, (on) => save({ suggested_replies: on }))),
        row(
          "Close the bubble after",
          "If you don't reply, Clanky folds the bubble away.",
          segmented("Close the bubble after", [[8, "8 s"], [15, "15 s"], [0, "Never"]], prefs.auto_close_secs, (auto_close_secs) => save({ auto_close_secs })),
        ),
      ),
    ];
  }

  let usageDays = 7;
  let usageGroup: "model" | "project" | "thread" = "model";
  let usageReport: UsageReport | null = null;

  const loadUsage = async () => {
    usageReport = await api.usageReport(usageDays);
    if (section === "usage") void render();
  };

  function usage(u: UsageReport): HTMLElement[] {
    const sections: HTMLElement[] = [];

    // Plan limits, only once Claude Code has reported them.
    const windows = (u.limits?.windows ?? []).filter((w) => WINDOW_NAME[w.kind]);
    if (windows.length) {
      const limits = el("section", { class: "usage-section" });
      limits.setAttribute("aria-labelledby", "h-limits");
      limits.append(
        el("div", { class: "usage-head" }, el("h2", { id: "h-limits" }, "Claude Code plan limits"), el("span", { class: "row-desc" }, "From the Claude Code CLI, updated after every run.")),
      );
      for (const w of windows) {
        const pct = Math.round((w.utilization ?? 0) * 100);
        const level = limitLevel(w);
        const name = WINDOW_NAME[w.kind];
        const meter = el("div", { class: "meter" }, el("div", { class: `meter-fill ${level}` }));
        (meter.firstChild as HTMLElement).style.width = `${Math.min(pct, 100)}%`;
        meter.setAttribute("role", "meter");
        meter.setAttribute("aria-valuemin", "0");
        meter.setAttribute("aria-valuemax", "100");
        meter.setAttribute("aria-valuenow", String(pct));
        meter.setAttribute("aria-label", name);
        const reset = resetText(w.resets_at);
        const note =
          level === "bad"
            ? `Claude Code runs wait until ${reset.replace(/^(at|on) /, "")}.`
            : reset
              ? `Resets ${reset}.`
              : "";
        limits.append(
          el(
            "div",
            { class: "limit" },
            el(
              "div",
              { class: "limit-line" },
              el("span", { class: "row-title" }, name),
              el("span", { class: "num" }, `${pct}% used`),
              el("span", { class: "spacer" }),
              el("span", { class: `limit-status ${level}` }, statusIcon(level), level === "ok" ? "Allowed" : level === "warn" ? "Close to the limit" : "Limit reached"),
            ),
            meter,
            el("span", { class: "row-desc" }, note),
          ),
        );
      }
      sections.push(limits);
    }

    // Totals and cost per day.
    const t = u.totals;
    const totals = el("section", { class: "usage-section" });
    totals.setAttribute("aria-labelledby", "h-totals");
    totals.append(
      el(
        "div",
        { class: "usage-head" },
        el("h2", { id: "h-totals" }, "Totals"),
        el("span", { class: "spacer" }),
        segmented("Period", [[1, "Today"], [7, "7 days"], [30, "30 days"]], usageDays, (d) => {
          usageDays = d;
          void loadUsage();
        }),
      ),
      el(
        "dl",
        { class: "stats" },
        ...([
          ["Cost", usd(t.cost_usd)],
          ["Tokens in / out", `${compact(t.input_tokens)} / ${compact(t.output_tokens)}`],
          ["Runs", String(t.calls)],
          ["Agent time", duration(t.duration_ms)],
        ] as const).map(([k, v]) => el("div", {}, el("dt", {}, k), el("dd", { class: "num" }, v))),
      ),
      el("p", { class: "row-desc" }, "Claude Code cost is what the same work would cost on the API. You pay for it through your subscription. Local models only count tokens."),
    );
    if (u.days > 1) totals.append(chart(u));
    sections.push(totals);

    // Breakdown.
    const rows = usageGroup === "model" ? u.by_model : usageGroup === "project" ? u.by_project : u.by_thread;
    const head = usageGroup === "model" ? "Model" : usageGroup === "project" ? "Project" : "Thread";
    const table = el("table", { class: "tbl" });
    table.append(
      el("thead", {}, el("tr", {}, ...[head, "Runs", "Tokens in", "Tokens out", "Cache read", "Cost"].map((h) => {
        const th = el("th", {}, h);
        th.scope = "col";
        return th;
      }))),
      el(
        "tbody",
        {},
        ...(rows.length
          ? rows.map((r) =>
              el(
                "tr",
                {},
                el("td", {}, el("span", { class: "cell-name" }, el("span", {}, r.label), el("span", { class: "row-desc small" }, usageGroup === "model" ? modelDetail(r) : r.detail))),
                el("td", {}, String(r.totals.calls)),
                el("td", {}, compact(r.totals.input_tokens)),
                el("td", {}, compact(r.totals.output_tokens)),
                el("td", {}, compact(r.totals.cache_read_tokens)),
                el("td", {}, costOf(r.totals, usageGroup === "model" ? r.provider : null)),
              ),
            )
          : [el("tr", {}, Object.assign(el("td", { class: "row-desc" }, "Nothing yet in this period."), { colSpan: 6 }))]),
      ),
    );
    const breakdown = el("section", { class: "usage-section" });
    breakdown.setAttribute("aria-labelledby", "h-break");
    breakdown.append(
      el(
        "div",
        { class: "usage-head" },
        el("h2", { id: "h-break" }, "Breakdown"),
        el("span", { class: "spacer" }),
        segmented<typeof usageGroup>("Group by", [["model", "Model"], ["project", "Project"], ["thread", "Thread"]], usageGroup, (g) => {
          usageGroup = g;
          void render();
        }),
      ),
      el("div", { class: "tbl-wrap" }, table),
    );
    sections.push(breakdown);
    return sections;
  }

  /** Cost per day as bars; hover or focus a bar for its numbers. */
  function chart(u: UsageReport): HTMLElement {
    const max = Math.max(1, ...u.daily.map((d) => d.totals.cost_usd));
    const top = Math.ceil(max);
    const day = (start: number) => new Date(start * 1000).toLocaleDateString("en-GB", { weekday: "short", day: "numeric", month: "short" });
    const tip = el("div", { class: "tip" });
    tip.setAttribute("role", "status");
    tip.hidden = true;
    const bars = el("div", { class: "bars" });
    u.daily.forEach((d, i) => {
      const text = `${usd(d.totals.cost_usd)}, ${compact(d.totals.input_tokens + d.totals.output_tokens)} tokens, ${d.totals.calls} runs`;
      const fill = el("span", { class: "bar-fill" });
      fill.style.height = `${Math.max(2, (d.totals.cost_usd / top) * 100)}%`;
      const bar = el("button", { type: "button", class: "bar" }, fill);
      bar.setAttribute("aria-label", `${day(d.start)}: ${text}`);
      const show = () => {
        tip.replaceChildren(el("strong", {}, day(d.start)), el("br"), el("span", { class: "num" }, text));
        tip.style.left = `${((i + 0.5) / u.daily.length) * 100}%`;
        tip.hidden = false;
      };
      const hide = () => (tip.hidden = true);
      bar.addEventListener("mouseenter", show);
      bar.addEventListener("focus", show);
      bar.addEventListener("mouseleave", hide);
      bar.addEventListener("blur", hide);
      bars.append(bar);
    });
    const half = top / 2;
    return el(
      "figure",
      { class: "chart" },
      el("figcaption", { class: "row-title" }, "Cost per day, in USD"),
      el(
        "div",
        { class: "chart-grid" },
        Object.assign(el("div", { class: "axis num" }, el("span", {}, `$${top}`), el("span", {}, `$${Number.isInteger(half) ? half : half.toFixed(1)}`), el("span", {}, "0")), { ariaHidden: "true" }),
        el("div", { class: "plot" }, el("div", { class: "grid-line top" }), el("div", { class: "grid-line mid" }), bars, tip),
      ),
      Object.assign(el("div", { class: "chart-x" }, el("span", {}), el("span", { class: "chart-x-labels" }, el("span", {}, day(u.daily[0].start)), el("span", {}, "Today"))), { ariaHidden: "true" }),
    );
  }

  let conn: ConnectionsView | null = null;
  let connError = "";

  const connect = async (call: () => Promise<ConnectionsView | void>) => {
    try {
      const next = await call();
      if (next) conn = next;
      connError = "";
    } catch (err) {
      connError = String(err);
    }
    if (section === "connections") void render();
  };

  let gh: GitHubView | null = null;
  let ghError = "";
  let ghPoll: number | undefined;

  const github = async (call: () => Promise<GitHubView>) => {
    try {
      gh = await call();
      ghError = "";
    } catch (err) {
      ghError = String(err);
    }
    watchSignIn();
    if (section === "connections") void render();
  };

  /** While a sign-in waits for GitHub, check every two seconds whether it finished. */
  function watchSignIn() {
    if (gh?.sign_in && ghPoll === undefined) {
      ghPoll = window.setInterval(async () => {
        const next = await api.github().catch(() => gh);
        const changed = JSON.stringify(next?.account) !== JSON.stringify(gh?.account) || !next?.sign_in || next.error !== gh?.error;
        gh = next;
        if (!gh?.sign_in) {
          window.clearInterval(ghPoll);
          ghPoll = undefined;
        }
        if (changed && section === "connections") void render();
      }, 2000);
    }
  }

  function githubGroup(g: GitHubView): HTMLElement[] {
    const rows = el("div", { class: "rows" });
    if (g.account) {
      const how = g.account.via === "app" ? "Through the Clanky GitHub App." : "With a personal access token.";
      rows.append(
        row(
          `Signed in as ${g.account.login}`,
          `${how} The token stays in the system keychain on this device.`,
          el("div", { class: "controls" }, el("span", { class: "state on" }, "Connected"), button("Sign out", () => void github(api.githubSignOut), true)),
        ),
      );
      if (g.install_url) {
        rows.append(
          row(
            "Repositories",
            "Clanky can only reach repositories where the app is installed.",
            button("Choose repositories", () => void api.githubOpen(g.install_url!).catch((e) => ((ghError = String(e)), render())), true),
          ),
        );
      }
    } else if (g.sign_in) {
      const s = g.sign_in;
      rows.append(
        el(
          "div",
          { class: "pair-box msg-in" },
          el(
            "div",
            { class: "pair-code" },
            el("span", { class: "row-desc" }, "Your code"),
            Object.assign(el("span", { class: "pair-value" }, s.user_code), { ariaLabel: `Code ${s.user_code.split("").join(" ")}` }),
            el("span", { class: "row-desc" }, `Copied. Expires in ${Math.max(1, Math.round(s.expires_in / 60))} minutes.`),
          ),
          el(
            "div",
            { class: "gh-wait" },
            el("p", {}, "GitHub opened in your browser. Paste the code there and approve Clanky."),
            el("span", { class: "row-desc", role: "status" }, el("span", { class: "spin-dot", ariaHidden: "true" }), "Waiting for GitHub"),
          ),
          el(
            "div",
            { class: "controls" },
            button("Open GitHub again", () => void api.githubOpen(s.verification_uri), true),
            el("button", { type: "button", class: "link-btn", onclick: () => void github(api.githubCancel) }, "Cancel"),
          ),
        ),
      );
    } else {
      const signIn = button("Sign in with GitHub", () => void github(api.githubSignIn));
      signIn.disabled = !g.app_ready;
      rows.append(
        row(
          "Account",
          g.app_ready
            ? "Lets Clanky read your repositories, push the branches it makes and open pull requests. Your token stays in the system keychain."
            : "This build has no Clanky GitHub App yet. Use a token for now.",
          signIn,
        ),
      );
      const token = textField("gh-token", "", "github_pat_...", () => {}, "password");
      token.addEventListener("keydown", (e) => {
        if (e.key === "Enter") save.click();
      });
      const save = button("Save", () => void github(() => api.githubSetToken(token.value)), true);
      rows.append(
        row(
          "Or use a token",
          "A fine-grained personal access token with contents, pull requests and issues.",
          el("div", { class: "controls" }, token, save),
          "gh-token",
        ),
      );
    }
    const problem = ghError || g.error;
    return [
      el("h2", { class: "group" }, "GitHub"),
      rows,
      ...(problem ? [el("p", { class: "form-error", role: "alert" }, problem)] : []),
      el(
        "p",
        { class: "row-desc" },
        "Coding runs never get the token: Clanky itself pushes, and only branches it made. Like API keys, the GitHub sign-in is not synced, so sign in on each device.",
      ),
    ];
  }

  function connections(c: ConnectionsView): HTMLElement[] {
    const using = c.active
      ? `Using ${PROVIDER_NAME[c.active]}.`
      : `Not connected: ${c.problem ?? "no model is set up."}`;

    const cli = c.claude_cli;
    const cliState = !cli.installed ? "Not installed" : cli.logged_in === false ? "Not signed in" : cli.logged_in ? "Signed in" : "Installed";
    const cliControls = el("div", { class: "controls" }, el("span", { class: cli.logged_in ? "state on" : "state" }, cliState));
    if (cli.installed) cliControls.append(button(cli.logged_in ? "Switch account" : "Sign in", () => void connect(api.claudeLogin), !!cli.logged_in));
    cliControls.append(button("Check again", () => void connect(api.refreshConnections), true));

    const key = c.anthropic;
    const keyControls = el("div", { class: "controls" });
    if (key.key_saved) {
      keyControls.append(el("span", { class: "state on" }, "Saved"), button("Remove", () => void connect(() => api.setApiKey("")), true));
    } else {
      const input = textField("api-key", "", "sk-ant-...", () => {}, "password");
      keyControls.append(input, button("Save", () => void connect(() => api.setApiKey(input.value))));
    }
    const keyDesc = key.key_from_env && !key.key_saved
      ? "Kept in your system keychain. A key from ANTHROPIC_API_KEY is used until you save one here."
      : "Kept in your system keychain, never in a settings file.";

    const children: HTMLElement[] = [
      el(
        "div",
        { class: "rows" },
        row("Clanky's brain", connError || using, el("span", { class: c.active ? "state on" : "state" }, c.active ? "Connected" : "Off")),
        row(
          "Use",
          "Auto picks the first that works: Claude API, then a local model, then Claude Code.",
          segmented<ProviderChoice>(
            "Use",
            [["auto", "Auto"], ["claude-cli", "Claude Code"], ["anthropic", "Claude API"], ["openai-compatible", "Local"]],
            c.provider,
            (provider) => void connect(() => api.setConnections({ provider })),
          ),
        ),
      ),
      el("h2", { class: "group" }, "Claude Code"),
      el(
        "div",
        { class: "rows" },
        row(
          "Your Claude Code",
          cli.installed
            ? "Runs your own claude command with its own sign-in. Clanky never sees your credentials."
            : "Install Claude Code and sign in to use your Claude plan.",
          cliControls,
        ),
        row(
          "Model",
          "The latest model of each kind. Default lets Claude Code choose.",
          segmented<string>(
            "Claude Code model",
            CLI_MODELS,
            CLI_MODELS.some(([m]) => m === cli.model) ? cli.model : "custom",
            (claude_cli_model) => void connect(() => api.setConnections({ claude_cli_model })),
          ),
        ),
        row(
          "Full model id",
          "Pins one exact model instead, such as claude-opus-5-5. Leave empty to use the choice above.",
          textField("cli-model", CLI_MODELS.some(([m]) => m === cli.model) ? "" : cli.model, "claude-opus-5-5", (claude_cli_model) => void connect(() => api.setConnections({ claude_cli_model }))),
          "cli-model",
        ),
        row(
          "Effort",
          "More effort thinks longer and uses more of your plan.",
          segmented<ConnectionsView["claude_cli"]["effort"]>(
            "Claude Code effort",
            [["", "Default"], ["low", "Low"], ["medium", "Medium"], ["high", "High"], ["xhigh", "Extra high"], ["max", "Max"]],
            cli.effort,
            (claude_cli_effort) => void connect(() => api.setConnections({ claude_cli_effort })),
          ),
        ),
      ),
      el("h2", { class: "group" }, "Claude API"),
      el(
        "div",
        { class: "rows" },
        row("API key", keyDesc, keyControls, key.key_saved ? undefined : "api-key"),
        row("Model", "For example claude-opus-5-5 or claude-sonnet-5-5.", textField("api-model", key.model, "claude-opus-5-5", (anthropic_model) => void connect(() => api.setConnections({ anthropic_model }))), "api-model"),
      ),
      el("h2", { class: "group" }, "Local model"),
      el(
        "div",
        { class: "rows" },
        row(
          "Server",
          "Any OpenAI-compatible server, such as Ollama or LM Studio.",
          textField("local-url", c.local.base_url, "http://localhost:11434/v1", (local_base_url) => void connect(() => api.setConnections({ local_base_url }))),
          "local-url",
        ),
        row(
          "Model",
          "The model name on that server. Leave empty to turn local off.",
          textField("local-model", c.local.model, "llama3.1", (local_model) => void connect(() => api.setConnections({ local_model }))),
          "local-model",
        ),
      ),
    ];
    return children;
  }

  let tools: ToolsView | null = null;
  let toolsError = "";

  const changeTools = async (call: () => Promise<ToolsView>) => {
    try {
      tools = await call();
      toolsError = "";
    } catch (err) {
      toolsError = String(err);
    }
    if (section === "tools") void render();
  };

  function modules(list: ModuleStatus[]): HTMLElement[] {
    return [
      el(
        "div",
        { class: "rows" },
        ...list.map((m) =>
          row(m.name, m.reason ? `${MODULE_STATE[m.state]}: ${m.reason}` : MODULE_STATE[m.state], el("span", { class: m.state === "running" ? "state on" : "state" }, m.state === "running" ? "On" : "Off")),
        ),
      ),
    ];
  }

  function about(): HTMLElement[] {
    const sprite = new Avatar();
    void api.avatarViewFor("idle").then((v) => sprite.show(v));
    return [
      el(
        "div",
        { class: "about" },
        el("div", { class: "about-sprite" }, sprite.element),
        el(
          "div",
          { class: "about-text" },
          el("span", { class: "about-name" }, "Clanky"),
          el("span", { class: "value" }, `Version ${info.version} (development build)`),
          el("span", { class: "row-desc" }, "Your personal assistant, built in Rust. New skills arrive as modules."),
        ),
      ),
    ];
  }

  // --- Sync ---

  let sync: SyncView | null = null;
  let syncDevices: SyncDevice[] = [];
  let syncError = "";
  let syncBusy = false;
  let confirmRevoke: string | null = null;
  let revokedNote = "";
  let pairCode: string | null = null;

  const clock = (secs: number) => new Date(secs * 1000).toLocaleTimeString("en-GB", { hour: "2-digit", minute: "2-digit" });
  const seen = (d: SyncDevice) => {
    if (d.this_device) return "This device";
    if (!d.last_seen) return "Not seen yet";
    const diff = Date.now() / 1000 - d.last_seen;
    if (diff < 120) return "Synced just now";
    const day = new Date(d.last_seen * 1000);
    const today = new Date();
    const sameDay = day.toDateString() === today.toDateString();
    const yesterday = new Date(today.getTime() - 86400000).toDateString() === day.toDateString();
    return sameDay ? `Last seen today at ${clock(d.last_seen)}` : yesterday ? "Last seen yesterday" : `Last seen ${day.toLocaleDateString("en-GB", { day: "numeric", month: "short" })}`;
  };

  async function loadSync() {
    sync = await api.syncView();
    if (sync.connected) syncDevices = await api.syncDevices().catch(() => syncDevices);
  }

  function statusLine(v: SyncView): [string, string, "ok" | "warn" | "bad" | "busy"] {
    const st = v.status;
    switch (st.state) {
      case "syncing":
        return ["Syncing", "Sending and receiving changes.", "busy"];
      case "up_to_date":
        return ["Up to date", `Last synced at ${clock(st.at)}. Changes from your other devices arrive within seconds.`, "ok"];
      case "offline":
        return [`Offline since ${clock(st.since)}`, "Keep working. Changes stay on this device and go to the server when it is back.", "warn"];
      case "revoked":
        return ["This device was revoked", "The server no longer accepts it. Disconnect, then pair again with a new code.", "bad"];
      case "error":
        return ["Can’t sync with the server", `${st.why}. Check the server, then choose Sync now to try again.`, "bad"];
      default:
        return ["Not connected", "", "warn"];
    }
  }

  function syncSection(v: SyncView): HTMLElement[] {
    if (!v.connected) {
      const address = textField("sync-addr", "", "https://clanky.home.arpa", () => {});
      address.autocomplete = "off";
      const code = textField("sync-code", "", "XXXX-XXXX", () => {});
      code.autocomplete = "one-time-code";
      code.classList.add("code-field");
      code.addEventListener("input", () => (code.value = code.value.toUpperCase()));
      const note = el("p", { class: "form-error", role: "alert" }, syncError);
      note.hidden = !syncError;
      const go = button("Connect", () => {
        if (!address.value.trim() || !code.value.trim()) {
          syncError = "Enter both the server address and the pairing code.";
          void render();
          return;
        }
        syncBusy = true;
        syncError = "";
        void render().then(async () => {
          try {
            sync = await api.syncConnect(address.value, code.value);
            await loadSync();
          } catch (e) {
            syncError = String(e);
          }
          syncBusy = false;
          void render();
        });
      });
      go.disabled = syncBusy;
      const form = el(
        "section",
        { class: "sync-form" },
        el("h2", { class: "group" }, "Connect to a server"),
        el("label", { class: "row-title", htmlFor: "sync-addr" }, "Server address"),
        address,
        el("label", { class: "row-title", htmlFor: "sync-code" }, "Pairing code"),
        code,
        el("span", { class: "row-desc" }, "Get a code on a device that is already paired (Settings, Sync, Pair a new device) or on the server itself. A code works once and expires after 10 minutes."),
        note,
        el("div", { class: "controls" }, go, ...(syncBusy ? [el("span", { class: "row-desc" }, "Connecting…")] : [])),
      );
      return [form];
    }

    const [title, text, kind] = statusLine(v);
    const icon = kind === "busy" ? el("span", { class: "spin-dot", ariaHidden: "true" }) : statusIcon(kind);
    const name = textField("sync-name", v.device_name, "This computer", (value) => {
      if (value.trim() && value.trim() !== v.device_name) void api.syncRename(value).then(loadSync).then(render).catch((e) => ((syncError = String(e)), render()));
    });

    const devices = el(
      "div",
      { class: "rows" },
      ...syncDevices.map((d) => {
        const label = d.this_device ? `${d.name} (this device)` : d.name;
        const line = el("div", { class: "row" }, el("div", { class: "row-text" }, el("span", { class: "row-title" }, label), el("span", { class: "row-desc" }, seen(d))));
        if (!d.this_device) {
          const ask = el("button", { type: "button", class: "link-btn" }, "Revoke");
          ask.setAttribute("aria-label", `Revoke ${d.name}`);
          ask.addEventListener("click", () => {
            confirmRevoke = d.id;
            void render();
          });
          line.append(ask);
        }
        if (confirmRevoke !== d.id) return line;
        return el(
          "div",
          {},
          line,
          el(
            "div",
            { class: "confirm msg-in" },
            el("span", {}, `${d.name} stops syncing right away and has to be paired again to come back. Its own copy stays on that device.`),
            Object.assign(
              button(`Revoke ${d.name}`, async () => {
                try {
                  await api.syncRevoke(d.id);
                  revokedNote = `${d.name} was revoked.`;
                } catch (e) {
                  syncError = String(e);
                }
                confirmRevoke = null;
                await loadSync();
                void render();
              }),
              { className: "btn danger" },
            ),
            el("button", { type: "button", class: "link-btn", onclick: () => ((confirmRevoke = null), void render()) }, "Cancel"),
          ),
        );
      }),
    );

    const pair = pairCode
      ? el(
          "div",
          { class: "pair-box msg-in" },
          el(
            "div",
            { class: "pair-code" },
            el("span", { class: "row-desc" }, "Pairing code"),
            Object.assign(el("span", { class: "pair-value" }, pairCode), { ariaLabel: `Pairing code ${pairCode.split("").join(" ")}` }),
            el("span", { class: "row-desc" }, "Works once. Expires in 10 minutes."),
          ),
          el("p", {}, `On the new device, open Settings, then Sync, and enter this code with the address ${v.address}.`),
          el("button", { type: "button", class: "link-btn", onclick: () => ((pairCode = null), void render()) }, "Hide code"),
        )
      : el(
          "div",
          { class: "controls" },
          button("Pair a new device", async () => {
            try {
              pairCode = await api.syncNewCode();
            } catch (e) {
              syncError = String(e);
            }
            void render();
          }, true),
        );

    return [
      el(
        "div",
        { class: "rows" },
        row(v.server_name || "Server", v.address, button("Sync now", () => void api.syncNow(), true)),
        el("div", { class: "row", role: "status" }, el("div", { class: "row-text status-line" }, icon, el("div", {}, el("span", { class: "row-title" }, title), el("span", { class: "row-desc" }, text)))),
        row("This device's name", "How it shows up on your other devices.", name, "sync-name"),
      ),
      ...(syncError ? [el("p", { class: "form-error", role: "alert" }, syncError)] : []),
      el("h2", { class: "group" }, "Devices"),
      devices,
      ...(revokedNote ? [el("p", { class: "note-copper", role: "status" }, revokedNote)] : []),
      pair,
      el(
        "div",
        { class: "sync-foot" },
        el("p", { class: "row-desc" }, "API keys and other secrets stay on each device. They are never sent to the server, so set them up again on every device that needs them."),
        el(
          "button",
          {
            type: "button",
            class: "link-btn",
            onclick: async () => {
              await api.syncDisconnect().catch((e) => (syncError = String(e)));
              pairCode = null;
              syncDevices = [];
              await loadSync();
              void render();
            },
          },
          "Disconnect this device",
        ),
      ),
    ];
  }

  async function render() {
    nav.replaceChildren(
      ...SECTIONS.map((s) => {
        const b = el("button", { type: "button", class: "nav" }, s.label);
        if (s.id === section) b.setAttribute("aria-current", "page");
        b.addEventListener("click", () => {
          section = s.id;
          if (s.id === "usage") usageReport = null;
          if (s.id === "sync") {
            sync = null;
            syncError = "";
            revokedNote = "";
          }
          void render();
        });
        return b;
      }),
    );
    const current = SECTIONS.find((s) => s.id === section)!;
    title.textContent = current.label;
    subtitle.textContent = current.subtitle;
    const body =
      section === "general" ? general()
      : section === "look" ? look()
      : section === "chat" ? chat(profile ?? (profile = await api.profile()))
      : section === "connections" ? [...connections(conn ?? (conn = await api.connections())), ...githubGroup(gh ?? (gh = await api.github()))]
      : section === "tools" ? toolsSection({ el, row, toggle, segmented, textField, button }, tools ?? (tools = await toolsApi.view()), toolsError, (call) => void changeTools(call))
      : section === "sync" ? syncSection(sync ?? (await loadSync(), sync!))
      : section === "usage" ? usage(usageReport ?? (usageReport = await api.usageReport(usageDays)))
      : section === "modules" ? modules(await api.modules())
      : about();
    content.replaceChildren(...body);
  }

  await api.onSyncStatus((v) => {
    sync = v;
    if (section === "sync") void loadSync().then(render);
  });
  await api.onPrefs((p) => {
    prefs = p;
    void render();
  });
  await api.onAvatarView((v) => {
    void who.show(v);
    whoState.textContent = STATE_LABEL[v.status] ?? v.label;
  });
  const view = await api.avatarView();
  void who.show(view);
  whoState.textContent = STATE_LABEL[view.status] ?? view.label;
  await render();
}

boot().catch((err) => console.error("[clanky] settings failed", err));

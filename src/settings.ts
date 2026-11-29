/**
 * The settings window. Every control writes straight to the preferences in Rust, which
 * validates, saves and broadcasts them; this page redraws from what comes back.
 */
import "./fonts";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { Avatar } from "./avatar";
import { toolsSection } from "./settings-tools";
import { toolsApi, type ToolsView } from "./tools-api";
import { api, type AppInfo, type ConnectionsView, type ModuleStatus, type Preferences, type ProviderChoice, type Status } from "./bridge";

type SectionId = "general" | "look" | "chat" | "connections" | "tools" | "modules" | "about";

const SECTIONS: { id: SectionId; label: string; subtitle: string }[] = [
  { id: "general", label: "General", subtitle: "How Clanky starts and behaves on your desktop." },
  { id: "look", label: "Appearance", subtitle: "How big Clanky is and how smoothly he moves." },
  { id: "chat", label: "Chat", subtitle: "When and how Clanky talks to you." },
  { id: "connections", label: "Connections", subtitle: "Which model Clanky thinks with." },
  { id: "tools", label: "Tools", subtitle: "What Clanky may do on the web and on this computer." },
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
  return el("div", { class: "row" }, el("div", { class: "row-text" }, name, el("span", { class: "row-desc" }, desc)), control);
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

  const loginLabel = info.os === "windows" ? "Start with Windows" : info.os === "macos" ? "Open at login" : "Start when you sign in";

  function general(): HTMLElement[] {
    return [
      el(
        "div",
        { class: "rows" },
        row(loginLabel, "Clanky is there as soon as you sign in.", toggle(loginLabel, prefs.start_at_login, (on) => save({ start_at_login: on }))),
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

  function chat(): HTMLElement[] {
    return [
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

  async function render() {
    nav.replaceChildren(
      ...SECTIONS.map((s) => {
        const b = el("button", { type: "button", class: "nav" }, s.label);
        if (s.id === section) b.setAttribute("aria-current", "page");
        b.addEventListener("click", () => {
          section = s.id;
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
      : section === "chat" ? chat()
      : section === "connections" ? connections(conn ?? (conn = await api.connections()))
      : section === "tools" ? toolsSection({ el, row, toggle, segmented, textField, button }, tools ?? (tools = await toolsApi.view()), toolsError, (call) => void changeTools(call))
      : section === "modules" ? modules(await api.modules())
      : about();
    content.replaceChildren(...body);
  }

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

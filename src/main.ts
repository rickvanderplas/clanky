/**
 * The overlay: Clanky, and the bubble under him.
 *
 * Whenever Clanky says something, a speech bubble with his latest reply pops up. Hover over
 * him or the bubble and it becomes the full chat; move away and it folds back. Clicking
 * Clanky opens the chat and keeps it open until you close it.
 *
 * Right-click Clanky for his menu. The overlay window grows while a menu is open so the
 * menu fits, and the menu counts as a part of the window that takes clicks.
 *
 * Window sizing is done in Rust (`overlay_fit`); this file only decides when.
 */
import "./fonts";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { Appearance } from "./appear";
import { Avatar } from "./avatar";
import { api, type Preferences } from "./bridge";
import { Bubble } from "./chat";
import { contextMenu, setMenuHost, shortcut, type MenuEntry } from "./contextmenu";

/** Room under the bubble for its shadow. */
const SHADOW_SPACE = 48;
const NUDGE_MS = 1300;
const TYPING_MS = 800;
const CLOSE_MS = 180;
/** Hover this long before the speech bubble becomes the chat, so passing by does nothing. */
const HOVER_IN_MS = 250;
/** Grace period after the cursor leaves before the chat folds back. */
const HOVER_OUT_MS = 700;
/** The tallest the overlay window gets (see `overlay::fit`). */
const MAX_HEIGHT = 900;

const reducedMotion = () => matchMedia("(prefers-reduced-motion: reduce)").matches;
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

async function boot() {
  const stage = document.querySelector<HTMLElement>(".stage")!;
  const badge = document.querySelector<HTMLElement>(".badge")!;
  const holder = document.querySelector<HTMLElement>(".bubble-slot")!;
  const win = getCurrentWindow();

  const avatar = new Avatar();
  avatar.element.tabIndex = 0;
  avatar.element.setAttribute("role", "button");
  avatar.element.setAttribute("aria-label", "Clanky. Click to chat, drag to move, right-click or Shift+F10 for the menu.");
  stage.prepend(avatar.element);
  const appearance = new Appearance(stage, avatar.element);
  const bubble = new Bubble(
    () => void close(),
    () => void open(),
  );
  holder.append(bubble.element);

  let nudging = 0; // id of the running nudge; 0 = none
  let prefs: Preferences | undefined;
  /** You opened the chat on purpose: it stays until you close it. */
  let pinned = false;
  let hovering = false;
  let hoverTimer = 0;
  /** Newest Clanky message already shown or present at startup. */
  let lastSpoken = 0;
  /** The open right-click menu, if any, in window coordinates. */
  let menuBox: DOMRect | null = null;

  const fit = () => {
    // offsetTop/offsetHeight ignore the pop animation's transform.
    const el = bubble.element;
    let height = bubble.isOpen ? el.offsetTop + el.offsetHeight + SHADOW_SPACE : stage.offsetHeight;
    if (menuBox) height = Math.max(height, Math.ceil(menuBox.bottom) + 8);
    reportHitRegions();
    return api.overlayFit(height).catch(() => {});
  };
  new ResizeObserver(() => bubble.isOpen && void fit()).observe(bubble.element);

  // Tell Rust which parts take clicks; the rest of the window lets them through.
  // offset* metrics ignore the pop animation's transform, so the region is the final one.
  const box = (el: HTMLElement) => {
    let x = 0, y = 0;
    for (let n: HTMLElement | null = el; n; n = n.offsetParent as HTMLElement | null) {
      x += n.offsetLeft;
      y += n.offsetTop;
    }
    return { x, y, width: el.offsetWidth, height: el.offsetHeight };
  };
  function reportHitRegions() {
    const regions = [box(avatar.element)];
    if (bubble.isOpen) {
      const b = box(bubble.element);
      // Include the tail above the bubble.
      regions.push({ ...b, y: b.y - 16, height: b.height + 16 });
    }
    if (menuBox) regions.push({ x: menuBox.x, y: menuBox.y, width: menuBox.width, height: menuBox.height });
    void api.overlayHitRegions(regions).catch(() => {});
  }

  const setNudge = (on: boolean) => {
    stage.classList.toggle("hop", on);
    badge.hidden = !on;
  };

  // Close the bubble after a while without activity, if the preferences say so.
  let idleTimer = 0;
  const resetIdle = () => {
    clearTimeout(idleTimer);
    const secs = prefs?.auto_close_secs ?? 0;
    if (!bubble.isOpen || secs === 0 || hovering) return;
    idleTimer = window.setTimeout(() => {
      // Never fold away a half-typed reply or a reply in progress.
      if (bubble.isBusy || hovering) resetIdle();
      else void close();
    }, secs * 1000);
  };
  for (const ev of ["pointerdown", "keydown", "wheel"]) bubble.element.addEventListener(ev, resetIdle);

  const applyPrefs = (p: Preferences) => {
    prefs = p;
    document.documentElement.style.setProperty("--scale", String(p.size / 100));
    avatar.setMaxFps(p.fps);
    bubble.setShowSuggestions(p.suggested_replies);
    resetIdle();
    if (!bubble.isOpen) void fit();
  };

  /** Pops the bubble open (if it isn't) in the given mode. */
  async function show(mode: "speech" | "chat") {
    nudging = 0;
    setNudge(false);
    bubble.setMode(mode);
    if (!bubble.isOpen) {
      bubble.element.hidden = false;
      bubble.element.classList.remove("pop-out");
      await fit();
      bubble.element.classList.add("pop-in");
    } else {
      await fit();
    }
    void api.chatAcknowledge();
    resetIdle();
  }

  /** Opens the full chat on purpose (click, menu, keyboard) and puts the cursor in it. */
  async function open(intro = false) {
    pinned = true;
    await show("chat");
    void win.setFocus().catch(() => {});
    bubble.focus();
    if (intro) await bubble.typeIntro(reducedMotion() ? 0 : TYPING_MS);
  }

  /** Clanky said something: show it as a speech bubble, without taking focus. */
  async function speak(intro = false) {
    if (bubble.isOpen && bubble.isChat) return void api.chatAcknowledge();
    await show("speech");
    if (intro) await bubble.typeIntro(reducedMotion() ? 0 : TYPING_MS);
  }

  /** Back to the speech bubble once you leave, unless you are busy in the chat. */
  function foldBack() {
    if (!bubble.isOpen || !bubble.isChat || pinned || hovering) return;
    if (bubble.isBusy || bubble.isTyping) return;
    if (bubble.hasSpeech) void show("speech");
    else void close();
  }

  function onHover(over: boolean) {
    hovering = over;
    clearTimeout(hoverTimer);
    if (over) {
      clearTimeout(idleTimer);
      // Only the speech bubble grows into the chat; a closed bubble waits for a click.
      if (bubble.isOpen && !bubble.isChat) hoverTimer = window.setTimeout(() => void show("chat"), HOVER_IN_MS);
    } else {
      hoverTimer = window.setTimeout(foldBack, HOVER_OUT_MS);
      resetIdle();
    }
  }

  async function close() {
    pinned = false;
    if (!bubble.isOpen) return;
    clearTimeout(idleTimer);
    bubble.element.classList.replace("pop-in", "pop-out");
    await sleep(reducedMotion() ? 0 : CLOSE_MS);
    bubble.element.hidden = true;
    bubble.element.classList.remove("pop-out");
    await fit();
  }

  async function nudge() {
    if (bubble.isOpen) return void api.chatAcknowledge();
    const id = ++nudging;
    setNudge(true);
    // With auto-open the bubble pops up right away; the hop is only a short flourish.
    await sleep(prefs?.auto_open_chat !== false ? 0 : NUDGE_MS);
    // Without auto-open he keeps hopping until you click him.
    if (nudging === id && prefs?.auto_open_chat !== false) await speak(true);
  }

  // Click Clanky to open or close the chat; drag him to move the window.
  let press: { x: number; y: number } | undefined;
  avatar.element.addEventListener("pointerdown", (e) => {
    if (e.button === 0) press = { x: e.screenX, y: e.screenY };
  });
  avatar.element.addEventListener("pointermove", (e) => {
    if (press && Math.hypot(e.screenX - press.x, e.screenY - press.y) > 4) {
      press = undefined;
      void win.startDragging();
    }
  });
  avatar.element.addEventListener("pointerup", () => {
    if (!press) return;
    press = undefined;
    if (bubble.isOpen) void close();
    else void open(nudging !== 0);
  });
  // Any interaction with the overlay wakes Clanky and keeps him awake.
  for (const ev of ["pointerdown", "keydown"]) {
    document.addEventListener(ev, () => void api.activity().catch(() => {}), { capture: true });
  }

  // Menus may use the screen below the window's top; the window grows to fit them.
  setMenuHost({
    bounds: () => {
      const screenBottom = screen.availHeight + ((screen as Screen & { availTop?: number }).availTop ?? 0);
      return { width: innerWidth, height: Math.min(MAX_HEIGHT, Math.max(innerHeight, screenBottom - screenY)) };
    },
    onChange: (box) => {
      // Take focus so the keyboard works in the menu and a click elsewhere closes it.
      if (box && !menuBox) void win.setFocus().catch(() => {});
      menuBox = box;
      void fit();
    },
  });

  const place = (placement: Preferences["placement"]) => prefs && void api.setPrefs({ ...prefs, placement }).then(applyPrefs);
  const spriteMenu = (): MenuEntry[] => [
    { label: bubble.isOpen && bubble.isChat ? "Close chat" : "Talk to Clanky", key: "Enter", run: () => (bubble.isOpen && bubble.isChat ? close() : open(nudging !== 0)) },
    {
      label: "New chat",
      key: shortcut("Ctrl+N"),
      run: async () => {
        if (!bubble.isOpen || !bubble.isChat) await open();
        bubble.newChat();
      },
    },
    { label: "Chat history…", key: shortcut("Ctrl+H"), run: () => api.openHistory() },
    "-",
    { label: "Open workspace", run: () => api.openWorkspace() },
    { label: "Open terminal", run: () => api.openTerminal() },
    "-",
    { label: "Hide Clanky", run: () => api.menuAction("hide") },
    { label: "Stay on top", checked: prefs?.stay_on_top ?? true, run: () => prefs && api.setPrefs({ ...prefs, stay_on_top: !prefs.stay_on_top }).then(applyPrefs) },
    {
      label: "Move to",
      sub: [
        { label: "Bottom right", run: () => place("bottom_right") },
        { label: "Bottom left", run: () => place("bottom_left") },
      ],
    },
    "-",
    { label: "Settings…", run: () => api.openSettings() },
    { label: "Quit Clanky", run: () => api.menuAction("quit") },
  ];
  contextMenu(avatar.element, spriteMenu);
  avatar.element.addEventListener("keydown", (e) => {
    if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      if (bubble.isOpen) void close();
      else void open(nudging !== 0);
    }
  });

  await api.onAvatarView((view) => void avatar.show(view));
  await api.onChatView((view) => {
    bubble.update(view);
    // A new reply from Clanky always pops up, even if the bubble was closed meanwhile.
    // Messages he starts himself come with a nudge, which handles them.
    const last = view.messages.at(-1);
    if (last?.author === "clanky" && last.id > lastSpoken) {
      lastSpoken = last.id;
      if (!bubble.isOpen && !view.wants_to_talk) void speak();
    }
    resetIdle();
  });
  await api.onOverlayHover(onHover);
  await api.onPrefs(applyPrefs);
  // Shown, the window is already up: he springs out of a puff of steam. Hidden, the
  // window waits for him to vanish into one before it goes.
  await api.onOverlayVisibility(async ({ visible, generation }) => {
    if (visible) {
      if (appearance.isGone) await appearance.play("in", reducedMotion());
    } else if (await appearance.play("out", reducedMotion())) {
      await api.overlayHidden(generation).catch(() => {});
    }
  });
  await api.onChatNudge(() => void nudge());
  await api.onChatOpen(() => void open());

  const startPrefs = await api.prefs();
  // Starting hidden: be gone already, so the next show starts from the steam.
  if (!startPrefs.show_on_desktop) appearance.hideNow();
  applyPrefs(startPrefs);
  void avatar.show(await api.avatarView());
  void api.greet();
  const chat = await api.chatView();
  lastSpoken = chat.messages.reduce((max, m) => (m.author === "clanky" ? Math.max(max, m.id) : max), 0);
  bubble.update(chat);
  if (chat.wants_to_talk) void nudge();

  for (const m of await api.modules()) {
    if (m.state !== "running") console.warn(`[clanky] module ${m.id}: ${m.state}${m.reason ? ` (${m.reason})` : ""}`);
  }
}

boot().catch((err) => console.error("[clanky] boot failed", err));

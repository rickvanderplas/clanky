/**
 * The overlay: Clanky, and the bubble under him.
 *
 * Whenever Clanky says something, a speech bubble with his latest reply pops up. Hover over
 * him or the bubble and it becomes the full chat; move away and it folds back. Clicking
 * Clanky opens the chat and keeps it open until you close it.
 *
 * Window sizing is done in Rust (`overlay_fit`); this file only decides when.
 */
import "./fonts";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { Avatar } from "./avatar";
import { api, type Preferences } from "./bridge";
import { Bubble } from "./chat";

/** Room under the bubble for its shadow. */
const SHADOW_SPACE = 48;
const NUDGE_MS = 1300;
const TYPING_MS = 800;
const CLOSE_MS = 180;
/** Hover this long before the speech bubble becomes the chat, so passing by does nothing. */
const HOVER_IN_MS = 250;
/** Grace period after the cursor leaves before the chat folds back. */
const HOVER_OUT_MS = 700;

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
  avatar.element.setAttribute("aria-label", "Clanky. Click to chat, drag to move, right-click for the menu.");
  stage.prepend(avatar.element);
  const bubble = new Bubble(() => void close());
  holder.append(bubble.element);

  let nudging = 0; // id of the running nudge; 0 = none
  let prefs: Preferences | undefined;
  /** You opened the chat on purpose: it stays until you close it. */
  let pinned = false;
  let hovering = false;
  let hoverTimer = 0;
  /** Newest Clanky message already shown or present at startup. */
  let lastSpoken = 0;

  const fit = () => {
    // offsetTop/offsetHeight ignore the pop animation's transform.
    const el = bubble.element;
    const height = bubble.isOpen ? el.offsetTop + el.offsetHeight + SHADOW_SPACE : stage.offsetHeight;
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

  avatar.element.addEventListener("contextmenu", (e) => {
    e.preventDefault();
    void api.overlayMenu();
  });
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
  await api.onChatNudge(() => void nudge());
  await api.onChatOpen(() => void open());

  applyPrefs(await api.prefs());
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

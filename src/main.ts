/**
 * The overlay: Clanky, and the chat bubble that pops open under him.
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
  avatar.element.setAttribute("aria-label", "Clanky. Click to chat, drag to move, right-click for settings.");
  stage.prepend(avatar.element);
  const bubble = new Bubble(() => void close());
  holder.append(bubble.element);

  let nudging = 0; // id of the running nudge; 0 = none
  let prefs: Preferences | undefined;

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
    if (!bubble.isOpen || secs === 0) return;
    idleTimer = window.setTimeout(() => {
      // Never fold away a half-typed reply or a reply in progress.
      if (bubble.isBusy) resetIdle();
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

  async function open(intro = false) {
    nudging = 0;
    setNudge(false);
    if (!bubble.isOpen) {
      bubble.element.hidden = false;
      bubble.element.classList.remove("pop-out");
      await fit();
      bubble.element.classList.add("pop-in");
      void win.setFocus().catch(() => {});
    }
    bubble.focus();
    void api.chatAcknowledge();
    resetIdle();
    if (intro) await bubble.typeIntro(reducedMotion() ? 0 : TYPING_MS);
  }

  async function close() {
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
    await sleep(NUDGE_MS);
    // Without auto-open he keeps hopping until you click him.
    if (nudging === id && prefs?.auto_open_chat !== false) await open(true);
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
    void api.openSettings();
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
    resetIdle();
  });
  await api.onPrefs(applyPrefs);
  await api.onChatNudge(() => void nudge());
  await api.onChatOpen(() => void open());

  applyPrefs(await api.prefs());
  void avatar.show(await api.avatarView());
  void api.greet();
  const chat = await api.chatView();
  bubble.update(chat);
  if (chat.wants_to_talk) void nudge();

  for (const m of await api.modules()) {
    if (m.state !== "running") console.warn(`[clanky] module ${m.id}: ${m.state}${m.reason ? ` (${m.reason})` : ""}`);
  }
}

boot().catch((err) => console.error("[clanky] boot failed", err));

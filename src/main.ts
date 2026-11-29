/**
 * The overlay: Clanky, and the chat bubble that pops open under him.
 * Window sizing is done in Rust (`overlay_fit`); this file only decides when.
 */
import "@fontsource/schibsted-grotesk/400.css";
import "@fontsource/schibsted-grotesk/400-italic.css";
import "@fontsource/schibsted-grotesk/500.css";
import "@fontsource/schibsted-grotesk/600.css";
import "@fontsource/young-serif/400.css";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { Avatar } from "./avatar";
import { api } from "./bridge";
import { Bubble } from "./chat";

/** Window size with only Clanky in it. Must match `overlay::COLLAPSED` in Rust. */
const COLLAPSED = { width: 168, height: 152 };
/** Room around the bubble for its shadow. */
const EXPANDED_WIDTH = 420;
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
  avatar.element.setAttribute("aria-label", "Clanky. Click to chat, drag to move.");
  stage.prepend(avatar.element);
  const bubble = new Bubble(() => void close());
  holder.append(bubble.element);

  let nudging = 0; // id of the running nudge; 0 = none

  const fit = () => {
    // offsetTop/offsetHeight ignore the pop animation's transform.
    const el = bubble.element;
    const height = bubble.isOpen ? el.offsetTop + el.offsetHeight + SHADOW_SPACE : COLLAPSED.height;
    return api.overlayFit(bubble.isOpen ? EXPANDED_WIDTH : COLLAPSED.width, height).catch(() => {});
  };
  new ResizeObserver(() => bubble.isOpen && void fit()).observe(bubble.element);

  const setNudge = (on: boolean) => {
    stage.classList.toggle("hop", on);
    badge.hidden = !on;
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
    if (intro) await bubble.typeIntro(reducedMotion() ? 0 : TYPING_MS);
  }

  async function close() {
    if (!bubble.isOpen) return;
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
    if (nudging === id) await open(true);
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
  avatar.element.addEventListener("keydown", (e) => {
    if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      if (bubble.isOpen) void close();
      else void open(nudging !== 0);
    }
  });

  await api.onAvatarView((view) => void avatar.show(view));
  await api.onChatView((view) => bubble.update(view));
  await api.onChatNudge(() => void nudge());
  await api.onChatOpen(() => void open());

  void avatar.show(await api.avatarView());
  const chat = await api.chatView();
  bubble.update(chat);
  if (chat.wants_to_talk) void nudge();

  for (const m of await api.modules()) {
    if (m.state !== "running") console.warn(`[clanky] module ${m.id}: ${m.state}${m.reason ? ` (${m.reason})` : ""}`);
  }
}

boot().catch((err) => console.error("[clanky] boot failed", err));

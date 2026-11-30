/**
 * Clanky's own right-click menus, used in every window instead of the webview's menu.
 *
 * Attach a menu to an element with `contextMenu(el, () => items)`. Right-clicking it, or
 * pressing Shift+F10 or the Menu key while it (or something inside it) has focus, opens the
 * nearest attached menu. Text fields always get Undo, Cut, Copy, Paste and Select all, with
 * any attached items below a separator. Elsewhere, selected text gets Copy.
 *
 * Look and behaviour follow the design board "Context menus on every surface": glass,
 * copper rim, 32px items, one submenu level, checkmarks only for toggles, no icons,
 * danger last. Mouse and keyboard share one highlight.
 */
import { api } from "./bridge";

export type MenuEntry =
  | "-"
  | { head: string }
  | {
      label: string;
      /** Shortcut shown on the right, for reference only. */
      key?: string;
      run?: () => unknown;
      disabled?: boolean;
      danger?: boolean;
      /** A toggle: shows a checkmark when true. */
      checked?: boolean;
      sub?: MenuEntry[];
    };

type Item = Exclude<MenuEntry, "-" | { head: string }>;

export interface MenuHost {
  /** Room the menu may use, in page px. Defaults to the viewport. */
  bounds?: () => { width: number; height: number };
  /** Called with the menu's box once it is placed, and with null when it closes. */
  onChange?: (box: DOMRect | null) => void;
}

const SUB_DELAY_MS = 150;
const isMac = /Mac/i.test(navigator.platform);
const mod = isMac ? "Cmd" : "Ctrl";

/** "Ctrl+C" on Windows and Linux, "Cmd+C" on macOS. */
export const shortcut = (keys: string) => keys.replace(/^Ctrl\b/, mod);

const menus = new WeakMap<Element, (target: Element) => MenuEntry[]>();
let host: MenuHost = {};

/** Attaches a menu to `el`. `items` gets the element that was right-clicked inside it. */
export function contextMenu(el: Element, items: (target: Element) => MenuEntry[]): void {
  menus.set(el, items);
}

export function setMenuHost(h: MenuHost): void {
  host = h;
}

// --- text fields ---

type Field = HTMLInputElement | HTMLTextAreaElement;
const TEXT_INPUTS = /^(text|search|url|email|tel|password|number|)$/;

function asField(el: Element | null): Field | null {
  if (el instanceof HTMLTextAreaElement) return el;
  if (el instanceof HTMLInputElement && TEXT_INPUTS.test(el.type)) return el;
  return null;
}

async function writeClipboard(text: string): Promise<void> {
  await api.clipboardWrite(text).catch(() => navigator.clipboard?.writeText(text));
}

async function readClipboard(): Promise<string> {
  return api.clipboardRead().catch(() => navigator.clipboard?.readText() ?? "");
}

/** Copies text to the clipboard. */
export const copyText = (text: string) => void writeClipboard(text);

/** The selected text inside `el`, or "" when nothing there is selected. */
export function selectionIn(el: Element): string {
  const sel = window.getSelection();
  if (!sel || sel.isCollapsed || !el.contains(sel.anchorNode)) return "";
  return sel.toString().trim() ? sel.toString() : "";
}

function fieldItems(field: Field): MenuEntry[] {
  const start = field.selectionStart ?? 0;
  const end = field.selectionEnd ?? 0;
  const selected = field.value.slice(start, end);
  const locked = field.readOnly || field.disabled;
  const secret = field instanceof HTMLInputElement && field.type === "password";
  const edit = (command: string, value?: string) => {
    field.focus();
    field.setSelectionRange(start, end);
    // execCommand keeps the field's own undo history; fall back to setRangeText.
    if (!document.execCommand(command, false, value) && command === "insertText") {
      field.setRangeText(value ?? "", start, end, "end");
      field.dispatchEvent(new Event("input", { bubbles: true }));
    }
  };
  return [
    { label: "Undo", key: shortcut("Ctrl+Z"), disabled: locked, run: () => (field.focus(), document.execCommand("undo")) },
    { label: "Redo", key: shortcut("Ctrl+Shift+Z"), disabled: locked, run: () => (field.focus(), document.execCommand("redo")) },
    "-",
    {
      label: "Cut",
      key: shortcut("Ctrl+X"),
      disabled: locked || secret || !selected,
      run: async () => {
        await writeClipboard(selected);
        edit("delete");
      },
    },
    { label: "Copy", key: shortcut("Ctrl+C"), disabled: secret || !selected, run: () => writeClipboard(selected) },
    {
      label: "Paste",
      key: shortcut("Ctrl+V"),
      disabled: locked,
      run: async () => {
        const text = await readClipboard();
        if (text) edit("insertText", field instanceof HTMLInputElement ? text.replace(/\r?\n/g, " ") : text);
      },
    },
    { label: "Select all", key: shortcut("Ctrl+A"), run: () => (field.focus(), field.select()) },
  ];
}

// --- the menu itself ---

interface Open {
  root: HTMLElement;
  sub: HTMLElement | null;
  /** Element to give focus back to. */
  returnTo: HTMLElement | null;
}

let current: Open | null = null;
let subTimer = 0;
/** When a menu was last opened from the keyboard; the webview may follow with its own
 *  contextmenu event, which is skipped. Any pointer press ends this. */
let keyboardOpenedAt = -Infinity;

const clamp = (v: number, lo: number, hi: number) => Math.max(lo, Math.min(v, hi));

function viewport() {
  return host.bounds?.() ?? { width: innerWidth, height: innerHeight };
}

function buttons(menu: HTMLElement): HTMLButtonElement[] {
  return Array.from(menu.querySelectorAll<HTMLButtonElement>(":scope > .cm-item:not(.dis)"));
}

function highlight(menu: HTMLElement, b: HTMLButtonElement | undefined, focus = true) {
  for (const x of menu.querySelectorAll(":scope > .cm-item.act")) x.classList.remove("act");
  if (!b) return;
  b.classList.add("act");
  if (focus) b.focus({ preventScroll: true });
}

function build(entries: MenuEntry[], label: string, level: 0 | 1): HTMLElement {
  const menu = document.createElement("div");
  menu.className = "cm";
  menu.setAttribute("role", "menu");
  menu.setAttribute("aria-label", label);
  const checks = entries.some((e) => typeof e === "object" && "checked" in e && e.checked !== undefined);
  for (const entry of entries) {
    if (entry === "-") {
      const sep = document.createElement("div");
      sep.className = "cm-sep";
      sep.setAttribute("role", "separator");
      menu.append(sep);
      continue;
    }
    if ("head" in entry) {
      const head = document.createElement("div");
      head.className = "cm-head";
      head.setAttribute("role", "presentation");
      head.textContent = entry.head;
      menu.append(head);
      continue;
    }
    const b = document.createElement("button");
    b.type = "button";
    b.tabIndex = -1;
    b.className = "cm-item" + (entry.danger ? " danger" : "") + (entry.disabled ? " dis" : "");
    b.setAttribute("role", entry.checked !== undefined ? "menuitemcheckbox" : "menuitem");
    if (entry.checked !== undefined) b.setAttribute("aria-checked", String(entry.checked));
    if (entry.disabled) b.setAttribute("aria-disabled", "true");
    if (checks) {
      const mark = document.createElement("span");
      mark.className = "cm-check";
      mark.setAttribute("aria-hidden", "true");
      mark.textContent = entry.checked ? "✓" : "";
      b.append(mark);
    }
    const text = document.createElement("span");
    text.className = "cm-label";
    text.textContent = entry.label;
    b.append(text);
    if (entry.key) {
      const k = document.createElement("span");
      k.className = "k";
      k.textContent = entry.key;
      b.append(k);
    }
    if (entry.sub && level === 0) {
      b.setAttribute("aria-haspopup", "menu");
      b.setAttribute("aria-expanded", "false");
      b.insertAdjacentHTML(
        "beforeend",
        '<svg class="cm-more" aria-hidden="true" width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.4"><path d="M4.5 2.5L8 6l-3.5 3.5"/></svg>',
      );
    }
    b.addEventListener("pointerenter", () => {
      clearTimeout(subTimer);
      highlight(menu, entry.disabled ? undefined : b);
      if (level === 0) {
        if (entry.sub && !entry.disabled) subTimer = window.setTimeout(() => openSub(b, entry, false), SUB_DELAY_MS);
        else subTimer = window.setTimeout(closeSub, SUB_DELAY_MS);
      }
    });
    b.addEventListener("click", (e) => {
      e.stopPropagation();
      if (entry.disabled) return;
      if (entry.sub && level === 0) return void openSub(b, entry, true);
      activate(entry);
    });
    menu.append(b);
  }
  menu.addEventListener("contextmenu", (e) => e.preventDefault());
  menu.addEventListener("keydown", (e) => onKey(e, menu, entries, level));
  return menu;
}

function activate(item: Item) {
  // Focus goes back where it was; an action that moves it (to a field, say) still can.
  close(true);
  try {
    void Promise.resolve(item.run?.()).catch((err) => console.error("[clanky] menu action failed", err));
  } catch (err) {
    console.error("[clanky] menu action failed", err);
  }
}

/** Places a menu at (x, y), flipping at the edges. Returns the origin for the animation. */
function place(menu: HTMLElement, x: number, y: number, flipFrom?: number) {
  const { width, height } = viewport();
  const w = menu.offsetWidth;
  const h = menu.offsetHeight;
  let ox = "0", oy = "0";
  if (x + w > width - 8) {
    x = flipFrom !== undefined ? flipFrom - w : x - w;
    ox = "100%";
  }
  if (y + h > height - 8) {
    y = flipFrom !== undefined ? height - 8 - h : y - h;
    oy = "100%";
  }
  menu.style.left = `${clamp(x, 8, Math.max(8, width - w - 8))}px`;
  menu.style.top = `${clamp(y, 8, Math.max(8, height - h - 8))}px`;
  menu.style.setProperty("--ox", ox);
  menu.style.setProperty("--oy", oy);
}

function openSub(parent: HTMLButtonElement, item: Item, focusFirst: boolean) {
  if (!current || !item.sub) return;
  if (current.sub?.dataset.for === item.label) {
    if (focusFirst) highlight(current.sub, buttons(current.sub)[0]);
    return;
  }
  closeSub();
  const sub = build(item.sub, item.label, 1);
  sub.dataset.for = item.label;
  sub.classList.add("cm-sub");
  document.body.append(sub);
  const r = parent.getBoundingClientRect();
  place(sub, r.right - 2, r.top - 6, r.left + 2);
  parent.setAttribute("aria-expanded", "true");
  parent.classList.add("open");
  current.sub = sub;
  report();
  if (focusFirst) highlight(sub, buttons(sub)[0]);
}

function closeSub() {
  if (!current?.sub) return;
  current.sub.remove();
  current.sub = null;
  for (const b of current.root.querySelectorAll(".cm-item.open")) {
    b.classList.remove("open");
    b.setAttribute("aria-expanded", "false");
  }
  report();
}

function report() {
  if (!current || !host.onChange) return;
  const a = current.root.getBoundingClientRect();
  const b = current.sub?.getBoundingClientRect();
  host.onChange(b ? new DOMRect(Math.min(a.left, b.left), Math.min(a.top, b.top), Math.max(a.right, b.right) - Math.min(a.left, b.left), Math.max(a.bottom, b.bottom) - Math.min(a.top, b.top)) : a);
}

function onKey(e: KeyboardEvent, menu: HTMLElement, entries: MenuEntry[], level: 0 | 1) {
  const list = buttons(menu);
  const active = menu.querySelector<HTMLButtonElement>(":scope > .cm-item.act:not(.dis)");
  const i = active ? list.indexOf(active) : -1;
  const items = Array.from(menu.querySelectorAll<HTMLButtonElement>(":scope > .cm-item"));
  const entryOf = (b: HTMLButtonElement) => entries.filter((x): x is Item => typeof x === "object" && "label" in x)[items.indexOf(b)];
  const k = e.key;
  e.stopPropagation();
  if (k === "Escape" || (k === "ArrowLeft" && level === 1)) {
    e.preventDefault();
    if (level === 1) {
      const parent = current?.root.querySelector<HTMLButtonElement>(".cm-item.open");
      closeSub();
      if (parent && current) highlight(current.root, parent);
    } else close(true);
  } else if (k === "ArrowDown" || k === "ArrowUp") {
    e.preventDefault();
    const next = i < 0 ? (k === "ArrowDown" ? 0 : list.length - 1) : (i + (k === "ArrowDown" ? 1 : -1) + list.length) % list.length;
    if (list.length) highlight(menu, list[next]);
  } else if (k === "Home" || k === "End") {
    e.preventDefault();
    highlight(menu, k === "Home" ? list[0] : list.at(-1));
  } else if (k === "Tab") {
    e.preventDefault();
    close(true);
  } else if ((k === "ArrowRight" || k === "Enter" || k === " ") && active) {
    e.preventDefault();
    const item = entryOf(active);
    if (item?.sub && level === 0) openSub(active, item, true);
    else if (k !== "ArrowRight" && item) activate(item);
  } else if (k.length === 1 && /\S/.test(k)) {
    const starts = (b: HTMLButtonElement) => b.querySelector(".cm-label")?.textContent?.toLowerCase().startsWith(k.toLowerCase());
    const hit = list.slice(i + 1).find(starts) ?? list.find(starts);
    if (hit) highlight(menu, hit);
  }
}

/** Opens a menu at a point in the page. With `keyboard`, the first item is highlighted. */
export function openMenu(entries: MenuEntry[], x: number, y: number, opts: { keyboard?: boolean; returnTo?: HTMLElement | null; label?: string } = {}): void {
  close();
  if (!entries.some((e) => typeof e === "object" && "label" in e)) return;
  // Drop leading, trailing and doubled separators left by optional items.
  const clean = entries.filter((e, i, all) => e !== "-" || (i > 0 && i < all.length - 1 && all[i - 1] !== "-"));
  const root = build(clean, opts.label ?? "Actions", 0);
  document.body.append(root);
  place(root, x, y);
  current = { root, sub: null, returnTo: opts.returnTo ?? (document.activeElement as HTMLElement | null) };
  report();
  root.tabIndex = -1;
  if (opts.keyboard) highlight(root, buttons(root)[0]);
  else root.focus({ preventScroll: true });
}

export function close(restoreFocus = false): void {
  clearTimeout(subTimer);
  if (!current) return;
  const { root, sub, returnTo } = current;
  current = null;
  root.remove();
  sub?.remove();
  host.onChange?.(null);
  if (restoreFocus && returnTo?.isConnected) returnTo.focus({ preventScroll: true });
}

export const isMenuOpen = () => current !== null;

/** The menu for an element: its attached items, plus text-field or selection items. */
function entriesFor(target: Element): MenuEntry[] {
  let attached: MenuEntry[] = [];
  for (let n: Element | null = target; n; n = n.parentElement) {
    const items = menus.get(n);
    if (items) {
      attached = items(target);
      break;
    }
  }
  const field = asField(target.closest("input, textarea"));
  if (field) return attached.length ? [...fieldItems(field), "-", ...attached] : fieldItems(field);
  const selected = window.getSelection()?.toString() ?? "";
  if (selected.trim() && !attached.some((e) => typeof e === "object" && "label" in e && e.label.startsWith("Copy"))) {
    return [{ label: "Copy", key: shortcut("Ctrl+C"), run: () => writeClipboard(selected) }, ...(attached.length ? ["-" as const, ...attached] : [])];
  }
  return attached;
}

function install() {
  document.addEventListener("contextmenu", (e) => {
    // Never the webview's own menu.
    e.preventDefault();
    const target = e.target instanceof Element ? e.target : null;
    if (!target || target.closest(".cm")) return;
    // Shift+F10 and the Menu key also fire this event in some webviews; the keydown
    // handler already opened the menu.
    if (performance.now() - keyboardOpenedAt < 500) return;
    const entries = entriesFor(target);
    if (entries.length) openMenu(entries, e.clientX, e.clientY, { returnTo: target.closest<HTMLElement>("[tabindex], button, input, textarea, a") });
    else close();
  });
  document.addEventListener("keydown", (e) => {
    if (current) {
      // Keys typed while the menu is open but focus slipped away still drive it.
      if (!current.root.contains(document.activeElement) && !current.sub?.contains(document.activeElement)) {
        const menu = current.sub ?? current.root;
        menu.dispatchEvent(new KeyboardEvent("keydown", { key: e.key, bubbles: false }));
        e.preventDefault();
      }
      return;
    }
    if (!((e.key === "F10" && e.shiftKey) || e.key === "ContextMenu")) return;
    const target = (document.activeElement as HTMLElement | null) ?? document.body;
    const entries = entriesFor(target);
    if (!entries.length) return;
    e.preventDefault();
    keyboardOpenedAt = performance.now();
    const r = target.getBoundingClientRect();
    openMenu(entries, r.left + Math.min(16, r.width / 2), r.top + Math.min(r.height, 32), { keyboard: true, returnTo: target });
  });
  document.addEventListener(
    "pointerdown",
    (e) => {
      keyboardOpenedAt = -Infinity;
      if (current && !(e.target instanceof Element && e.target.closest(".cm"))) close();
    },
    { capture: true },
  );
  // Not on resize: the overlay window grows to fit an open menu.
  addEventListener("blur", () => close());
  document.addEventListener("scroll", () => close(), { capture: true, passive: true });
}

install();

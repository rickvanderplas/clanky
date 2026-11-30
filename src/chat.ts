/**
 * The chat bubble under Clanky. It draws the `ChatView` it gets from Rust and passes what
 * you type back; the conversation itself lives in `clanky-core`.
 *
 * Two modes: a speech bubble with only Clanky's latest reply, shown whenever he says
 * something, and the full chat (history, suggestions, input) while you hover or after you
 * click him.
 *
 * New chat (the round arrow, or Ctrl+N) empties the bubble and starts over; the old
 * conversation stays in the chat history window (Ctrl+H).
 */
import { api, type ChatView } from "./bridge";
import { contextMenu, copyText, selectionIn, shortcut, type MenuEntry } from "./contextmenu";
import { renderMarkdown } from "./markdown";

const SCREW_A = `<svg aria-hidden="true" class="screw screw-top" width="9" height="9" viewBox="0 0 10 10"><circle cx="5" cy="5" r="4.5"/><path d="M2.4 7.6 L7.6 2.4"/></svg>`;
const SCREW_B = `<svg aria-hidden="true" class="screw screw-bottom" width="9" height="9" viewBox="0 0 10 10"><circle cx="5" cy="5" r="4.5"/><path d="M2.4 2.4 L7.6 7.6"/></svg>`;
const NEW_ICON = `<svg aria-hidden="true" width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M4 12a8 8 0 1 0 2.4-5.7"/><path d="M4 4v4.5h4.5"/></svg>`;
const CLOSE_ICON = `<svg aria-hidden="true" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round"><path d="M5 5l14 14M19 5L5 19"/></svg>`;

export class Bubble {
  readonly element = document.createElement("div");
  private status: HTMLElement;
  private log: HTMLElement;
  private list: HTMLElement;
  private thinking: HTMLElement;
  private chips: HTMLElement;
  private input: HTMLInputElement;
  private send: HTMLButtonElement;
  private seen = new Set<number>();
  private view: ChatView = {
    messages: [],
    suggestions: [],
    thinking: false,
    answering: false,
    wants_to_talk: false,
  };
  /** While Clanky "types" his opening line, his newest message stays hidden. */
  private holdBack = false;
  private showSuggestions = true;
  private mode: "speech" | "chat" = "chat";
  /** Just started a new chat: say where the old one went until something is said. */
  private fresh = false;
  private freshNote: HTMLElement;

  /** `onReply` opens the full chat with the cursor in the input. */
  constructor(
    private onClose: () => void,
    private onReply: () => void,
  ) {
    this.element.className = "bubble";
    this.element.hidden = true;
    this.element.innerHTML = `
      <div class="tail-fill glass"></div>
      <svg aria-hidden="true" class="tail-line" width="28" height="17" viewBox="0 0 28 17"><path d="M0 17 C 8 15, 12 9, 14 0 C 16 9, 20 15, 28 17"/></svg>
      <section class="panel glass rim" aria-label="Chat with Clanky">
        <div class="sheen" aria-hidden="true"></div>
        ${SCREW_A}${SCREW_B}
        <header>
          <span class="name">Clanky</span>
          <span class="state" aria-live="polite"></span>
          <button type="button" class="close new-chat" aria-label="New chat" title="New chat">${NEW_ICON}</button>
          <button type="button" class="close" aria-label="Close chat">${CLOSE_ICON}</button>
        </header>
        <div class="log"><div class="messages" role="log" aria-live="polite"></div><div class="fresh msg-in" hidden><p>Clean slate. What's next?</p><p class="fresh-note">The last chat is in <button type="button" class="link">Chat history</button>.</p></div><p class="thinking" hidden>Clanky is thinking</p></div>
        <div class="chips"></div>
        <form class="well">
          <label class="sr-only" for="reply">Reply to Clanky</label>
          <input id="reply" autocomplete="off" placeholder="Reply to Clanky" maxlength="4000" />
          <button type="submit" class="send">Send</button>
        </form>
      </section>`;
    const $ = <T extends HTMLElement>(sel: string) => this.element.querySelector<T>(sel)!;
    this.status = $(".state");
    this.log = $(".log");
    this.list = $(".messages");
    this.thinking = $(".thinking");
    this.chips = $(".chips");
    this.input = $<HTMLInputElement>("input");
    this.send = $<HTMLButtonElement>(".send");
    this.freshNote = $(".fresh");

    $(".close:not(.new-chat)").addEventListener("click", () => this.onClose());
    $(".new-chat").addEventListener("click", () => this.newChat());
    $(".fresh .link").addEventListener("click", () => void api.openHistory());
    $<HTMLFormElement>("form").addEventListener("submit", (e) => {
      e.preventDefault();
      void this.submit(this.input.value);
    });
    this.element.addEventListener("keydown", (e) => {
      if (!(e.ctrlKey || e.metaKey) || e.altKey || e.shiftKey) return;
      const key = e.key.toLowerCase();
      if (key === "n") {
        e.preventDefault();
        this.newChat();
      } else if (key === "h") {
        e.preventDefault();
        void api.openHistory();
      }
    });
    this.input.addEventListener("keydown", (e) => {
      if (e.key === "Escape") this.onClose();
      // Up in an empty input brings back what you said last, to edit and send again.
      if (e.key === "ArrowUp" && !this.input.value) {
        const mine = this.view.messages.filter((m) => m.author === "you").at(-1);
        if (mine) {
          e.preventDefault();
          this.editAgain(mine.text);
        }
      }
    });
    contextMenu($(".panel"), () => this.panelMenu());
  }

  get isOpen(): boolean {
    return !this.element.hidden;
  }

  get isChat(): boolean {
    return this.mode === "chat";
  }

  /** True while the input has focus. */
  get isTyping(): boolean {
    return document.activeElement === this.input;
  }

  /** Something to show as a speech bubble: Clanky's answer to your last message, or
   *  that he is still working on it. */
  get hasSpeech(): boolean {
    return this.speech().length > 0 || this.view.thinking || this.view.answering;
  }

  setMode(mode: "speech" | "chat"): void {
    if (mode === this.mode) return;
    this.mode = mode;
    this.element.classList.toggle("speech", mode === "speech");
    if (mode === "speech" && this.isTyping) this.input.blur();
    this.render();
  }

  /** Clanky's latest message, if nothing you said came after it. */
  private speech() {
    const last = this.view.messages.at(-1);
    return last?.author === "clanky" ? [last] : [];
  }

  /** True while you are typing or Clanky is answering: not a good moment to close. */
  get isBusy(): boolean {
    return this.view.answering || this.input.value.trim() !== "";
  }

  setShowSuggestions(show: boolean): void {
    this.showSuggestions = show;
    this.render();
  }

  focus(): void {
    this.input.focus({ preventScroll: true });
  }

  /** Shows "Clanky is thinking" for `ms` before revealing his newest message. */
  async typeIntro(ms: number): Promise<void> {
    this.holdBack = true;
    this.render();
    await new Promise((r) => setTimeout(r, ms));
    this.holdBack = false;
    this.render();
  }

  update(view: ChatView): void {
    this.view = view;
    if (view.messages.length > 0) this.fresh = false;
    this.render();
  }

  /** Empties the bubble and starts a new conversation; the old one stays in the history. */
  newChat(): void {
    this.input.value = "";
    void api.chatNew().then(() => {
      this.fresh = true;
      this.render();
      if (this.mode === "chat") this.focus();
    });
  }

  private editAgain(text: string): void {
    this.onReply();
    this.input.value = text;
    this.input.focus();
    this.input.setSelectionRange(text.length, text.length);
  }

  /** Copies the selected part of a message, or all of it. */
  private copy(el: HTMLElement, text: string): void {
    copyText(selectionIn(el) || text);
  }

  private panelMenu(): MenuEntry[] {
    if (this.mode === "chat") {
      return [
        { label: "New chat", key: shortcut("Ctrl+N"), run: () => this.newChat() },
        { label: "Chat history…", key: shortcut("Ctrl+H"), run: () => api.openHistory() },
        "-",
        { label: "Close chat", key: "Esc", run: () => this.onClose() },
      ];
    }
    const last = this.speech()[0];
    return [
      { label: "Reply", run: () => this.onReply() },
      ...(last ? [{ label: "Copy text", run: () => copyText(last.text) }] : []),
      "-",
      { label: "Dismiss", run: () => this.onClose() },
    ];
  }

  private messageMenu(el: HTMLElement, m: ChatView["messages"][number]): MenuEntry[] {
    if (m.author === "you") {
      return [
        { label: "Edit and resend", key: "Up", disabled: this.view.answering, run: () => this.editAgain(m.text) },
        { label: "Copy", key: shortcut("Ctrl+C"), run: () => this.copy(el, m.text) },
      ];
    }
    if (this.mode === "speech") {
      return [{ label: "Reply", run: () => this.onReply() }, { label: "Copy text", run: () => this.copy(el, m.text) }, "-", { label: "Dismiss", run: () => this.onClose() }];
    }
    return [
      { label: "Reply", key: "Enter", run: () => this.onReply() },
      { label: "Copy", key: shortcut("Ctrl+C"), run: () => this.copy(el, m.text) },
      "-",
      { label: "New chat", key: shortcut("Ctrl+N"), run: () => this.newChat() },
      { label: "Close chat", key: "Esc", run: () => this.onClose() },
    ];
  }

  private async submit(text: string): Promise<void> {
    if (!text.trim() || this.view.answering) return;
    if (await api.chatSend(text)) this.input.value = "";
  }

  private render(): void {
    const v = this.view;
    let messages = this.mode === "speech" ? this.speech() : v.messages;
    if (this.holdBack && messages.at(-1)?.author === "clanky") messages = messages.slice(0, -1);
    const thinking = v.thinking || this.holdBack;

    this.status.textContent = thinking
      ? "is thinking"
      : v.answering
        ? "is typing"
      : v.wants_to_talk
        ? "has something to say"
        : "is listening";

    const nodes = messages.map((m) => {
      let el: HTMLElement;
      if (m.author === "you") {
        el = document.createElement("div");
        el.className = "msg you";
        el.textContent = m.text;
      } else {
        el = renderMarkdown(m.text);
        el.classList.add("msg", "clanky");
      }
      if (!this.seen.has(m.id)) el.classList.add("msg-in");
      contextMenu(el, () => this.messageMenu(el, m));
      return el;
    });
    this.list.replaceChildren(...nodes);
    this.freshNote.hidden = !(this.fresh && this.mode === "chat" && messages.length === 0 && !thinking);
    messages.forEach((m) => this.seen.add(m.id));
    this.thinking.hidden = !thinking;

    const chips = thinking || v.answering || !this.showSuggestions || this.mode === "speech" ? [] : v.suggestions;
    this.chips.hidden = chips.length === 0;
    this.chips.replaceChildren(
      ...chips.map((label) => {
        const b = document.createElement("button");
        b.type = "button";
        b.className = "chip msg-in";
        b.textContent = label;
        b.addEventListener("click", () => void this.submit(label));
        return b;
      }),
    );
    this.send.disabled = v.answering;
    this.log.scrollTop = this.log.scrollHeight;
  }
}

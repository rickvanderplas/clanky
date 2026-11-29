/**
 * A small, safe Markdown renderer for Clanky's replies and Markdown artifacts.
 *
 * It builds DOM nodes directly and only ever sets text, never HTML, so whatever a model
 * writes (raw HTML, scripts, odd links) shows up as text. Links open in the system
 * browser through Rust, and only for http, https and mailto.
 *
 * Supported: headings, paragraphs, bold, italic, strikethrough, inline code, fenced code
 * blocks, bulleted and numbered lists (nested), task list boxes, quotes, rules, links and
 * simple tables.
 */
import { api } from "./bridge";

export interface MarkdownOptions {
  /** Treat a single newline as a line break, like a chat message. Default true. */
  breaks?: boolean;
}

const SAFE_LINK = /^(https?:\/\/|mailto:)/i;

function h<K extends keyof HTMLElementTagNameMap>(tag: K, cls?: string, ...children: (Node | string)[]): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  if (cls) node.className = cls;
  node.append(...children);
  return node;
}

function link(text: Node[], href: string): Node[] {
  if (!SAFE_LINK.test(href)) return text;
  const a = h("a", undefined, ...text);
  a.href = href;
  a.title = href;
  a.rel = "noopener noreferrer";
  a.addEventListener("click", (e) => {
    e.preventDefault();
    void api.openLink(href);
  });
  return [a];
}

// Order matters: code first, so nothing inside backticks is formatted.
const INLINE =
  /(\\[\\`*_{}[\]()#+\-.!~|>])|(`+)([\s\S]*?[^`])\2(?!`)|\[([^\]\n]+)\]\(((?:[^()\s]|\([^()\s]*\))+)(?:\s+"[^"]*")?\)|<((?:https?:\/\/|mailto:)[^>\s]+)>|((?:https?:\/\/)[^\s<]*[^\s<.,:;"')\]!?])|(\*\*|__)(?=\S)([\s\S]*?\S)\8|(\*|_)(?=\S)([\s\S]*?\S)\10(?![*_\w])|~~(?=\S)([\s\S]*?\S)~~/g;

function inline(text: string): Node[] {
  const out: Node[] = [];
  let last = 0;
  for (const m of text.matchAll(INLINE)) {
    const start = m.index ?? 0;
    // `_` only counts as emphasis at a word edge, so snake_case stays as it is.
    if (m[10] === "_" && start > 0 && /\w/.test(text[start - 1])) continue;
    if (start > last) out.push(document.createTextNode(text.slice(last, start)));
    if (m[1]) out.push(document.createTextNode(m[1].slice(1)));
    else if (m[2]) out.push(h("code", undefined, m[3].replace(/^ (.*) $/, "$1")));
    else if (m[4] !== undefined) out.push(...link(inline(m[4]), m[5]));
    else if (m[6]) out.push(...link([document.createTextNode(m[6])], m[6]));
    else if (m[7]) out.push(...link([document.createTextNode(m[7])], m[7]));
    else if (m[8]) out.push(h("strong", undefined, ...inline(m[9])));
    else if (m[10]) out.push(h("em", undefined, ...inline(m[11])));
    else if (m[12] !== undefined) out.push(h("del", undefined, ...inline(m[12])));
    last = start + m[0].length;
  }
  if (last < text.length) out.push(document.createTextNode(text.slice(last)));
  return out;
}

/** Inline content of a paragraph, with line breaks when `breaks` is on. */
function lines(parts: string[], breaks: boolean): Node[] {
  if (!breaks) return inline(parts.join(" "));
  const out: Node[] = [];
  parts.forEach((p, i) => {
    if (i > 0) out.push(document.createElement("br"));
    out.push(...inline(p));
  });
  return out;
}

const FENCE = /^ {0,3}(`{3,}|~{3,})\s*([\w+#.-]*)/;
const HEADING = /^ {0,3}(#{1,6})\s+(.*?)\s*#*\s*$/;
const RULE = /^ {0,3}([-*_])(\s*\1){2,}\s*$/;
const QUOTE = /^ {0,3}>\s?/;
const ITEM = /^(\s*)([-*+]|\d{1,9}[.)])\s+(.*)$/;
const TABLE_SEP = /^\s*\|?\s*:?-{2,}:?\s*(\|\s*:?-{2,}:?\s*)*\|?\s*$/;

function cells(row: string): string[] {
  return row
    .trim()
    .replace(/^\|/, "")
    .replace(/(?<!\\)\|$/, "")
    .split(/(?<!\\)\|/)
    .map((c) => c.trim());
}

function startsBlock(line: string): boolean {
  return FENCE.test(line) || HEADING.test(line) || RULE.test(line) || QUOTE.test(line) || ITEM.test(line);
}

function blocks(src: string[], breaks: boolean): Node[] {
  const out: Node[] = [];
  let i = 0;
  while (i < src.length) {
    const line = src[i];

    const fence = FENCE.exec(line);
    if (fence) {
      const close = new RegExp(`^ {0,3}${fence[1][0]}{${fence[1].length},}\\s*$`);
      const code: string[] = [];
      i++;
      while (i < src.length && !close.test(src[i])) code.push(src[i++]);
      i++;
      const pre = h("pre", undefined, h("code", undefined, code.join("\n")));
      if (fence[2]) pre.dataset.lang = fence[2];
      out.push(pre);
      continue;
    }

    if (!line.trim()) {
      i++;
      continue;
    }

    const heading = HEADING.exec(line);
    if (heading) {
      const level = Math.min(heading[1].length, 3);
      out.push(h((["h1", "h2", "h3"] as const)[level - 1], undefined, ...inline(heading[2])));
      i++;
      continue;
    }

    if (RULE.test(line)) {
      out.push(document.createElement("hr"));
      i++;
      continue;
    }

    if (QUOTE.test(line)) {
      const inner: string[] = [];
      while (i < src.length && src[i].trim() && (QUOTE.test(src[i]) || !startsBlock(src[i]))) inner.push(src[i++].replace(QUOTE, ""));
      out.push(h("blockquote", undefined, ...blocks(inner, breaks)));
      continue;
    }

    const item = ITEM.exec(line);
    if (item) {
      const indent = item[1].length;
      const ordered = /\d/.test(item[2]);
      const list = h(ordered ? "ol" : "ul");
      if (ordered && parseInt(item[2], 10) !== 1) list.setAttribute("start", String(parseInt(item[2], 10)));
      while (i < src.length) {
        const m = ITEM.exec(src[i]);
        if (!m || m[1].length < indent || m[1].length > indent + 1 || /\d/.test(m[2]) !== ordered) break;
        // The item's own text, then anything indented under it (wrapped text, nested lists).
        const body = [m[3]];
        i++;
        while (i < src.length) {
          const next = src[i];
          if (!next.trim()) {
            const after = src[i + 1];
            if (after && after.length - after.trimStart().length > indent) {
              body.push("");
              i++;
              continue;
            }
            break;
          }
          const lead = next.length - next.trimStart().length;
          if (lead <= indent && (ITEM.test(next) || startsBlock(next))) break;
          body.push(next.slice(Math.min(lead, indent + 2)));
          i++;
        }
        const li = h("li");
        const task = /^\[([ xX])\]\s+/.exec(body[0]);
        if (task) {
          body[0] = body[0].slice(task[0].length);
          const box = h("span", task[1] === " " ? "task" : "task done", task[1] === " " ? "☐" : "☑");
          box.setAttribute("aria-hidden", "true");
          li.classList.add("task-item");
          li.append(box, " ");
        }
        const inner = blocks(body, breaks);
        // A tight item is just text, not a paragraph.
        if (inner.length === 1 && inner[0] instanceof HTMLParagraphElement) li.append(...Array.from(inner[0].childNodes));
        else li.append(...inner);
        list.append(li);
      }
      out.push(list);
      continue;
    }

    if (line.includes("|") && i + 1 < src.length && TABLE_SEP.test(src[i + 1])) {
      const head = cells(line);
      const align = cells(src[i + 1]).map((c) => (c.startsWith(":") && c.endsWith(":") ? "center" : c.endsWith(":") ? "right" : ""));
      i += 2;
      const row = (values: string[], tag: "th" | "td") => {
        const tr = h("tr");
        head.forEach((_, n) => {
          const cell = h(tag, undefined, ...inline(values[n] ?? ""));
          if (align[n]) cell.style.textAlign = align[n];
          tr.append(cell);
        });
        return tr;
      };
      const body = h("tbody");
      while (i < src.length && src[i].includes("|") && src[i].trim()) body.append(row(cells(src[i++]), "td"));
      out.push(h("div", "table", h("table", undefined, h("thead", undefined, row(head, "th")), body)));
      continue;
    }

    const para: string[] = [];
    while (i < src.length && src[i].trim() && (para.length === 0 || !startsBlock(src[i]))) para.push(src[i++].trim());
    out.push(h("p", undefined, ...lines(para, breaks)));
  }
  return out;
}

/** Renders Markdown into a `div.md`. */
export function renderMarkdown(src: string, options: MarkdownOptions = {}): HTMLDivElement {
  const breaks = options.breaks ?? true;
  return h("div", "md", ...blocks(src.replace(/\r\n?/g, "\n").replace(/\t/g, "    ").split("\n"), breaks));
}

/** Development only: buttons to set each status, plus app info from Rust. */
import { STATUSES, api, type Status } from "./bridge";

export function createDevtools(): { element: HTMLElement; sync(status: Status): void } {
  const element = document.createElement("div");
  const bar = document.createElement("div");
  bar.className = "devtools";
  const buttons = STATUSES.map((s) => {
    const b = document.createElement("button");
    b.type = "button";
    b.textContent = s;
    b.dataset.status = s;
    b.addEventListener("click", () => void api.setStatus(s));
    return b;
  });
  bar.append(...buttons);

  const info = document.createElement("div");
  info.className = "clanky-label";
  api.appInfo().then(
    (a) => (info.textContent = `${a.name} ${a.version} · ${a.os}`),
    (err) => (info.textContent = `Rust bridge failed: ${err}`),
  );
  element.append(bar, info);

  return {
    element,
    sync: (status) => buttons.forEach((b) => b.setAttribute("aria-pressed", String(b.dataset.status === status))),
  };
}

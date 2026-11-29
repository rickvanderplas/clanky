import { defineModule } from "../../core";
import { STATUSES, STATUS_LABELS } from "../status";

/**
 * Alleen in development: knoppen om statussen met de hand te zetten, plus app-info uit Rust
 * (controleert meteen dat de brug frontend ↔ Rust en de opslag van instellingen werken).
 */
export default defineModule({
  id: "devtools",
  name: "Devtools",
  dependsOn: ["status"],
  setup(ctx) {
    const status = ctx.services.get("status");
    const bar = document.createElement("div");
    bar.className = "devtools";
    const buttons = STATUSES.map((s) => {
      const b = document.createElement("button");
      b.type = "button";
      b.textContent = STATUS_LABELS[s] || "Idle";
      b.dataset.status = s;
      b.addEventListener("click", () => {
        status.set(s);
        ctx.settings.set("lastStatus", s);
      });
      return b;
    });
    const sync = () => buttons.forEach((b) => b.setAttribute("aria-pressed", String(b.dataset.status === status.current())));
    bar.append(...buttons);
    sync();
    ctx.onDispose(ctx.events.on("status:changed", sync));
    ctx.onDispose(ctx.ui.mount("panel", bar));

    const info = document.createElement("div");
    info.className = "clanky-label";
    info.dataset.testid = "app-info";
    ctx.onDispose(ctx.ui.mount("panel", info));
    if (ctx.platform.kind === "tauri") {
      ctx.platform
        .invoke<{ name: string; version: string; os: string }>("plugin:clanky-core|app_info")
        .then((a) => (info.textContent = `${a.name} ${a.version} · ${a.os}`))
        .catch((err) => (info.textContent = `Rust-brug faalt: ${err}`));
    } else {
      info.textContent = `Browsermodus (${ctx.platform.kind})`;
    }
  },
});

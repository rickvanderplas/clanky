import { Kernel, createLogger, detectPlatform, domUiHost } from "./core";
import { devModules, modules } from "./modules";

async function boot() {
  const platform = await detectPlatform();
  const kernel = new Kernel({ platform, ui: domUiHost(), logger: createLogger("clanky") });
  kernel.register(...modules, ...(import.meta.env.DEV ? devModules : []));
  await kernel.start();

  for (const m of kernel.list()) {
    if (m.state !== "running") console.warn(`[clanky] module ${m.id}: ${m.state}${m.error ? ` (${m.error})` : ""}`);
  }
  window.addEventListener("beforeunload", () => void kernel.stop());
}

boot().catch((err) => console.error("[clanky] opstarten mislukt", err));

import { AssetRegistry } from "./assets";
import { EventBus } from "./events";
import { createLogger, type Logger } from "./logger";
import type { ClankyModule, ModuleContext } from "./module";
import type { Platform } from "./platform";
import { ServiceRegistry } from "./services";
import { ModuleSettings } from "./settings";
import { headlessUiHost, type UiHost } from "./ui";

export type ModuleState = "registered" | "running" | "failed" | "skipped" | "stopped";

export interface ModuleStatus {
  id: string;
  name: string;
  state: ModuleState;
  error?: string;
}

export interface KernelOptions {
  platform: Platform;
  ui?: UiHost;
  logger?: Logger;
  /** Module-ids die niet gestart worden (bijv. uit gebruikersinstellingen). */
  disabled?: string[];
}

const ID_PATTERN = /^[a-z][a-z0-9-]*$/;

/**
 * Laadt modules in afhankelijkheidsvolgorde. Een module die faalt, neemt alleen
 * de modules mee die van haar afhangen; de rest van Clanky blijft draaien.
 */
export class Kernel {
  readonly events: EventBus;
  readonly services = new ServiceRegistry();
  readonly assets = new AssetRegistry();
  private modules = new Map<string, ClankyModule>();
  private status = new Map<string, ModuleStatus>();
  private contexts = new Map<string, { ctx: ModuleContext; disposers: (() => void)[] }>();
  private started: string[] = [];
  private log: Logger;

  constructor(private opts: KernelOptions) {
    this.log = opts.logger ?? createLogger();
    this.events = new EventBus((event, err) => this.log.error(`Fout in handler voor "${event}":`, err));
  }

  register(...modules: ClankyModule[]): this {
    for (const m of modules) {
      if (!ID_PATTERN.test(m.id)) throw new Error(`Ongeldige module-id "${m.id}" (kebab-case verwacht).`);
      if (this.modules.has(m.id)) throw new Error(`Module "${m.id}" is dubbel geregistreerd.`);
      this.modules.set(m.id, m);
      this.status.set(m.id, { id: m.id, name: m.name, state: "registered" });
    }
    return this;
  }

  list(): ModuleStatus[] {
    return [...this.status.values()].map((s) => ({ ...s }));
  }

  /** Topologische volgorde; gooit bij een cyclus. Ontbrekende afhankelijkheden worden bij start afgehandeld. */
  resolveOrder(): string[] {
    const order: string[] = [];
    const visiting = new Set<string>();
    const done = new Set<string>();
    const visit = (id: string, path: string[]) => {
      if (done.has(id)) return;
      if (visiting.has(id)) throw new Error(`Cyclische afhankelijkheid: ${[...path, id].join(" → ")}`);
      visiting.add(id);
      for (const dep of this.modules.get(id)?.dependsOn ?? []) if (this.modules.has(dep)) visit(dep, [...path, id]);
      visiting.delete(id);
      done.add(id);
      order.push(id);
    };
    for (const id of this.modules.keys()) visit(id, []);
    return order;
  }

  async start(): Promise<void> {
    const disabled = new Set(this.opts.disabled ?? []);
    for (const id of this.resolveOrder()) {
      const mod = this.modules.get(id)!;
      const st = this.status.get(id)!;
      if (disabled.has(id)) {
        this.setState(st, "skipped", "uitgeschakeld");
        continue;
      }
      const blocker = (mod.dependsOn ?? []).find((d) => this.status.get(d)?.state !== "running");
      if (blocker) {
        const why = this.modules.has(blocker) ? `afhankelijkheid "${blocker}" draait niet` : `afhankelijkheid "${blocker}" ontbreekt`;
        this.setState(st, "skipped", why);
        this.log.warn(`Module "${id}" overgeslagen: ${why}.`);
        continue;
      }
      try {
        const entry = await this.createContext(mod);
        this.contexts.set(id, entry);
        await mod.setup(entry.ctx);
        this.started.push(id);
        this.setState(st, "running");
      } catch (err) {
        this.runDisposers(id);
        this.services.removeOwnedBy(id);
        this.setState(st, "failed", err instanceof Error ? err.message : String(err));
        this.log.error(`Module "${id}" kon niet starten:`, err);
      }
    }
    this.events.emit("kernel:ready", { modules: [...this.started] });
  }

  async stop(): Promise<void> {
    for (const id of [...this.started].reverse()) {
      const mod = this.modules.get(id)!;
      const entry = this.contexts.get(id)!;
      try {
        await mod.teardown?.(entry.ctx);
      } catch (err) {
        this.log.error(`Teardown van "${id}" faalde:`, err);
      }
      this.runDisposers(id);
      await entry.ctx.settings.flush();
      this.services.removeOwnedBy(id);
      this.setState(this.status.get(id)!, "stopped");
    }
    this.started = [];
  }

  private async createContext(mod: ClankyModule) {
    const settings = new ModuleSettings(mod.id, this.opts.platform.storage);
    await settings.load();
    const disposers: (() => void)[] = [];
    const services = this.services;
    const ctx: ModuleContext = {
      id: mod.id,
      events: this.events,
      // Services die deze module aanbiedt, worden aan haar gekoppeld voor opruimen.
      services: new Proxy(services, {
        get(target, prop, receiver) {
          if (prop === "provide") {
            return (name: never, impl: never) => target.provide(name, impl, mod.id);
          }
          const v = Reflect.get(target, prop, receiver);
          return typeof v === "function" ? v.bind(target) : v;
        },
      }),
      settings,
      assets: this.assets,
      platform: this.opts.platform,
      ui: this.opts.ui ?? headlessUiHost,
      log: this.log.child(mod.id),
      onDispose: (fn) => disposers.push(fn),
    };
    return { ctx, disposers };
  }

  private runDisposers(id: string) {
    const entry = this.contexts.get(id);
    if (!entry) return;
    for (const fn of entry.disposers.splice(0).reverse()) {
      try {
        fn();
      } catch (err) {
        this.log.error(`Opruimen van "${id}" faalde:`, err);
      }
    }
  }

  private setState(st: ModuleStatus, state: ModuleState, error?: string) {
    st.state = state;
    if (error) st.error = error;
    else delete st.error;
  }
}

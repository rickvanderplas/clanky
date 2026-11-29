/**
 * Platformlaag: verbergt of Clanky in Tauri (desktop/mobiel) of in een gewone browser draait.
 * Modules praten alleen met deze interface, nooit direct met `@tauri-apps/api`.
 */
export interface KeyValueStorage {
  load(namespace: string): Promise<Record<string, unknown>>;
  save(namespace: string, data: Record<string, unknown>): Promise<void>;
}

export interface Platform {
  readonly kind: "tauri" | "web" | "memory";
  /** Roept een Rust-command aan. In de browser gooit dit een fout. */
  invoke<T>(command: string, args?: Record<string, unknown>): Promise<T>;
  readonly storage: KeyValueStorage;
}

export function isTauri(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export async function detectPlatform(): Promise<Platform> {
  if (isTauri()) {
    const { invoke } = await import("@tauri-apps/api/core");
    return {
      kind: "tauri",
      invoke: (cmd, args) => invoke(cmd, args),
      storage: {
        load: (namespace) => invoke("plugin:clanky-core|settings_load", { namespace }),
        save: (namespace, data) => invoke("plugin:clanky-core|settings_save", { namespace, data }),
      },
    };
  }
  return webPlatform();
}

function webPlatform(): Platform {
  const key = (ns: string) => `clanky:settings:${ns}`;
  return {
    kind: "web",
    invoke: async (cmd) => {
      throw new Error(`Command "${cmd}" is alleen beschikbaar in de Tauri-app.`);
    },
    storage: {
      async load(ns) {
        try {
          return JSON.parse(localStorage.getItem(key(ns)) ?? "{}");
        } catch {
          return {};
        }
      },
      async save(ns, data) {
        try {
          localStorage.setItem(key(ns), JSON.stringify(data));
        } catch {
          /* opslag niet beschikbaar: instellingen blijven alleen in het geheugen */
        }
      },
    },
  };
}

/** Voor tests en headless gebruik. */
export function memoryPlatform(initial: Record<string, Record<string, unknown>> = {}): Platform {
  const store = new Map(Object.entries(structuredClone(initial)));
  return {
    kind: "memory",
    invoke: async (cmd) => {
      throw new Error(`Command "${cmd}" niet beschikbaar op memory-platform.`);
    },
    storage: {
      load: async (ns) => structuredClone(store.get(ns) ?? {}),
      save: async (ns, data) => void store.set(ns, structuredClone(data)),
    },
  };
}

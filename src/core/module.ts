import type { AssetRegistry } from "./assets";
import type { EventBus } from "./events";
import type { Logger } from "./logger";
import type { Platform } from "./platform";
import type { ServiceRegistry } from "./services";
import type { ModuleSettings } from "./settings";
import type { UiHost } from "./ui";

/** Alles wat een module van de kernel krijgt. Modules importeren elkaar niet direct. */
export interface ModuleContext {
  readonly id: string;
  readonly events: EventBus;
  readonly services: ServiceRegistry;
  /** Eigen instellingen, opgeslagen onder de module-id. */
  readonly settings: ModuleSettings;
  readonly assets: AssetRegistry;
  readonly platform: Platform;
  readonly ui: UiHost;
  readonly log: Logger;
  /** Opruimactie die de kernel uitvoert bij teardown (listeners, timers, DOM). */
  onDispose(fn: () => void): void;
}

export interface ClankyModule {
  /** Unieke id in kebab-case, bijv. "avatar". Ook de naam van het instellingenbestand. */
  id: string;
  name: string;
  description?: string;
  /** Modules die eerst gestart moeten zijn. */
  dependsOn?: string[];
  setup(ctx: ModuleContext): void | Promise<void>;
  teardown?(ctx: ModuleContext): void | Promise<void>;
}

/** Hulpfunctie voor type-inferentie. */
export function defineModule(module: ClankyModule): ClankyModule {
  return module;
}

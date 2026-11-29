import type { KeyValueStorage } from "./platform";

type Listener = (key: string, value: unknown) => void;

/**
 * Instellingen per module, elk in een eigen namespace (= eigen bestand in de app-datamap).
 * Schrijven wordt kort gebundeld zodat snelle wijzigingen niet elk een schrijfactie geven.
 */
export class ModuleSettings {
  private data: Record<string, unknown> = {};
  private listeners = new Set<Listener>();
  private pending: ReturnType<typeof setTimeout> | undefined;
  private saving: Promise<void> = Promise.resolve();

  constructor(
    readonly namespace: string,
    private storage: KeyValueStorage,
    private saveDelayMs = 250,
  ) {}

  async load(): Promise<void> {
    this.data = (await this.storage.load(this.namespace)) ?? {};
  }

  get<T>(key: string, fallback: T): T {
    return key in this.data ? (this.data[key] as T) : fallback;
  }

  set(key: string, value: unknown): void {
    this.data[key] = value;
    for (const l of this.listeners) l(key, value);
    this.scheduleSave();
  }

  onChange(listener: Listener): () => void {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }

  /** Schrijft wachtende wijzigingen direct weg. */
  async flush(): Promise<void> {
    if (this.pending) {
      clearTimeout(this.pending);
      this.pending = undefined;
      this.saving = this.storage.save(this.namespace, { ...this.data });
    }
    await this.saving;
  }

  private scheduleSave(): void {
    if (this.pending) clearTimeout(this.pending);
    this.pending = setTimeout(() => {
      this.pending = undefined;
      this.saving = this.storage.save(this.namespace, { ...this.data });
    }, this.saveDelayMs);
  }
}

/**
 * Service-register: modules bieden functionaliteit aan elkaar aan zonder directe imports.
 * Breid `ClankyServices` uit via declaration merging om een service te typeren.
 */
// eslint-disable-next-line @typescript-eslint/no-empty-interface
export interface ClankyServices {}

export type ServiceName = keyof ClankyServices;

export class ServiceRegistry {
  private services = new Map<string, { owner: string; impl: unknown }>();

  provide<K extends ServiceName>(name: K, impl: ClankyServices[K], owner = "unknown"): void {
    const existing = this.services.get(name as string);
    if (existing) {
      throw new Error(`Service "${String(name)}" wordt al aangeboden door module "${existing.owner}".`);
    }
    this.services.set(name as string, { owner, impl });
  }

  get<K extends ServiceName>(name: K): ClankyServices[K] {
    const entry = this.services.get(name as string);
    if (!entry) throw new Error(`Service "${String(name)}" is niet beschikbaar.`);
    return entry.impl as ClankyServices[K];
  }

  tryGet<K extends ServiceName>(name: K): ClankyServices[K] | undefined {
    return this.services.get(name as string)?.impl as ClankyServices[K] | undefined;
  }

  has(name: ServiceName): boolean {
    return this.services.has(name as string);
  }

  /** Verwijdert alle services van een module (bij teardown). */
  removeOwnedBy(owner: string): void {
    for (const [name, entry] of this.services) if (entry.owner === owner) this.services.delete(name);
  }
}

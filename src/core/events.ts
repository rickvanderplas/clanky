/**
 * Getypeerde event-bus. Modules breiden `ClankyEvents` uit via declaration merging:
 *
 *   declare module "../../core/events" {
 *     interface ClankyEvents { "status:changed": { status: Status } }
 *   }
 */
// eslint-disable-next-line @typescript-eslint/no-empty-interface
export interface ClankyEvents {
  "kernel:ready": { modules: string[] };
}

export type EventName = keyof ClankyEvents;
type Handler<K extends EventName> = (payload: ClankyEvents[K]) => void;

export class EventBus {
  private handlers = new Map<EventName, Set<Handler<never>>>();

  constructor(private onError: (event: string, err: unknown) => void = () => {}) {}

  on<K extends EventName>(event: K, handler: Handler<K>): () => void {
    let set = this.handlers.get(event);
    if (!set) this.handlers.set(event, (set = new Set()));
    set.add(handler as Handler<never>);
    return () => set!.delete(handler as Handler<never>);
  }

  once<K extends EventName>(event: K, handler: Handler<K>): () => void {
    const off = this.on(event, (payload) => {
      off();
      handler(payload);
    });
    return off;
  }

  /** Een fout in één handler stopt de andere handlers niet. */
  emit<K extends EventName>(event: K, payload: ClankyEvents[K]): void {
    for (const handler of [...(this.handlers.get(event) ?? [])]) {
      try {
        (handler as Handler<K>)(payload);
      } catch (err) {
        this.onError(event, err);
      }
    }
  }
}

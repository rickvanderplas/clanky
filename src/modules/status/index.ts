import { defineModule } from "../../core";

/** Statussen uit docs/STATUSSEN.md, op prioriteit (hoog → laag). */
export const STATUSES = [
  "needs_you",
  "error",
  "done",
  "subagents",
  "running",
  "writing",
  "reading",
  "thinking",
  "compacting",
  "idle",
] as const;

export type Status = (typeof STATUSES)[number];

export const STATUS_LABELS: Record<Status, string> = {
  needs_you: "Heeft je nodig",
  error: "Oeps",
  done: "Klaar",
  subagents: "Hulpjes bezig",
  running: "Draait commando",
  writing: "Schrijft",
  reading: "Leest",
  thinking: "Denkt",
  compacting: "Ruimt op",
  idle: "",
};

/** Kortstondige statussen vallen na een paar seconden terug op de vorige status. */
const TRANSIENT: ReadonlySet<Status> = new Set(["done", "error"]);

export interface StatusService {
  current(): Status;
  set(status: Status): void;
}

declare module "../../core/events" {
  interface ClankyEvents {
    "status:changed": { status: Status; previous: Status };
  }
}

declare module "../../core/services" {
  interface ClankyServices {
    status: StatusService;
  }
}

export function isStatus(x: unknown): x is Status {
  return typeof x === "string" && (STATUSES as readonly string[]).includes(x);
}

export default defineModule({
  id: "status",
  name: "Status",
  description: "Houdt bij wat Clanky aan het doen is en meldt wijzigingen.",
  setup(ctx) {
    let current: Status = "idle";
    let base: Status = "idle";
    let timer: ReturnType<typeof setTimeout> | undefined;
    const transientMs = () => ctx.settings.get("transientMs", 3000);

    const apply = (next: Status) => {
      if (next === current) return;
      const previous = current;
      current = next;
      ctx.events.emit("status:changed", { status: next, previous });
    };

    ctx.services.provide("status", {
      current: () => current,
      set(status) {
        if (!isStatus(status)) throw new Error(`Onbekende status "${String(status)}".`);
        if (timer) clearTimeout(timer);
        timer = undefined;
        if (TRANSIENT.has(status)) {
          apply(status);
          timer = setTimeout(() => apply(base), transientMs());
        } else {
          base = status;
          apply(status);
        }
      },
    });
    ctx.onDispose(() => timer && clearTimeout(timer));
  },
});

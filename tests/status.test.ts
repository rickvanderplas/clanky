import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Kernel, createLogger, memoryPlatform } from "../src/core";
import statusModule from "../src/modules/status";

const quiet = createLogger("test", { debug() {}, info() {}, warn() {}, error() {} });

describe("status-module", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it("meldt wijzigingen en valt na done terug op de vorige status", async () => {
    const k = new Kernel({ platform: memoryPlatform(), logger: quiet }).register(statusModule);
    await k.start();
    const status = k.services.get("status");
    const seen: string[] = [];
    k.events.on("status:changed", (e) => seen.push(e.status));

    status.set("thinking");
    status.set("done");
    expect(status.current()).toBe("done");
    vi.advanceTimersByTime(3000);
    expect(status.current()).toBe("thinking");
    expect(seen).toEqual(["thinking", "done", "thinking"]);
    expect(() => status.set("bogus" as never)).toThrow(/Onbekende/);
  });
});

import { describe, expect, it, vi } from "vitest";
import { Kernel, createLogger, defineModule, memoryPlatform } from "../src/core";

const quiet = createLogger("test", { debug() {}, info() {}, warn() {}, error() {} });
const kernel = (disabled?: string[]) => new Kernel({ platform: memoryPlatform(), logger: quiet, disabled });

describe("Kernel", () => {
  it("start modules in afhankelijkheidsvolgorde", async () => {
    const order: string[] = [];
    const k = kernel().register(
      defineModule({ id: "c", name: "C", dependsOn: ["b"], setup: () => void order.push("c") }),
      defineModule({ id: "a", name: "A", setup: () => void order.push("a") }),
      defineModule({ id: "b", name: "B", dependsOn: ["a"], setup: () => void order.push("b") }),
    );
    await k.start();
    expect(order).toEqual(["a", "b", "c"]);
    expect(k.list().every((m) => m.state === "running")).toBe(true);
  });

  it("weigert cyclische afhankelijkheden", () => {
    const k = kernel().register(
      defineModule({ id: "a", name: "A", dependsOn: ["b"], setup() {} }),
      defineModule({ id: "b", name: "B", dependsOn: ["a"], setup() {} }),
    );
    expect(() => k.resolveOrder()).toThrow(/Cyclische/);
  });

  it("weigert dubbele en ongeldige ids", () => {
    const m = defineModule({ id: "a", name: "A", setup() {} });
    expect(() => kernel().register(m, m)).toThrow(/dubbel/);
    expect(() => kernel().register({ ...m, id: "Foo" })).toThrow(/Ongeldige/);
  });

  it("isoleert een falende module en slaat afhankelijke modules over", async () => {
    const k = kernel().register(
      defineModule({ id: "broken", name: "Broken", setup: () => { throw new Error("kapot"); } }),
      defineModule({ id: "child", name: "Child", dependsOn: ["broken"], setup() {} }),
      defineModule({ id: "other", name: "Other", setup() {} }),
      defineModule({ id: "orphan", name: "Orphan", dependsOn: ["missing"], setup() {} }),
    );
    await k.start();
    const state = Object.fromEntries(k.list().map((m) => [m.id, m.state]));
    expect(state).toEqual({ broken: "failed", child: "skipped", other: "running", orphan: "skipped" });
  });

  it("slaat uitgeschakelde modules over", async () => {
    const setup = vi.fn();
    const k = kernel(["a"]).register(defineModule({ id: "a", name: "A", setup }));
    await k.start();
    expect(setup).not.toHaveBeenCalled();
    expect(k.list()[0].state).toBe("skipped");
  });

  it("deelt services tussen modules en ruimt ze op bij stop", async () => {
    const dispose = vi.fn();
    const k = kernel().register(
      defineModule({
        id: "provider",
        name: "P",
        setup(ctx) {
          ctx.services.provide("status" as never, { hello: () => "hoi" } as never);
          ctx.onDispose(dispose);
        },
      }),
      defineModule({
        id: "consumer",
        name: "C",
        dependsOn: ["provider"],
        setup(ctx) {
          expect((ctx.services.get("status" as never) as { hello(): string }).hello()).toBe("hoi");
        },
      }),
    );
    await k.start();
    await k.stop();
    expect(dispose).toHaveBeenCalledOnce();
    expect(k.services.has("status" as never)).toBe(false);
  });

  it("meldt kernel:ready met de gestarte modules", async () => {
    const k = kernel().register(defineModule({ id: "a", name: "A", setup() {} }));
    const ready = vi.fn();
    k.events.on("kernel:ready", ready);
    await k.start();
    expect(ready).toHaveBeenCalledWith({ modules: ["a"] });
  });
});

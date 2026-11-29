import { describe, expect, it, vi } from "vitest";
import { EventBus, ModuleSettings, frameRect, memoryPlatform, validateManifest } from "../src/core";
import { frameAt } from "../src/modules/avatar/clock";

describe("EventBus", () => {
  it("levert events af, ook als een handler faalt", () => {
    const onError = vi.fn();
    const bus = new EventBus(onError);
    const ok = vi.fn();
    bus.on("kernel:ready", () => { throw new Error("x"); });
    bus.on("kernel:ready", ok);
    bus.emit("kernel:ready", { modules: [] });
    expect(ok).toHaveBeenCalled();
    expect(onError).toHaveBeenCalledOnce();
  });

  it("once en afmelden", () => {
    const bus = new EventBus();
    const h = vi.fn();
    bus.once("kernel:ready", h);
    const g = vi.fn();
    const off = bus.on("kernel:ready", g);
    off();
    bus.emit("kernel:ready", { modules: [] });
    bus.emit("kernel:ready", { modules: [] });
    expect(h).toHaveBeenCalledOnce();
    expect(g).not.toHaveBeenCalled();
  });
});

describe("ModuleSettings", () => {
  it("laadt, wijzigt en schrijft weg per namespace", async () => {
    const platform = memoryPlatform({ avatar: { spriteSet: "clanky" } });
    const s = new ModuleSettings("avatar", platform.storage, 0);
    await s.load();
    expect(s.get("spriteSet", "x")).toBe("clanky");
    expect(s.get("missing", 5)).toBe(5);
    s.set("volume", 0.4);
    await s.flush();
    expect(await platform.storage.load("avatar")).toEqual({ spriteSet: "clanky", volume: 0.4 });
  });
});

describe("Sprites", () => {
  const manifest = {
    id: "clanky",
    frameWidth: 96,
    frameHeight: 96,
    fps: 60,
    animations: { idle: { src: "idle.png", frames: 60 }, done: { src: "done.png", frames: 30, loop: false, columns: 8 } },
  };

  it("accepteert een geldig manifest en weigert fouten", () => {
    expect(() => validateManifest(manifest)).not.toThrow();
    expect(() => validateManifest({ ...manifest, frameWidth: 0 })).toThrow(/frameWidth/);
    expect(() => validateManifest({ ...manifest, fps: undefined })).toThrow(/fps/);
    expect(() => validateManifest({ ...manifest, animations: { x: { frames: 2 } } })).toThrow(/src/);
  });

  it("vindt frames in strip en raster", () => {
    expect(frameRect(3, 96, 96)).toEqual({ sx: 288, sy: 0, sw: 96, sh: 96 });
    expect(frameRect(9, 96, 96, 8)).toEqual({ sx: 96, sy: 96, sw: 96, sh: 96 });
  });

  it("rekent het frame uit op tijd en fps", () => {
    expect(frameAt(0, 60, 60, true)).toBe(0);
    expect(frameAt(500, 60, 60, true)).toBe(30);
    expect(frameAt(1500, 60, 60, true)).toBe(30);
    expect(frameAt(5000, 30, 60, false)).toBe(29);
  });
});

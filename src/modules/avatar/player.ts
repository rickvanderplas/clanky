import type { SpriteAnimation, SpriteSet } from "../../core";
import { frameAt } from "./clock";

/**
 * Speelt animaties uit een sprite-set af op een canvas. Tekent alleen als het frame
 * verandert en pauzeert als het venster verborgen is, zodat Clanky licht blijft.
 */
export class SpritePlayer {
  readonly canvas: HTMLCanvasElement;
  private ctx: CanvasRenderingContext2D;
  private anim: SpriteAnimation | undefined;
  private startedAt = 0;
  private lastFrame = -1;
  private raf = 0;

  constructor(private set: SpriteSet) {
    this.canvas = document.createElement("canvas");
    this.canvas.className = "clanky-sprite";
    this.canvas.width = set.width;
    this.canvas.height = set.height;
    this.ctx = this.canvas.getContext("2d")!;
    this.ctx.imageSmoothingEnabled = false;
    document.addEventListener("visibilitychange", this.onVisibility);
  }

  /** Speelt `name`, of de eerste beschikbare uit `fallbacks`. */
  play(name: string, ...fallbacks: string[]): string | undefined {
    const pick = [name, ...fallbacks].find((n) => n in this.set.animations);
    if (!pick) return undefined;
    this.anim = this.set.animations[pick];
    this.startedAt = performance.now();
    this.lastFrame = -1;
    this.loop();
    return pick;
  }

  destroy(): void {
    cancelAnimationFrame(this.raf);
    document.removeEventListener("visibilitychange", this.onVisibility);
    this.canvas.remove();
  }

  private onVisibility = () => {
    if (document.hidden) cancelAnimationFrame(this.raf);
    else this.loop();
  };

  private loop = () => {
    cancelAnimationFrame(this.raf);
    const anim = this.anim;
    if (!anim) return;
    const frame = frameAt(performance.now() - this.startedAt, anim.frames, anim.fps, anim.loop);
    if (frame !== this.lastFrame) {
      this.ctx.clearRect(0, 0, this.canvas.width, this.canvas.height);
      anim.drawFrame(this.ctx, frame);
      this.lastFrame = frame;
    }
    const finished = !anim.loop && frame === anim.frames - 1;
    if (!finished && !document.hidden) this.raf = requestAnimationFrame(this.loop);
  };
}

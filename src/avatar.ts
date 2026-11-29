/**
 * Draws Clanky. All decisions (which animation, fps, fallback) are made in Rust;
 * this file only plays the `AvatarView` it receives.
 */
import type { AvatarView, SpriteView, Status } from "./bridge";

const SIZE = 96;

export class Avatar {
  readonly element = document.createElement("div");
  private canvas = document.createElement("canvas");
  private ctx: CanvasRenderingContext2D;
  private images = new Map<string, Promise<HTMLImageElement>>();
  /** The view being loaded; `view` and `image` change together once it is ready. */
  private pending: AvatarView | undefined;
  private view: AvatarView | undefined;
  private image: HTMLImageElement | undefined;
  private startedAt = 0;
  private lastFrame = -1;
  private raf = 0;
  /** Frame rate cap from the "Smoothness" preference. */
  private maxFps = 60;

  constructor() {
    this.canvas.className = "clanky-sprite";
    this.canvas.width = SIZE;
    this.canvas.height = SIZE;
    this.ctx = this.canvas.getContext("2d")!;
    this.element.className = "avatar";
    this.element.append(this.canvas);
    document.addEventListener("visibilitychange", () => (document.hidden ? cancelAnimationFrame(this.raf) : this.tick()));
  }

  setMaxFps(fps: number): void {
    this.maxFps = fps;
    this.startedAt = performance.now();
    this.lastFrame = -1;
  }

  async show(view: AvatarView): Promise<void> {
    this.pending = view;
    const image = view.sprite ? await this.load(view.sprite.src).catch(() => undefined) : undefined;
    if (this.pending !== view) return; // a newer view arrived while loading
    // Switch view and image together: drawing one view's frames from another view's
    // sheet reads past the end of a shorter sheet and draws nothing.
    this.view = view;
    this.image = image;
    if (view.sprite) {
      this.canvas.width = view.sprite.frameWidth;
      this.canvas.height = view.sprite.frameHeight;
    }
    this.ctx.imageSmoothingEnabled = false;
    this.startedAt = performance.now();
    this.lastFrame = -1;
    this.tick();
  }

  private load(src: string): Promise<HTMLImageElement> {
    let p = this.images.get(src);
    if (!p) {
      p = new Promise((resolve, reject) => {
        const img = new Image();
        img.onload = () => resolve(img);
        img.onerror = () => reject(new Error(`failed to load ${src}`));
        img.src = src;
      });
      this.images.set(src, p);
    }
    return p;
  }

  private tick = () => {
    cancelAnimationFrame(this.raf);
    const view = this.view;
    if (!view || document.hidden) return;
    const s: Pick<SpriteView, "frames" | "fps" | "loop"> =
      view.sprite && this.image ? view.sprite : { frames: 4, fps: view.status === "idle" ? 2 : 6, loop: true };
    // At a lower cap, skip frames so the animation keeps its speed.
    const fps = Math.min(s.fps, this.maxFps);
    const step = Math.max(1, Math.round(s.fps / fps));
    const raw = Math.floor(((performance.now() - this.startedAt) * fps) / 1000) * step;
    const frame = s.frames <= 1 ? 0 : s.loop ? raw % s.frames : Math.min(raw, s.frames - 1);
    if (frame !== this.lastFrame) {
      this.ctx.clearRect(0, 0, this.canvas.width, this.canvas.height);
      if (view.sprite && this.image) drawSprite(this.ctx, this.image, view.sprite, frame);
      else drawPlaceholder(this.ctx, view.status, frame);
      this.lastFrame = frame;
    }
    if (s.loop || frame < s.frames - 1) this.raf = requestAnimationFrame(this.tick);
  };
}

function drawSprite(ctx: CanvasRenderingContext2D, img: HTMLImageElement, s: SpriteView, frame: number) {
  const cols = s.columns ?? s.frames;
  const sx = (frame % cols) * s.frameWidth;
  const sy = Math.floor(frame / cols) * s.frameHeight;
  ctx.drawImage(img, sx, sy, s.frameWidth, s.frameHeight, 0, 0, s.frameWidth, s.frameHeight);
}

const FACE: Record<Status, string> = {
  idle: "#5fd3c6", thinking: "#8fb8ff", reading: "#8fb8ff", writing: "#8fb8ff",
  running: "#ffc65c", subagents: "#ffc65c", compacting: "#b9a7ff",
  needs_you: "#ff5c7a", error: "#ff5c3a", done: "#7be07b", greeting: "#7be07b", sleeping: "#3a4a5a",
};

/** Simple code-drawn robot, shown when no sprites are available. */
function drawPlaceholder(ctx: CanvasRenderingContext2D, status: Status, frame: number) {
  const PX = 4; // 24 × 24 "pixels"
  const bob = status === "idle" ? frame % 2 : status === "done" ? -(frame % 2) * 2 : 0;
  const shake = status === "error" ? (frame % 2 ? 1 : -1) : 0;
  const px = (x: number, y: number, w: number, h: number, c: string) => {
    ctx.fillStyle = c;
    ctx.fillRect((x + shake) * PX, (y + bob) * PX, w * PX, h * PX);
  };
  const outline = "#1d1b18";
  const metal = "#b07a45";
  px(11, 2, 2, 3, outline); // antenna
  px(11, 1, 2, 1, frame % 2 && status !== "idle" ? FACE[status] : metal);
  px(5, 5, 14, 10, outline); // head
  px(6, 6, 12, 8, metal);
  px(7, 7, 10, 6, outline);
  px(8, 8, 8, 4, FACE[status]);
  const blink = status === "idle" && frame === 2; // eyes
  px(9, 9, 2, blink ? 1 : 2, outline);
  px(13, 9, 2, blink ? 1 : 2, outline);
  px(7, 15, 10, 6, outline); // body
  px(8, 16, 8, 4, metal);
  const wave = status === "needs_you" && frame % 2 ? -3 : 0; // arms
  px(5, 16 + wave, 2, 4, outline);
  px(17, 16, 2, 4, outline);
  px(8, 21, 3, 2, outline); // feet
  px(13, 21, 3, 2, outline);
}

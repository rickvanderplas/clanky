/**
 * Clanky's entrance and exit: he springs up out of a puff of steam, or squashes, hops and
 * vanishes into one while a small cog spins off his hat.
 *
 * The steam and the cog are drawn as pixel art at the sprite's own pixel size, with dark
 * outlines like the sprites, and dissolve with an ordered dither instead of fading. Clanky
 * himself is only moved and scaled (squash and stretch); his frames are never blended.
 */

/** Length of the exit, in ms. */
export const OUT_MS = 560;
/** Length of the entrance, in ms. */
export const IN_MS = 620;
const FADE_MS = 150;

type Kind = "in" | "out";

// Steam and cog colours, matched to the sprite's warm dark outline.
const OUTLINE = [27, 23, 22];
const STEAM = [207, 198, 187];
const STEAM_LIGHT = [239, 232, 222];
const STEAM_SHADE = [156, 143, 132];
const COPPER = [198, 123, 75];
const COPPER_LIGHT = [227, 162, 122];
const COPPER_DARK = [122, 68, 38];

/** 4 × 4 ordered-dither thresholds, 0..15. */
const BAYER = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];

const clamp01 = (x: number) => Math.min(1, Math.max(0, x));
const lerp = (a: number, b: number, t: number) => a + (b - a) * t;
const easeOut = (t: number) => 1 - (1 - t) ** 3;
const easeIn = (t: number) => t * t * t;
const easeInOut = (t: number) => (t < 0.5 ? 4 * t * t * t : 1 - (-2 * t + 2) ** 3 / 2);
/** Progress of `t` through the span `[from, to]`, 0..1. */
const span = (t: number, from: number, to: number) => clamp01((t - from) / (to - from));

interface Pose {
  sx: number;
  sy: number;
  /** Vertical offset in sprite px; negative is up. */
  ty: number;
}

/** Clanky's squash and stretch at `t` ms. Scales are around his feet. */
function pose(kind: Kind, t: number): Pose {
  if (kind === "out") {
    // Squash down, spring up, then shrink into the steam.
    const a = easeOut(span(t, 0, 100));
    const b = easeInOut(span(t, 100, 220));
    const c = easeIn(span(t, 220, 400));
    const sx = lerp(lerp(lerp(1, 1.08, a), 0.9, b), 0, c);
    const sy = lerp(lerp(lerp(1, 0.9, a), 1.12, b), 0, c);
    const ty = lerp(lerp(0, -10, easeOut(span(t, 100, 220))), -22, c);
    return { sx, sy, ty };
  }
  // Pop up stretched out of the steam, land with a squash, settle.
  const a = easeOut(span(t, 90, 260));
  const b = easeInOut(span(t, 260, 360));
  const c = easeInOut(span(t, 360, 450));
  const d = easeInOut(span(t, 450, 540));
  const sx = lerp(lerp(lerp(lerp(0, 0.86, a), 1.08, b), 0.97, c), 1, d);
  const sy = lerp(lerp(lerp(lerp(0, 1.16, a), 0.9, b), 1.03, c), 1, d);
  const ty = lerp(lerp(0, -7, a), 0, b);
  return { sx, sy, ty };
}

interface Puff {
  /** Where it drifts to, relative to the centre, in sprite px. */
  x: number;
  y: number;
  r: number;
  /** ms after the steam starts. */
  delay: number;
}

/** The steam cloud: a lumpy core and smaller puffs around it. Later puffs draw on top. */
const PUFFS: Puff[] = [
  { x: -8, y: 5, r: 12, delay: 0 },
  { x: 8, y: 4, r: 12, delay: 10 },
  { x: 0, y: 10, r: 11, delay: 20 },
  { x: -1, y: -6, r: 13, delay: 5 },
  ...[200, 250, 300, 345, 30, 80, 125, 160].map((deg, i) => {
    const a = (deg * Math.PI) / 180;
    const dist = 22 + ((i * 7) % 9);
    return { x: Math.cos(a) * dist, y: Math.sin(a) * dist, r: 7 + ((i * 5) % 5), delay: 30 + ((i * 13) % 50) };
  }),
];

interface Timing {
  /** When the steam starts. */
  start: number;
  /** When it starts to dissolve, and when it is gone. */
  dissolve: number;
  end: number;
}

const STEAM_TIMING: Record<Kind, Timing> = {
  out: { start: 190, dissolve: 380, end: OUT_MS },
  in: { start: 0, dissolve: 250, end: 500 },
};

export class Appearance {
  private canvas = document.createElement("canvas");
  private ctx: CanvasRenderingContext2D;
  private raf = 0;
  private finish: ((done: boolean) => void) | undefined;
  private gone = false;

  constructor(
    private stage: HTMLElement,
    private avatar: HTMLElement,
  ) {
    this.canvas.className = "steam";
    this.canvas.setAttribute("aria-hidden", "true");
    this.ctx = this.canvas.getContext("2d")!;
    stage.append(this.canvas);
  }

  /** True while Clanky is gone or leaving. */
  get isGone(): boolean {
    return this.gone;
  }

  /** Puts Clanky out of sight at once, as if he had just left. */
  hideNow(): void {
    this.stop(false);
    this.gone = true;
    this.avatar.style.transform = "scale(0)";
    this.avatar.style.opacity = "0";
    this.stage.classList.add("gone");
  }

  /**
   * Plays the entrance or the exit. Resolves `true` once it has finished, `false` when
   * another one took over first.
   */
  play(kind: Kind, reducedMotion: boolean): Promise<boolean> {
    this.stop(false);
    this.gone = kind === "out";
    this.stage.classList.toggle("gone", this.gone);
    const length = reducedMotion ? FADE_MS : kind === "out" ? OUT_MS : IN_MS;
    const started = performance.now();
    return new Promise((resolve) => {
      this.finish = resolve;
      const frame = () => {
        const t = Math.min(length, performance.now() - started);
        if (reducedMotion) this.fade(kind, t / length);
        else this.draw(kind, t);
        if (t < length) this.raf = requestAnimationFrame(frame);
        else this.stop(true);
      };
      frame();
    });
  }

  private stop(done: boolean) {
    cancelAnimationFrame(this.raf);
    this.ctx.clearRect(0, 0, this.canvas.width, this.canvas.height);
    if (!this.gone) {
      this.avatar.style.transform = "";
      this.avatar.style.opacity = "";
    }
    const finish = this.finish;
    this.finish = undefined;
    finish?.(done);
  }

  private fade(kind: Kind, p: number) {
    this.avatar.style.transform = "";
    this.avatar.style.opacity = String(kind === "out" ? 1 - p : p);
  }

  private draw(kind: Kind, t: number) {
    const scale = this.avatar.offsetWidth / 96 || 1;
    const p = pose(kind, t);
    this.avatar.style.opacity = p.sx < 0.02 ? "0" : "1";
    this.avatar.style.transform = `translateY(${p.ty * scale}px) scale(${p.sx}, ${p.sy})`;

    // One canvas pixel per sprite pixel, stretched over the whole stage.
    const w = Math.max(1, Math.round(this.stage.clientWidth / scale));
    const h = Math.max(1, Math.round(this.stage.clientHeight / scale));
    if (this.canvas.width !== w || this.canvas.height !== h) {
      this.canvas.width = w;
      this.canvas.height = h;
    }
    // Clanky's body centre, in canvas pixels. The avatar sits 4 px above the stage bottom.
    const cx = w / 2;
    const feet = h - 4 / scale;
    const image = this.ctx.createImageData(w, h);
    drawSteam(image, kind, t, cx, feet - 38);
    if (kind === "out") drawCog(image, t, cx + 4, feet - 80);
    this.ctx.putImageData(image, 0, 0);
  }
}

function put(image: ImageData, x: number, y: number, c: number[]) {
  const i = (y * image.width + x) * 4;
  image.data[i] = c[0];
  image.data[i + 1] = c[1];
  image.data[i + 2] = c[2];
  image.data[i + 3] = 255;
}

/** Whether a pixel survives the dissolve at `amount` (0 = all, 1 = none). */
const kept = (x: number, y: number, amount: number) => BAYER[(y & 3) * 4 + (x & 3)] >= amount * 16;

function drawSteam(image: ImageData, kind: Kind, t: number, cx: number, cy: number) {
  const timing = STEAM_TIMING[kind];
  const local = t - timing.start;
  if (local < 0 || t >= timing.end) return;
  const circles: { x: number; y: number; r: number }[] = [];
  const total = timing.end - timing.start;
  for (const puff of PUFFS) {
    const grow = span(local, puff.delay, puff.delay + 150);
    if (grow <= 0) continue;
    // Overshoot a little as it bursts; each puff then shrinks away on its own beat.
    const pop = grow < 1 ? easeOut(grow) * (1 + 0.15 * Math.sin(grow * Math.PI)) : 1;
    const fade = easeIn(span(t, timing.dissolve + puff.delay, timing.end - 50 + puff.delay));
    const r = puff.r * pop * (1 - fade);
    if (r < 1) continue;
    const drift = 0.3 + 0.7 * easeOut(span(local, puff.delay, total));
    circles.push({ x: cx + puff.x * drift, y: cy + puff.y * drift - 8 * drift, r });
  }
  if (!circles.length) return;
  const inside = (x: number, y: number) => circles.some((c) => (x - c.x) ** 2 + (y - c.y) ** 2 <= c.r * c.r);
  const x0 = Math.max(0, Math.floor(Math.min(...circles.map((c) => c.x - c.r)) - 1));
  const x1 = Math.min(image.width - 1, Math.ceil(Math.max(...circles.map((c) => c.x + c.r)) + 1));
  const y0 = Math.max(0, Math.floor(Math.min(...circles.map((c) => c.y - c.r)) - 1));
  const y1 = Math.min(image.height - 1, Math.ceil(Math.max(...circles.map((c) => c.y + c.r)) + 1));
  for (let y = y0; y <= y1; y++) {
    for (let x = x0; x <= x1; x++) {
      const px = x + 0.5;
      const py = y + 0.5;
      if (!inside(px, py)) continue;
      const edge = !inside(px - 1, py) || !inside(px + 1, py) || !inside(px, py - 1) || !inside(px, py + 1);
      if (edge) {
        put(image, x, y, OUTLINE);
        continue;
      }
      // Shade by the topmost puff under this pixel, lit from the top left.
      let top = circles[0];
      for (const c of circles) if ((px - c.x) ** 2 + (py - c.y) ** 2 <= c.r * c.r) top = c;
      const lx = (px - top.x) / top.r;
      const ly = (py - top.y) / top.r;
      const rim = Math.hypot(lx, ly);
      const side = lx + ly;
      put(image, x, y, rim > 0.5 && side < -0.55 ? STEAM_LIGHT : rim > 0.55 && side > 0.6 ? STEAM_SHADE : STEAM);
    }
  }
}

/** A small copper cog that pops off Clanky's hat and arcs away. */
function drawCog(image: ImageData, t: number, x0: number, y0: number) {
  const p = span(t, 230, OUT_MS);
  if (p <= 0 || p >= 1) return;
  const ms = (p * (OUT_MS - 230)) / 1000;
  // Thrown up and to the right, then falls.
  const cx = x0 + 70 * ms;
  const cy = y0 - 120 * ms + 260 * ms * ms;
  const rot = p * Math.PI * 1.5;
  const dissolve = span(t, 430, OUT_MS);
  const R = 4.6;
  const solid = (x: number, y: number) => {
    const dx = x - cx;
    const dy = y - cy;
    const r = Math.hypot(dx, dy);
    if (r < 1.3) return false; // axle hole
    if (r <= 3.2) return true;
    return r <= R && Math.cos(6 * (Math.atan2(dy, dx) - rot)) > 0.1;
  };
  for (let y = Math.floor(cy - R - 1); y <= Math.ceil(cy + R + 1); y++) {
    for (let x = Math.floor(cx - R - 1); x <= Math.ceil(cx + R + 1); x++) {
      if (x < 0 || y < 0 || x >= image.width || y >= image.height || !kept(x, y, dissolve)) continue;
      const px = x + 0.5;
      const py = y + 0.5;
      if (solid(px, py)) {
        const light = -(px - cx + py - cy);
        put(image, x, y, light > 1.5 ? COPPER_LIGHT : light < -2 ? COPPER_DARK : COPPER);
      } else if (solid(px - 1, py) || solid(px + 1, py) || solid(px, py - 1) || solid(px, py + 1)) {
        put(image, x, y, OUTLINE);
      }
    }
  }
}

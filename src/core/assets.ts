/**
 * Asset-register voor sprite-sets. Een set is een verzameling animaties met vaste framemaat.
 * Bronnen: een JSON-manifest met afbeeldingen (zie docs/SPRITES-MANIFEST.md) of code (placeholder).
 */
export interface SpriteAnimation {
  frames: number;
  fps: number;
  loop: boolean;
  /** Tekent frame `frame` (0-based) op (0,0) in een context van width × height. */
  drawFrame(ctx: CanvasRenderingContext2D, frame: number): void;
}

export interface SpriteSet {
  id: string;
  width: number;
  height: number;
  animations: Record<string, SpriteAnimation>;
}

export interface SpriteManifest {
  id: string;
  frameWidth: number;
  frameHeight: number;
  /** Standaard-fps voor animaties zonder eigen fps. */
  fps?: number;
  animations: Record<
    string,
    {
      /** Pad naar een PNG-strip of -raster, relatief aan het manifest. */
      src: string;
      frames: number;
      fps?: number;
      loop?: boolean;
      /** Aantal kolommen in het raster; standaard één rij (strip). */
      columns?: number;
    }
  >;
}

export function validateManifest(m: unknown): asserts m is SpriteManifest {
  const fail = (msg: string): never => {
    throw new Error(`Ongeldig sprite-manifest: ${msg}`);
  };
  if (!m || typeof m !== "object") fail("geen object");
  const x = m as Record<string, unknown>;
  if (typeof x.id !== "string" || !x.id) fail("id ontbreekt");
  for (const k of ["frameWidth", "frameHeight"]) {
    if (!Number.isInteger(x[k]) || (x[k] as number) <= 0) fail(`${k} moet een positief geheel getal zijn`);
  }
  if (!x.animations || typeof x.animations !== "object") fail("animations ontbreekt");
  for (const [name, a] of Object.entries(x.animations as Record<string, Record<string, unknown>>)) {
    if (typeof a?.src !== "string") fail(`animatie "${name}" mist src`);
    if (!Number.isInteger(a.frames) || (a.frames as number) <= 0) fail(`animatie "${name}" heeft geen geldig aantal frames`);
    const fps = a.fps ?? x.fps;
    if (typeof fps !== "number" || fps <= 0) fail(`animatie "${name}" heeft geen fps (ook geen standaard)`);
  }
}

/** Positie van een frame in de bronafbeelding. */
export function frameRect(frame: number, w: number, h: number, columns?: number) {
  const cols = columns && columns > 0 ? columns : Number.POSITIVE_INFINITY;
  const col = cols === Number.POSITIVE_INFINITY ? frame : frame % cols;
  const row = cols === Number.POSITIVE_INFINITY ? 0 : Math.floor(frame / cols);
  return { sx: col * w, sy: row * h, sw: w, sh: h };
}

function loadImage(url: string): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    const img = new Image();
    img.onload = () => resolve(img);
    img.onerror = () => reject(new Error(`Kan afbeelding niet laden: ${url}`));
    img.src = url;
  });
}

export async function loadSpriteSet(manifestUrl: string): Promise<SpriteSet> {
  const res = await fetch(manifestUrl);
  if (!res.ok) throw new Error(`Manifest niet gevonden: ${manifestUrl} (${res.status})`);
  const manifest: unknown = await res.json();
  validateManifest(manifest);
  const base = new URL(manifestUrl, location.href);
  const { frameWidth: w, frameHeight: h } = manifest;
  const animations: Record<string, SpriteAnimation> = {};
  await Promise.all(
    Object.entries(manifest.animations).map(async ([name, a]) => {
      const img = await loadImage(new URL(a.src, base).href);
      animations[name] = {
        frames: a.frames,
        fps: a.fps ?? manifest.fps!,
        loop: a.loop ?? true,
        drawFrame(ctx, frame) {
          const r = frameRect(frame, w, h, a.columns);
          ctx.drawImage(img, r.sx, r.sy, r.sw, r.sh, 0, 0, w, h);
        },
      };
    }),
  );
  return { id: manifest.id, width: w, height: h, animations };
}

type SpriteSource = SpriteSet | (() => Promise<SpriteSet>);

export class AssetRegistry {
  private sources = new Map<string, SpriteSource>();
  private cache = new Map<string, Promise<SpriteSet>>();

  /** Registreert een set direct of lui (alleen geladen bij eerste gebruik). */
  registerSpriteSet(id: string, source: SpriteSource): void {
    this.sources.set(id, source);
    this.cache.delete(id);
  }

  /** Registreert een set vanaf een manifest-URL, bijv. "sprites/clanky/manifest.json". */
  registerSpriteManifest(id: string, manifestUrl: string): void {
    this.registerSpriteSet(id, () => loadSpriteSet(manifestUrl));
  }

  hasSpriteSet(id: string): boolean {
    return this.sources.has(id);
  }

  spriteSet(id: string): Promise<SpriteSet> {
    const cached = this.cache.get(id);
    if (cached) return cached;
    const source = this.sources.get(id);
    if (!source) return Promise.reject(new Error(`Sprite-set "${id}" is niet geregistreerd.`));
    const p = typeof source === "function" ? source() : Promise.resolve(source);
    this.cache.set(id, p);
    p.catch(() => this.cache.delete(id));
    return p;
  }
}

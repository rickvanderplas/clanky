/** Bepaalt welk frame zichtbaar is op basis van verstreken tijd. Puur, dus testbaar. */
export function frameAt(elapsedMs: number, frames: number, fps: number, loop: boolean): number {
  if (frames <= 1 || elapsedMs <= 0) return 0;
  const raw = Math.floor((elapsedMs * fps) / 1000);
  return loop ? raw % frames : Math.min(raw, frames - 1);
}

import type { SpriteAnimation, SpriteSet } from "../../core";
import { STATUSES, type Status } from "../status";

const SIZE = 96;
const PX = 4; // 24 × 24 "pixels"

const FACE: Record<Status, string> = {
  idle: "#5fd3c6",
  thinking: "#8fb8ff",
  reading: "#8fb8ff",
  writing: "#8fb8ff",
  running: "#ffc65c",
  subagents: "#ffc65c",
  compacting: "#b9a7ff",
  needs_you: "#ff5c7a",
  error: "#ff5c3a",
  done: "#7be07b",
};

/** Eenvoudige robot in code, tot de echte sprites er zijn. */
function drawRobot(ctx: CanvasRenderingContext2D, status: Status, frame: number) {
  const bob = status === "idle" ? (frame % 2) : status === "done" ? -(frame % 2) * 2 : 0;
  const shake = status === "error" ? (frame % 2 ? 1 : -1) : 0;
  const px = (x: number, y: number, w: number, h: number, c: string) => {
    ctx.fillStyle = c;
    ctx.fillRect((x + shake) * PX, (y + bob) * PX, w * PX, h * PX);
  };
  const outline = "#1d1b18";
  const metal = "#b07a45";
  // antenne
  px(11, 2, 2, 3, outline);
  px(11, 1, 2, 1, frame % 2 && status !== "idle" ? FACE[status] : metal);
  // hoofd
  px(5, 5, 14, 10, outline);
  px(6, 6, 12, 8, metal);
  px(7, 7, 10, 6, outline);
  px(8, 8, 8, 4, FACE[status]);
  // ogen (knipperen bij idle frame 2)
  const blink = status === "idle" && frame === 2;
  px(9, 9, 2, blink ? 1 : 2, outline);
  px(13, 9, 2, blink ? 1 : 2, outline);
  // lijf
  px(7, 15, 10, 6, outline);
  px(8, 16, 8, 4, metal);
  // armen
  const wave = status === "needs_you" && frame % 2 ? -3 : 0;
  px(5, 16 + wave, 2, 4, outline);
  px(17, 16, 2, 4, outline);
  // voeten
  px(8, 21, 3, 2, outline);
  px(13, 21, 3, 2, outline);
}

export function createPlaceholderSet(): SpriteSet {
  const animations: Record<string, SpriteAnimation> = {};
  for (const status of STATUSES) {
    animations[status] = {
      frames: 4,
      fps: status === "idle" ? 2 : 6,
      loop: true,
      drawFrame: (ctx, frame) => drawRobot(ctx, status, frame),
    };
  }
  return { id: "placeholder", width: SIZE, height: SIZE, animations };
}

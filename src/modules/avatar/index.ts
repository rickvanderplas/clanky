import { defineModule } from "../../core";
import { STATUS_LABELS } from "../status";
import { createPlaceholderSet } from "./placeholder";
import { SpritePlayer } from "./player";

/**
 * Toont Clanky als geanimeerde sprite. De animatienaam is gelijk aan de status-id;
 * ontbreekt die in de set, dan valt de speler terug op "idle".
 *
 * Echte sprites: zet een manifest in assets/sprites/clanky/ (zie docs/SPRITES-MANIFEST.md).
 * Lukt laden niet, dan blijft de placeholder staan.
 */
export default defineModule({
  id: "avatar",
  name: "Avatar",
  description: "Geanimeerde Clanky-sprite die de huidige status volgt.",
  dependsOn: ["status"],
  async setup(ctx) {
    ctx.assets.registerSpriteSet("placeholder", createPlaceholderSet());
    if (!ctx.assets.hasSpriteSet("clanky")) {
      ctx.assets.registerSpriteManifest("clanky", "sprites/clanky/manifest.json");
    }

    const wanted = ctx.settings.get("spriteSet", "clanky");
    const set = await ctx.assets.spriteSet(wanted).catch((err) => {
      ctx.log.info(`Sprite-set "${wanted}" niet geladen, placeholder gebruikt.`, err instanceof Error ? err.message : err);
      return ctx.assets.spriteSet("placeholder");
    });

    const wrapper = document.createElement("div");
    const player = new SpritePlayer(set);
    const label = document.createElement("div");
    label.className = "clanky-label";
    wrapper.append(player.canvas, label);
    ctx.onDispose(ctx.ui.mount("stage", wrapper));
    ctx.onDispose(() => player.destroy());

    const status = ctx.services.get("status");
    const show = (s: ReturnType<typeof status.current>) => {
      player.play(s, "idle");
      label.textContent = STATUS_LABELS[s];
    };
    show(status.current());
    ctx.onDispose(ctx.events.on("status:changed", ({ status: s }) => show(s)));
  },
});

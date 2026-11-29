# Sprites aansluiten

De Rust-module `avatar` leest `assets/sprites/clanky/manifest.json` (meegebundeld als resource), valideert het en kiest per status de animatie. De webfrontend tekent alleen wat Rust aanlevert. Ontbreekt of faalt het manifest, dan toont de app een placeholder-robot.

## Manifest

```json
{
  "id": "clanky",
  "frameWidth": 96,
  "frameHeight": 96,
  "fps": 60,
  "animations": {
    "idle":      { "src": "idle.png", "frames": 60 },
    "thinking":  { "src": "thinking.png", "frames": 60, "columns": 10 },
    "done":      { "src": "done.png", "frames": 45, "loop": false }
  }
}
```

| Veld | Betekenis |
|---|---|
| `frameWidth`, `frameHeight` | Maat van één frame in pixels. |
| `fps` | Standaard voor elke animatie; per animatie te overschrijven. |
| `src` | PNG relatief aan het manifest: één rij frames (strip), of een raster met `columns` kolommen, links-boven naar rechts-onder. |
| `frames` | Aantal frames. |
| `loop` | Standaard `true`. Bij `false` blijft het laatste frame staan. |

## Animatienamen

De naam is gelijk aan de status: `idle`, `thinking`, `reading`, `writing`, `running`, `subagents`, `needs_you`, `done`, `error`, `compacting`. Ontbreekt een animatie, dan speelt `idle`. Extra animaties (bijv. `greeting`) mogen erin staan; die worden genegeerd tot een module ze gebruikt.

## Andere opbouw?

Het formaat staat in `crates/clanky-core/src/sprites.rs` (`SpriteManifest`). Paden met `..` of een leidende `/` worden geweigerd.

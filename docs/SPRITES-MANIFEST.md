# Sprites aansluiten

De `avatar`-module laadt `assets/sprites/clanky/manifest.json`. Ontbreekt dat bestand, dan toont hij de placeholder-robot. Een andere set kiezen kan met de instelling `spriteSet` van de module `avatar`.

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

De naam is gelijk aan de status: `idle`, `thinking`, `reading`, `writing`, `running`, `subagents`, `needs_you`, `done`, `error`, `compacting`. Ontbreekt een animatie, dan speelt `idle`.

## Andere opbouw?

Gebruikt een set een ander formaat, registreer hem dan in code met `ctx.assets.registerSpriteSet(id, async () => ({ ... }))` en een eigen `drawFrame` per animatie.

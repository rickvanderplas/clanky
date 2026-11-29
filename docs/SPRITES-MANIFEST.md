# Plugging in sprites

The Rust `avatar` module reads `assets/sprites/clanky/manifest.json` (bundled as a resource), validates it and picks the animation for each status. The web frontend only draws what Rust provides. If the manifest is missing or invalid, the app shows a placeholder robot.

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

| Field | Meaning |
|---|---|
| `frameWidth`, `frameHeight` | Size of one frame in pixels. |
| `fps` | Default for every animation; can be overridden per animation. |
| `src` | PNG relative to the manifest: a single row of frames (strip), or a grid with `columns` columns, top-left to bottom-right. |
| `frames` | Number of frames. |
| `loop` | Defaults to `true`. With `false` the last frame stays visible. |

## Animation names

The name equals the status id: `idle`, `thinking`, `reading`, `writing`, `running`, `subagents`, `needs_you`, `done`, `error`, `compacting`. If an animation is missing, `idle` plays. Extra animations (e.g. `greeting`) are allowed; they are ignored until a module uses them.

## Format

The format is defined in `crates/clanky-core/src/sprites.rs` (`SpriteManifest`). Paths containing `..` or starting with `/` are rejected.

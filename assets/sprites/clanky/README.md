# Clanky sprites

96 × 96 per frame, 60 fps, grid of 12 columns. Format: see `docs/SPRITES-MANIFEST.md`.

| File | Frames | Duration | Linked to status |
|---|---|---|---|
| `idle.png` | 180 | 3 s, loop | idle |
| `thinking.png` | 180 | 3 s, loop | thinking |
| `working.png` | 120 | 2 s, loop | reading, writing, running, subagents, compacting |
| `waiting.png` | 180 | 3 s, loop | needs_you |
| `success.png` | 90 | 1.5 s, once | done |
| `error.png` | 90 | 1.5 s, once | error |
| `greeting.png` | 54 | 0.9 s, once | not linked yet |
| `sleeping.png` | 180 | 3 s, loop | not linked yet |

Drawn without morphing: each animation uses one pose from `source/clanky-sheet.png`, with redrawn eyes and effects and motion in code. `greeting` switches pose at 10 fps like the source; the waves run at 60 fps.

Rebuild:

```
pip install -r tools/sprites/requirements.txt
python tools/sprites/build.py
```

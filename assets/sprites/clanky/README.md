# Clanky-sprites

96 × 96 per frame, 60 fps, raster van 12 kolommen. Formaat: zie `docs/SPRITES-MANIFEST.md`.

| Bestand | Frames | Duur | Gekoppeld aan status |
|---|---|---|---|
| `idle.png` | 180 | 3 s, loop | idle |
| `thinking.png` | 180 | 3 s, loop | thinking |
| `working.png` | 120 | 2 s, loop | reading, writing, running, subagents, compacting |
| `waiting.png` | 180 | 3 s, loop | needs_you |
| `success.png` | 90 | 1,5 s, eenmalig | done |
| `error.png` | 90 | 1,5 s, eenmalig | error |
| `greeting.png` | 54 | 0,9 s, eenmalig | nog niet gekoppeld |
| `sleeping.png` | 180 | 3 s, loop | nog niet gekoppeld |

Uitgetekend zonder morphing: per animatie een pose uit `source/clanky-sheet.png`, met opnieuw getekende ogen en effecten en beweging in code. `greeting` wisselt pose op 10 fps zoals de bron; de golfjes lopen op 60 fps.

Opnieuw bouwen:

```
pip install -r tools/sprites/requirements.txt
python tools/sprites/build.py
```

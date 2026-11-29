# Sprites

The sprites live in `assets/sprites/clanky/` (see its `README.md`) and are rebuilt with `tools/sprites/build.py` from `source/clanky-sheet.png`. How the app loads them: `../SPRITES-MANIFEST.md`.

## Specification

- Style: friendly pixel-art robot, readable at small sizes (shown at about 64-96 px).
- 96 × 96 px per frame, transparent background, robot centred with the feet at the same height in every frame.
- Limited palette and a dark outline, so it stays visible on any game background.
- One animation per status; the animation name equals the status id (see `STATUSES.md`).

## Animation descriptions

- **idle**: stands still, breathes lightly, blinks.
- **thinking**: hand to chin, antenna glows, a thought bubble.
- **reading / writing / running / subagents / compacting**: busy working (shared `working` animation for now).
- **needs_you**: waves one arm high, exclamation mark above the head, face screen lights up.
- **done**: jumps with both arms up, happy eyes.
- **error**: startles, crossed eyes, shakes.
- **sleeping** (not linked yet): eyes closed, a "z" floating up.
- **greeting** (not linked yet): waves hello.

## Quality checks

- No jumping or flickering between frames; align frames on the feet.
- If frames differ too much, use one pose per status and do the motion in code: bouncing, blinking, shaking, pulsing and separate effects (exclamation mark, check mark, "z").

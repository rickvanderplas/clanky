"""Builds Clanky's 60 fps sprites (96x96) from the source sheet.

No morphing: every animation uses one or more poses from the source sheet,
with redrawn eyes and effects and motion done in code (see anims.py).

Usage: python tools/sprites/build.py
"""
import json
import sys
import tempfile
from pathlib import Path

import cv2
import numpy as np

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import anim_idle  # noqa: E402
import anims  # noqa: E402
import kit  # noqa: E402
from extract_frames import main as extract  # noqa: E402

ROOT = HERE.parent.parent
SRC = ROOT / "assets/sprites/clanky/source/clanky-sheet.png"
OUT = ROOT / "assets/sprites/clanky"

# animation -> loops
SHEETS = {
    "idle": True, "working": True, "thinking": True, "waiting": True, "sleeping": True,
    "success": False, "error": False, "greeting": False,
}
# app status id -> animation
STATUS = {
    "idle": "idle", "thinking": "thinking", "reading": "working", "writing": "working",
    "running": "working", "subagents": "working", "compacting": "working",
    "needs_you": "waiting", "done": "success", "error": "error",
}


def main():
    with tempfile.TemporaryDirectory() as tmp:
        extract(SRC, Path(tmp))
        kit.FR = tmp
        manifest = {"id": "clanky", "frameWidth": kit.OUT, "frameHeight": kit.OUT, "fps": 60, "animations": {}}
        entries = {}
        for name, loop in SHEETS.items():
            if name == "idle":
                frames = anim_idle.render(cv2.imread(f"{tmp}/idle_00.png", cv2.IMREAD_UNCHANGED))
            else:
                frames = getattr(anims, name)()
            frames = [kit.to96(f) for f in frames]
            cv2.imwrite(str(OUT / f"{name}.png"), kit.sheet(frames, 12), [cv2.IMWRITE_PNG_COMPRESSION, 9])
            entries[name] = {"src": f"{name}.png", "frames": len(frames), "columns": 12, "loop": loop}
            print(f"{name}: {len(frames)} frames")
        for status, name in STATUS.items():
            manifest["animations"][status] = entries[name]
        for name in ("greeting", "sleeping"):  # extra, not mapped to a status yet
            manifest["animations"][name] = entries[name]
    (OUT / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")


if __name__ == "__main__":
    main()

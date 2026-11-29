"""Snijdt de Clanky-animatiesheet in losse, uitgelijnde RGBA-frames.

Bron: 8 rijen (animaties) x 9 kolommen (frames), kolompitch 160 px, met labels
in de linker 150 px. Elk pixel krijgt een cel toegewezen via de component
(robot of effect) waar het bij hoort, zodat effecten die over een celgrens
steken bij het juiste frame blijven. Rijen worden per animatie verankerd op de
voeten van frame 1, zodat de beweging binnen een rij behouden blijft.

Gebruik: python extract_frames.py <sheet.png> <uitvoermap>
"""
import json
import sys
from pathlib import Path

import cv2
import numpy as np

ANIMATIONS = ["idle", "working", "thinking", "success", "error", "waiting", "greeting", "sleeping"]
COLS = 9
PITCH_X = 160
COL0_X = 150  # linkergrens van kolom 0; effecten rechts van de robot horen bij die robot
LABEL_W = 150
# Grenzen tussen de rijen: midden tussen onderkant robot en bovenkant volgende robot.
ROW_EDGES = [0, 143, 272, 406, 534, 663, 787, 905, 1024]
CELL_W, CELL_H = 192, 160
BASELINE = 150  # y van de voeten in de uitvoercel
ALPHA_MIN = 8


def main(src: Path, out_dir: Path) -> None:
    im = cv2.imread(str(src), cv2.IMREAD_UNCHANGED)
    assert im is not None and im.shape[2] == 4, "verwacht een RGBA-PNG"
    H, W = im.shape[:2]
    a = im[..., 3].copy()
    a[:, :LABEL_W] = 0

    row_of_y = np.searchsorted(ROW_EDGES, np.arange(H), side="right") - 1
    n, lab, _, _ = cv2.connectedComponentsWithStats((a > ALPHA_MIN).astype(np.uint8), connectivity=8)

    cell = np.full((H, W), -1, np.int32)
    ys, xs = np.nonzero(lab)
    ids = lab[ys, xs]
    rows = row_of_y[ys]
    key = ids.astype(np.int64) * 16 + rows
    order = np.argsort(key)
    key, ys, xs, rows = key[order], ys[order], xs[order], rows[order]
    splits = np.flatnonzero(np.diff(key)) + 1
    for gy, gx, gr in zip(np.split(ys, splits), np.split(xs, splits), np.split(rows, splits)):
        col = int(np.clip((gx.mean() - COL0_X) // PITCH_X, 0, COLS - 1))
        cell[gy, gx] = gr[0] * COLS + col

    # Zachte randen en gloed (lage alpha) bij de dichtstbijzijnde cel voegen.
    for _ in range(6):
        todo = (cell < 0) & (a > 0)
        if not todo.any():
            break
        grown = cv2.dilate((cell + 1).astype(np.float32), np.ones((3, 3), np.uint8)).astype(np.int32) - 1
        upd = todo & (grown >= 0) & (row_of_y[:, None] == grown // COLS)
        cell[upd] = grown[upd]
    rest = (cell < 0) & (a > 0)
    ry, rx = np.nonzero(rest)
    cell[ry, rx] = row_of_y[ry] * COLS + np.clip((rx - COL0_X) // PITCH_X, 0, COLS - 1)

    meta = {"cell": [CELL_W, CELL_H], "baseline": BASELINE, "animations": {}}
    out_dir.mkdir(parents=True, exist_ok=True)
    for r, name in enumerate(ANIMATIONS):
        # Anker: voeten en horizontaal midden van de robot in frame 1 (alpha > 128).
        m0 = (cell == r * COLS) & (a > 128)
        y_idx, x_idx = np.nonzero(m0)
        foot_y = int(y_idx.max()) + 1
        hist = np.bincount(x_idx)
        mid_x = float((np.flatnonzero(hist > 20).min() + np.flatnonzero(hist > 20).max()) / 2)
        frames = []
        for c in range(COLS):
            sel = cell == r * COLS + c
            py, px = np.nonzero(sel)
            x0 = int(round(mid_x + c * PITCH_X - CELL_W / 2))
            y0 = foot_y - BASELINE
            frame = np.zeros((CELL_H, CELL_W, 4), np.uint8)
            sx0, sy0 = max(x0, 0), max(y0, 0)
            sx1, sy1 = min(x0 + CELL_W, W), min(y0 + CELL_H, H)
            patch = im[sy0:sy1, sx0:sx1].copy()
            patch[~sel[sy0:sy1, sx0:sx1]] = 0
            frame[sy0 - y0:sy1 - y0, sx0 - x0:sx1 - x0] = patch
            strong = sel & (a > 64)
            sy_, sx_ = np.nonzero(strong)
            clipped = {
                "outside_cell": int(((px < x0) | (px >= x0 + CELL_W) | (py < y0) | (py >= y0 + CELL_H)).sum()),
                "at_sheet_edge": bool(sx_.size and (sx_.max() >= W - 1 or sy_.max() >= H - 1)),
            }
            cv2.imwrite(str(out_dir / f"{name}_{c:02d}.png"), frame)
            frames.append({"col": c, **clipped})
        meta["animations"][name] = frames
    (out_dir / "frames.json").write_text(json.dumps(meta, indent=2))


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]))

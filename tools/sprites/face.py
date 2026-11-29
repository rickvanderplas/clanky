"""Gezichtsscherm van Clanky: originele ogen wegpoetsen en ogen opnieuw tekenen."""
import cv2
import numpy as np

SS = 8  # supersampling bij het tekenen

# BGR-kleuren, gemeten uit de bronsheet
HALO = (210, 95, 14)
EDGE = (235, 120, 25)
BODY = (252, 175, 60)
CORE = (252, 246, 200)


def screen_mask(img, box):
    x0, y0, x1, y1 = box
    b, g, r = [img[..., i].astype(int) for i in range(3)]
    dark = (r + g + b < 140) | ((b > r + 30) & (b > 50))
    m = np.zeros(img.shape[:2], np.uint8)
    m[y0:y1, x0:x1] = dark[y0:y1, x0:x1]
    # grootste samenhangende gebied = het scherm
    n, lab, st, _ = cv2.connectedComponentsWithStats(m, 4)
    i = 1 + int(np.argmax(st[1:, 4]))
    m = (lab == i).astype(np.uint8)
    m = cv2.morphologyEx(m, cv2.MORPH_CLOSE, np.ones((3, 3), np.uint8))
    return m


def clean_screen(img, box):
    """Verwijdert de getekende ogen; vult met de schermkleur eromheen."""
    out = img.copy()
    m = screen_mask(img, box)
    b, g, r = [img[..., i].astype(int) for i in range(3)]
    eyes = ((b > r + 25) & (b > 45) & (m > 0)).astype(np.uint8)
    eyes = cv2.dilate(eyes, np.ones((3, 3), np.uint8)) & m
    out[..., :3] = cv2.inpaint(np.ascontiguousarray(img[..., :3]), eyes, 4, cv2.INPAINT_TELEA)
    # zachte, licht gestructureerde vulling: iets blur binnen het gat
    blur = cv2.GaussianBlur(out[..., :3], (5, 5), 0)
    out[..., :3][eyes > 0] = blur[eyes > 0]
    return out, cv2.erode(m, np.ones((2, 2), np.uint8))


def _canvas(shape):
    h, w = shape[:2]
    return np.zeros((h * SS, w * SS, 4), np.float32)


def _over(dst, color, mask):
    a = mask[..., None]
    dst[..., :3] = dst[..., :3] * (1 - a) + np.array(color, np.float32) / 255 * a
    dst[..., 3:] = dst[..., 3:] * (1 - a) + a


def _rrect(shape_ss, cx, cy, w, h, r):
    m = np.zeros(shape_ss, np.uint8)
    x0, y0, x1, y1 = (cx - w / 2) * SS, (cy - h / 2) * SS, (cx + w / 2) * SS, (cy + h / 2) * SS
    r = max(0.5, min(r, w / 2, h / 2)) * SS
    rr = int(r)
    xi0, yi0, xi1, yi1 = int(x0), int(y0), int(x1), int(y1)
    cv2.rectangle(m, (xi0 + rr, yi0), (xi1 - rr, yi1), 255, -1)
    cv2.rectangle(m, (xi0, yi0 + rr), (xi1, yi1 - rr), 255, -1)
    for px, py in [(xi0 + rr, yi0 + rr), (xi1 - rr, yi0 + rr), (xi0 + rr, yi1 - rr), (xi1 - rr, yi1 - rr)]:
        cv2.circle(m, (px, py), rr, 255, -1)
    return m.astype(np.float32) / 255


def _arc(shape_ss, cx, cy, w, h, thick):
    """Omgekeerde U (blije ogen)."""
    m = np.zeros(shape_ss, np.uint8)
    cv2.ellipse(m, (int(cx * SS), int((cy + h / 2) * SS)), (int(w / 2 * SS), int(h * SS)), 0, 180, 360, 255,
                int(thick * SS), lineType=cv2.LINE_AA)
    return m.astype(np.float32) / 255


def eye_layer(shape, eyes, glow=1.0, box=None):
    """eyes: lijst van dicts {cx, cy, w, h, open (0..1), happy (0..1)}.
    box: (x0, y0, x1, y1) gebied waarbinnen getekend wordt (sneller)."""
    x0, y0, x1, y1 = box or (0, 0, shape[1], shape[0])
    c = _canvas((y1 - y0, x1 - x0))
    hs, ws = c.shape[:2]
    eyes = [dict(e, cx=e["cx"] - x0, cy=e["cy"] - y0) for e in eyes]
    for e in eyes:
        h = max(1.2, e["h"] * e.get("open", 1.0))
        cy = e["cy"] + (e["h"] - h) * 0.35  # oogleden sluiten iets naar beneden
        if e.get("happy", 0) > 0.5:
            body = _arc((hs, ws), e["cx"], e["cy"] - 1.5, e["w"] + 0.5, e["h"] * 0.6, 2.6)
            core = _arc((hs, ws), e["cx"] - 0.2, e["cy"] - 1.7, e["w"] - 0.3, e["h"] * 0.55, 1.0)
        else:
            body = _rrect((hs, ws), e["cx"], cy, e["w"], h, 1.6)
            core = _rrect((hs, ws), e["cx"] - e["w"] * 0.15, cy - 0.2, e["w"] * 0.55, max(0.6, h - 2.4), 1.2)
        halo = np.clip(cv2.GaussianBlur(body, (0, 0), 2.3 * SS) * 2.2, 0, 1) * 0.9 * glow
        edge = cv2.dilate(body, np.ones((SS, SS), np.uint8))
        _over(c, HALO, np.clip(halo, 0, 1))
        _over(c, EDGE, edge * 0.9)
        _over(c, BODY, body)
        _over(c, CORE, core * (0.85 + 0.15 * glow))
    small = cv2.resize(c, (x1 - x0, y1 - y0), interpolation=cv2.INTER_AREA)
    full = np.zeros((shape[0], shape[1], 4), np.float32)
    full[y0:y1, x0:x1] = small
    return full


def paint(base, layer, clip):
    out = base.astype(np.float32)
    a = layer[..., 3:] * clip[..., None]
    out[..., :3] = out[..., :3] * (1 - a) + layer[..., :3] * 255 * a
    return np.clip(out + 0.5, 0, 255).astype(np.uint8)

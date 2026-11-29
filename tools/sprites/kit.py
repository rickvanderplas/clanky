"""Gereedschap om Clanky-frames uit te tekenen: basis-pose, ogen en effecten."""
import sys
import cv2
import numpy as np
import face

FR = None  # map met gesneden bronframes; gezet door build.py
SS = 6


def ease(x):
    x = min(max(x, 0.0), 1.0)
    return x * x * (3 - 2 * x)


def ramp(f, a, b):
    return ease((f - a) / (b - a))


def sharpen(img, amount=0.7, sigma=0.8):
    f = img.astype(np.float32)
    al = f[..., 3:] / 255
    pm = f[..., :3] * al
    pm = pm + amount * (pm - cv2.GaussianBlur(pm, (0, 0), sigma))
    out = img.copy()
    out[..., :3] = np.clip(np.where(al > 0.01, pm / np.maximum(al, 0.01), 0) + 0.5, 0, 255).astype(np.uint8)
    return out


def load(name, c, main_only=True):
    img = cv2.imread(f'{FR}/{name}_{c:02d}.png', cv2.IMREAD_UNCHANGED)
    if main_only:
        m = (img[..., 3] > 16).astype(np.uint8)
        n, lab, st, _ = cv2.connectedComponentsWithStats(m, 8)
        i = 1 + int(np.argmax(st[1:, 4]))
        keep = cv2.dilate((lab == i).astype(np.uint8), np.ones((5, 5), np.uint8))
        img = img.copy()
        img[keep == 0] = 0
    return img


def find_eyes(img, box):
    """Blauwe oog-componenten binnen het scherm -> lijst (cx, cy, w, h)."""
    x0, y0, x1, y1 = box
    b, g, r = [img[y0:y1, x0:x1, i].astype(int) for i in range(3)]
    m = ((b > r + 60) & (b > 120)).astype(np.uint8)
    n, lab, st, cen = cv2.connectedComponentsWithStats(m, 8)
    eyes = [(cen[i][0] + x0, cen[i][1] + y0, st[i, 2], st[i, 3]) for i in range(1, n) if st[i, 4] > 6]
    return sorted(eyes)


def shift_region(img, y_split, dy, above=True):
    """Verschuift alles boven (of onder) y_split met dy pixels; schuift over de rest heen."""
    if dy == 0:
        return img
    layer = np.zeros_like(img)
    rest = img.copy()
    if above:
        part = img[:y_split]
        rest[:y_split] = 0
        lo = max(0, dy)
        layer[lo:y_split + dy] = part[lo - dy:]
    a = layer[..., 3:].astype(np.float32) / 255
    out = (layer.astype(np.float32) * a + rest.astype(np.float32) * (1 - a)).astype(np.uint8)
    out[..., 3] = np.maximum(layer[..., 3], rest[..., 3])
    return out


def translate(img, dx, dy):
    """Hele figuur verschuiven met hele pixels."""
    out = np.zeros_like(img)
    h, w = img.shape[:2]
    xs0, xd0 = max(0, -dx), max(0, dx)
    ys0, yd0 = max(0, -dy), max(0, dy)
    ww, hh = w - abs(dx), h - abs(dy)
    out[yd0:yd0 + hh, xd0:xd0 + ww] = img[ys0:ys0 + hh, xs0:xs0 + ww]
    return out


# ---------- effectenlaag (supersampled tekenen, dan verkleinen) ----------

class Layer:
    def __init__(self, shape):
        self.h, self.w = shape[:2]
        self.c = np.zeros((self.h * SS, self.w * SS, 4), np.float32)

    def _mask(self):
        return np.zeros((self.h * SS, self.w * SS), np.uint8)

    def put(self, mask, color, alpha=1.0):
        a = mask.astype(np.float32)[..., None] / 255 * alpha
        self.c[..., :3] = self.c[..., :3] * (1 - a) + np.array(color, np.float32) / 255 * a
        self.c[..., 3:] = self.c[..., 3:] * (1 - a) + a

    def glow(self, mask, color, sigma, alpha):
        g = cv2.GaussianBlur(mask.astype(np.float32), (0, 0), sigma * SS)
        g = np.clip(g * 1.5, 0, 255).astype(np.uint8)
        self.put(g, color, alpha)

    def poly(self, pts, color, alpha=1.0, outline=None, ow=1.0):
        m = self._mask()
        p = (np.array(pts, np.float32) * SS).astype(np.int32)
        cv2.fillPoly(m, [p], 255, cv2.LINE_AA)
        if outline is not None:
            o = cv2.dilate(m, np.ones((int(ow * SS * 2) + 1,) * 2, np.uint8))
            self.put(o, outline, alpha)
        self.put(m, color, alpha)
        return m

    def stroke(self, pts, color, width, alpha=1.0, outline=None, ow=1.0):
        m = self._mask()
        p = (np.array(pts, np.float32) * SS).astype(np.int32)
        cv2.polylines(m, [p], False, 255, max(1, int(width * SS)), cv2.LINE_AA)
        if outline is not None:
            o = self._mask()
            cv2.polylines(o, [p], False, 255, max(1, int((width + 2 * ow) * SS)), cv2.LINE_AA)
            self.put(o, outline, alpha)
        self.put(m, color, alpha)
        return m

    def dot(self, x, y, r, color, alpha=1.0, outline=None, ow=1.0):
        if outline is not None:
            m = self._mask()
            cv2.circle(m, (int(x * SS), int(y * SS)), int((r + ow) * SS), 255, -1, cv2.LINE_AA)
            self.put(m, outline, alpha)
        m = self._mask()
        cv2.circle(m, (int(x * SS), int(y * SS)), max(1, int(r * SS)), 255, -1, cv2.LINE_AA)
        self.put(m, color, alpha)
        return m

    def result(self):
        return cv2.resize(self.c, (self.w, self.h), interpolation=cv2.INTER_AREA)


def over(base, layer):
    """layer: float RGBA 0..1 (premultiplied-achtig via alpha-over)."""
    out = base.astype(np.float32) / 255
    a = layer[..., 3:]
    rgb = np.where(a > 1e-4, layer[..., :3] / np.maximum(a, 1e-4), 0)  # Layer is premultiplied
    oa = out[..., 3:]
    na = a + oa * (1 - a)
    out[..., :3] = np.where(na > 1e-4, (rgb * a + out[..., :3] * oa * (1 - a)) / np.maximum(na, 1e-4), 0)
    out[..., 3:] = na
    return np.clip(out * 255 + 0.5, 0, 255).astype(np.uint8)


def arc_pts(cx, cy, r, a0, a1, n=24):
    t = np.linspace(np.radians(a0), np.radians(a1), n)
    return np.stack([cx + r * np.cos(t), cy + r * np.sin(t)], 1)


# ---------- effecten ----------
INK = (28, 20, 18)


def question(L, x, y, s=1.0, alpha=1.0, color=(110, 84, 66)):
    pts = np.concatenate([arc_pts(x, y - 3 * s, 3 * s, 190, 400), [[x, y + 1.5 * s]]])
    L.stroke(pts, color, 1.8 * s, alpha, outline=INK, ow=0.6)
    L.dot(x, y + 4.2 * s, 1.1 * s, color, alpha, outline=INK, ow=0.6)


def exclaim(L, x, y, s=1.0, alpha=1.0, color=(36, 30, 214)):
    L.poly([[x - 1.6 * s, y - 7 * s], [x + 1.6 * s, y - 7 * s], [x + 0.8 * s, y + 2 * s], [x - 0.8 * s, y + 2 * s]],
           color, alpha, outline=(20, 10, 60), ow=0.6)
    L.dot(x, y + 4.6 * s, 1.3 * s, color, alpha, outline=(20, 10, 60), ow=0.6)


def warn(L, x, y, s=1.0, alpha=1.0):
    L.poly([[x, y - 6 * s], [x + 6.5 * s, y + 5 * s], [x - 6.5 * s, y + 5 * s]], (40, 30, 205), alpha,
           outline=(20, 10, 70), ow=0.6)
    L.poly([[x - 0.8 * s, y - 2.5 * s], [x + 0.8 * s, y - 2.5 * s], [x + 0.5 * s, y + 1.5 * s], [x - 0.5 * s, y + 1.5 * s]],
           (230, 235, 250), alpha)
    L.dot(x, y + 3.2 * s, 0.7 * s, (230, 235, 250), alpha)


def sparkle(L, x, y, s=1.0, alpha=1.0, rot=0.0):
    pts = []
    for k in range(8):
        r = (4.5 if k % 2 == 0 else 1.2) * s
        a = rot + k * np.pi / 4
        pts.append([x + r * np.cos(a), y + r * np.sin(a)])
    m = L.poly(pts, (40, 165, 248), alpha)
    L.glow(m, (40, 140, 240), 1.2, 0.35 * alpha)
    L.dot(x, y, 0.9 * s, (190, 240, 255), alpha)


def zee(L, x, y, s=1.0, alpha=1.0):
    pts = [[x - 2.5 * s, y - 2.5 * s], [x + 2.5 * s, y - 2.5 * s], [x - 2.5 * s, y + 2.5 * s], [x + 2.5 * s, y + 2.5 * s]]
    m = L.stroke(pts, (225, 135, 45), 1.4 * s, alpha)
    L.glow(m, (230, 120, 30), 1.5, 0.3 * alpha)


def puff(L, x, y, r, alpha):
    L.dot(x, y, r, (150, 150, 160), alpha * 0.8, outline=(60, 55, 55), ow=0.5)


def steam(L, x, y, r, alpha):
    m = L.dot(x, y, r, (215, 215, 222), alpha * 0.55)
    L.glow(m, (230, 230, 235), 1.0, alpha * 0.25)


def waves(L, x, y, s=1.0, alpha=1.0, color=(200, 185, 170)):
    for k in range(2):
        L.stroke(arc_pts(x + k * 3 * s, y, (3 + k * 1.5) * s, -50, 50, 12), color, 1.1 * s, alpha, outline=INK, ow=0.5)


def drop(L, x, y, s=1.0, alpha=1.0):
    L.poly([[x, y - 3 * s], [x + 1.8 * s, y + 0.5 * s], [x, y + 2.2 * s], [x - 1.8 * s, y + 0.5 * s]],
           (245, 205, 130), alpha, outline=(120, 60, 20), ow=0.5)


# ---------- schalen naar 96x96 ----------
OUT = 96
CROP = (16, 0, 176, 160)  # vierkant rond de robot in de 192x160-cel


def to96(img):
    x0, y0, x1, y1 = CROP
    f = img[y0:y1, x0:x1].astype(np.float32) / 255
    f[..., :3] *= f[..., 3:]
    s = cv2.resize(f, (OUT, OUT), interpolation=cv2.INTER_AREA)
    a = s[..., 3:]
    s[..., :3] = np.where(a > 1e-4, s[..., :3] / np.maximum(a, 1e-4), 0)
    return np.clip(s * 255 + 0.5, 0, 255).astype(np.uint8)


def sheet(frames, cols=12):
    h, w = frames[0].shape[:2]
    rows = -(-len(frames) // cols)
    s = np.zeros((rows * h, cols * w, 4), np.uint8)
    for i, f in enumerate(frames):
        r, c = divmod(i, cols)
        s[r * h:(r + 1) * h, c * w:(c + 1) * w] = f
    return s

import numpy as np, cv2, face, kit
from kit import ramp, ease, Layer, over


class Face:
    def __init__(self, img, w=7.5, h=13):
        e = kit.find_eyes(img, (60, 30, 150, 125))[:2]
        assert len(e) == 2, e
        xs = [v[0] for v in e]; ys = [v[1] for v in e]
        self.box = (int(min(xs)) - 14, int(min(ys)) - 14, int(max(xs)) + 12, int(max(ys)) + 14)
        self.clean, self.clip = face.clean_screen(img, self.box)
        self.E = [dict(cx=x, cy=y, w=w, h=h) for x, y, _, _ in e]
        self.neck = int(max(ys)) + 13

    def draw(self, dx=0, dy=0, open=1.0, happy=False, glow=1.0, w=None, h=None):
        eyes = [dict(e, cx=e["cx"] + dx, cy=e["cy"] + dy, open=max(open, 0.0), happy=1.0 if happy else 0.0,
                     **({"w": w} if w else {}), **({"h": h} if h else {})) for e in self.E]
        x0, y0, x1, y1 = self.box
        lay = face.eye_layer(self.clean.shape, eyes, glow, box=(x0 - 4, y0 - 4, x1 + 4, y1 + 4))
        return face.paint(self.clean, lay, self.clip)


def blink_curve(f, starts, close=4, hold=2, reopen=5):
    v = 1.0
    for a in starts:
        v = min(v, 1 - ramp(f, a, a + close) + ramp(f, a + close + hold, a + close + hold + reopen))
    return v


def breathe(img, neck, f, period=90):
    p = f % period
    return kit.shift_region(img, neck, 1 if period / 3 <= p < period * 5 / 6 else 0)


# ---------------- thinking ----------------
def thinking(n=180):
    base = kit.load('thinking', 0)
    F = Face(base)
    out = []
    for f in range(n):
        look = ramp(f, 0, 1)  # looks up and to the right
        op = blink_curve(f, [60, 150]) * 0.9
        im = F.draw(dx=1.4, dy=-1.2, open=op, glow=0.9 + 0.1 * np.sin(f / n * 4 * np.pi))
        im = breathe(im, F.neck, f)
        L = Layer(im.shape)
        for k, off in enumerate([0]):
            t = (f % 90) / 90.0  # one question mark every 1.5 s
            if t > 0.95: continue
            s = (0.6 + 0.5 * ease(t / 0.12)) if t < 0.12 else 1.1 - 0.1 * ease((t - 0.12) / 0.1)
            a = ease(t / 0.08) * (1 - ease((t - 0.75) / 0.2))
            x = 147 + 3 * np.sin(t * 2 * np.pi) + 9 * k
            y = 64 - 34 * t
            kit.question(L, x, y, s * (1.9 if k == 0 else 1.4), a)
        out.append(over(im, L.result()))
    return out


# ---------------- waiting ----------------
def waiting(n=180):
    base = kit.load('waiting', 0)
    F = Face(base)
    out = []
    for f in range(n):
        down = 1 - ramp(f, 100, 108) + ramp(f, 140, 148)  # looks at the watch, briefly looks up
        op = blink_curve(f, [40, 120, 170])
        im = F.draw(dx=1.5 * down, dy=1.8 * down, open=op * (0.85 + 0.15 * (1 - down)))
        im = breathe(im, F.neck, f)
        L = Layer(im.shape)
        # glint on the watch
        t = (f % 90) / 90
        if t < 0.25:
            s = np.sin(t / 0.25 * np.pi)
            kit.sparkle(L, 128, 116, 1.1 * s + 0.05, 0.9 * s, rot=t * 3)
        out.append(over(im, L.result()))
    return out


# ---------------- working ----------------
def working(n=120):
    base = kit.load('working', 0)
    base[95:110, 131:155] = 0  # remove the source smoke curl; it is redrawn below
    F = Face(base, w=9, h=4.5)
    out = []
    for f in range(n):
        scan = 1.2 * np.sin(f / n * 2 * np.pi)
        op = blink_curve(f, [70], close=3, hold=1, reopen=4)
        im = F.draw(dx=scan, dy=0, open=op)
        # typing: hands alternately move down
        beat = (f // 5) % 4
        if beat == 1:
            im = shift_box(im, (62, 120, 82, 142), 2)
        elif beat == 3:
            im = shift_box(im, (82, 124, 100, 142), 2)
        L = Layer(im.shape)
        for k in range(3):
            t = ((f + k * 40) % 120) / 120
            a = np.sin(t * np.pi) * 0.75
            kit.steam(L, 144 + 6 * t + 2 * np.sin(t * 8), 106 - 30 * t, 2.2 + 3.5 * t, a)
        out.append(over(im, L.result()))
    return out


def shift_box(img, box, dy):
    x0, y0, x1, y1 = box
    out = img.copy()
    patch = img[y0:y1, x0:x1]
    dst = out[y0 + dy:y1 + dy, x0:x1].astype(np.float32)
    a = patch[..., 3:].astype(np.float32) / 255
    dst[..., :3] = patch[..., :3] * a + dst[..., :3] * (1 - a)
    dst[..., 3] = np.maximum(dst[..., 3], patch[..., 3])
    out[y0 + dy:y1 + dy, x0:x1] = dst.astype(np.uint8)
    return out


# ---------------- success ----------------
def success(n=90):
    base = kit.load('success', 4)
    F = Face(base)
    stars = [(52, 60, 0, 1.0), (140, 48, 4, 1.1), (147, 66, 10, 0.8), (44, 80, 14, 0.9), (135, 30, 20, 0.7)]
    out = []
    for f in range(n):
        im = F.draw(happy=True, glow=1.0)
        # hop: crouch, jump, land
        if f < 8: dy = round(2 * ramp(f, 0, 8))
        elif f < 30: dy = round(2 - 9 * np.sin((f - 8) / 22 * np.pi))
        elif f < 40: dy = round(1.5 * np.sin((f - 30) / 10 * np.pi))
        else: dy = 0
        im = kit.translate(im, 0, int(dy))
        L = Layer(im.shape)
        for x, y, start, s in stars:
            t = f - start
            if t < 0: continue
            pop = 1.25 * ease(t / 8) - 0.25 * ease((t - 8) / 8)
            tw = 0.85 + 0.15 * np.sin(f * 0.25 + x)
            kit.sparkle(L, x, y, 1.7 * s * pop * tw, 1.0, rot=0.02 * f)
        out.append(over(im, L.result()))
    return out


# ---------------- error ----------------
def error(n=90):
    base = kit.load('error', 0)
    F = Face(base)
    out = []
    for f in range(n):
        shock = 1 - ramp(f, 6, 20)
        im = F.draw(open=1.0, w=8.5 - 2.5 * shock, h=13 - 3 * shock, glow=1.0)
        decay = 1 - ramp(f, 4, 40)
        dx = int(round(3 * np.sin(f * 1.1) * decay)) if f >= 4 else 0
        im = kit.translate(im, dx, 0)
        L = Layer(im.shape)
        pe = 1.35 * ease(f / 6) - 0.35 * ease((f - 6) / 6)
        if f > 0: kit.exclaim(L, 141 + dx * 0.5, 46, pe * 2.0)
        pt = 1.3 * ease((f - 10) / 7) - 0.3 * ease((f - 17) / 6)
        if f > 10:
            pulse = 0.85 + 0.15 * np.sin((f - 10) * 0.35)
            kit.warn(L, 146, 102, pt * 1.9, pulse)
        if 10 <= f < 60:
            t = (f - 10) / 50
            pass
        out.append(over(im, L.result()))
    return out


# ---------------- sleeping ----------------
def sleeping(n=180):
    base = kit.load('sleeping', 6)
    out = []
    for f in range(n):
        p = f % 90
        dy = 1 if 30 <= p < 75 else 0
        im = kit.shift_region(base, 118, dy)  # hat and head sink on the exhale
        L = Layer(im.shape)
        for k in range(3):
            t = ((f + k * 60) % 180) / 180
            a = ease(t / 0.15) * (1 - ease((t - 0.7) / 0.3))
            kit.zee(L, 122 + 32 * t + 3 * np.sin(t * 7), 104 - 56 * t, 1.2 + 1.2 * t, a)
        out.append(over(im, L.result()))
    return out


# ---------------- greeting ----------------
def greeting():
    """Pose-to-pose from the source (10 fps); the '))' effect is drawn smoothly at 60 fps."""
    keys = [kit.load('greeting', c) for c in range(9)]
    out = []
    for c, img in enumerate(keys):
        for k in range(6):
            f = c * 6 + k
            L = Layer(img.shape)
            if c >= 3:
                t = ((f - 18) % 24) / 24
                a = np.sin(t * np.pi)
                kit.waves(L, 150 + 4 * t, 72, 1.8 + 0.4 * t, a * 0.9)
            out.append(over(img, L.result()))
    return out

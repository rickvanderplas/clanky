import cv2, numpy as np, face

def ease(x): x = min(max(x, 0.0), 1.0); return x * x * (3 - 2 * x)
def ramp(f, a, b): return ease((f - a) / (b - a))

def shift_head(img, neck_y, dy):
    if dy == 0: return img
    out = img.copy()
    head = img[:neck_y]
    out[dy:neck_y + dy] = np.where(head[..., 3:] > 0, head, out[dy:neck_y + dy]) if dy > 0 else head
    if dy > 0:
        # bovenrand vrijmaken waar het hoofd vandaan schoof
        top = img[:neck_y].copy()
        out[:dy] = 0
        # samengesteld: hoofd over romp
        layer = np.zeros_like(img); layer[dy:neck_y + dy] = head
        body = img.copy(); body[:neck_y] = 0
        a = layer[..., 3:].astype(np.float32) / 255
        out = (layer.astype(np.float32) * a + body.astype(np.float32) * (1 - a)).astype(np.uint8)
        out[..., 3] = np.maximum(layer[..., 3], body[..., 3])
    return out

def sharpen(img, amount=0.7, sigma=0.8):
    """Unsharp mask op premultiplied kleur, alpha ongemoeid op de randen na."""
    f = img.astype(np.float32)
    al = f[..., 3:] / 255
    pm = f[..., :3] * al
    blur = cv2.GaussianBlur(pm, (0, 0), sigma)
    pm = pm + amount * (pm - blur)
    out = img.copy()
    rgb = np.where(al > 0.01, pm / np.maximum(al, 0.01), 0)
    out[..., :3] = np.clip(rgb + 0.5, 0, 255).astype(np.uint8)
    return out

def render(src, n=180):
    # (verscherpen teruggedraaid op verzoek)
    clean, clip = face.clean_screen(src, (84, 60, 125, 90))
    E = [dict(cx=95.5, cy=76, w=7.5, h=13), dict(cx=115.5, cy=73.5, w=7, h=12.5)]
    frames = []
    for f in range(n):
        # knipperen
        def blink(a): return 1 - ramp(f, a, a + 4) + ramp(f, a + 6, a + 11)
        op = min(blink(46), 1.0)
        happy = 120 <= f < 170
        if 120 <= f < 126: op = 1 - ramp(f, 120, 124)
        if 123 <= f < 170: op = 1.0
        if 166 <= f < 180: op = min(1.0, 1 - ramp(f, 166, 169) + ramp(f, 171, 176)); happy = f < 169
        look = 1.3 * (ramp(f, 68, 78) - ramp(f, 98, 108))
        glow = 0.88 + 0.12 * np.sin(f / n * 2 * np.pi * 2)
        eyes = [dict(e, cx=e["cx"] + look, open=max(op, 0.0), happy=1.0 if happy and op > 0.6 else 0.0) for e in E]
        breath = f % 90
        dy = 1 if 30 <= breath < 75 else 0
        im = face.paint(clean, face.eye_layer(src.shape, eyes, glow, box=(80, 56, 130, 94)), clip)
        frames.append(shift_head(im, 89, dy))
    return frames

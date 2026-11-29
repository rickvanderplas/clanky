"""Render the animated README hero: Clanky's idle loop on an anthracite plate with a copper rim.

Usage: python tools/sprites/readme_hero.py [sprite.png] [out.png]
Defaults: assets/sprites/clanky/idle.png -> docs/assets/clanky-hero.png (APNG, 60 fps).
"""
import sys
from PIL import Image, ImageDraw
args = sys.argv[1:] + [None, None]
src = args[0] or 'assets/sprites/clanky/idle.png'
out = args[1] or 'docs/assets/clanky-hero.png'
W = H = 124; R = 22; SS = 4
def plate():
    big = Image.new('RGBA', (W*SS, H*SS), (0,0,0,0))
    d = ImageDraw.Draw(big)
    d.rounded_rectangle((0,0,W*SS-1,H*SS-1), R*SS, fill=(0x5A,0x4A,0x3F,255))  # rim base
    d.rounded_rectangle((SS,SS,W*SS-1-SS,H*SS-1-SS), (R-1)*SS, fill=(0x2E,0x28,0x26,255))
    p = big.resize((W,H), Image.LANCZOS)
    # copper wash bottom-right, inside the plate only
    wash = Image.new('RGBA', (W,H)); px = wash.load()
    for y in range(H):
        for x in range(W):
            t = max(0.0, ((x+y)/(W+H-2) - 0.45)/0.55)
            px[x,y] = (0xC6,0x7B,0x4B,int(255*0.22*t*t))
    inner = Image.new('L',(W*SS,H*SS),0)
    ImageDraw.Draw(inner).rounded_rectangle((SS,SS,W*SS-1-SS,H*SS-1-SS),(R-1)*SS,fill=255)
    inner = inner.resize((W,H),Image.LANCZOS)
    wash.putalpha(Image.composite(wash.getchannel('A'), Image.new('L',(W,H),0), inner))
    p.alpha_composite(wash)
    # copper top edge highlight
    rim = Image.new('RGBA',(W*SS,H*SS))
    ImageDraw.Draw(rim).rounded_rectangle((0,0,W*SS-1,H*SS-1),R*SS,outline=(0xC6,0x7B,0x4B,150),width=SS)
    p.alpha_composite(rim.resize((W,H),Image.LANCZOS))
    return p
sheet = Image.open(src).convert('RGBA')
base = plate(); frames = []
for i in range(180):
    c, r = i % 12, i // 12
    f = sheet.crop((c*96, r*96, c*96+96, r*96+96))
    fr = base.copy(); fr.alpha_composite(f, ((W-96)//2, (H-96)//2 - 2))
    frames.append(fr)
frames[0].save(out, save_all=True, append_images=frames[1:], duration=1000/60, loop=0, disposal=0, blend=0, optimize=True)

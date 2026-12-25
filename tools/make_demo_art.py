"""Original artwork for the README screenshots and demo: nothing here is anyone's photo.

    python tools/make_demo_art.py <folder>
"""
import sys
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFilter

W, H = 2400, 1600
out = Path(sys.argv[1])
out.mkdir(parents=True, exist_ok=True)
rng = np.random.default_rng(7)


def rgb(hex_):
    return np.array([(hex_ >> 16) & 255, (hex_ >> 8) & 255, hex_ & 255], np.float32)


def sky(stops):
    """A vertical gradient through (position, colour) stops."""
    y = np.linspace(0, 1, H)
    cols = np.stack([np.interp(y, [p for p, _ in stops], [rgb(c)[i] for _, c in stops]) for i in range(3)], 1)
    return np.repeat(cols[:, None, :], W, 1).astype(np.float32)


def noise(rough=0.55, octaves=7, base=4):
    """One line of fractal noise in -1..1, as wide as the picture."""
    x = np.linspace(0, 1, W)
    y, amp = np.zeros(W), 1.0
    for o in range(octaves):
        n = base * 2 ** o + 1
        y += np.interp(x, np.linspace(0, 1, n), rng.uniform(-1, 1, n)) * amp
        amp *= rough
    return y / np.abs(y).max()


def below(img, ridge, colour, haze=None, depth=260.0):
    """Paints everything under a ridge line, fading towards the haze colour further down."""
    yy = np.arange(H)[:, None]
    cover = np.clip(yy - ridge[None, :] + 0.5, 0, 1)[..., None]
    fill = np.broadcast_to(rgb(colour), img.shape)
    if haze is not None:
        t = np.clip((yy - ridge[None, :]) / depth, 0, 1)[..., None]
        fill = fill * (1 - t) + rgb(haze) * t
    return img * (1 - cover) + fill * cover


def glow(img, cx, cy, radius, colour, strength=1.0, disc=0):
    yy, xx = np.mgrid[0:H, 0:W]
    d = np.hypot(xx - cx, yy - cy)
    img = img + rgb(colour) * (np.exp(-(d / radius) ** 2) * strength)[..., None]
    if disc:
        a = np.clip(disc - d + 0.5, 0, 1)[..., None]
        img = img * (1 - a) + rgb(0xFFF1D0) * a
    return img


def stars(img, n, bottom):
    for x, y, b in zip(rng.integers(2, W - 2, n), rng.integers(2, bottom, n), rng.uniform(0.15, 1, n) ** 2):
        img[y:y + 2, x:x + 2] += 235 * b
    return img


def save(img, name):
    grain = rng.normal(0, 1.4, (H, W, 1))
    Image.fromarray(np.clip(img + grain, 0, 255).astype(np.uint8)).save(out / name, quality=93, subsampling=0)


# Alpine dusk
img = sky([(0, 0x14163A), (0.38, 0x4B3B73), (0.62, 0xC9637A), (0.76, 0xF7A66B), (1, 0xFFD39A)])
img = stars(img, 500, 500)
img = glow(img, 1580, 930, 330, 0x8A4A20, 1.0, disc=105)
for base, amp, col, haze in [(940, 190, 0x8D5A86, 0xD98B86), (1060, 210, 0x5E4274, 0x9D6585), (1220, 170, 0x36294F, 0x57406A), (1400, 130, 0x17122A, None)]:
    img = below(img, base + noise(0.56, base=3) * amp, col, haze)
save(img, 'Alpine dusk.jpg')

# Aurora
img = sky([(0, 0x02050F), (0.6, 0x08213A), (1, 0x123A4A)])
img = stars(img, 1600, 1000)
yy, xx = np.mgrid[0:H, 0:W]
for cy, amp, col, k, ph, s in [(520, 150, 0x2BFFA0, 2.1, 0.4, 0.75), (430, 110, 0x35C9FF, 3.0, 2.0, 0.45), (340, 130, 0xB45CFF, 1.6, 4.1, 0.40)]:
    path = cy + amp * np.sin(xx / W * np.pi * k + ph) + 50 * np.sin(xx / W * 17 + ph)
    d = yy - path
    band = np.where(d < 0, np.exp(-(d / 260) ** 2), np.exp(-(d / 60) ** 2))
    streak = 0.62 + 0.38 * np.interp(np.linspace(0, 1, W), np.linspace(0, 1, 140), rng.uniform(0, 1, 140))
    img = img + rgb(col) * (band * streak[None, :] * s)[..., None]
img = below(img, 1080 + noise(0.58, base=4) * 210, 0x0B1B2C, 0x1C3C50)
img = below(img, 1330 + noise(0.5, base=3) * 80, 0x9FC4D6, 0x2A4660, 300)
save(img, 'Aurora.jpg')

# Desert dunes
img = sky([(0, 0x2E6FA8), (0.45, 0x9CC3D5), (0.62, 0xF6D9AE), (1, 0xF3C084)])
img = glow(img, 520, 470, 250, 0x6A4A18, 1.0, disc=80)
x = np.linspace(0, 1, W)
for base, amp, k, ph, lit, shade in [(930, 90, 1.3, 0.3, 0xE9A766, 0xC47A4A), (1070, 140, 1.0, 2.2, 0xD98A4B, 0x9C4F32), (1260, 170, 0.8, 4.4, 0xC06A35, 0x6E2F22), (1480, 120, 1.1, 1.1, 0x8A3F24, 0x3D1A16)]:
    ridge = base + amp * np.sin(x * np.pi * 2 * k + ph) + 18 * noise(0.4, 4)
    img = below(img, ridge, lit, shade, 340)
save(img, 'Desert dunes.jpg')

# Misty forest
img = sky([(0, 0xA9C2C4), (0.5, 0xD5E0DC), (1, 0xE7EBE4)])
img = glow(img, 1700, 380, 420, 0x30301C, 1.0)
for i, (base, size, col) in enumerate([(820, 150, 0x93ABA7), (1010, 230, 0x6C8985), (1220, 330, 0x47655F), (1470, 470, 0x24403A), (1760, 640, 0x10241F)]):
    mask = Image.new('L', (W, H), 0)
    d = ImageDraw.Draw(mask)
    ground = base + noise(0.5, 4) * 70
    for cx in np.arange(-60, W + 60, size * 0.2):
        cx += rng.uniform(-size * 0.08, size * 0.08)
        foot = float(np.interp(cx, np.arange(W), ground))
        tall = size * rng.uniform(0.65, 1.15)
        for tier in range(7):
            t = tier / 7
            top = foot - tall + tall * t * 0.86
            half = size * 0.17 * (0.25 + t)
            d.polygon([(cx, top), (cx - half, top + tall * 0.24), (cx + half, top + tall * 0.24)], fill=255)
    d.polygon([(0, H)] + [(int(px), float(ground[px])) for px in range(0, W, 8)] + [(W, H)], fill=255)
    a = np.asarray(mask.filter(ImageFilter.GaussianBlur(1)), np.float32)[..., None] / 255
    img = img * (1 - a) + rgb(col) * a
    fog = np.exp(-((np.arange(H) - base - 40) / 90.0) ** 2)[:, None, None] * (0.55 - i * 0.09)
    img = img * (1 - fog) + rgb(0xDCE6E1) * fog
save(img, 'Misty forest.jpg')

# Ocean sunset
img = sky([(0, 0x231A4D), (0.3, 0x813A6B), (0.52, 0xF0705A), (0.62, 0xFFC76B), (1, 0xFFC76B)])
img = glow(img, 1200, 900, 380, 0x7A3A10, 1.0, disc=170)
sea = 990
depth = np.linspace(0, 1, H - sea)[:, None, None]
water = rgb(0x9A4A63) * (1 - depth) + rgb(0x0C0F2C) * depth
img[sea:] = np.repeat(water, W, 1)
for y in range(sea + 4, H, 7):
    spread = 90 + (y - sea) * 0.55
    for _ in range(int(7 + (y - sea) / 40)):
        cx = 1200 + rng.normal(0, spread * 0.6)
        half = rng.uniform(12, 70) * (0.6 + (y - sea) / 600)
        fade = np.exp(-((cx - 1200) / (spread * 1.3)) ** 2)
        a, b = int(max(cx - half, 0)), int(min(cx + half, W))
        if b > a:
            img[y:y + 3, a:b] = img[y:y + 3, a:b] * (1 - fade) + rgb(0xFFD58A) * fade
save(img, 'Ocean sunset.jpg')

# Orbit: a short loop, for the pause and frame-step controls.
frames = []
for i in range(48):
    t = i / 48 * 2 * np.pi
    im = Image.new('RGB', (1440, 960), (9, 10, 20))
    d = ImageDraw.Draw(im)
    for r, speed, size, col in [(170, 3, 20, (96, 205, 255)), (290, 2, 30, (167, 139, 250)), (420, 1, 44, (251, 146, 60))]:
        d.ellipse([720 - r, 480 - r, 720 + r, 480 + r], outline=(44, 48, 72), width=3)
        for tail in range(14, -1, -1):
            a = t * speed - tail * 0.045
            f = 1 - tail / 16
            s = size * f
            x, y = 720 + r * np.cos(a), 480 + r * np.sin(a)
            d.ellipse([x - s, y - s, x + s, y + s], fill=tuple(int(c * f ** 2 + 12) for c in col))
    d.ellipse([650, 410, 790, 550], fill=(255, 214, 110))
    frames.append(im.resize((960, 640), Image.LANCZOS))
frames[0].save(out / 'Orbit.gif', save_all=True, append_images=frames[1:], duration=40, loop=0)
print('wrote', sorted(p.name for p in out.iterdir()))

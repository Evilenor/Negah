"""Before/after pictures of the editor, produced by the editor's own code.

    python tools/make_showcase.py

Needs Pillow, numpy and rustc. Writes docs/media/enhance.webp and remove.webp.
"""
import subprocess
import sys
import tempfile
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFont

ROOT = Path(__file__).resolve().parent.parent
MEDIA = ROOT / 'docs' / 'media'
W, H = 636, 424


def run(exe, work, mode, picture, *extra):
    rgb = np.asarray(picture)
    np.dstack([rgb[..., ::-1], np.full(rgb.shape[:2], 255, np.uint8)]).tofile(work / 'in.raw')
    subprocess.run([exe, mode, work / 'in.raw', work / 'out.raw', str(picture.width),
                    str(picture.height), *map(str, extra)], check=True)
    out = np.fromfile(work / 'out.raw', np.uint8).reshape(picture.height, picture.width, 4)
    return Image.fromarray(out[..., 2::-1].copy())


def balloon(picture, cx, cy, r):
    """Something to remove: a hot-air balloon that was never in the scene."""
    im = picture.copy()
    d = ImageDraw.Draw(im)
    d.ellipse([cx - r, cy - r * 1.15, cx + r, cy + r], fill=(214, 58, 52))
    d.ellipse([cx - r * 0.45, cy - r * 1.15, cx + r * 0.45, cy + r], fill=(236, 120, 60))
    for side in (-1, 1):
        d.line([cx + side * r * 0.55, cy + r * 0.8, cx + side * r * 0.18, cy + r * 1.55],
               fill=(60, 40, 30), width=5)
    d.rectangle([cx - r * 0.22, cy + r * 1.5, cx + r * 0.22, cy + r * 1.85], fill=(74, 47, 30))
    return im


def pair(before, after, label, name):
    sheet = Image.new('RGBA', (W * 2 + 8, H), (0, 0, 0, 0))
    font = ImageFont.load_default(size=20)
    for i, (picture, text) in enumerate([(before, 'Before'), (after, label)]):
        panel = picture.resize((W, H), Image.LANCZOS)
        d = ImageDraw.Draw(panel, 'RGBA')
        d.rounded_rectangle([14, H - 50, 42 + d.textlength(text, font=font), H - 14], 18, fill=(0, 0, 0, 170))
        d.text((28, H - 32), text, font=font, fill=(255, 255, 255), anchor='lm')
        sheet.paste(panel, (i * (W + 8), 0))
    sheet.save(MEDIA / name, quality=90, method=6)


with tempfile.TemporaryDirectory() as tmp:
    work = Path(tmp)
    art = work / 'art'
    subprocess.run([sys.executable, ROOT / 'tools' / 'make_demo_art.py', art], check=True)
    exe = work / 'showcase.exe'
    subprocess.run(['rustc', '--edition', '2021', '-C', 'opt-level=3', '-A', 'warnings', '-o', exe,
                    ROOT / 'tools' / 'showcase.rs'], check=True)

    # Enhance: a deliberately flat, hazy copy of the sunset.
    sunset = Image.open(art / 'Ocean sunset.jpg').convert('RGB')
    flat = Image.fromarray((np.asarray(sunset, np.float32) * 0.46 + 46).astype(np.uint8))
    pair(flat, run(exe, work, 'enhance', flat), 'One click: Enhance', 'enhance.webp')

    # Remove object: the stroke covers the balloon the way a hand would paint over it.
    forest = Image.open(art / 'Misty forest.jpg').convert('RGB')
    cx, cy, r = 760, 760, 120
    marked = balloon(forest, cx, cy, r)
    stroke = (r * 1.15 * 1.12, cx, cy - r * 0.1, cx, cy + r * 0.9, cx, cy + r * 1.55)
    pair(marked, run(exe, work, 'remove', marked, *stroke), 'Remove object', 'remove.webp')

print('wrote', MEDIA / 'enhance.webp', MEDIA / 'remove.webp')

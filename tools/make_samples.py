"""Makes one test picture per supported format (used by CI)."""
import os
import sys

from PIL import Image, ImageDraw

out = sys.argv[1]
os.makedirs(out, exist_ok=True)


def art(red):
    im = Image.new("RGB", (1600, 1000))
    d = ImageDraw.Draw(im)
    for y in range(1000):
        d.line([(0, y), (1600, y)], fill=(red, 60 + y // 8, 200 - y // 8))
    d.ellipse([1100, 150, 1350, 400], fill=(255, 210, 90))
    d.polygon([(0, 1000), (500, 450), (1000, 1000)], fill=(30, 60, 70))
    d.polygon([(600, 1000), (1150, 550), (1600, 1000)], fill=(20, 45, 55))
    return im


base = art(60)
for ext in ("jpg", "png", "bmp", "tiff", "webp", "tga", "ppm", "ico", "gif"):
    # Windows icons must be RGBA.
    (base.convert("RGBA") if ext == "ico" else base).save(f"{out}/photo.{ext}")

frames = [art(h) for h in (40, 120, 200)]
for ext in ("gif", "webp", "png"):
    frames[0].save(f"{out}/animated.{ext}", save_all=True, append_images=frames[1:], duration=200, loop=0)

with open(f"{out}/vector.svg", "w") as f:
    f.write('<svg xmlns="http://www.w3.org/2000/svg" width="320" height="200">'
            '<rect width="320" height="200" fill="#256"/><circle cx="160" cy="100" r="70" fill="#fc5"/></svg>')

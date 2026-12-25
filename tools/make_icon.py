"""Draws assets/negah.ico and negah.png: a photo inside a silver shield. Sizes up to 32 px get a bolder drawing."""
import os
import numpy as np
from PIL import Image, ImageChops, ImageDraw, ImageFilter

ASSETS = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "assets")
S = 1024
SIZES = [256, 128, 64, 48, 40, 32, 24, 20, 16]
both, minus = ImageChops.multiply, ImageChops.subtract

def mask(kind, *args):
    m = Image.new("L", (S, S), 0)
    getattr(ImageDraw.Draw(m), kind)(*args, fill=255)
    return m

def fill(img, m, top, bottom=None, y0=0, y1=S, alpha=1.0):
    a, b = (np.array([int(c[i:i + 2], 16) for i in (1, 3, 5)], np.float32) for c in (top, bottom or top))
    t = np.clip((np.arange(S, dtype=np.float32) - y0) / (y1 - y0), 0, 1)[:, None]
    layer = np.zeros((S, S, 4), np.uint8)
    layer[..., :3] = (a * (1 - t) + b * t).round().astype(np.uint8)[:, None, :]
    layer[..., 3] = (np.asarray(m, np.float32) * alpha).astype(np.uint8)
    img.alpha_composite(Image.fromarray(layer, "RGBA"))

def curve(a, b, c, d, n=64):
    return [tuple((1 - t) ** 3 * a[i] + 3 * (1 - t) ** 2 * t * b[i] + 3 * (1 - t) * t * t * c[i] + t ** 3 * d[i]
                  for i in (0, 1)) for t in (k / n for k in range(n + 1))]

def shield(scale):
    right = curve((512, 168), (606, 232), (706, 262), (808, 270)) + curve((808, 270), (810, 590), (700, 766), (512, 872))
    pts = right + [(1024 - x, y) for x, y in reversed(right)]
    return mask("polygon", [(512 + (x - 512) * scale, 505 + (y - 505) * scale) for x, y in pts])

def tile():
    img = Image.new("RGBA", (S, S))
    body = mask("rounded_rectangle", (32, 32, 992, 992), 230)
    fill(img, body, "#2A2A30", "#040405")
    glow = mask("ellipse", (120, -320, 904, 500)).filter(ImageFilter.GaussianBlur(130))
    fill(img, both(glow, body), "#FFFFFF", alpha=0.09)
    fill(img, minus(body, mask("rounded_rectangle", (39, 39, 985, 985), 223)), "#6A6A75", "#17171B")
    return img, body

def large():
    img, body = tile()
    shade = ImageChops.offset(shield(1.0).filter(ImageFilter.GaussianBlur(34)), 0, 32)
    fill(img, both(shade, body), "#000000", alpha=0.75)
    fill(img, shield(1.0), "#FFFFFF", "#84848F", 170, 872)
    inner, clip = shield(0.84), shield(0.765)
    fill(img, inner, "#08080B", "#24242C", 170, 872)
    back = mask("polygon", [(250, 730), (480, 610), (648, 466), (850, 660), (850, 900), (250, 900)])
    front = mask("polygon", [(170, 712), (418, 462), (720, 760), (760, 900), (170, 900)])
    fill(img, both(back, clip), "#94949F", "#34343D", 466, 790)
    fill(img, both(front, clip), "#FFFFFF", "#A6A6B1", 462, 830)
    sun = mask("ellipse", (556, 308, 660, 412))
    fill(img, both(sun.filter(ImageFilter.GaussianBlur(36)), inner), "#FFFFFF", alpha=0.65)
    fill(img, sun, "#FFFFFF")
    return img

def little():
    """One mountain range, a thicker rim, a bigger sun and no soft effects."""
    img, _ = tile()
    fill(img, shield(1.14), "#FFFFFF", "#B4B4BE", 130, 920)
    fill(img, shield(0.90), "#0B0B0F")
    hills = mask("polygon", [(150, 730), (420, 440), (548, 580), (640, 500), (880, 760), (880, 900), (150, 900)])
    fill(img, both(hills, shield(0.79)), "#FFFFFF")
    fill(img, mask("ellipse", (548, 270, 704, 426)), "#FFFFFF")
    return img.crop((32, 32, 992, 992))

if __name__ == "__main__":
    big, bold = large(), little()
    icons = [(bold if s <= 32 else big).resize((s, s), Image.LANCZOS) for s in SIZES]
    big.crop((32, 32, 992, 992)).resize((512, 512), Image.LANCZOS).save(os.path.join(ASSETS, "negah.png"))
    icons[0].save(os.path.join(ASSETS, "negah.ico"), format="ICO", sizes=[(s, s) for s in SIZES], append_images=icons[1:])
    # Every size as Windows will show it, and the small ones enlarged, on dark and light.
    sheet = Image.new("RGBA", (900, 600), "#1C1C1F")
    ImageDraw.Draw(sheet).rectangle((0, 300, 900, 600), fill="#EDEEF1")
    saved = Image.open(os.path.join(ASSETS, "negah.ico"))
    for row in (0, 300):
        sheet.alpha_composite(icons[0], (20, row + 22))
        x = 300
        for s in (48, 32, 24, 20, 16):
            saved.size = (s, s)
            frame = saved.copy().convert("RGBA")
            sheet.alpha_composite(frame, (x, row + 30))
            if s <= 32:
                sheet.alpha_composite(frame.resize((s * 5, s * 5), Image.NEAREST), ({32: 300, 24: 480, 20: 620, 16: 740}[s], row + 110))
            x += s + 34
    sheet.convert("RGB").save(os.path.join(os.environ.get("TEMP", "."), "negah-icon-final.png"))
    print("ok")

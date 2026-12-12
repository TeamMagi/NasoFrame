"""Gerçek veri kullanmadan belirlenimci sentetik yüz varyasyonları çizer."""

import numpy as np
from PIL import Image, ImageDraw, ImageFilter


VARIATIONS = {
    "on": (640, 640, 0.0, 0),
    "sag15": (640, 640, 0.12, 0),
    "sol15": (640, 640, -0.12, 0),
    "egik20": (640, 640, 0.0, 20),
    "yatay": (800, 600, 0.05, -10),
    "dikey": (600, 800, 0.0, 0),
}


def draw(width, height, shift, roll):
    ss = 2
    w, h = width * ss, height * ss
    img = Image.new("RGB", (w, h), (120, 135, 150))
    yy, xx = np.mgrid[0:h, 0:w].astype(np.float32)
    cx, cy = w * 0.5, h * 0.52
    rx, ry = w * 0.19, h * 0.27

    d = ImageDraw.Draw(img)
    d.ellipse([cx - rx * 1.18, cy - ry * 1.3, cx + rx * 1.18, cy + ry * 0.45], fill=(55, 38, 28))
    d.rectangle([cx - rx * 0.45, cy + ry * 0.6, cx + rx * 0.45, h], fill=(196, 148, 120))
    d.ellipse([cx - rx * 2.0, cy + ry * 1.25, cx + rx * 2.0, cy + ry * 2.6], fill=(60, 70, 95))
    for side in (-1, 1):
        d.ellipse([cx + side * rx * 0.95 - rx * 0.13, cy - ry * 0.15, cx + side * rx * 0.95 + rx * 0.13, cy + ry * 0.2], fill=(205, 155, 128))

    # Gölgeli yüz: merkeze yakın açık, kenarda koyu; hafif sağdan ışık.
    nx = (xx - cx) / rx
    ny = (yy - cy) / ry
    jaw = np.where(ny > 0, 1.0 + 0.28 * ny**2, 1.0)
    r2 = (nx * jaw) ** 2 + ny**2
    nz = np.sqrt(np.clip(1.0 - r2, 0.0, 1.0))
    light = np.clip(0.62 + 0.38 * (0.25 * nx - 0.25 * ny + 0.9 * nz), 0.35, 1.08)
    skin = np.array([224, 172, 142], np.float32)
    face = np.clip(skin * light[..., None], 0, 255).astype(np.uint8)
    mask = Image.fromarray(((r2 < 1.0) * 255).astype(np.uint8))
    img.paste(Image.fromarray(face), (0, 0), mask)
    d = ImageDraw.Draw(img)
    d.chord([cx - rx * 1.02, cy - ry * 1.22, cx + rx * 1.02, cy - ry * 0.35], 180, 360, fill=(55, 38, 28))

    sx = shift * rx
    eye_y = cy - ry * 0.16
    for side in (-1, 1):
        ex = cx + side * rx * 0.42 + sx
        d.ellipse([ex - rx * 0.27, eye_y - ry * 0.13, ex + rx * 0.27, eye_y + ry * 0.13], fill=(182, 126, 104))
        d.ellipse([ex - rx * 0.2, eye_y - ry * 0.062, ex + rx * 0.2, eye_y + ry * 0.062], fill=(238, 232, 228))
        d.ellipse([ex - rx * 0.085, eye_y - ry * 0.062, ex + rx * 0.085, eye_y + ry * 0.062], fill=(90, 58, 40))
        d.ellipse([ex - rx * 0.038, eye_y - ry * 0.028, ex + rx * 0.038, eye_y + ry * 0.028], fill=(20, 14, 12))
        d.ellipse([ex - rx * 0.03, eye_y - ry * 0.035, ex - rx * 0.005, eye_y - ry * 0.012], fill=(255, 255, 255))
        d.arc([ex - rx * 0.21, eye_y - ry * 0.082, ex + rx * 0.21, eye_y + ry * 0.085], 190, 350, fill=(70, 40, 32), width=int(5 * ss))
        d.arc([ex - rx * 0.28, eye_y - ry * 0.22, ex + rx * 0.28, eye_y - ry * 0.02], 195, 345, fill=(70, 46, 34), width=int(9 * ss))

    nose_x = cx + sx * 1.6
    d.line([(nose_x - rx * 0.07, eye_y + ry * 0.02), (nose_x - rx * 0.12, cy + ry * 0.2)], fill=(188, 132, 108), width=int(5 * ss))
    d.ellipse([nose_x - rx * 0.14, cy + ry * 0.14, nose_x + rx * 0.14, cy + ry * 0.29], fill=(214, 156, 128))
    for side in (-1, 1):
        d.ellipse([nose_x + side * rx * 0.085 - rx * 0.035, cy + ry * 0.245, nose_x + side * rx * 0.085 + rx * 0.035, cy + ry * 0.285], fill=(110, 66, 56))
    mouth_x = cx + sx * 1.2
    mouth_y = cy + ry * 0.49
    d.polygon([(mouth_x - rx * 0.36, mouth_y), (mouth_x - rx * 0.12, mouth_y - ry * 0.062), (mouth_x, mouth_y - ry * 0.035), (mouth_x + rx * 0.12, mouth_y - ry * 0.062), (mouth_x + rx * 0.36, mouth_y)], fill=(166, 82, 78))
    d.chord([mouth_x - rx * 0.36, mouth_y - ry * 0.1, mouth_x + rx * 0.36, mouth_y + ry * 0.1], 0, 180, fill=(184, 98, 92))
    d.line([(mouth_x - rx * 0.36, mouth_y), (mouth_x + rx * 0.36, mouth_y)], fill=(96, 40, 40), width=int(3 * ss))

    img = img.filter(ImageFilter.GaussianBlur(1.6 * ss)).rotate(roll, resample=Image.Resampling.BILINEAR, fillcolor=(120, 135, 150))
    return img.resize((width, height), Image.Resampling.LANCZOS)


def images():
    """Altı yüz çizimi ve yüz içermeyen düz arka planı sırayla üretir."""
    for name, args in VARIATIONS.items():
        yield name, draw(*args)
    yield "bos", Image.new("RGB", (640, 480), (120, 135, 150))

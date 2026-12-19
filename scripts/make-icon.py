"""Genera los iconos de YouDownload en assets/ (icon.ico, icon.png, splash.png).

Uso: python scripts/make-icon.py
Requiere Pillow.
"""

from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter

ROOT = Path(__file__).resolve().parent.parent
ASSETS = ROOT / "assets"
S = 1024  # se dibuja grande y se reduce para que quede suave

TOP = (255, 92, 92)  # coral
BOTTOM = (124, 58, 237)  # violeta


def gradient(size: int) -> Image.Image:
    img = Image.new("RGB", (size, size))
    px = img.load()
    for y in range(size):
        for x in range(size):
            t = (x * 0.35 + y) / (size * 1.35)
            px[x, y] = tuple(round(a + (b - a) * t) for a, b in zip(TOP, BOTTOM))
    return img


def rounded_mask(size: int, radius: float) -> Image.Image:
    mask = Image.new("L", (size, size), 0)
    ImageDraw.Draw(mask).rounded_rectangle((0, 0, size - 1, size - 1), radius=radius, fill=255)
    return mask


def glyph(size: int) -> Image.Image:
    """Dos corcheas unidas y una flecha de descarga, en blanco."""
    g = Image.new("L", (size, size), 0)
    d = ImageDraw.Draw(g)
    u = size / 1024

    # Notas: cabezas (elipses inclinadas aproximadas), plicas y barra.
    head_w, head_h = 190 * u, 150 * u
    heads = [(250 * u, 560 * u), (600 * u, 500 * u)]
    for cx, cy in heads:
        d.ellipse((cx - head_w / 2, cy - head_h / 2, cx + head_w / 2, cy + head_h / 2), fill=255)
    stem_w = 52 * u
    tops = [(250 * u + head_w / 2 - stem_w, 230 * u), (600 * u + head_w / 2 - stem_w, 170 * u)]
    for (cx, cy), (sx, sy) in zip(heads, tops):
        d.rectangle((sx, sy, sx + stem_w, cy), fill=255)
    # Barra inclinada que une las plicas.
    (x1, y1), (x2, y2) = tops
    beam_h = 95 * u
    d.polygon(
        [(x1, y1), (x2 + stem_w, y2), (x2 + stem_w, y2 + beam_h), (x1, y1 + beam_h)], fill=255
    )

    # Flecha de descarga abajo a la derecha.
    ax, ay = 760 * u, 640 * u
    shaft_w = 70 * u
    d.rectangle((ax - shaft_w / 2, ay, ax + shaft_w / 2, ay + 140 * u), fill=255)
    d.polygon([(ax - 120 * u, ay + 120 * u), (ax + 120 * u, ay + 120 * u), (ax, ay + 250 * u)], fill=255)
    d.rounded_rectangle((ax - 150 * u, ay + 275 * u, ax + 150 * u, ay + 325 * u), radius=25 * u, fill=255)
    return g


def make_icon() -> Image.Image:
    base = gradient(S).convert("RGBA")
    base.putalpha(rounded_mask(S, S * 0.22))

    mark = glyph(S)
    shadow = Image.new("RGBA", (S, S), (40, 0, 60, 0))
    shadow.putalpha(mark.filter(ImageFilter.GaussianBlur(S * 0.02)).point(lambda v: v * 0.45))
    base.alpha_composite(shadow, (0, int(S * 0.015)))

    white = Image.new("RGBA", (S, S), (255, 255, 255, 255))
    white.putalpha(mark)
    base.alpha_composite(white)
    return base


def make_splash(icon: Image.Image) -> Image.Image:
    w, h = 640, 360
    img = gradient(max(w, h)).resize((w, h)).convert("RGBA")
    ic = icon.resize((180, 180), Image.LANCZOS)
    img.alpha_composite(ic, ((w - 180) // 2, (h - 180) // 2))
    return img


def main() -> None:
    ASSETS.mkdir(exist_ok=True)
    icon = make_icon()
    icon.resize((256, 256), Image.LANCZOS).save(ASSETS / "icon.png")
    sizes = [(s, s) for s in (16, 20, 24, 32, 40, 48, 64, 128, 256)]
    icon.save(ASSETS / "icon.ico", sizes=sizes)
    make_splash(icon).save(ASSETS / "splash.png")
    print("Iconos generados en", ASSETS)


if __name__ == "__main__":
    main()

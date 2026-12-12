"""Génère l'identité visuelle de Sillon : icône (ICO + PNG), icône de notification et bannière.

    python tools/make_brand.py

Le logo : un écran sombre aux coins arrondis, avec la pilule de Sillon suspendue au bord haut,
en dégradé corail → rose → iris, et le « sillon » (la barre de progression) gravé dedans.
Pas de vert, de cercle ni d'ondes : la charte Spotify interdit tout rappel de son logo.
"""

from pathlib import Path

from PIL import Image, ImageChops, ImageDraw, ImageFilter, ImageFont

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "assets" / "brand"

INK_TOP = (30, 31, 38)
INK_BOTTOM = (11, 12, 16)
CORAL = (255, 138, 76)
ROSE = (255, 77, 126)
IRIS = (154, 107, 255)
FONT = Path("C:/Windows/Fonts/SegUIVar.ttf")


def lerp(a, b, t):
    return tuple(round(x + (y - x) * t) for x, y in zip(a, b))


def gradient(size, stops, horizontal=True):
    """Dégradé linéaire RGBA à plusieurs arrêts."""
    w, h = size
    line = Image.new("RGBA", (w if horizontal else 1, 1 if horizontal else h))
    n = w if horizontal else h
    for i in range(n):
        t = i / max(n - 1, 1)
        seg = min(int(t * (len(stops) - 1)), len(stops) - 2)
        local = t * (len(stops) - 1) - seg
        c = lerp(stops[seg], stops[seg + 1], local)
        line.putpixel((i, 0) if horizontal else (0, i), c + (255,))
    return line.resize((w, h), Image.BILINEAR)


def rounded_mask(size, box, radius):
    m = Image.new("L", size, 0)
    ImageDraw.Draw(m).rounded_rectangle(box, radius=radius, fill=255)
    return m


def pill_mask(size, box):
    """Pilule accrochée en haut : dessus plat, bas en demi-cercles."""
    x0, y0, x1, y1 = box
    r = (y1 - y0) / 2
    m = Image.new("L", size, 0)
    d = ImageDraw.Draw(m)
    d.rounded_rectangle((x0, y0 - r * 2, x1, y1), radius=r, fill=255)
    d.rectangle((0, 0, size[0], y0), fill=0)
    return m


def icon(px: int) -> Image.Image:
    s = px * 4  # suréchantillonnage
    size = (s, s)
    margin = round(s * 0.035)
    radius = round(s * 0.205)
    screen = (margin, margin, s - margin, s - margin)

    img = Image.new("RGBA", size, (0, 0, 0, 0))
    base = gradient(size, [INK_TOP, INK_BOTTOM], horizontal=False)
    img.paste(base, (0, 0), rounded_mask(size, screen, radius))

    # La pilule couvre toute la partie droite du bord haut.
    left, right = margin + radius, s - margin - radius
    height = round(s * 0.2)
    box = (left, margin, right, margin + height)
    pmask = pill_mask(size, box)

    # Halo coloré sous la pilule.
    glow = Image.new("RGBA", size, (0, 0, 0, 0))
    gd = ImageDraw.Draw(glow)
    cx = s / 2
    gd.ellipse((cx - s * 0.3, margin + height * 0.2, cx + s * 0.3, margin + height * 1.9), fill=ROSE + (110,))
    glow = glow.filter(ImageFilter.GaussianBlur(s * 0.07))
    img = Image.alpha_composite(img, Image.composite(glow, Image.new("RGBA", size, (0, 0, 0, 0)), rounded_mask(size, screen, radius)))

    fill = gradient(size, [CORAL, ROSE, IRIS])
    img.paste(fill, (0, 0), pmask)

    # Le sillon : la barre de progression gravée dans la pilule (visible dès 48 px).
    if px >= 48:
        d = ImageDraw.Draw(img)
        y = margin + height * 0.62
        th = max(s * 0.016, 2)
        x0 = left + height * 0.55
        x1 = right - height * 0.55
        d.rounded_rectangle((x0, y - th / 2, x1, y + th / 2), radius=th / 2, fill=(255, 255, 255, 80))
        d.rounded_rectangle((x0, y - th / 2, x0 + (x1 - x0) * 0.62, y + th / 2), radius=th / 2, fill=(255, 255, 255, 235))

    # Liseré clair sur le haut de l'écran.
    rim = Image.new("RGBA", size, (0, 0, 0, 0))
    ImageDraw.Draw(rim).rounded_rectangle(screen, radius=radius, outline=(255, 255, 255, 26), width=max(s // 160, 2))
    img = Image.alpha_composite(img, rim)
    return img.resize((px, px), Image.LANCZOS)


def font(size, weight="Semibold"):
    f = ImageFont.truetype(str(FONT), size)
    try:
        names = [n.decode() if isinstance(n, bytes) else n for n in f.get_variation_names()]
        pick = next((n for n in names if n.lower() == f"display {weight}".lower()), None) or next(
            (n for n in names if weight.lower() in n.lower()), None
        )
        if pick:
            f.set_variation_by_name(pick)
    except OSError:
        pass
    return f


def banner():
    w, h = 1280, 640
    s = 2
    W, H = w * s, h * s
    img = gradient((W, H), [(20, 21, 27), (9, 10, 13)], horizontal=False)

    # La pilule de l'app, accrochée en haut au centre.
    pw, ph = 380 * 2 * s, 40 * 2 * s
    px0 = (W - pw) // 2
    shadow = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    ImageDraw.Draw(shadow).rounded_rectangle((px0, -ph, px0 + pw, ph + 18 * s), radius=ph / 2, fill=ROSE + (70,))
    img = Image.alpha_composite(img, shadow.filter(ImageFilter.GaussianBlur(40 * s)))
    pill = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    pd = ImageDraw.Draw(pill)
    pd.rounded_rectangle((px0, -ph, px0 + pw, ph), radius=ph / 2, fill=(17, 18, 22, 250), outline=(255, 255, 255, 22), width=2 * s)
    # pochette abstraite (pas de vraie pochette Spotify dans la bannière)
    cov = 28 * 2 * s
    cx0, cy0 = px0 + 6 * 2 * s, (ph - cov) // 2
    cover = gradient((cov, cov), [IRIS, ROSE, CORAL])
    cm = rounded_mask((cov, cov), (0, 0, cov, cov), 4 * 2 * s)
    pill.paste(cover, (cx0, cy0), cm)
    f = font(13 * 2 * s)
    pd.text((cx0 + cov + 10 * 2 * s, ph / 2), "Ta musique", font=f, fill=(244, 244, 246), anchor="lm")
    tw = pd.textlength("Ta musique", font=f)
    pd.text((cx0 + cov + 10 * 2 * s + tw, ph / 2), "  ·  en haut de l'écran", font=font(13 * 2 * s, "Regular"), fill=(169, 172, 182), anchor="lm")
    # barres d'égaliseur
    bx = px0 + pw - 16 * 2 * s - 18 * 2 * s
    for i, k in enumerate((0.55, 1.0, 0.4, 0.8)):
        bh = 14 * 2 * s * k
        pd.rounded_rectangle((bx + i * 5 * 2 * s, ph / 2 + 7 * 2 * s - bh, bx + i * 5 * 2 * s + 3 * 2 * s, ph / 2 + 7 * 2 * s), radius=2 * s, fill=ROSE)
    # sillon (progression)
    pd.rectangle((px0, ph - 2 * 2 * s, px0 + pw * 0.38, ph), fill=ROSE)
    img = Image.alpha_composite(img, pill)

    # Logo + nom + accroche.
    ic = icon(168).resize((168 * s, 168 * s), Image.LANCZOS)
    title = font(112 * s)
    d = ImageDraw.Draw(img)
    tw = d.textlength("Sillon", font=title)
    total = 168 * s + 40 * s + tw
    x = (W - total) / 2
    y = H * 0.56
    img.alpha_composite(ic, (round(x), round(y - 84 * s)))
    d.text((x + 168 * s + 40 * s, y), "Sillon", font=title, fill=(244, 244, 246), anchor="lm")
    d.text((W / 2, y + 150 * s), "Ta musique, accrochée en haut de l'écran Windows.", font=font(30 * s, "Regular"), fill=(169, 172, 182), anchor="mm")
    return img.resize((w, h), Image.LANCZOS)


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    sizes = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256]
    frames = {n: icon(n) for n in sizes}
    frames[256].save(OUT / "sillon.ico", sizes=[(n, n) for n in sizes], append_images=[frames[n] for n in sizes[:-1]])
    frames[256].save(OUT / "sillon-256.png")
    frames[64].save(OUT / "sillon-64.png")
    frames[32].save(OUT / "sillon-tray.png")
    icon(1024).save(OUT / "sillon-1024.png")
    banner().save(OUT / "banner.png")
    print("ok :", ", ".join(sorted(p.name for p in OUT.iterdir())))


if __name__ == "__main__":
    main()

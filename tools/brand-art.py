#!/usr/bin/env python3
"""
The B for brahmin artwork (pink two-headed brahmin on berry), drawn with Pillow. The drawing comes from tools/brahmin_art.py (github.com/o1crimsor1o/b_for_brahmin); keep the
two in step when the brand changes.

    python3 tools/brand-art.py      -> rewrites everything below

    share/icons/b-for-brahmin-gui-<size>.png   the app icon at each size the Makefile installs (the GUI embeds the 256)
    share/icons/b-for-brahmin-tui-logo-64.rgba the same icon as raw 64x64 RGBA for the TUI's Dashboard
    share/icons/brahmin-walk.rgba            the About and status animation frames
    docs/banner.png                         the README's header
"""
import math
import os
import subprocess

from PIL import Image, ImageChops, ImageDraw, ImageFont

ICON_SIZES = (32, 48, 64, 128, 256, 512)
SS = 4                      # supersampling: draw 4x, then shrink with a good filter for smooth edges
INK, PAPER = (34, 34, 34), (255, 255, 255)
PINK, SPOT = (244, 163, 190), (168, 70, 111)
BERRY, BERRY_DEEP = (91, 30, 60), (51, 16, 31)


def bezier(p0, p1, p2, n=60):
    return [((1 - t) ** 2 * p0[0] + 2 * (1 - t) * t * p1[0] + t * t * p2[0],
             (1 - t) ** 2 * p0[1] + 2 * (1 - t) * t * p1[1] + t * t * p2[1]) for t in (i / n for i in range(n + 1))]


def stroke(d, pts, w0, w1, fill):
    """A tapering stroke along points (width w0 -> w1)."""
    for i, (x, y) in enumerate(pts):
        r = (w0 + (w1 - w0) * i / max(1, len(pts) - 1)) / 2
        d.ellipse((x - r, y - r, x + r, y + r), fill=fill)


def rotate(pts, cx, cy, deg):
    a = math.radians(deg)
    c, s = math.cos(a), math.sin(a)
    return [(cx + (x - cx) * c - (y - cy) * s, cy + (x - cx) * s + (y - cy) * c) for x, y in pts]


def ellipse_pts(cx, cy, rx, ry, n=80):
    return [(cx + rx * math.cos(2 * math.pi * i / n), cy + ry * math.sin(2 * math.pi * i / n)) for i in range(n)]


def head_front(d, cx, cy, s, tilt, fill, hole, inner_side):
    """One brahmin head seen from the front; the inner horn is shorter so the two heads' horns never cross."""
    def R(pts):
        return rotate(pts, cx, cy, tilt)
    for side in (-1, 1):
        inner = side == inner_side
        base = (cx + side * 0.26 * s, cy - 0.58 * s)
        if inner:
            stroke(d, R(bezier(base, (cx + side * 0.55 * s, cy - 0.80 * s), (cx + side * 0.42 * s, cy - 1.10 * s))), 0.22 * s, 0.07 * s, fill)
        else:
            stroke(d, R(bezier(base, (cx + side * 1.05 * s, cy - 0.70 * s), (cx + side * 0.92 * s, cy - 1.32 * s))), 0.26 * s, 0.07 * s, fill)
        ex = 0.50 if inner else 0.58
        d.polygon(R(ellipse_pts(cx + side * ex * s, cy - 0.30 * s, 0.22 * s, 0.10 * s)), fill=fill)
    face = [(cx - 0.36 * s, cy - 0.62 * s), (cx + 0.36 * s, cy - 0.62 * s), (cx + 0.29 * s, cy + 0.20 * s),
            (cx + 0.33 * s, cy + 0.55 * s), (cx - 0.33 * s, cy + 0.55 * s), (cx - 0.29 * s, cy + 0.20 * s)]
    d.polygon(R(face), fill=fill)
    d.polygon(R(ellipse_pts(cx, cy - 0.60 * s, 0.36 * s, 0.14 * s)), fill=fill)
    d.polygon(R(ellipse_pts(cx, cy + 0.64 * s, 0.40 * s, 0.27 * s)), fill=fill)
    for side in (-1, 1):
        d.polygon(R(ellipse_pts(cx + side * 0.19 * s, cy - 0.20 * s, 0.065 * s, 0.085 * s)), fill=hole)
        d.polygon(R(ellipse_pts(cx + side * 0.15 * s, cy + 0.70 * s, 0.06 * s, 0.085 * s)), fill=hole)


def emblem(size):
    """The round badge with the two heads, dark on white."""
    W = size * SS
    c = W / 2
    im = Image.new("RGB", (W, W), PAPER)
    d = ImageDraw.Draw(im)
    d.ellipse((c - 0.47 * W, c - 0.47 * W, c + 0.47 * W, c + 0.47 * W), fill=INK)
    d.ellipse((c - 0.435 * W, c - 0.435 * W, c + 0.435 * W, c + 0.435 * W), fill=PAPER)
    d.ellipse((c - 0.415 * W, c - 0.415 * W, c + 0.415 * W, c + 0.415 * W), fill=INK)
    layer = Image.new("L", (W, W), 0)
    ld = ImageDraw.Draw(layer)
    s = 0.19 * W
    ld.polygon(ellipse_pts(c, c + 0.50 * W, 0.30 * W, 0.30 * W), fill=255)
    for side in (-1, 1):
        hx, hy = c + side * 0.165 * W, c + 0.03 * W
        ld.polygon([(hx - 0.045 * W, hy - 0.02 * W), (hx + 0.045 * W, hy - 0.02 * W),
                    (c + side * 0.16 * W, c + 0.24 * W), (c + side * 0.02 * W, c + 0.24 * W)], fill=255)
    head_front(ld, c - 0.165 * W, c + 0.03 * W, s, -20, 255, 0, inner_side=1)
    head_front(ld, c + 0.165 * W, c + 0.03 * W, s, 20, 255, 0, inner_side=-1)
    disc = Image.new("L", (W, W), 0)
    ImageDraw.Draw(disc).ellipse((c - 0.38 * W, c - 0.38 * W, c + 0.38 * W, c + 0.38 * W), fill=255)
    im.paste(PAPER, (0, 0), ImageChops.multiply(layer, disc))
    return im.resize((size, size), Image.LANCZOS)


def logo(w=900, h=374, phase=None):
    """The side view of the two-headed brahmin, dark on white."""
    W, H = w * SS, h * SS
    im = Image.new("RGB", (W, H), PAPER)
    d = ImageDraw.Draw(im)
    u = H / 100.0
    gx, gy = W * 0.40, 50 * u

    def body(fill):
        d.polygon(ellipse_pts(gx, gy, 50 * u, 23 * u), fill=fill)
        d.polygon(ellipse_pts(gx + 30 * u, gy - 8 * u, 24 * u, 19 * u), fill=fill)
    body(INK)
    for index, lx in enumerate((gx - 38 * u, gx - 24 * u, gx + 24 * u, gx + 38 * u)):
        step = None if phase is None else phase + math.tau * (0, 0.5, 0.75, 0.25)[index]
        if step is None:
            d.rounded_rectangle((lx - 5.5 * u, gy + 10 * u, lx + 5.5 * u, 92 * u), radius=3 * u, fill=INK)
            d.rounded_rectangle((lx - 6.5 * u, 88 * u, lx + 6.5 * u, 95 * u), radius=2 * u, fill=INK)
        else:
            swing = math.cos(step) * 11 * u
            lift = max(0, math.sin(step)) * 9 * u
            knee = (lx + 0.45 * swing, 76 * u - 0.4 * lift)
            hoof = (lx + swing, 91 * u - lift)
            stroke(d, bezier((lx, gy + 10 * u), knee, hoof), 11 * u, 8.5 * u, INK)
            x, y = hoof
            d.rounded_rectangle((x - 6.5 * u, y - 3 * u, x + 6.5 * u, y + 4 * u), radius=2 * u, fill=INK)
    stroke(d, bezier((gx - 48 * u, gy - 10 * u), (gx - 62 * u, gy - 2 * u), (gx - 58 * u, gy + 24 * u)), 3.4 * u, 2.4 * u, INK)
    d.polygon(ellipse_pts(gx - 58 * u, gy + 28 * u, 3.8 * u, 6.5 * u), fill=INK)

    def head(hx, hy, ang, fill, eye, neck=True):
        def L(x, y):
            return rotate([(hx + x * u, hy + y * u)], hx, hy, ang)[0]
        if neck:
            stroke(d, bezier((gx + 40 * u, hy + 10 * u), (hx - 10 * u, hy + 4 * u), L(-6, 0)), 22 * u, 16 * u, fill)
        d.polygon(rotate(ellipse_pts(hx + 4 * u, hy, 14 * u, 8.5 * u), hx, hy, ang), fill=fill)
        d.polygon(rotate(ellipse_pts(hx + 15 * u, hy + 1.5 * u, 6.5 * u, 6.8 * u), hx, hy, ang), fill=fill)
        stroke(d, bezier(L(-4, -6), L(-6, -17), L(2, -20)), 5 * u, 1.6 * u, fill)
        ex, ey = L(-9, -1)
        d.polygon(rotate(ellipse_pts(ex - 3 * u, ey + 1 * u, 6.5 * u, 2.4 * u), ex, ey, ang + 25), fill=fill)
        if eye:
            x, y = L(4, -2.5)
            d.ellipse((x - 1.6 * u, y - 1.6 * u, x + 1.6 * u, y + 1.6 * u), fill=PAPER)
    head(gx + 64 * u, gy - 28 * u, 14, INK, True)
    o = 1.8 * u
    hx, hy, ang = gx + 80 * u, gy + 1 * u, 28
    for dx, dy in ((o, 0), (-o, 0), (0, o), (0, -o), (o, o), (-o, -o), (o, -o), (-o, o)):
        head(hx + dx, hy + dy, ang, PAPER, False, neck=False)
    head(hx, hy, ang, INK, True)
    body(INK)
    return im.resize((w, h), Image.LANCZOS)


def mask_of(mark):
    """A one-colour mark (dark on white) as a mask: 255 where the shape is."""
    return mark.convert("L").point(lambda v: 255 if v < 128 else 0)


def side_brahmin(width, phase=None):
    """The side view in colour: pink hide with darker patches, eyes see-through."""
    m = mask_of(logo(phase=phase))
    m = m.crop(m.getbbox())
    fig = Image.new("RGBA", m.size, PINK + (255,))
    fig.putalpha(m)
    spots = Image.new("RGBA", m.size, (0, 0, 0, 0))
    d = ImageDraw.Draw(spots)
    sx, sy = m.size[0] / 900 * 1.08, m.size[1] / 374 * 1.06
    for cx, cy, rx, ry in ((250, 130, 46, 26), (345, 190, 32, 19), (170, 185, 26, 18), (430, 120, 24, 17)):
        d.ellipse(((cx - rx) * sx, (cy - ry) * sy, (cx + rx) * sx, (cy + ry) * sy), fill=SPOT + (255,))
    spots.putalpha(ImageChops.multiply(spots.getchannel("A"), m))
    fig.alpha_composite(spots)
    h = round(fig.height * width / fig.width)
    return fig.convert("RGBa").resize((width, h), Image.LANCZOS).convert("RGBA")


def icon(size):
    """The app icon: the pink badge on a berry tile, readable on light and dark desktops."""
    W = size * SS
    im = Image.new("RGBA", (W, W), (0, 0, 0, 0))
    ImageDraw.Draw(im).rounded_rectangle((0, 0, W - 1, W - 1), radius=W * 0.22, fill=BERRY + (255,))
    inner = round(W * 0.84)
    badge = Image.new("RGBA", (inner, inner), PINK + (255,))
    badge.putalpha(mask_of(emblem(inner // SS).resize((inner, inner), Image.LANCZOS)))
    im.alpha_composite(badge, ((W - inner) // 2, (W - inner) // 2))
    return im.convert("RGBa").resize((size, size), Image.LANCZOS).convert("RGBA")


def font(size):
    """Roboto Condensed Bold, falling back to DejaVu Sans Condensed Bold."""
    for name in ("Roboto Condensed:style=Bold", "DejaVu Sans Condensed:style=Bold"):
        try:
            path = subprocess.run(["fc-match", "-f", "%{file}", name], capture_output=True, text=True).stdout
        except OSError:
            break
        if path and name.split(":")[0].replace(" ", "").lower() in os.path.basename(path).replace("-", "").lower():
            return ImageFont.truetype(path, size)
    return ImageFont.load_default(size)


def banner(w=1280, h=320):
    """The README header: badge and name on the berry band, with the side brahmin on the right."""
    im = Image.new("RGBA", (w, h), BERRY_DEEP + (255,))
    d = ImageDraw.Draw(im)
    for y in range(h):
        t = y / h
        d.line((0, y, w, y), fill=tuple(round(a + (b - a) * t) for a, b in zip(BERRY, BERRY_DEEP)) + (255,))
    d.rectangle((0, h - 8, w, h), fill=PINK + (255,))
    size = round(h * 0.70)
    badge = Image.new("RGBA", (size, size), PINK + (255,))
    badge.putalpha(mask_of(emblem(size)))
    im.alpha_composite(badge, (round(h * 0.16), round((h - 8 - size) / 2)))
    x = round(h * 0.16 + size + h * 0.12)
    d.text((x, h * 0.24), "B for brahmin", font=font(round(h * 0.27)), fill=(247, 232, 236))
    d.text((x + 4, h * 0.59), "Fallout 76 tools for Linux", font=font(round(h * 0.11)), fill=PINK)
    side = side_brahmin(round(w * 0.20))
    im.alpha_composite(side, (w - side.width - round(h * 0.14), h - 8 - side.height - round(h * 0.10)))
    return im


def write_walk(root):
    path = os.path.join(root, "share", "icons", "brahmin-walk.rgba")
    with open(path, "wb") as out:
        for frame in range(8):
            sprite = side_brahmin(64, frame * math.tau / 8)
            canvas = Image.new("RGBA", (64, 32))
            canvas.alpha_composite(sprite, (0, 32 - sprite.height))
            out.write(canvas.tobytes())


def write_all(root):
    icons = os.path.join(root, "share", "icons")
    for size in ICON_SIZES:
        icon(size).save(os.path.join(icons, f"b-for-brahmin-gui-{size}.png"), optimize=True)
    with open(os.path.join(icons, "b-for-brahmin-tui-logo-64.rgba"), "wb") as out:
        out.write(icon(64).tobytes())
    write_walk(root)
    os.makedirs(os.path.join(root, "docs"), exist_ok=True)
    banner().save(os.path.join(root, "docs", "banner.png"), optimize=True)


if __name__ == "__main__":
    write_all(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

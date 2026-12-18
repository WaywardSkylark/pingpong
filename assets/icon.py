#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-or-later
"""Draws pingpong's icon, a rally as a diagram (an orange ball, its path in dots, the table and net) on a
charcoal tile: assets/icon.rgba (64x64, for the window) and assets/pingpong.png (256, for launchers).
Needs Pillow. Run from the project's folder."""
from PIL import Image, ImageDraw


def draw(n):
    k = 4
    size = n * k
    u = size / 64
    tile = Image.new("RGBA", (size, size))
    td = ImageDraw.Draw(tile)
    for y in range(size):
        t = y / (size - 1)
        td.line([(0, y), (size, y)], fill=(int(36 - 10 * t), int(40 - 11 * t), int(32 - 10 * t), 255))
    mask = Image.new("L", (size, size), 0)
    ImageDraw.Draw(mask).rounded_rectangle([2 * u, 2 * u, 62 * u, 62 * u], radius=13 * u, fill=255)
    im = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    im.paste(tile, (0, 0), mask)
    d = ImageDraw.Draw(im)
    sage, pale, orange = (140, 150, 122, 255), (224, 228, 212, 255), (255, 122, 42, 255)
    # the table and the net
    d.line([(10 * u, 45 * u), (54 * u, 45 * u)], fill=pale, width=int(2 * u))
    d.line([(32 * u, 45 * u), (32 * u, 37 * u)], fill=pale, width=int(2.2 * u))
    # the ball's path: down onto this side, up over the net
    dots = [(10 + 11 * t, 21 + 24 * t * t) for t in (i / 5 for i in range(6))]
    dots += [(21 + 19 * t, 45 - 21 * t - 16 * t * (1 - t)) for t in (i / 6 for i in range(1, 6))]
    for x, y in dots:
        d.ellipse([(x - 1.5) * u, (y - 1.5) * u, (x + 1.5) * u, (y + 1.5) * u], fill=pale)
    d.ellipse([34.5 * u, 8.5 * u, 57.5 * u, 31.5 * u], outline=sage, width=int(1.0 * u))
    d.ellipse([38 * u, 12 * u, 54 * u, 28 * u], fill=orange)
    return im.resize((n, n), Image.LANCZOS)


open("assets/icon.rgba", "wb").write(draw(64).tobytes())
draw(256).save("assets/pingpong.png")

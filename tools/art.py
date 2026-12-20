"""Shapes shared by the proofs and the firmware assets: the Ferrite logo and small UI icons.

Every shape is a function draw(d, n) that draws white on an n x n Pillow "L" image. mask() renders it
at 8x and scales down, then quantises to 4 bits, which is what the firmware stores.
"""
import math
import os

from PIL import Image, ImageDraw, ImageFont


def mask(size, draw_fn):
    big = Image.new("L", (size * 8, size * 8), 0)
    draw_fn(ImageDraw.Draw(big), size * 8)
    small = big.resize((size, size), Image.LANCZOS)
    return bytes((v * 15 + 127) // 255 for v in small.getdata())


# Ferrite logo: a toroid core (ring) with 14 windings over 270 degrees, in a 120-unit box.
# The geometry of assets/logo/ferrite-logo.svg, the windings reaching a little further in (to the hole, ferrite#672).
# Ring and windings are separate masks (two colours).
def toroid_ring(d, n, r=38, width=16, label=None):
    """The ring: outer radius r, `width` thick (units of the 120 box). A label (a flavour's: "XL") is cut out of
    the ring's bottom, in the gap between the first and last windings, in the wordmark's face (Barlow)."""
    k = n / 120
    d.ellipse([(60 - r) * k, (60 - r) * k, (60 + r) * k, (60 + r) * k], outline=255, width=int(width * k))
    if label:
        f = ImageFont.truetype(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "fonts",
                                            "BarlowSemiCondensed-SemiBold.ttf"), int(21 * k))
        d.text((60 * k, (60 + r - 5) * k), label, font=f, fill=0, anchor="ms")


# Ferrite XL's logo (ferrite#672): the same toroid with a fatter ring (24 units, out to 42) and "XL" on it.
def toroid_ring_xl(d, n):
    toroid_ring(d, n, r=42, width=24, label="XL")


def toroid_wind(d, n, r0=21.5, r1=52):
    """The 14 windings over 270 degrees, from radius r0 to r1: on the standard ring (22 to 38) from just inside
    the hole's edge, so each visibly reaches it (ferrite#672; they started at 24 before), to 14 past the outer
    edge."""
    k = n / 120
    for i in range(14):
        a = math.radians(-225 + i * 270 / 13)
        d.line([((60 + r0 * math.cos(a)) * k, (60 + r0 * math.sin(a)) * k),
                ((60 + r1 * math.cos(a)) * k, (60 + r1 * math.sin(a)) * k)], fill=255, width=max(1, int(5 * k)))


# Ferrite XL's windings, on its ring (18 to 42): from just inside the hole's edge (17.5) to 57 past the outer edge
# (the standard's 14 past it, scaled to the thickness, would be 63, outside the 120-unit box). Near the hole they crowd, so each
# narrows from 5 units wide at radius 24 to 3 at its inner end: the windings stay apart there (the boot
# animation finds a pixel's winding once per run along a row, bootanim.rs). The label sits in the windings'
# 90-degree gap at the bottom, clear of the first and last.
def toroid_wind_xl(d, n, r0=17.5, w0=3, rt=24, r1=57, w=5):
    k = n / 120
    for i in range(14):
        a = math.radians(-225 + i * 270 / 13)
        c, s = math.cos(a), math.sin(a)
        side = [(r0, w0 / 2), (rt, w / 2), (r1, w / 2)]
        d.polygon([((60 + r * c - h * s) * k, (60 + r * s + h * c) * k) for r, h in side] +
                  [((60 + r * c + h * s) * k, (60 + r * s - h * c) * k) for r, h in reversed(side)], fill=255)


def check(d, n):
    d.line([(n * .15, n * .52), (n * .40, n * .76), (n * .86, n * .26)], fill=255, width=int(n * .14), joint="curve")


def star(d, n):
    """A five-pointed star (★), point up: the text fonts' drawn glyph for the priority channel (decision 157)."""
    c, ro, ri = n / 2, n / 2, n / 2 * 0.42
    pts = [(c + (ro if i % 2 == 0 else ri) * math.sin(math.radians(i * 36)),
            c + 0.06 * n - (ro if i % 2 == 0 else ri) * math.cos(math.radians(i * 36))) for i in range(10)]
    d.polygon(pts, fill=255)


def dot(d, n):
    d.ellipse([n * .25, n * .25, n * .75, n * .75], outline=255, width=int(n * .1))


def cross(d, n):
    w = int(n * .14)
    d.line([(n * .22, n * .22), (n * .78, n * .78)], fill=255, width=w)
    d.line([(n * .78, n * .22), (n * .22, n * .78)], fill=255, width=w)


def lock(d, n):
    d.rounded_rectangle([n * .2, n * .45, n * .8, n * .9], radius=n * .08, outline=255, width=int(n * .1))
    d.arc([n * .32, n * .12, n * .68, n * .62], 180, 360, fill=255, width=int(n * .1))


def gps(d, n):
    d.ellipse([n * .22, n * .22, n * .78, n * .78], outline=255, width=int(n * .11))
    for a, b in (((.5, 0), (.5, .2)), ((.5, .8), (.5, 1)), ((0, .5), (.2, .5)), ((.8, .5), (1, .5))):
        d.line([(a[0] * n, a[1] * n), (b[0] * n, b[1] * n)], fill=255, width=int(n * .11))


def bt(d, n):
    pts = [(.25, .3), (.75, .7), (.5, .92), (.5, .08), (.75, .3), (.25, .7)]
    d.line([(x * n, y * n) for x, y in pts], fill=255, width=int(n * .1), joint="curve")

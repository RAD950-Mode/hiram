#!/usr/bin/env python3
"""Render Ferrite's own APRS symbol icons (ferrite#593) from symbols.txt.

    ../.venv/bin/python tools/aprs-symbols/render.py            # from ferrite/
        -> target/aprs-symbols.bin, target/aprs-symbols-preview.html
    ... render.py --sheet target/aprs-symbols-sheet.png         # also a contact sheet
    ... render.py --app target/aprs-symbols-app                 # the phone apps' sheet (.png, .json)

Each icon is drawn on a 64x64 grid (supersampled 4x, so anti-aliased), then
box-filtered down to 16x16 and stored as 4-bit grey (0 = clear, 15 = full).
The source format is described at the top of symbols.txt.

Binary layout (version 1):
    header, 16 bytes: b"APSY", u8 version=1, u8 size=16, u8 bits=4, u8 tables=2,
                      u16 LE codes per table=94, u16 LE icon bytes=128, 4 zero bytes
    then 188 icons: primary '/' codes 0x21..0x7E, then alternate '\\' the same;
    each icon 16 rows x 8 bytes, two pixels a byte, the left one in the high nibble.
    All zeros = no icon (the radio shows the text tag).
"""
import argparse
import base64
import json
import html
import io
import math
import os
import struct
import sys

from PIL import Image, ImageDraw, ImageFont

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.normpath(os.path.join(HERE, "..", ".."))
FONT = os.path.join(REPO, "fonts", "JetBrainsMono-ExtraBold.ttf")

GRID = 64          # drawing units
SS = 4             # supersampling per unit
SIZE = 16          # output pixels
CODES = [chr(c) for c in range(0x21, 0x7F)]
TABLES = ["/", "\\"]
DEFAULT_W = 6.0
DEFAULT_CLEAR = (16, 12, 48, 48)   # overlay clear box: pixels 4..11 across, 3..11 down (8x9)

HEADER = b"APSY" + struct.pack("<BBBBHH", 1, SIZE, 4, 2, len(CODES), SIZE * SIZE // 2) + bytes(4)


class SourceError(Exception):
    pass


class Symbol:
    def __init__(self, table, code, name, overlay, line):
        self.table, self.code, self.name, self.overlay, self.line = table, code, name, overlay, line
        self.shapes = []
        self.clear = DEFAULT_CLEAR if overlay else None


def parse(text):
    """-> (defs: name -> [shape], symbols: {(table, code): Symbol})."""
    defs, syms = {}, {}
    cur = None
    for n, raw in enumerate(text.splitlines(), 1):
        line = raw.rstrip()      # comments are whole lines: '#' is a symbol code
        if line.lstrip().startswith("#") and not line.startswith("sym") or not line.strip():
            continue
        if not line[0].isspace():
            words = line.split()
            if words[0] == "def":
                if len(words) != 2:
                    raise SourceError(f"line {n}: def NAME")
                cur = defs.setdefault(words[1], [])
                if cur:
                    raise SourceError(f"line {n}: def {words[1]} twice")
            elif words[0] == "sym":
                if len(words) < 3 or words[1] not in TABLES or len(words[2]) != 1 or words[2] not in CODES:
                    raise SourceError(f"line {n}: sym TABLE CODE [overlay] NAME")
                overlay = len(words) > 3 and words[3] == "overlay"
                name = " ".join(words[4:] if overlay else words[3:])
                key = (words[1], words[2])
                if key in syms:
                    raise SourceError(f"line {n}: {key[0]}{key[1]} twice")
                s = Symbol(words[1], words[2], name, overlay, n)
                syms[key] = s
                cur = s.shapes
            else:
                raise SourceError(f"line {n}: expected def or sym, got {words[0]!r}")
            continue
        if cur is None:
            raise SourceError(f"line {n}: shape outside a def or sym")
        words = line.split()
        if words[0] == "clearbox":
            s = list(syms.values())[-1] if syms else None
            if s is None or s.shapes is not cur:
                raise SourceError(f"line {n}: clearbox belongs in a sym")
            s.clear = tuple(float(v) for v in words[1].split(",") + words[2].split(","))
            continue
        cur.append((n, words))
    for s in syms.values():
        if s.clear and not s.overlay:
            raise SourceError(f"line {s.line}: clearbox on a symbol without overlay")
    return defs, syms


class Xform:
    """x' = s * (flip ? 64 - x : x) + dx, likewise y without the flip."""

    def __init__(self, dx=0.0, dy=0.0, s=1.0, flip=False):
        self.dx, self.dy, self.s, self.flip = dx, dy, s, flip

    def pt(self, x, y):
        if self.flip:
            x = GRID - x
        return (x * self.s + self.dx) * SS, (y * self.s + self.dy) * SS

    def len(self, v):
        return v * self.s * SS

    def angles(self, a0, a1):
        return (180 - a1, 180 - a0) if self.flip else (a0, a1)

    def then(self, inner):
        """The transform that applies `inner` first, then self."""
        out = Xform(s=self.s * inner.s, flip=self.flip != inner.flip)
        xi = (GRID if inner.flip else 0.0) * inner.s + inner.dx      # inner's image of x = 0
        xo = (GRID - xi if self.flip else xi) * self.s + self.dx
        out.dx = xo - (GRID if out.flip else 0.0) * out.s
        out.dy = inner.dy * self.s + self.dy
        return out


def nums(word, n=2):
    try:
        v = [float(p) for p in word.split(",")]
    except ValueError:
        raise SourceError(f"bad numbers {word!r}") from None
    if len(v) != n:
        raise SourceError(f"expected {n} numbers in {word!r}")
    return v


def split_opts(words):
    pos, opt = [], {}
    for w in words:
        if "=" in w:
            k, v = w.split("=", 1)
            opt[k] = v
        elif w == "flip":
            opt["flip"] = True
        else:
            pos.append(w)
    return pos, opt


_fonts = {}


def font(px):
    px = max(1, int(round(px)))
    if px not in _fonts:
        _fonts[px] = ImageFont.truetype(FONT, px)
    return _fonts[px]


def draw_shapes(d, shapes, defs, xf, depth=0):
    if depth > 8:
        raise SourceError("use nests too deep")
    for n, words in shapes:
        try:
            draw_one(d, words, defs, xf, depth)
        except SourceError as e:
            raise SourceError(f"line {n}: {e}") from None
        except (ValueError, IndexError) as e:
            raise SourceError(f"line {n}: {e}") from None


def stroke(d, pts, w, ink, closed=False):
    if closed:
        pts = pts + [pts[0]]
    if len(pts) >= 2:
        d.line(pts, fill=ink, width=max(1, int(round(w))), joint="curve")
    r = w / 2
    for x, y in pts:
        d.ellipse((x - r, y - r, x + r, y + r), fill=ink)


def draw_one(d, words, defs, xf, depth):
    op = words[0]
    ink = 255
    if op.startswith("-"):
        ink, op = 0, op[1:]
    if op == "text":
        # text CX,CY SIZE STRING (the rest of the line, spaces kept as one)
        cx, cy = nums(words[1])
        size = float(words[2])
        s = " ".join(words[3:])
        x, y = xf.pt(cx, cy)
        d.text((x, y), s, fill=ink, font=font(xf.len(size)), anchor="mm")
        return
    pos, opt = split_opts(words[1:])
    w = xf.len(float(opt.get("w", DEFAULT_W)))
    if op == "use":
        name = pos[0]
        if name not in defs:
            raise SourceError(f"no def {name!r}")
        dx, dy = nums(pos[1]) if len(pos) > 1 else (0.0, 0.0)
        inner = Xform(dx, dy, float(opt.get("s", 1)), bool(opt.get("flip")))
        draw_shapes(d, defs[name], defs, xf.then(inner), depth + 1)
        return
    if op in ("line", "polyline"):
        stroke(d, [xf.pt(*nums(p)) for p in pos], w, ink)
    elif op == "poly":
        d.polygon([xf.pt(*nums(p)) for p in pos], fill=ink)
    elif op == "polyo":
        stroke(d, [xf.pt(*nums(p)) for p in pos], w, ink, closed=True)
    elif op in ("circle", "circleo", "ellipse", "ellipseo"):
        cx, cy = nums(pos[0])
        if op.startswith("circle"):
            rx = ry = float(pos[1])
        else:
            rx, ry = nums(pos[1])
        x, y = xf.pt(cx, cy)
        rx, ry = xf.len(rx), xf.len(ry)
        if op.endswith("o"):
            h = w / 2
            d.ellipse((x - rx - h, y - ry - h, x + rx + h, y + ry + h), outline=ink, width=max(1, int(round(w))))
        else:
            d.ellipse((x - rx, y - ry, x + rx, y + ry), fill=ink)
    elif op in ("rect", "recto"):
        (x0, y0), (x1, y1) = xf.pt(*nums(pos[0])), xf.pt(*nums(pos[1]))
        x0, x1 = sorted((x0, x1))
        y0, y1 = sorted((y0, y1))
        r = xf.len(float(opt.get("r", 0)))
        if op == "rect":
            d.rounded_rectangle((x0, y0, x1, y1), radius=r, fill=ink)
        else:
            h = w / 2
            d.rounded_rectangle((x0 - h, y0 - h, x1 + h, y1 + h), radius=r + h if r else 0,
                                outline=ink, width=max(1, int(round(w))))
    elif op in ("arc", "pie"):
        cx, cy = nums(pos[0])
        r = xf.len(float(pos[1]))
        a0, a1 = xf.angles(float(pos[2]), float(pos[3]))
        x, y = xf.pt(cx, cy)
        if op == "pie":
            d.pieslice((x - r, y - r, x + r, y + r), a0, a1, fill=ink)
        else:
            h = w / 2
            d.arc((x - r - h, y - r - h, x + r + h, y + r + h), a0, a1, fill=ink, width=max(1, int(round(w))))
            for a in (a0, a1):   # round caps
                px, py = x + r * math.cos(math.radians(a)), y + r * math.sin(math.radians(a))
                d.ellipse((px - h, py - h, px + h, py + h), fill=ink)
    elif op in ("star", "staro", "ngon", "ngono"):
        # star CX,CY R,r N [a=DEG] / ngon CX,CY R N [a=DEG]; a = first point's angle (-90 = up)
        cx, cy = nums(pos[0])
        if op.startswith("star"):
            ro, ri = nums(pos[1])
            radii = [ro, ri]
        else:
            radii = [float(pos[1])]
        n = int(pos[2]) * len(radii)
        a0 = float(opt.get("a", -90))
        pts = []
        for i in range(n):
            a = math.radians(a0 + 360.0 * i / n)
            r = radii[i % len(radii)]
            pts.append(xf.pt(cx + r * math.cos(a), cy + r * math.sin(a)))
        if op.endswith("o"):
            stroke(d, pts, w, ink, closed=True)
        else:
            d.polygon(pts, fill=ink)
    else:
        raise SourceError(f"unknown shape {op!r}")


def render_big(sym, defs):
    """-> the 256x256 'L' image the icons are cut down from."""
    big = Image.new("L", (GRID * SS, GRID * SS), 0)
    d = ImageDraw.Draw(big)
    draw_shapes(d, sym.shapes, defs, Xform())
    if sym.overlay and sym.clear and sym.shapes:
        x0, y0, x1, y1 = sym.clear
        d.rectangle((x0 * SS, y0 * SS, x1 * SS - 1, y1 * SS - 1), fill=0)
    return big


def render64(sym, defs):
    """-> the anti-aliased 64x64 'L' image."""
    return render_big(sym, defs).resize((GRID, GRID), Image.BOX)


APP_PX = 96   # the phone apps' icon (32 pt at @3x)
APP_COLS = 16


def app_sheet(path, src=None, px=APP_PX):
    """The phone apps' sheet (Ferrite Pocket, iOS and Android: the same icons as the radio, drawn at their size from
    the same shapes): `path`.png, white on clear, icon i = table * 94 + (code - 0x21) at column i % 16, row i // 16,
    for the apps to tint as the radio does; and `path`.json: the size, the columns, and for each symbol that takes an
    overlay character its clear box (fractions of the icon) to draw it in. An empty icon stays clear (the apps show
    their own)."""
    defs, syms = load(src)
    n = len(TABLES) * len(CODES)
    sheet_img = Image.new("RGBA", (APP_COLS * px, math.ceil(n / APP_COLS) * px), (255, 255, 255, 0))
    overlays, drawn = {}, 0
    for ti, t in enumerate(TABLES):
        for ci, c in enumerate(CODES):
            sym = syms.get((t, c))
            if sym is None or not sym.shapes:
                continue
            i = ti * len(CODES) + ci
            alpha = render_big(sym, defs).resize((px, px), Image.LANCZOS)
            icon = Image.new("RGBA", (px, px), (255, 255, 255, 0))
            icon.putalpha(alpha)
            sheet_img.paste(icon, ((i % APP_COLS) * px, (i // APP_COLS) * px))
            drawn += 1
            if sym.overlay and sym.clear:
                x0, y0, x1, y1 = sym.clear
                overlays[t + c] = [round(v / GRID, 4) for v in (x0, y0, x1, y1)]
    sheet_img.save(path + ".png", optimize=True)
    meta = {"about": "Ferrite's own APRS symbol icons (tools/aprs-symbols in FerriteFW/ferrite), as on the radio",
            "size": px, "columns": APP_COLS, "codes": len(CODES), "tables": list(TABLES), "overlay": overlays}
    with open(path + ".json", "w", encoding="utf-8") as f:
        json.dump(meta, f, indent=1, sort_keys=True)
    return drawn


def to16(img64):
    """64x64 grey -> 16x16 list of rows of 0..15."""
    small = img64.resize((SIZE, SIZE), Image.BOX)
    px = list(small.tobytes())
    return [[(px[y * SIZE + x] * 15 + 127) // 255 for x in range(SIZE)] for y in range(SIZE)]


def pack(rows):
    out = bytearray()
    for row in rows:
        for x in range(0, SIZE, 2):
            out.append((row[x] << 4) | row[x + 1])
    return bytes(out)


def unpack(icon):
    rows = []
    for y in range(SIZE):
        row = []
        for b in icon[y * 8:(y + 1) * 8]:
            row += [b >> 4, b & 15]
        rows.append(row)
    return rows


def load(path=None):
    path = path or os.path.join(HERE, "symbols.txt")
    with open(path, encoding="utf-8") as f:
        return parse(f.read())


def build(path=None):
    """-> (binary bytes, {(table, code): Symbol}, {(table, code): 64x64 image})."""
    defs, syms = load(path)
    blob = bytearray(HEADER)
    imgs = {}
    for t in TABLES:
        for c in CODES:
            s = syms.get((t, c))
            if s is None or not s.shapes:
                blob += bytes(SIZE * SIZE // 2)
                continue
            img = render64(s, defs)
            imgs[(t, c)] = img
            blob += pack(to16(img))
    return bytes(blob), syms, imgs


THEMES = [("white on black", (255, 255, 255), (0, 0, 0)),
          ("black on white", (0, 0, 0), (255, 255, 255)),
          ("amber on black", (255, 176, 0), (0, 0, 0))]


def tinted(rows, fg, bg):
    img = Image.new("RGB", (SIZE, SIZE))
    img.putdata([tuple(round(b + (f - b) * v / 15) for f, b in zip(fg, bg)) for row in rows for v in row])
    return img


def png_uri(img):
    buf = io.BytesIO()
    img.save(buf, "PNG", optimize=True)
    return "data:image/png;base64," + base64.b64encode(buf.getvalue()).decode()


def preview(blob, syms):
    parts = ["""<!doctype html><html><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>Ferrite APRS symbols</title><style>
body{background:#222;color:#ddd;font:13px system-ui,sans-serif;margin:16px}
h2{margin:24px 0 8px}
.grid{display:grid;grid-template-columns:repeat(auto-fill,minmax(150px,1fr));gap:6px}
.c{background:#333;padding:6px;border-radius:4px}
.c.e{opacity:.45}
.t{font-family:ui-monospace,monospace;font-weight:bold}
.n{font-size:11px;min-height:2.6em}
.r{display:flex;gap:4px;align-items:end;margin-top:4px}
img{image-rendering:pixelated;display:block}
.x4{width:64px;height:64px}
.ov{font-size:10px;color:#fb0}
</style></head><body>
<h1>Ferrite APRS symbols</h1>
<p>Each icon at 1x and 4x: white on black, black on white, amber on black.
Overlay symbols (marked) keep the centre clear for the radio's overlay character.</p>
"""]
    for ti, t in enumerate(TABLES):
        parts.append(f"<h2>{'Primary' if t == '/' else 'Alternate'} table <span class=t>{html.escape(t)}</span></h2><div class=grid>")
        for ci, c in enumerate(CODES):
            off = 16 + (ti * len(CODES) + ci) * 128
            icon = blob[off:off + 128]
            s = syms.get((t, c))
            name = s.name if s else ""
            empty = not any(icon)
            cell = [f"<div class='c{' e' if empty else ''}'><div class=t>{html.escape(t + c)} "
                    f"<small>0x{ord(c):02X}</small></div><div class=n>{html.escape(name) or '&nbsp;'}"]
            if s and s.overlay:
                cell.append(" <span class=ov>[overlay]</span>")
            cell.append("</div>")
            if empty:
                cell.append("<div class=n>no icon (text tag)</div>")
            else:
                rows = unpack(icon)
                for _, fg, bg in THEMES:
                    uri = png_uri(tinted(rows, fg, bg))
                    cell.append(f"<div class=r><img src='{uri}' width=16 height=16><img class=x4 src='{uri}'></div>")
            cell.append("</div>")
            parts.append("".join(cell))
        parts.append("</div>")
    parts.append("</body></html>\n")
    return "".join(parts)


def sheet(blob, syms, path, scale=4):
    """A contact sheet for checking the set by eye: 16 icons a row, per table."""
    cols, cell = 16, SIZE * scale + 6
    rows_per = math.ceil(len(CODES) / cols)
    img = Image.new("L", (cols * cell, 2 * rows_per * cell + cell), 40)
    for ti in range(2):
        for ci in range(len(CODES)):
            off = 16 + (ti * len(CODES) + ci) * 128
            rows = unpack(blob[off:off + 128])
            ic = Image.new("L", (SIZE, SIZE))
            ic.putdata([v * 17 for r in rows for v in r])
            ic = ic.resize((SIZE * scale, SIZE * scale), Image.NEAREST)
            x = (ci % cols) * cell + 3
            y = (ti * (rows_per * cell + cell // 2)) + (ci // cols) * cell + 3
            img.paste(0, (x, y, x + SIZE * scale, y + SIZE * scale))
            img.paste(ic, (x, y))
    img.save(path)


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--src", default=os.path.join(HERE, "symbols.txt"))
    ap.add_argument("--out", default=os.path.join(REPO, "target", "aprs-symbols.bin"))
    ap.add_argument("--preview", default=os.path.join(REPO, "target", "aprs-symbols-preview.html"))
    ap.add_argument("--sheet", help="also write a contact-sheet PNG here")
    ap.add_argument("--app", help="also write the phone apps' sheet here (PATH.png and PATH.json)")
    a = ap.parse_args()
    try:
        blob, syms, _ = build(a.src)
    except SourceError as e:
        sys.exit(f"{a.src}: {e}")
    os.makedirs(os.path.dirname(a.out) or ".", exist_ok=True)
    with open(a.out, "wb") as f:
        f.write(blob)
    with open(a.preview, "w", encoding="utf-8") as f:
        f.write(preview(blob, syms))
    if a.sheet:
        sheet(blob, syms, a.sheet)
    if a.app:
        print(f"{a.app}.png, .json: {app_sheet(a.app, a.src)} icons at {APP_PX} px")
    drawn = sum(1 for i in range(188) if any(blob[16 + i * 128:16 + (i + 1) * 128]))
    print(f"{a.out}: {len(blob)} bytes, {drawn} icons, {188 - drawn} empty; preview {a.preview}")


if __name__ == "__main__":
    main()

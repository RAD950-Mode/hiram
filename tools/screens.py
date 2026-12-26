#!/usr/bin/env python3
"""The golden screens that changed, to look at: one HTML page and contact sheets (`just screens`).

    tools/screens.py                          origin/main against the working tree
    tools/screens.py v0.9.17 HEAD             two refs
    tools/screens.py --merge-base             only this branch's own changes, when origin/main has moved on
    tools/screens.py --all --radios           every screen, and sheets of the three radios side by side

Writes `target/screens/index.html` (self-contained: before, after and difference of every changed screen, sorted by
how much changed, and the same screen on the other radios) and PNG sheets beside it: `overview-*` (every changed
screen as it is now, the changed area boxed), `sheet-*` (before, after, difference at 2x, the most changed first) and
with --radios `radios-*` (a screen on every radio). Needs Pillow (the repo's .venv).
"""
import argparse
import base64
import html
import io
import json
import os
import re
import subprocess
import sys
import tarfile

from PIL import Image, ImageChops, ImageDraw

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
GOLDEN = "sim/golden"
WORKTREE = "."
# a folder of sim/golden -> the radio's name, in the order they're shown; any other folder with PNGs shows by its own name
RADIOS = {"": "RT-950 Pro", "rt950xl": "Ferrite XL", "rm08": "RM-08"}
MARK = (255, 0, 255)
BACK, INK = (70, 70, 74), (255, 255, 255)


def git(root, *args):
    return subprocess.run(["git", "-C", root, *args], stdout=subprocess.PIPE, check=True).stdout


def split(path):
    """A path under sim/golden -> (radio folder, name), or None when it isn't a screen."""
    parts = path.split("/")
    if len(parts) > 2 or not path.endswith(".png"):
        return None
    return ("" if len(parts) == 1 else parts[0], parts[-1][:-4])


def load(root, ref):
    """{(radio, name): the PNG's bytes} of the goldens at `ref`; WORKTREE reads the files as they are now."""
    if ref == WORKTREE:
        base = os.path.join(root, GOLDEN)
        paths = [os.path.relpath(os.path.join(d, f), base).replace(os.sep, "/") for d, _, files in os.walk(base) for f in files]
        out = {}
        for p in filter(split, paths):
            with open(os.path.join(base, p), "rb") as f:
                out[split(p)] = f.read()
        return out
    with tarfile.open(fileobj=io.BytesIO(git(root, "archive", ref, GOLDEN))) as tar:
        files = {m.name[len(GOLDEN) + 1:]: m for m in tar if m.isfile()}
        return {split(p): tar.extractfile(m).read() for p, m in files.items() if split(p)}


def plain(name):
    """The name without the jump list's number, which moves when a screen is added before it."""
    return re.sub(r"^\d{3}-", "", name)


def keyed(shots):
    """{(radio, plain name): (name, bytes)}; a plain name used twice on a radio keeps its number."""
    count = {}
    for r, n in shots:
        count[r, plain(n)] = count.get((r, plain(n)), 0) + 1
    return {(r, plain(n) if count[r, plain(n)] == 1 else n): (n, v) for (r, n), v in shots.items()}


def image(data):
    return Image.open(io.BytesIO(data)).convert("RGB")


def compare(old, new):
    """(changed pixels, their box or None, the difference: `new` dimmed with the changed pixels in magenta)."""
    if old.size != new.size:
        return new.width * new.height, (0, 0, *new.size), Image.new("RGB", new.size, MARK)
    r, g, b = ImageChops.difference(old, new).split()
    mask = ImageChops.lighter(ImageChops.lighter(r, g), b).point(lambda v: 255 if v else 0)
    out = new.convert("L").point(lambda v: v // 3).convert("RGB")
    out.paste(MARK, mask=mask)
    return mask.histogram()[255], mask.getbbox(), out


class Change:
    """One screen on one radio: `kind` is changed, new, removed or same."""

    def __init__(self, radio, key, name, kind, old, new, pixels=0, box=None, diff=None):
        self.radio, self.key, self.name, self.kind = radio, key, name, kind
        self.old, self.new, self.pixels, self.box, self.diff = old, new, pixels, box, diff

    @property
    def share(self):
        im = self.new or self.old
        return self.pixels / (im.width * im.height)


def order(radio):
    known = list(RADIOS)
    return (known.index(radio) if radio in known else len(known), radio)


def changes(before, after, radios=None, everything=False):
    """The screens that differ in pixels, the most changed first (new and removed ones count as wholly changed)."""
    a, b, out = keyed(before), keyed(after), []
    for k in set(a) | set(b):
        radio, key = k
        if radios is not None and radio not in radios:
            continue
        o, n = a.get(k), b.get(k)
        if o and n and o[1] == n[1]:
            if everything:
                out.append(Change(radio, key, n[0], "same", None, image(n[1])))
            continue
        old, new = (image(v[1]) if v else None for v in (o, n))
        if old and new:
            px, box, diff = compare(old, new)
            if px or everything:
                out.append(Change(radio, key, n[0], "changed" if px else "same", old if px else None, new, px, box, diff if px else None))
        else:
            im = new or old
            out.append(Change(radio, key, (n or o)[0], "new" if new else "removed", old, new, im.width * im.height))
    return sorted(out, key=lambda c: (-c.share, order(c.radio), c.name))


# ---- contact sheets ----

def cell(im, scale, box=None):
    im = im.resize((im.width * scale, im.height * scale), Image.NEAREST)
    if box:
        x0, y0, x1, y1 = (v * scale for v in box)
        ImageDraw.Draw(im).rectangle((max(x0 - 2, 0), max(y0 - 2, 0), min(x1 + 1, im.width - 1), min(y1 + 1, im.height - 1)), outline=MARK)
    return im


def sheet(rows, gap=10, label=16):
    """`rows` of (text, image) cells on one picture."""
    widths = [sum(im.width + gap for _, im in r) + gap for r in rows]
    heights = [max(im.height for _, im in r) + label + gap for r in rows]
    out = Image.new("RGB", (max(widths), sum(heights)), BACK)
    d, y = ImageDraw.Draw(out), 0
    for r, h in zip(rows, heights):
        x = gap
        for text, im in r:
            d.text((x, y + 2), text, fill=INK)
            out.paste(im, (x, y + label))
            x += im.width + gap
        y += h
    return out


def paged(rows, tall=2000):
    """The rows in pages about `tall` px high."""
    page, h = [], 0
    for r in rows:
        rh = max(im.height for _, im in r) + 26
        if page and h + rh > tall:
            yield page
            page, h = [], 0
        page.append(r)
        h += rh
    if page:
        yield page


def radio_name(r):
    return RADIOS.get(r, r)


def write_sheets(out, items, latest, limit, radios):
    """The PNG sheets in `out`; returns their file names."""
    names = []

    def save(stem, rows):
        for i, page in enumerate(paged(rows)):
            names.append(f"{stem}-{i + 1:02}.png")
            sheet(page).save(os.path.join(out, names[-1]))

    for radio in sorted({c.radio for c in items}, key=order):
        cells = [(f"{c.name} {c.share:.1%}"[:38], cell(c.new or c.old, 1, c.box)) for c in items if c.radio == radio]
        per = max(1, 1560 // (cells[0][1].width + 10))
        save(f"overview-{radio or 'rt950'}", [cells[i:i + per] for i in range(0, len(cells), per)])
    rows = []
    for c in [c for c in items if c.kind != "same"][:limit]:
        text = f"{radio_name(c.radio)} {c.name}: {c.kind} {c.share:.1%}"
        rows.append([(t, cell(im, 2)) for t, im in ((text, c.old), ("after", c.new), ("difference", c.diff)) if im])
        rows[-1][0] = (text, rows[-1][0][1])
    save("sheet", rows)
    if radios:
        rows = []
        for key in sorted({c.key for c in items}):
            row = [(f"{radio_name(r)} {n}", cell(im, 2)) for r, n, im in latest(key)]
            if row:
                rows.append(row)
        save("radios", rows)
    return names


# ---- the page ----

PAGE = """<!DOCTYPE html>
<html lang="en-CA"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>@TITLE@</title><style>
body{margin:0;background:#26272b;color:#eee;font:14px/1.4 system-ui,sans-serif}
header{position:sticky;top:0;z-index:1;background:#17181b;padding:10px 16px;display:flex;flex-wrap:wrap;gap:8px 16px;align-items:center}
h1{font-size:16px;margin:0}
select,input{font:inherit;background:#26272b;color:#eee;border:1px solid #666;border-radius:4px;padding:3px 6px}
article{padding:14px 16px;border-top:1px solid #44464d;content-visibility:auto;contain-intrinsic-size:auto 720px}
h2{font-size:15px;margin:0 0 8px}
h2 small{font-weight:400;color:#b8bac2;margin-left:8px}
.row{display:flex;flex-wrap:wrap;gap:12px}
figure{margin:0}
figcaption{color:#b8bac2;font-size:13px}
img{display:block;image-rendering:pixelated;border:1px solid #55575f}
.flip{cursor:pointer}
summary{cursor:pointer;margin:10px 0;color:#9cc4ff}
</style></head><body>
<header><h1>@TITLE@</h1><span id="n"></span>
<label>Sort <select id="sort"><option value="most">most changed</option><option value="least">least changed</option><option value="name">name</option></select></label>
<label>Radio <select id="radio"><option value="">all</option></select></label>
<label>Kind <select id="kind"><option value="">all</option></select></label>
<label>Size <select id="zoom"><option>1</option><option selected>2</option><option>3</option><option>4</option></select></label>
<label>Name <input id="find" size="14"></label>
<span>Click a before or after picture to flip between the two.</span></header>
<main id="list"></main>
<script>
const D=@DATA@;
const $=i=>document.getElementById(i),el=(t,p={},...k)=>{const e=Object.assign(document.createElement(t),p);e.append(...k);return e};
const pic=i=>{const m=D.images[i],e=el('img',{src:'data:image/png;base64,'+m[2],alt:''});e.w=m[0];size(e);return e};
const size=e=>e.style.width=e.w*$('zoom').value+'px';
const fig=(i,t)=>el('figure',{},el('figcaption',{textContent:t}),pic(i));
function card(c){
  const a=el('article'),row=el('div',{className:'row'});
  a.append(el('h2',{},c.name,el('small',{textContent:c.radio+' · '+c.kind+(c.kind=='changed'?' · '+c.pixels+' px, '+(c.share*100).toFixed(1)+' %':'')})),row);
  for(const [k,t] of [['old','before'],['new',c.kind=='same'?'now':'after'],['diff','difference']]){
    if(c[k]==null)continue;
    const f=fig(c[k],t);row.append(f);
    if(k!='diff'&&c.old!=null&&c.new!=null){const im=f.lastChild,other=k=='old'?'new':'old';let s=k;im.className='flip';
      im.onclick=()=>{s=s==k?other:k;im.src=pic(c[s]).src;f.firstChild.textContent=s=='old'?'before':'after'}}
  }
  const r=D.radios[c.key]||[];
  if(r.length>1){const d=el('details',{},el('summary',{textContent:'The same screen on '+r.length+' radios'}));
    d.ontoggle=()=>{if(d.open&&d.children.length<2)d.append(el('div',{className:'row'},...r.map(x=>fig(x[2],x[0]+' · '+x[1]))))};a.append(d)}
  return a;
}
const by={most:(a,b)=>b.share-a.share,least:(a,b)=>a.share-b.share,name:(a,b)=>a.key.localeCompare(b.key)||a.radio.localeCompare(b.radio)};
function draw(){
  const f=$('find').value.toLowerCase(),l=D.items.filter(c=>(!$('radio').value||c.radio==$('radio').value)&&(!$('kind').value||c.kind==$('kind').value)&&c.name.includes(f)).sort(by[$('sort').value]);
  $('n').textContent=l.length+' of '+D.items.length+' screens';$('list').replaceChildren(...l.map(card));
}
for(const k of ['radio','kind'])for(const v of new Set(D.items.map(c=>c[k])))$(k).append(el('option',{textContent:v}));
for(const k of ['sort','radio','kind'])$(k).onchange=draw;
$('find').oninput=draw;$('zoom').onchange=()=>document.querySelectorAll('img').forEach(size);
draw();
</script></body></html>
"""


def page(title, items, latest):
    """The gallery as one HTML text; a picture used twice is in it once."""
    images, seen = [], {}

    def add(im):
        if im is None:
            return None
        k = (im.size, im.tobytes())
        if k not in seen:
            buf = io.BytesIO()
            im.save(buf, "PNG", optimize=True)
            seen[k] = len(images)
            images.append([im.width, im.height, base64.b64encode(buf.getvalue()).decode()])
        return seen[k]

    data = {
        "items": [{"key": c.key, "name": c.name, "radio": radio_name(c.radio), "kind": c.kind, "pixels": c.pixels,
                   "share": c.share, "old": add(c.old), "new": add(c.new), "diff": add(c.diff)} for c in items],
        "radios": {k: [[radio_name(r), n, add(im)] for r, n, im in latest(k)] for k in {c.key for c in items}},
        "images": images,
    }
    return PAGE.replace("@TITLE@", html.escape(title)).replace("@DATA@", json.dumps(data).replace("</", "<\\/"))


def main(argv=None, root=ROOT):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("before", nargs="?", default="origin/main")
    ap.add_argument("after", nargs="?", default=WORKTREE, help="a ref, or . for the working tree (the default)")
    ap.add_argument("--merge-base", action="store_true", help="compare with where the branch left BEFORE")
    ap.add_argument("--radio", action="append", help="only this radio: rt950, rt950xl, rm08 (repeatable)")
    ap.add_argument("--all", action="store_true", help="the unchanged screens too")
    ap.add_argument("--radios", action="store_true", help="sheets of each screen on every radio")
    ap.add_argument("--limit", type=int, default=24, help="screens on the before/after sheets (default 24, the most changed)")
    ap.add_argument("--out", default=os.path.join(root, "target", "screens"))
    a = ap.parse_args(argv)
    before = a.before
    if a.merge_base:
        before = git(root, "merge-base", before, "HEAD" if a.after == WORKTREE else a.after).decode().strip()
    old, new = load(root, before), load(root, a.after)
    radios = a.radio and {"" if r == "rt950" else r for r in a.radio}
    if radios and radios - {r for r, _ in {**old, **new}}:
        ap.error("no goldens for " + ", ".join(sorted(radios - {r for r, _ in {**old, **new}})))
    items = changes(old, new, radios, a.all)
    now = {}
    for (r, k), (n, v) in keyed(new).items():
        now.setdefault(k, []).append((r, n, v))

    def latest(key):
        return [(r, n, image(v)) for r, n, v in sorted(now.get(key, []), key=lambda x: order(x[0]))]

    os.makedirs(a.out, exist_ok=True)
    for f in os.listdir(a.out):  # the last run's sheets
        if re.fullmatch(r"(overview-.+|sheet|radios)-\d+\.png", f):
            os.remove(os.path.join(a.out, f))
    title = f"Screens: {a.before} to {'the working tree' if a.after == WORKTREE else a.after}"
    index = os.path.join(a.out, "index.html")
    with open(index, "w", encoding="utf-8") as f:
        f.write(page(title, items, latest))
    sheets = write_sheets(a.out, items, latest, a.limit, a.radios)
    kinds = {}
    for c in items:
        kinds.setdefault(radio_name(c.radio), {}).setdefault(c.kind, []).append(c)
    for r, k in kinds.items():
        print(f"{r}: " + ", ".join(f"{len(v)} {t}" for t, v in sorted(k.items())))
    if not items:
        print("no screen changed")
    left = len([c for c in items if c.kind != "same"]) - a.limit
    print(f"{os.path.abspath(index)} ({os.path.getsize(index) / 1e6:.1f} MB), {len(sheets)} sheets beside it"
          + (f"; {left} less changed screens are only on the page and the overviews (--limit)" if left > 0 else ""))
    return 0


if __name__ == "__main__":
    sys.exit(main())

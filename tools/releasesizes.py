#!/usr/bin/env python3
"""Flash and RAM of every published release, for the build report's "Size by release" table.

    python3 tools/releasesizes.py            # reads each GitHub release's build-report.html (needs gh), after a release
    python3 tools/releasesizes.py DIR        # the same from DIR/vX.Y.Z/build-report.html, already downloaded

Writes tools/release-sizes.tsv, one row per release and build. The sizes are the published reports' own, so a row is
always what shipped; `fast`, `slow` and `ram` are as exact as the report prints them (0.1 KB). Commit the file.
"""
import html, json, os, re, subprocess, sys, tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
FILE = os.path.join(ROOT, "tools/release-sizes.tsv")
HEAD = ["version", "date", "build", "bytes", "fast", "slow", "ram"]
LABELS = {"RT-950 Pro": "rt950", "Ferrite XL": "xl", "RM-08": "rm08"}


def parse(page):
    """{build key: dict(bytes, fast, slow, ram)} from one report page: the side-by-side one (ferrite#674) or the older
    one, which has the RT-950 Pro only."""
    size = lambda s: round(float(re.match(r"([\d.]+) KB", s).group(1)) * 1024)
    table = re.search(r"<h2>Builds</h2>(.*?)</table>", page, re.S)
    if table:
        rows = {}
        for tr in re.findall(r"<tr>(.*?)</tr>", table.group(1), re.S):
            head, *cells = [html.unescape(re.sub(r"<[^>]+>", "", c)) for c in re.findall(r"<t[hd][^>]*>(.*?)</t[hd]>", tr, re.S)]
            rows[head] = cells
        keys = [LABELS[c] for c in rows[""]]
        pick = {"bytes": "Total flash", "fast": "Fast flash", "slow": "Slow flash", "ram": "Static RAM"}
        return {k: {f: size(rows[name][i]) for f, name in pick.items()} for i, k in enumerate(keys)}
    card = lambda name: re.search(name + r"<b>([^<]*)</b>([^<]*)", page)
    return {"rt950": dict(bytes=size(card("Total flash").group(2)), fast=size(card("Fast flash").group(2)),
                          slow=size(card("Slow flash").group(2)), ram=size(card("Static RAM").group(1)))}


def load(path=FILE):
    if not os.path.exists(path):
        return []
    lines = open(path).read().splitlines()
    out = [dict(zip(HEAD, l.split("\t"))) for l in lines[1:] if l.strip()]
    for r in out:
        r.update({k: int(r[k]) for k in HEAD[3:]})
    return out


def main():
    gh = lambda *a: subprocess.run(["gh", *a, "-R", "FerriteFW/ferrite"], check=True, capture_output=True, text=True).stdout
    rels = json.loads(gh("release", "list", "-L", "200", "--exclude-drafts", "--json", "tagName,publishedAt"))
    rows = []
    with tempfile.TemporaryDirectory() as tmp:
        for r in rels:
            tag = r["tagName"]
            at = os.path.join(sys.argv[1] if len(sys.argv) > 1 else tmp, tag)
            page = os.path.join(at, "build-report.html")
            if len(sys.argv) < 2:
                subprocess.run(["gh", "release", "download", tag, "-R", "FerriteFW/ferrite", "-p", "build-report.html", "-D", at],
                               capture_output=True)
            if not os.path.exists(page):
                print(f"{tag}: no build report, left out", file=sys.stderr)
                continue
            for key, s in parse(open(page).read()).items():
                rows.append([tag.lstrip("v"), r["publishedAt"][:10], key] + [str(s[k]) for k in HEAD[3:]])
    rows.sort(key=lambda r: ([int(x) for x in re.findall(r"\d+", r[0])], r[2]))
    open(FILE, "w").write("\n".join("\t".join(r) for r in [HEAD] + rows) + "\n")
    print(f"{len(rows)} rows, up to {rows[-1][0]}")


if __name__ == "__main__":
    main()

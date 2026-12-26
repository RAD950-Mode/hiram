#!/usr/bin/env python3
"""A flash image written by a release's own code, for the upgrade tests (crates/ferrite-store/tests/upgrade.rs).

  tools/upgrade_image.py v0.9.19              the tag's tree -> images/v0.9.19.{flash.z,json}
  tools/upgrade_image.py v0.9.19 --ref HEAD   the same before the tag exists (the commit to be tagged)
  tools/upgrade_image.py v0.9.18 --going-back that release's code reads the image of the working tree's code:
                                              prints what a downgrade loses, writes nothing
                                              (--from v0.9.18: that release's image, not the working tree's)
  tools/upgrade_image.py --check              every release tag since v0.8.0 has its image

The release's tree (`git archive`) goes into $UPGRADE_DIR/src (default: ../targets/upgrade beside this checkout), with
tests/upgrade/{fill,make}.rs, less the lines for things it doesn't have (fill.rs says how they are marked); its own
ferrite-store fills a blank simulated chip and reads it back. The trees are removed after; the build folder
($UPGRADE_DIR/build, about 1 GB) stays for the next one: delete it when done.
"""
import argparse, json, os, re, shutil, struct, subprocess, sys, zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
HERE = ROOT / "crates/ferrite-store/tests/upgrade"
IMAGES = HERE / "images"
DIR = Path(os.environ.get("UPGRADE_DIR", ROOT.parent / "targets/upgrade")).resolve()
FIRST = (0, 8, 0)


def source(tree):
    """The release's own library code, in one string."""
    return "\n".join(p.read_text(errors="replace") for c in ("app", "core", "store") for p in sorted((tree / f"crates/ferrite-{c}/src").rglob("*.rs")))


def fields(tree):
    """The names of the release's settings."""
    text = (tree / "crates/ferrite-app/src/settings.rs").read_text()
    body = text[text.index("pub struct Settings {"):]
    return set(re.findall(r"^    pub (\w+):", body[: body.index("\n}")], re.M))


def adapt(text, has, settings):
    """`text` with the lines a tree lacks left out and its own `//~ ` lines put in."""
    out, skip = [], False
    for line in text.splitlines():
        if m := re.match(r"\s*//@\{ (.*)$", line):
            skip = not has(m[1])
            continue
        if re.match(r"\s*//@\}$", line):
            skip = False
            continue
        if skip or line.lstrip().startswith("//!"):
            continue
        keep = True
        if m := re.search(r"//@(!?) (.*)$", line):
            keep = has(m[2]) != bool(m[1])
        elif m := re.match(r"\s*(?://~ )?s\.(\w+)(?:\[\d\]|\.\w+)*(?:\.set\(| = )", line):
            keep = m[1] in settings
        if keep:
            out.append(re.sub(r"^(\s*)//~ ", r"\1", line))
    return "\n".join(out) + "\n"


def build(ref, env):
    """`ref`'s tree made to write (and read) an image; the folder the files are in."""
    src, out = DIR / "src", DIR / "out"
    for p in (src, out):
        shutil.rmtree(p, ignore_errors=True)
        p.mkdir(parents=True)
    ar = subprocess.Popen(["git", "-C", str(ROOT), "archive", ref], stdout=subprocess.PIPE)
    # -m: today's times, so cargo sees that the files changed since the release built before
    subprocess.run(["tar", "-xmf", "-", "-C", str(src)], stdin=ar.stdout, check=True)
    if ar.wait():
        sys.exit(f"git archive {ref} failed")
    text, cache = source(src), {}
    has = lambda rx: cache.setdefault(rx, re.search(rx, text) is not None)
    tests = src / "crates/ferrite-store/tests"
    (tests / "upgrade_make").mkdir()
    (tests / "upgrade_make/fill.rs").write_text(adapt((HERE / "fill.rs").read_text(), has, fields(src)))
    shutil.copy(HERE / "make.rs", tests / "upgrade_make.rs")
    env = {**os.environ, "CARGO_TARGET_DIR": str(DIR / "build"), "UPGRADE_OUT": str(out), "RUSTFLAGS": "-Awarnings", **env}
    env.setdefault("FERRITE_COMMIT", ref)
    r = subprocess.run(["cargo", "test", "-q", "-p", "ferrite-store", "--test", "upgrade_make"], cwd=src, env=env, capture_output=True, text=True)
    if r.returncode:
        sys.exit(f"{ref}: its code didn't write the image (tree kept in {src})\n" + (r.stdout + r.stderr)[-6000:])
    shutil.rmtree(src)
    return out


def flat(v, at=""):
    """{"a.b.0": leaf} of a JSON value."""
    if isinstance(v, (dict, list)) and v:
        rows = v.items() if isinstance(v, dict) else enumerate(v)
        return {k2: x for k, y in rows for k2, x in flat(y, f"{at}.{k}" if at else str(k)).items()}
    return {at: v}


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("version", nargs="?", help="vX.Y.Z")
    ap.add_argument("--ref", help="the commit to build (default: the version's tag)")
    ap.add_argument("--going-back", action="store_true")
    ap.add_argument("--from", dest="newer", help="with --going-back: the release whose image is read")
    ap.add_argument("--check", action="store_true")
    a = ap.parse_args()
    if a.check:
        tags = subprocess.run(["git", "-C", str(ROOT), "tag"], capture_output=True, text=True, check=True).stdout.split()
        rel = [t for t in tags if re.fullmatch(r"v\d+\.\d+\.\d+", t) and tuple(map(int, t[1:].split("."))) >= FIRST]
        gone = [t for t in rel if not (IMAGES / f"{t}.json").exists()]
        sys.exit("no upgrade image: " + " ".join(gone) + " (tools/upgrade_image.py VERSION)" if gone else None)
    if not a.version or not re.fullmatch(r"v\d+\.\d+\.\d+", a.version):
        ap.error("a version, as v0.9.19")
    ref = a.ref or a.version
    if a.going_back:
        raw = DIR / "now.raw"
        if a.newer:
            DIR.mkdir(parents=True, exist_ok=True)
            raw.write_bytes(zlib.decompress((IMAGES / f"{a.newer}.flash.z").read_bytes()))
            new = json.loads((IMAGES / f"{a.newer}.json").read_text())
        else:
            now = build("HEAD", {})
            shutil.copy(now / "flash.raw", raw)
            new = json.loads((now / "holds.json").read_text())
        out = build(ref, {"UPGRADE_READ": str(raw)})
        old = json.loads((out / "read.json").read_text())
        x, y = (flat({k: v for k, v in j.items() if k not in ("dump", "link", "factory")}) for j in (new, old))
        for k in sorted(x.keys() | y.keys()):
            if x.get(k) != y.get(k):
                print(f"{k}: {x.get(k, '(not there)')!r} -> {y.get(k, '(not known)')!r}")
        return
    out = build(ref, {})
    IMAGES.mkdir(exist_ok=True)
    raw = (out / "flash.raw").read_bytes()
    (IMAGES / f"{a.version}.flash.z").write_bytes(zlib.compress(raw, 9))
    shutil.copy(out / "holds.json", IMAGES / f"{a.version}.json")
    sizes = [(IMAGES / f"{a.version}.{e}").stat().st_size for e in ("flash.z", "json")]
    at = [struct.unpack_from("<I", raw, i)[0] for i in range(0, len(raw), 4100)]
    print(f"{a.version}: {len(at)} sectors, {sizes[0]:,} B compressed, {sizes[1]:,} B of JSON")


if __name__ == "__main__":
    main()

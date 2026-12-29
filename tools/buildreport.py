#!/usr/bin/env python3
"""Build report for a release (Alex, Oct 23, 2026): one HTML page (and the same facts as JSON) beside each image.

    python3 tools/buildreport.py tx                      # build the tx images (standard and XL), run the host tests
    python3 tools/buildreport.py tx --ui RESULTS.json --xl-ui XL.json    # with the sim UI runs (tools/uitest.py --sim;
                                                         #   XL's with --radio rt950xl)
    python3 tools/buildreport.py tx --rm08 --rm08-ui RM08.json           # the RM-08's build too (held back: never in CI)
    python3 tools/buildreport.py tx --no-build --no-tests --no-xl
    python3 tools/buildreport.py tx --from-logs HOST.log DRIVERS.log   # tests already run under cargo llvm-cov
    python3 tools/buildreport.py tx --sig FILE.ffw --xl-sig XL.ffw     # the update files' signatures (CI)

--from-logs takes the output of `cargo llvm-cov nextest --no-report` (or `cargo llvm-cov --no-report`) (the workspace, then the drivers with --all-features)
saved by the caller: the counts come from those logs and the coverage from that run's data, so nothing runs twice.
With --no-coverage the logs may be plain `cargo nextest run` ones: a release's are (ferrite#895).

The builds, side by side (ferrite#674), each from its own image, ELF (target/NAME.elf, kept by mkbtf.sh and
mkbinx.sh) and update file:
  - the RT-950 Pro's standard build (tools/mkbtf.sh BUILD): always;
  - Ferrite XL (tools/mkbtf.sh BUILD xl, ui-rt950xl): unless --no-xl (with --no-build, left out with a note when its
    image isn't there);
  - the RM-08 (tools/mkbinx.sh BUILD): only with --rm08, while it's held back from releases. Its SPI parts are its
    entry in the combined update file (tools/mkffw.sh, target/ferrite-all*.ffw) when that carries this image, else
    target/parts/NAME as mkbinx.sh wrote it.

What it shows:
  - code coverage: lines the host tests run (cargo llvm-cov), per crate; the headline counts only code that ships on
    the radio (the PC-only simulators are left out); the firmware crate runs only on the radio and isn't measured;
  - the build: version, commit (and whether the tree had changes), toolchain; per image its size, CRC-32, SHA-256
    and whether it carries this commit's build ID;
  - tests: host tests (workspace, and the drivers with their features), each build's sim UI run (with the commit
    and radio it ran on), and tools/slowcheck.py on each build's ELF;
  - static RAM: .data and .bss against the 96 KB the MCU has, and what is left for the stack;
  - MCU flash: the fast part (zero-wait, up to 256 KB from the chip's start) and the slow part, against what the
    radio's bootloader leaves the app (firmware/memory/<radio>.x: 948 KB on the RT-950 Pro, 944 KB on the RM-08);
  - SPI flash: the map, read from crates/ferrite-core/src/layout.rs (each region, its size, who owns it, whether
    Ferrite may write it; both radios use it), and the parts each build's update file writes there.
Output: target/build-report-<build>.html and .json. Needs arm-none-eabi-nm, -size and -objcopy (as slowcheck.py)
and, for coverage, cargo-llvm-cov (`cargo install cargo-llvm-cov`; --no-coverage skips it, about 4 minutes).
"""
import argparse, base64, datetime, hashlib, html, json, os, re, shutil, subprocess, sys, zlib

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TARGET = os.path.join(ROOT, "target")
ELF = os.path.join(TARGET, "thumbv7em-none-eabihf/release/ferrite")  # cargo's output: the last build made
LAYOUT = os.path.join(ROOT, "crates/ferrite-core/src/layout.rs")
BUILDS = {"rx": ("", "ferrite"), "tx": ("tx", "ferrite-tx"), "tx-bench": ("tx-bench", "ferrite-txbench")}
# Where each radio's app starts and how much flash it has (firmware/memory/<radio>.x). The RT-950 Pro: 948 KB
# (ferrite#523; the bootloader takes 1,012 KB, decision 338); the RM-08: 944 KB above its 16 KB bootloader.
RADIOS = {"rt950": dict(name="RT-950 Pro", app_base=0x0800_3000, app_size=948 * 1024),
          "rm08": dict(name="RM-08", app_base=0x0800_4000, app_size=944 * 1024)}
APP_BASE, APP_SIZE = RADIOS["rt950"]["app_base"], RADIOS["rt950"]["app_size"]
FAST_END = 0x0804_0000  # zero-wait flash ends 256 KB into the chip (memory.x)
RAM_BASE, RAM_SIZE = 0x2000_0000, 96 * 1024
SPI_SIZE = 4 << 20
DRIVERS = ["uradio-bus", "bk4829", "si4732", "st7789", "w25q", "keypad", "nmea"]


def run(*a, check=True):
    return subprocess.run(a, cwd=ROOT, capture_output=True, text=True, check=check)


def kb(n):
    return f"{n / 1024:.1f} KB"


def change(n):
    """A size change in KB with its sign, "0" when it rounds to nothing (never "-0.0")."""
    t = f"{n / 1024:+.1f}"
    return "0" if t in ("+0.0", "-0.0") else t


# ---- the build ------------------------------------------------------------------------------------------------------

def variant(key, build):
    """One build of the report (`key`: rt950, xl or rm08) for the flavour `build`: its label, radio, image file
    stem, the command that makes it, the update files that carry its SPI parts (file, model) and its sim's radio."""
    flavour, stem = BUILDS[build]
    tail = stem[len("ferrite"):]  # "", "-tx", "-txbench"
    if key == "rt950":
        return dict(key=key, label="RT-950 Pro", radio="rt950", sim="rt950", stem=stem, image=stem + ".btf",
                    make=["tools/mkbtf.sh"] + ([flavour] if flavour else []), ffw=[(stem + ".ffw", "rt950")])
    if key == "xl":
        stem = "ferrite-xl" + tail
        return dict(key=key, label="Ferrite XL", radio="rt950", sim="rt950xl", stem=stem, image=stem + ".btf",
                    make=["tools/mkbtf.sh", flavour, "xl"], ffw=[(stem + ".ffw", "rt950")])
    if key == "rm08":
        stem = "ferrite-rm08" + tail
        return dict(key=key, label="RM-08", radio="rm08", sim="rm08", stem=stem, image=stem + ".binX",
                    make=["tools/mkbinx.sh"] + ([flavour] if flavour else []),
                    ffw=[("ferrite-all.ffw" if build == "rx" else "ferrite-all-tx.ffw", "rm08")])
    raise ValueError(key)


def report_info(build):
    """What the builds share: the flavour, version, commit, toolchain."""
    commit = os.environ.get("FERRITE_COMMIT") or run("git", "rev-parse", "--short", "HEAD").stdout.strip()
    dirty = bool(run("git", "status", "--porcelain", "--", ".").stdout.strip())
    version = re.search(r'^version = "([^"]+)"', open(os.path.join(ROOT, "Cargo.toml")).read(), re.M).group(1)
    return dict(build=build, version=version, commit=commit, dirty=dirty,
                date=datetime.datetime.now().strftime("%Y-%m-%d %H:%M"), rustc=run("rustc", "-V").stdout.strip())


def ffw_module():
    sys.path.insert(0, os.path.join(ROOT, "tools"))
    import ffw
    return ffw


def image_info(v):
    """The packed image (.btf or .binX) and the flat one beside it: sizes, CRC-32 (of the flat image, as mkbtf.sh's
    first line), SHA-256 (of the packed file), the build ID it carries (None: not this commit's) and SELF-5.1's
    "Unofficial" label (in the image unless the release workflow built it, FERRITE_OFFICIAL=1)."""
    packed = open(os.path.join(TARGET, v["image"]), "rb").read()
    img = open(os.path.join(TARGET, v["stem"] + ".bin"), "rb").read()
    return dict(image=v["image"], image_bytes=len(packed), crc32=f"{zlib.crc32(img):08X}",
                sha256=hashlib.sha256(packed).hexdigest(), build_id=ffw_module().build_id(img),
                official=b"Unofficial" not in img)


def elf_for(v):
    """The build's own ELF (target/NAME.elf, kept by mkbtf.sh / mkbinx.sh), else cargo's last output; used only when
    its flat image is the build's .bin (arm-none-eabi-objcopy), so a size never comes from another build. None when
    neither matches."""
    import tempfile
    want = open(os.path.join(TARGET, v["stem"] + ".bin"), "rb").read()
    for elf in (os.path.join(TARGET, v["stem"] + ".elf"), ELF):
        if not os.path.exists(elf):
            continue
        with tempfile.TemporaryDirectory() as d:
            out = os.path.join(d, "image.bin")
            if run("arm-none-eabi-objcopy", "-O", "binary", elf, out, check=False).returncode == 0 \
                    and open(out, "rb").read() == want:
                return elf
    return None


def signature(path, btf):
    """The image's minisign signature (--sig): its key ID, trusted comment and text, and whether it verifies against
    minisign.pub (needs the minisign tool; None when it isn't installed). A signed `.ffw` (decision 335): the
    signature over its manifest, checked by tools/ffw.py."""
    if path.endswith(".ffw"):
        sys.path.insert(0, os.path.join(ROOT, "tools"))
        import ffw
        mbytes, sig, _ = ffw.read(open(path, "rb"))
        if sig is None:
            return None
        text = sig.decode()
        lines = text.splitlines()
        raw = base64.b64decode(lines[1])
        ok = not ffw.minisign_verify(open(os.path.join(ROOT, "minisign.pub")).read(), mbytes, sig)
        trusted = next((l.split(":", 1)[1].strip() for l in lines if l.startswith("trusted comment:")), "")
        return dict(file=os.path.basename(path) + " (manifest.minisig)", key_id=raw[2:10][::-1].hex().upper(),
                    trusted_comment=trusted, verified=ok, text=text)
    text = open(path).read()
    lines = text.splitlines()
    raw = base64.b64decode(lines[1])
    trusted = next((l.split(":", 1)[1].strip() for l in lines if l.startswith("trusted comment:")), "")
    ok = None
    if shutil.which("minisign"):
        ok = run("minisign", "-Vqm", btf, "-x", path, "-p", os.path.join(ROOT, "minisign.pub"), check=False).returncode == 0
    return dict(file=os.path.basename(path), key_id=raw[2:10][::-1].hex().upper(), trusted_comment=trusted,
                verified=ok, text=text)


# ---- tests ----------------------------------------------------------------------------------------------------------

def cargo_tests(*args):
    out = run("cargo", "test", *args, check=False)
    return test_counts(out.stdout + out.stderr, out.returncode == 0)


def test_counts(text, ok):
    tot = dict(passed=0, failed=0, ignored=0)
    for m in re.finditer(r"test result: \w+\. (\d+) passed; (\d+) failed; (\d+) ignored", text):
        for k, v in zip(tot, m.groups()):
            tot[k] += int(v)
    # cargo nextest's summary: "Summary [ 28.9s] 2016 tests run: 2016 passed, 2 failed, 38 skipped"
    for m in re.finditer(r"Summary \[[^\]]*\] \d+ tests? run: ([^\n]*)", text):
        for n, k in re.findall(r"(\d+) (passed|failed|skipped)", m.group(1)):
            tot["ignored" if k == "skipped" else k] += int(n)
    tot["ok"] = ok and tot["failed"] == 0 and tot["passed"] > 0
    return tot


def logged_tests(path):
    """The counts in a saved test log (--from-logs): ok when every suite in it said ok."""
    text = open(path, errors="replace").read()
    return test_counts(text, "test result: FAILED" not in text and "error: test run failed" not in text)


def ui_tests(path, radio="rt950"):
    """A sim UI run's results.json (tools/uitest.py): its counts and rules, the commit and radio (--radio) it ran
    on; `radio` is the one this build's run should be."""
    d = json.load(open(path))
    rules = d.get("rules", {})
    by = lambda r: sorted(k for k, v in rules.items() if v["result"] == r)
    return dict(counts=d["counts"], commit=(d.get("commit") or "").split()[0] if d.get("commit") else "",
                build=d.get("build"), radio=d.get("radio", "rt950"), expected_radio=radio, started=d.get("started"),
                rules_pass=len(by("pass")), rules_fail=by("fail"), rules_xfail=by("xfail"))


PC_ONLY = ("sim", "sim-web")  # host-only crates: left out of the coverage section (kept in the JSON)


def coverage(ran=False):
    """Line coverage of the host tests (the workspace, then the drivers with their features), per crate; `ran`: the
    caller already ran them under cargo llvm-cov --no-report (--from-logs), so only the report is made."""
    if not ran:
        run("cargo", "llvm-cov", "clean", "--workspace", check=False)
        for args in ([], sum((["-p", d] for d in DRIVERS), []) + ["--all-features"]):
            if run("cargo", "llvm-cov", "--no-report", *args, check=False).returncode:
                return None
    out = run("cargo", "llvm-cov", "report", "--json", "--summary-only", check=False)
    if out.returncode:
        return None
    crates = {}
    for f in json.loads(out.stdout)["data"][0]["files"]:
        p = os.path.relpath(f["filename"], ROOT).split(os.sep)
        if p[0].startswith(".."):
            continue
        name = p[1] if p[0] in ("crates", "drivers", "digimodes") else p[0]
        c = crates.setdefault(name, dict(lines=0, covered=0))
        c["lines"] += f["summary"]["lines"]["count"]
        c["covered"] += f["summary"]["lines"]["covered"]
    tot = lambda keep: (sum(c["lines"] for n, c in crates.items() if keep(n)), sum(c["covered"] for n, c in crates.items() if keep(n)))
    radio, every = tot(lambda n: n not in PC_ONLY), tot(lambda n: True)
    return dict(crates=crates, radio_lines=radio[0], radio_covered=radio[1], all_lines=every[0], all_covered=every[1])


# ---- MCU flash and RAM ----------------------------------------------------------------------------------------------

def elf_sizes(elf=ELF, radio="rt950"):
    app_base, app_size = RADIOS[radio]["app_base"], RADIOS[radio]["app_size"]
    syms = {}
    for line in run("arm-none-eabi-nm", elf).stdout.splitlines():
        p = line.split()
        if len(p) == 3:
            syms[p[2]] = int(p[0], 16)
    secs = {}
    for line in run("arm-none-eabi-size", "-A", elf).stdout.splitlines():
        p = line.split()
        if len(p) == 3 and p[0].startswith(".") and p[1].isdigit() and int(p[1]) and not p[0].startswith((".debug", ".comment", ".ARM")):
            secs[p[0]] = int(p[1])
    flash_secs = {k: v for k, v in secs.items() if k not in (".bss", ".uninit")}
    image = sum(flash_secs.values())
    fast = syms["__sslow_rodata"] - app_base
    data, bss = secs.get(".data", 0), secs.get(".bss", 0) + secs.get(".uninit", 0)
    return dict(sections=secs, image=image, fast=fast, fast_budget=FAST_END - app_base, slow=image - fast,
                slow_budget=app_size - (FAST_END - app_base), app_size=app_size,
                ram_data=data, ram_bss=bss, ram_static=data + bss, ram_size=RAM_SIZE, ram_stack=RAM_SIZE - data - bss)


# ---- SPI flash ------------------------------------------------------------------------------------------------------

OWNER = {"CALIBRATION": "factory", "UPDATE_AREA": "bootloader", "SSB_PATCH": "owner's stock firmware", "FREE": "free",
         "CONFIG_FREE": "free"}
# Ranges in layout.rs that aren't regions of the map (decision 333: layout 2's header place, the raw data range).
NOT_REGIONS = {"V2_HEADER", "DATA"}


def spi_map():
    src = open(LAYOUT).read()
    regions, doc = [], []
    for line in src.splitlines():
        s = line.strip()
        if s.startswith("///"):
            doc.append(s[3:].strip())
            continue
        m = re.match(r"pub const (\w+): Range<u32> = 0x([\w_]+)\.\.0x([\w_]+);", s)
        if m and m.group(1) not in NOT_REGIONS:
            a, b = (int(x.replace("_", ""), 16) for x in m.group(2, 3))
            regions.append(dict(name=m.group(1), start=a, end=b, size=b - a, note=" ".join(doc)))
        doc = [] if not s.startswith("///") else doc
    at = {r["name"]: r for r in regions}

    def addr(e):  # REGION.start or REGION.end
        n, edge = e.strip().split(".")
        return at[n][edge]
    w = re.search(r"pub static WRITABLE: \[Range<u32>; \d+\] =\s*\[(.*?)\];", src, re.S).group(1)
    writable = [tuple(addr(x) for x in part.split("..")) for part in w.split(",") if ".." in part]
    for r in regions:
        r["writable"] = any(a <= r["start"] and r["end"] <= b for a, b in writable)
        r["owner"] = OWNER.get(r["name"], "Ferrite")
    # the gaps: never written by Ferrite (stock's or empty); layout 3 leaves none
    out, at_ = [], 0
    for r in sorted(regions, key=lambda r: r["start"]):
        if r["start"] > at_:
            out.append(dict(name="(unmapped)", start=at_, end=r["start"], size=r["start"] - at_, note="not used by Ferrite",
                            writable=False, owner="untouched"))
        out.append(r)
        at_ = r["end"]
    if at_ < SPI_SIZE:
        out.append(dict(name="(unmapped)", start=at_, end=SPI_SIZE, size=SPI_SIZE - at_, note="", writable=False,
                        owner="untouched"))
    ferrite = sum(r["size"] for r in out if r["writable"] and r["owner"] == "Ferrite")
    return dict(regions=out, size=SPI_SIZE, ferrite_bytes=ferrite,
                writable_bytes=sum(r["size"] for r in out if r["writable"]))


# ---- the page -------------------------------------------------------------------------------------------------------

CSS = """
:root{--bg:#fbfaf7;--fg:#1d1b18;--muted:#6b665d;--line:#e3ded4;--card:#fff;--fast:#c2410c;--slow:#f0a46b;--free:#ece7dd;
--ok:#15803d;--bad:#b91c1c;--ferrite:#c2410c;--stock:#64748b;--factory:#7c3aed;--boot:#0f766e;--freec:#d6d0c4}
@media (prefers-color-scheme:dark){:root{--bg:#16140f;--fg:#ece8df;--muted:#a39d91;--line:#2f2b24;--card:#1e1b16;
--free:#2a261f;--freec:#3a352c;color-scheme:dark}}
body{background:var(--bg);color:var(--fg);font:15px/1.5 system-ui,sans-serif;margin:0;padding:24px 16px}
main{max-width:860px;margin:auto}h1{font-size:26px;margin:0 0 4px}h2{font-size:18px;margin:28px 0 8px}
.sub{color:var(--muted)}table{border-collapse:collapse;width:100%;font-variant-numeric:tabular-nums}
td,th{padding:5px 8px;border-bottom:1px solid var(--line);text-align:left;vertical-align:top}th{color:var(--muted);font-weight:600}
td.n,th.n{text-align:right;white-space:nowrap}h3{font-size:15px;margin:16px 0 4px}.wrap{overflow-x:auto}.bar{display:flex;height:22px;border-radius:4px;overflow:hidden;margin:8px 0;background:var(--free)}
.bar i{display:block;height:100%}.ok{color:var(--ok);font-weight:600}.bad{color:var(--bad);font-weight:600}
.grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(180px,1fr));gap:10px}.card{background:var(--card);border:1px solid var(--line);border-radius:8px;padding:10px 12px}
.card b{display:block;font-size:22px}.bar+.key{margin-bottom:12px}.key span{display:inline-block;width:10px;height:10px;border-radius:2px;margin:0 4px 0 12px}
code{font-size:13px}pre{font-size:12px;overflow-x:auto;white-space:pre}@media print{body{background:#fff;color:#000}}
"""


def spi_parts(v, regions):
    """The SPI parts this build's update file carries: each part's name, address and size, and the map region it
    lands in with how much of it the part fills. From the first of the build's update files whose entry holds this
    very image (the RT-950 Pro's target/NAME.ffw, the RM-08's entry in the combined file), else the parts directory
    mkbtf.sh / mkbinx.sh wrote (target/parts/NAME). source: where they came from (None: nowhere)."""
    ffw = ffw_module()
    image = open(os.path.join(TARGET, v["image"]), "rb").read()
    found, source = None, None
    for name, model in v["ffw"]:
        path = os.path.join(TARGET, name)
        if not os.path.exists(path):
            continue
        manifest, _sig, entries = ffw.read(path)
        m = json.loads(manifest)
        try:
            plan = ffw.plan(m, entries, model)
        except ffw.Refused:
            continue
        if plan.mcu == image:
            found, source = [(n, a, len(b)) for n, a, b in plan.parts], name
            break
    if found is None and os.path.exists(os.path.join(TARGET, "parts", v["stem"], "parts.json")):
        found = [("spi/" + f, a, len(b)) for f, b, a, _most in ffw.read_parts_dir(os.path.join(TARGET, "parts", v["stem"]))]
        source = f"parts/{v['stem']}"
    out = []
    for name, addr, size in found or []:
        r = next((x for x in regions if x["start"] <= addr < x["end"]), None)
        out.append(dict(file=name, addr=addr, size=size, region=r["name"] if r else "(none)",
                        region_size=r["size"] if r else 0))
    return dict(source=source, parts=out, bytes=sum(p["size"] for p in out))


def size_history(key, version, last=12):
    """The build's sizes in the published releases up to `version` (tools/release-sizes.tsv, from their own reports). A release's own
    report is made before its row exists; a build made after it still carries its version, and compares with it."""
    import releasesizes
    num = lambda v: [int(x) for x in re.findall(r"\d+", v)]
    return [r for r in releasesizes.load() if r["build"] == key and num(r["version"]) <= num(version)][-last:]


def build_entry(v, spi, version, ui=None, sig=None):
    """Everything the report says about one build (the JSON's builds[] entry): the same keys for every build."""
    info = image_info(v)
    elf = elf_for(v)
    if elf is None:
        sys.exit(f"buildreport: no ELF matches target/{v['stem']}.bin: rebuild it ({' '.join(x for x in v['make'] if x)})")
    slow = run(sys.executable, "tools/slowcheck.py", elf, check=False)
    return dict(key=v["key"], label=v["label"], radio=v["radio"], **info, elf=os.path.relpath(elf, ROOT),
                mcu=elf_sizes(elf, v["radio"]), slowcheck=slow.returncode == 0, parts=spi_parts(v, spi["regions"]),
                ui=ui_tests(ui, v["sim"]) if ui else None,
                signature=signature(sig, os.path.join(TARGET, v["image"])) if sig else None,
                history=size_history(v["key"], version))


def bar(parts):
    return '<div class="bar">' + "".join(f'<i style="width:{100 * f:.2f}%;background:var({c})" title="{html.escape(t)}"></i>'
                                         for f, c, t in parts) + "</div>"


def page(r):
    rep, bs, t, s = r["report"], r["builds"], r.get("tests"), r["spi"]
    e = html.escape
    res = lambda ok: '<span class="ok">pass</span>' if ok else '<span class="bad">FAIL</span>'
    pct = lambda a, b: f"{100 * a / b:.0f} %" if b else "-"
    same_commit = lambda c: bool(c) and (c.startswith(rep["commit"]) or rep["commit"].startswith(c))
    official = all(b["official"] for b in bs)
    out = [f"<!doctype html><meta charset=utf-8><meta name=viewport content='width=device-width,initial-scale=1'>"
           f"<title>Ferrite {e(rep['version'])} {e(rep['build'])} build report</title><style>{CSS}</style><main>",
           f"<h1>Ferrite {e(rep['version'])}, {e(rep['build'])} build</h1>",
           f"<p class=sub>{'Official release build' if official else 'Unofficial build'} · "
           f"commit <code>{e(rep['commit'])}</code>{' (with uncommitted changes)' if rep['dirty'] else ''} · "
           f"{e(rep['date'])} · {e(rep['rustc'])} · {', '.join(e(b['label']) for b in bs)}</p>"]

    # the headline: the tests and coverage, which every build shares
    cards = []
    if t:
        uis = [b["ui"]["counts"] for b in bs if b.get("ui")]
        tot = t["host"]["passed"] + t["drivers"]["passed"] + sum(c["pass"] for c in uis)
        bad = t["host"]["failed"] + t["drivers"]["failed"] + sum(c["fail"] + c["error"] for c in uis)
        cards.append(f"<div class=card>Tests<b class={'ok' if not bad else 'bad'}>{tot:,} pass</b>{bad} failed</div>")
    cov = r.get("coverage")
    if cov:
        cards.append(f"<div class=card>Code coverage<b>{100 * cov['radio_covered'] / cov['radio_lines']:.1f} %</b>"
                     f"of the radio's host-tested lines</div>")
    if cards:
        out.append("<div class=grid>" + "".join(cards) + "</div>")

    # the builds side by side: the same rows for each
    def ui_cell(b):
        u = b.get("ui")
        if not u:
            return "not run"
        c = u["counts"]
        warn = []
        if not same_commit(u["commit"]):
            warn.append("not this commit")
        if u["radio"] != u["expected_radio"]:
            warn.append(f"ran on {u['radio']}")
        return (f"{res(not c['fail'] and not c['error'])} {c['pass']} pass, {c['fail'] + c['error']} failed"
                + "".join(f" <span class=bad>({e(w)})</span>" for w in warn))

    def sig_cell(b):
        g = b.get("signature")
        if not g:
            return "not signed"
        return {True: "<span class=ok>verifies</span>", False: "<span class=bad>does not verify</span>",
                None: "signed, not checked"}[g["verified"]]

    def since(b):
        if not b.get("history"):
            return "no earlier release"
        h, m = b["history"][-1], b["mcu"]
        return (f"flash {change(m['image'] - h['bytes'])} KB, RAM {change(m['ram_static'] - h['ram'])} KB "
                f"(from {e(h['version'])})")
    rows = [
        ("Image", lambda b: f"<code>{e(b['image'])}</code>"),
        ("Image size", lambda b: kb(b["image_bytes"])),
        ("Fast flash", lambda b: f"{kb(b['mcu']['fast'])} of {kb(b['mcu']['fast_budget'])} · {pct(b['mcu']['fast'], b['mcu']['fast_budget'])}"),
        ("Slow flash", lambda b: f"{kb(b['mcu']['slow'])} of {kb(b['mcu']['slow_budget'])} · {pct(b['mcu']['slow'], b['mcu']['slow_budget'])}"),
        ("Total flash", lambda b: f"{kb(b['mcu']['image'])} of {kb(b['mcu']['app_size'])} · {pct(b['mcu']['image'], b['mcu']['app_size'])}"),
        ("Since the last release", since),
        ("Static RAM", lambda b: f"{kb(b['mcu']['ram_static'])} of {kb(b['mcu']['ram_size'])}"),
        ("Left for the stack", lambda b: kb(b["mcu"]["ram_stack"])),
        ("SPI parts", lambda b: f"{len(b['parts']['parts'])} · {kb(b['parts']['bytes'])}" if b["parts"]["source"] else "none found"),
        ("Build ID", lambda b: f"<code>{e(b['build_id'])}</code>" if b["build_id"] else "<span class=bad>not this commit</span>"),
        ("Image CRC-32", lambda b: f"<code>{b['crc32']}</code>"),
        ("Fast-flash check", lambda b: res(b["slowcheck"])),
        ("Sim UI tests", ui_cell),
        ("Signature", sig_cell),
    ]
    out.append("<h2>Builds</h2><div class=wrap><table><tr><th></th>"
               + "".join(f"<th>{e(b['label'])}</th>" for b in bs) + "</tr>")
    for name, f in rows:
        out.append(f"<tr><th>{name}</th>" + "".join(f"<td>{f(b)}</td>" for b in bs) + "</tr>")
    out.append("</table></div>")
    out.append("<p class=sub>The image CRC-32 is mkbtf.sh's first line; SHA-256 of each file as shipped:<br>"
               + "<br>".join(f"{e(b['label'])} <code>{b['sha256']}</code>" for b in bs) + "</p>")
    for b in bs:
        g = b.get("signature")
        if g:
            out.append(f"<p class=sub>{e(b['label'])}: signed with minisign, key ID <code>{g['key_id']}</code>, trusted "
                       f"comment “{e(g['trusted_comment'])}”. {e(g['file'])}:</p><pre>{e(g['text'])}</pre>")
    if not any(b.get("signature") for b in bs):
        out.append("<p class=sub>Not signed (a local build).</p>")

    if t:
        out.append("<h2>Tests</h2><div class=wrap><table><tr><th>Suite</th><th class=n>Passed</th><th class=n>Failed</th><th class=n>Other</th><th>Result</th></tr>")
        for name, x in (("Host tests (workspace)", t["host"]), ("Drivers, all features", t["drivers"])):
            out.append(f"<tr><td>{name}</td><td class=n>{x['passed']:,}</td><td class=n>{x['failed']}</td>"
                       f"<td class=n>{x['ignored']} ignored</td><td>{res(x['ok'] and not x['failed'])}</td></tr>")
        for b in bs:
            u = b.get("ui")
            if not u:
                continue
            c = u["counts"]
            out.append(f"<tr><td>Sim UI tests, {e(b['label'])} ({e(u['radio'])} sim, {e(u['build'] or '')}, commit "
                       f"<code>{e(u['commit'])}</code>{'' if same_commit(u['commit']) else ', <span class=bad>not this commit</span>'})"
                       f"</td><td class=n>{c['pass']}</td><td class=n>{c['fail'] + c['error']}</td>"
                       f"<td class=n>{c['skip']} skipped, {c['xfail']} known</td><td>{res(not c['fail'] and not c['error'])}</td></tr>")
        for b in bs:
            out.append(f"<tr><td>Fast-flash check (slowcheck), {e(b['label'])}</td><td class=n></td><td class=n></td>"
                       f"<td class=n></td><td>{res(b['slowcheck'])}</td></tr>")
        out.append("</table></div>")
        for b in bs:
            u = b.get("ui")
            if u:
                out.append(f"<p class=sub>Spec rules covered by {e(b['label'])}'s UI tests: {u['rules_pass']} pass"
                           + (f"; failing: {e(', '.join(u['rules_fail']))}" if u["rules_fail"] else "")
                           + (f"; known deviations: {e(', '.join(u['rules_xfail']))}" if u["rules_xfail"] else "") + ".</p>")

    if cov:
        cp = lambda c, n: f"{100 * c / n:.1f} %" if n else "-"
        out.append("<h2>Code coverage</h2>")
        out.append(f"<p class=sub>Lines the host tests run (cargo llvm-cov): {cov['radio_covered']:,} of {cov['radio_lines']:,} "
                   f"({cp(cov['radio_covered'], cov['radio_lines'])}) in code that ships on the radio (the PC-only simulators "
                   "aren't counted or listed). The firmware crate (Radio task, HAL) "
                   "runs only on the radio and isn't measured: the sim UI and on-radio tests cover it.</p>")
        out.append("<div class=wrap><table><tr><th>Crate</th><th class=n>Lines</th><th class=n>Not run</th><th class=n>Covered</th><th></th></tr>")
        for n, c in sorted(((n, c) for n, c in cov["crates"].items() if n not in PC_ONLY), key=lambda x: -x[1]["lines"]):
            out.append(f"<tr><td>{e(n)}</td><td class=n>{c['lines']:,}</td>"
                       f"<td class=n>{c['lines'] - c['covered']:,}</td><td class=n>{cp(c['covered'], c['lines'])}</td>"
                       f"<td style='min-width:6rem'>{bar([(c['covered'] / c['lines'] if c['lines'] else 0, '--fast', 'covered')])}</td></tr>")
        out.append("</table></div>")

    # each build's releases, oldest first, ending at the build this report is about: every row against the one above
    if any(b.get("history") for b in bs):
        out.append("<h2>Size by release</h2><p class=sub>Flash is everything the MCU holds; in brackets, the change in KB "
                   "from the row above. The last row is this build. The earlier rows are from each release's own report.</p>")
        for b in bs:
            if not b.get("history"):
                continue
            m = b["mcu"]
            now = dict(version=f"{rep['version']} (this build)", date=rep["date"][:10], bytes=m["image"], fast=m["fast"],
                       slow=m["slow"], ram=m["ram_static"])
            out.append(f"<h3>{e(b['label'])}</h3><div class=wrap><table><tr><th>Release</th><th>Date</th><th class=n>Flash</th>"
                       "<th class=n>Fast</th><th class=n>Slow</th><th class=n>Static RAM</th></tr>")
            prev = None
            for h in b["history"] + [now]:
                cell = lambda k: kb(h[k]) + ("" if prev is None else f" ({change(h[k] - prev[k])})")
                tag = "th" if h is now else "td"
                out.append(f"<tr><{tag}>{e(h['version'])}</{tag}><td>{e(h['date'])}</td>"
                           + "".join(f"<td class=n>{cell(k)}</td>" for k in ("bytes", "fast", "slow", "ram")) + "</tr>")
                prev = h
            out.append("</table></div>")

    out.append("<h2>Static RAM</h2>")
    for b in bs:
        m = b["mcu"]
        out.append(f"<p class=sub>{e(b['label'])}</p>")
        out.append(bar([(m["ram_data"] / m["ram_size"], "--fast", ".data"), (m["ram_bss"] / m["ram_size"], "--slow", ".bss")]))
        out.append(f"<div class=key><span style='background:var(--fast);margin-left:0'></span>.data {kb(m['ram_data'])}"
                   f"<span style='background:var(--slow)'></span>.bss {kb(m['ram_bss'])}"
                   f"<span style='background:var(--free)'></span>stack and free {kb(m['ram_stack'])} of {kb(m['ram_size'])}</div>")

    out.append("<h2>MCU flash</h2>")
    for b in bs:
        m, app = b["mcu"], b["mcu"]["app_size"]
        out.append(f"<p class=sub>{e(b['label'])}</p>")
        out.append(bar([(m["fast"] / app, "--fast", "fast used"), ((m["fast_budget"] - m["fast"]) / app, "--freec", "fast free"),
                        (m["slow"] / app, "--slow", "slow used")]))
        out.append(f"<div class=key><span style='background:var(--fast);margin-left:0'></span>fast {kb(m['fast'])} of {kb(m['fast_budget'])}"
                   f"<span style='background:var(--freec)'></span>fast free {kb(m['fast_budget'] - m['fast'])}"
                   f"<span style='background:var(--slow)'></span>slow {kb(m['slow'])} of {kb(m['slow_budget'])}"
                   f"<span style='background:var(--free)'></span>free {kb(app - m['image'])}</div>")
    where = {".text": "fast", ".rodata": "fast", ".fast_ui": "fast (drawing)", ".vector_table": "fast", ".slow_text": "slow",
             ".slow_rodata": "slow", ".data": "flash and RAM", ".bss": "RAM", ".uninit": "RAM"}
    secs = []
    for b in bs:
        secs += [k for k in b["mcu"]["sections"] if k not in secs]
    out.append("<div class=wrap><table><tr><th>Section</th>" + "".join(f"<th class=n>{e(b['label'])}</th>" for b in bs)
               + "<th>Where</th></tr>")
    for k in secs:
        out.append(f"<tr><td><code>{e(k)}</code></td>"
                   + "".join(f"<td class=n>{b['mcu']['sections'][k]:,}</td>" if k in b["mcu"]["sections"] else "<td class=n>-</td>"
                             for b in bs) + f"<td>{where.get(k, 'fast')}</td></tr>")
    out.append("</table></div>")

    out.append("<h2>SPI flash (4 MB)</h2>")
    if any(b["radio"] == "rm08" for b in bs):
        out.append("<p class=sub>One map for both radios: the RM-08 uses the RT-950 Pro's layout 3.</p>")
    col = {"Ferrite": "--ferrite", "stock": "--stock", "factory": "--factory", "bootloader": "--boot", "free": "--freec",
           "owner's stock firmware": "--stock", "untouched": "--free"}
    out.append(bar([(x["size"] / s["size"], col[x["owner"]], f"{x['name']} {kb(x['size'])}") for x in s["regions"]]))
    out.append("<div class=key>" + "".join(f"<span style='background:var({c})'></span>{n}" for n, c in
               (("Ferrite", "--ferrite"), ("stock", "--stock"), ("factory", "--factory"), ("bootloader", "--boot"),
                ("held free", "--freec"), ("not used", "--free"))) + "</div>")
    out.append(f"<p class=sub>Ferrite may write {kb(s['writable_bytes'])} ({kb(s['ferrite_bytes'])} of it in its own records);"
               " the flash driver refuses everything else.</p>")
    out.append("<div class=wrap><table><tr><th>Region</th><th>Start</th><th>End</th><th class=n>Size</th><th>Owner</th><th>Writes</th><th>Note</th></tr>")
    for x in s["regions"]:
        out.append(f"<tr><td>{e(x['name'])}</td><td><code>0x{x['start']:06X}</code></td><td><code>0x{x['end']:06X}</code></td>"
                   f"<td class=n>{kb(x['size'])}</td><td>{e(x['owner'])}</td><td>{'yes' if x['writable'] else 'never'}</td>"
                   f"<td>{e(x['note'])}</td></tr>")
    out.append("</table></div>")

    pb = [b for b in bs if b["parts"]["parts"]]
    if pb:
        out.append("<h2>SPI parts in the update files</h2>")
        out.append("<p class=sub>What each build's update file writes to the SPI flash besides the firmware, and where "
                   "(UPD-21): the size, and in brackets how much of its region it fills. From "
                   + "; ".join(f"{e(b['label'])}: <code>{e(b['parts']['source'])}</code>" for b in pb) + ".</p>")
        names, info = [], {}
        for b in pb:
            for p in b["parts"]["parts"]:
                if p["file"] not in info:
                    names.append(p["file"])
                    info[p["file"]] = p
        out.append("<div class=wrap><table><tr><th>Part</th><th>Start</th><th>Region</th>"
                   + "".join(f"<th class=n>{e(b['label'])}</th>" for b in pb) + "</tr>")
        for n in names:
            p0 = info[n]
            cells = []
            for b in pb:
                p = next((x for x in b["parts"]["parts"] if x["file"] == n), None)
                if p is None:
                    cells.append("<td class=n>-</td>")
                    continue
                used = f"{100 * p['size'] / p['region_size']:.0f} %" if p["region_size"] else "?"
                at_ = "" if p["addr"] == p0["addr"] else f" at <code>0x{p['addr']:06X}</code>"
                cells.append(f"<td class=n>{kb(p['size'])} ({used}){at_}</td>")
            out.append(f"<tr><td><code>{e(n)}</code></td><td><code>0x{p0['addr']:06X}</code></td><td>{e(p0['region'])}</td>"
                       + "".join(cells) + "</tr>")
        out.append("</table></div>")
    out.append("</main>")
    return "\n".join(out)


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("build", choices=list(BUILDS))
    ap.add_argument("--ui", metavar="RESULTS.json", help="the standard build's sim UI results.json (tools/uitest.py --sim)")
    ap.add_argument("--xl-ui", metavar="RESULTS.json", help="Ferrite XL's (tools/uitest.py --sim --radio rt950xl)")
    ap.add_argument("--no-xl", action="store_true", help="leave Ferrite XL out")
    ap.add_argument("--rm08", action="store_true", help="add the RM-08's build (held back from releases: not in CI)")
    ap.add_argument("--rm08-ui", metavar="RESULTS.json", help="the RM-08's (tools/uitest.py --sim --radio rm08)")
    ap.add_argument("--no-build", action="store_true", help="use the images as last built")
    ap.add_argument("--no-tests", action="store_true", help="skip the host tests")
    ap.add_argument("--no-coverage", action="store_true", help="skip code coverage (cargo llvm-cov, about 4 minutes)")
    ap.add_argument("--sig", metavar="IMAGE.btf.minisig", help="the standard image's minisign signature, or its signed "
                    ".ffw, shown in the report")
    ap.add_argument("--xl-sig", metavar="XL.ffw", help="Ferrite XL's signed .ffw (or its .btf's .minisig)")
    ap.add_argument("--from-logs", nargs=2, metavar=("HOST.log", "DRIVERS.log"),
                    help="the host and driver tests already run under cargo llvm-cov --no-report: count them from "
                    "these logs and report that run's coverage instead of running anything again")
    a = ap.parse_args(argv)
    if a.no_xl and (a.xl_ui or a.xl_sig):
        ap.error("--xl-ui and --xl-sig need Ferrite XL in the report (no --no-xl)")
    if a.rm08_ui and not a.rm08:
        ap.error("--rm08-ui needs --rm08")
    keys = ["rt950"] + ([] if a.no_xl else ["xl"]) + (["rm08"] if a.rm08 else [])
    vs = [variant(k, a.build) for k in keys]
    if not a.no_build:
        for v in vs:
            out = run(*v["make"], check=False)
            if out.returncode:
                sys.exit(f"buildreport: {' '.join(v['make'])} failed:\n{out.stdout[-2000:]}{out.stderr[-2000:]}")
    have = []
    for v in vs:
        if os.path.exists(os.path.join(TARGET, v["image"])) and os.path.exists(os.path.join(TARGET, v["stem"] + ".bin")):
            have.append(v)
        elif v["key"] == "xl" and not (a.xl_ui or a.xl_sig):
            print(f"buildreport: no target/{v['image']}: Ferrite XL left out ({' '.join(x for x in v['make'] if x)})",
                  file=sys.stderr)
        else:
            sys.exit(f"buildreport: no target/{v['image']}: build it first ({' '.join(x for x in v['make'] if x)})")
    spi = spi_map()
    ui = {"rt950": a.ui, "xl": a.xl_ui, "rm08": a.rm08_ui}
    sig = {"rt950": a.sig, "xl": a.xl_sig}
    info = report_info(a.build)
    r = dict(report=info, builds=[build_entry(v, spi, info["version"], ui.get(v["key"]), sig.get(v["key"])) for v in have],
             tests=None, coverage=None, spi=spi)
    if not a.no_tests:
        if a.from_logs:
            host, drivers = (logged_tests(f) for f in a.from_logs)
        else:
            host, drivers = cargo_tests(), cargo_tests(*sum((["-p", d] for d in DRIVERS), []), "--all-features")
        r["tests"] = dict(host=host, drivers=drivers)
    if not a.no_coverage:
        r["coverage"] = coverage(ran=bool(a.from_logs))
        if r["coverage"] is None:
            print("coverage: cargo llvm-cov failed or isn't installed (cargo install cargo-llvm-cov)", file=sys.stderr)
    stem = os.path.join(TARGET, f"build-report-{a.build}")
    open(stem + ".json", "w").write(json.dumps(r, indent=1))
    open(stem + ".html", "w").write(page(r))
    print(f"{stem}.html: {r['report']['commit']}"
          + (f", coverage {100 * r['coverage']['radio_covered'] / r['coverage']['radio_lines']:.1f} %" if r.get("coverage") else ""))
    for b in r["builds"]:
        m = b["mcu"]
        print(f"  {b['label']}: {b['image']}, fast {kb(m['fast'])}/{kb(m['fast_budget'])}, slow {kb(m['slow'])}, "
              f"RAM {kb(m['ram_static'])}/{kb(m['ram_size'])}" + ("" if b["build_id"] else " (not this commit)"))
    bad = [b["label"] for b in r["builds"] if not b["slowcheck"]]
    if bad:
        print(f"  slowcheck failed: {', '.join(bad)}", file=sys.stderr)


if __name__ == "__main__":
    main()

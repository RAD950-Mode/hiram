#!/usr/bin/env python3
"""The RM-08 restorer image (`tools/mkbinx.sh restorer`, BACKUP-16) writes the SPI flash only inside Ferrite's writable
ranges and nothing else: this checks the built image, as tools/reader_check.py checks the reader, with the same
machinery.

    tools/restorer_check.py ELF [BIN]       (BIN: the raw image; made with objcopy when not given)

Everything reader_check checks, unchanged: the vector table and the model tags; no store to the MCU's flash
controller, its option bytes or the MCU's flash, and none of their addresses or unlock keys in the image at all; no
UART started and none of the firmware's UART driver (the cable is USB, the mic's UART4 never touched); the HAL's UART
table only read; SPI2's data register stored to only by the shared bus's flash transfer (`bus::Flash`); no w25q write
code; the bootloader jump exactly once (FINISH and 'U' go there with no reset); VTOR set to 0x08004000.

Then the restorer's own writes, which the reader doesn't have:
- **One way to write**: `nor::Chip::start` (write enable, then a program or erase command) is reached only by direct
  calls, never through a pointer: no literal holds its address and every reference is a `bl`.
- **Every write behind the guard**: in each function calling it, every path from the function's start to a call of
  `start` goes through a call of the guard, `ferrite_radio::flash::writable` (the CFG with the guard's calls cut must
  not reach `start`), and each guard call's result is tested at once (cbz/cbnz r0, or cmp r0, #0 and a branch).
- **The guard's ranges**: `writable` reads its table from a literal, and that is `ferrite_core::layout::WRITABLE`,
  whose ranges (every one, by the symbol's size) lie below the update area (0x300000) and miss calibration
  (0x00F000-0x00FFFF) and the stock bootloader's fonts (0x0E0000-0x15CFFF). A guard that takes its ranges another way
  (not specialised to the table) fails: the check couldn't see them.
- The restore's own check (`ferrite_core::restore::allowed`) is in the image too (it refuses calibration and the update
  area whatever the ranges say); it is not relied on here.

What this can't see: the bytes the program writes (the owner's backup, by design) and the address passed (only that
the guard ran on the call's way). The firmware's guard has its host tests (ferrite-radio, SAFE-1, SAFE-2).
Exit 0 and "restorer_check: ok" when every check passes.
"""
import re
import struct
import subprocess
import sys

import explore_check as ec
import reader_check as rc

START = re.compile(r"<.*nor::Chip>::start$")
GUARD = "ferrite_radio::flash::writable"
TABLE = "ferrite_core::layout::WRITABLE"
CALIBRATION = (0x00F000, 0x010000)
BOOT_FONTS = (0x0E0000, 0x15D000)
UPDATE_AREA = 0x300000


def bl_target(ins):
    """The address a `bl` calls, or None."""
    _, mn, ops, _ = ins
    if re.sub(r"(\.w|\.n)$", "", mn) != "bl":
        return None
    m = re.match(r"([0-9a-f]+)", ops.strip())
    return int(m.group(1), 16) if m else None


def tested(body, i):
    """The guard's result (r0) is tested right after its call at body[i]."""
    nxt = [re.sub(r"(\.w|\.n)$", "", body[j][1]) + " " + body[j][2] for j in range(i + 1, min(i + 3, len(body)))]
    if nxt and re.match(r"cbn?z r0,", nxt[0]):
        return True
    return len(nxt) == 2 and re.match(r"cmp r0, #0$", nxt[0]) and re.match(r"b(eq|ne)", nxt[1]) is not None


def guarded(name, body, start, guard, msgs):
    """Every call of `start` in this function is reached only through a guard call (the CFG cut at them)."""
    index = {ins[0]: i for i, ins in enumerate(body)}
    calls = [i for i, ins in enumerate(body) if bl_target(ins) == start]
    if not calls:
        return 0
    for i, ins in enumerate(body):
        if bl_target(ins) == guard and not tested(body, i):
            ec.fail(msgs, f"the guard's result isn't tested right after its call at {ins[0]:#010x} in {name}")
    seen, work = set(), [0]
    while work:
        i = work.pop()
        if i in seen or i >= len(body):
            continue
        seen.add(i)
        addr, mn, ops, _ = body[i]
        if bl_target(body[i]) == guard:
            continue  # past the guard: cut
        base = re.sub(r"(\.w|\.n)$", "", mn)
        t = ec.branch_target(base, ops) if not mn.startswith(".") else None
        if t is not None:
            if t in index:
                work.append(index[t])
            elif not base.startswith("bl"):
                ec.fail(msgs, f"a branch out of {name} at {addr:#010x} (can't be followed)")
        if not ec.ends_flow(mn, ops):
            work.append(i + 1)
    for i in calls:
        if i in seen:
            ec.fail(msgs, f"a call of nor::Chip::start at {body[i][0]:#010x} in {name} can be reached without the guard")
    return len(calls)


def table_problems(elf, img, guard_body, syms):
    """The guard's literal is WRITABLE, and WRITABLE's ranges keep out of the never-written ones."""
    msgs = []
    tab = [(a, n) for a, n, nm in syms if nm == TABLE]
    if len(tab) != 1:
        return [f"{TABLE}: {len(tab)} symbols (want one)"]
    at, size = tab[0]
    lits = []
    for _, mn, ops, comment in guard_body:
        if mn.startswith("ldr") and "[pc" in ops:
            m = re.search(r"\(?([0-9a-f]{7,8})", comment)
            if m:
                lits.append(ec.word(img, int(m.group(1), 16)))
    if lits != [at]:
        msgs.append(f"{GUARD} loads {['%#x' % v for v in lits if v is not None]}, not only {TABLE} ({at:#x}): its "
                    "ranges can't be seen")
    if size == 0 or size % 8:
        return msgs + [f"{TABLE}: {size} bytes, not whole ranges"]
    o = at - ec.APP
    for k in range(size // 8):
        lo, hi = struct.unpack_from("<II", img, o + 8 * k)
        if not lo < hi <= UPDATE_AREA:
            msgs.append(f"{TABLE} range {k}: 0x{lo:06X}-0x{hi:06X} is empty or reaches the update area")
        for what, (a, b) in (("calibration", CALIBRATION), ("the bootloader's fonts", BOOT_FONTS)):
            if lo < b and a < hi:
                msgs.append(f"{TABLE} range {k}: 0x{lo:06X}-0x{hi:06X} overlaps {what}")
    return msgs


def main(argv):
    elf, img = rc.image_of(argv)
    msgs, funcs, spi_fns, followed = rc.checks(elf, img)
    syms = [(a, n, nm) for a, n, nm in rc.symbols(elf)]
    starts = [a for a, _, nm in syms if START.search(nm)]
    guards = [a for a, _, nm in syms if nm == GUARD]
    if len(starts) != 1 or len(guards) != 1:
        msgs.append(f"nor::Chip::start found {len(starts)} times and {GUARD} {len(guards)} times (want one each): "
                    "the write path can't be followed")
        start = guard = None
    else:
        start, guard = starts[0], guards[0]
    calls = 0
    if start is not None:
        for o in range(0, len(img) - 3, 2):
            if struct.unpack_from("<I", img, o)[0] in (start, start | 1):
                msgs.append(f"nor::Chip::start's address at image offset {o:#x}: it could be called through a pointer")
        for name, body in funcs:
            for ins in body:
                if f"{start:x}" in ins[2] and bl_target(ins) != start and re.match(r"b", ins[1]):
                    msgs.append(f"nor::Chip::start reached by {ins[1]} at {ins[0]:#010x} in {name}, not a call")
            calls += guarded(name, body, start, guard, msgs)
        if calls == 0:
            msgs.append("no call of nor::Chip::start found: the check proves nothing")
        gbody = next((b for _, b in funcs if b and b[0][0] == guard), None)
        if gbody is None:
            msgs.append(f"{GUARD}'s code not found")
        else:
            msgs += table_problems(elf, img, gbody, syms)
    if msgs:
        print("restorer_check: FAILED")
        for m in msgs:
            print("  " + m)
        return 1
    print(f"restorer_check: ok ({len(funcs)} functions; reader_check's checks; {calls} write call(s), each behind "
          f"{GUARD}; its table {TABLE} misses calibration, the boot fonts and the update area; SPI2 data only in "
          f"{sorted(spi_fns)})")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))

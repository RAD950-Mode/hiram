#!/usr/bin/env python3
"""rm08-explore is read only by construction: this checks the built image, so it is verified, not claimed.

    tools/explore_check.py ELF [BIN]       (BIN: the raw image; made with objcopy when not given)

On the raw image: the vector table and the model tags at their offsets (0x3E0, 0x7E0), the image the same bytes as
the ELF's load sections.

On the disassembly (arm-none-eabi-objdump), with each register's constant value followed through every function
(literal loads, mov/movw/movt, add/sub/orr; forgotten at branch targets and calls), every store whose address is
known is checked. The image fails on:
- any store to the MCU's flash controller (0x40022000-0x400223FF), its option bytes (0x1FFFF800-) or the MCU's
  flash itself; the flash controller's address and its unlock keys anywhere in the image at all;
- any store to the transmit data register of UART4 (the mic), USART1 (Bluetooth) or USART3 (GPS), and any write of
  their CTRL1 with the transmitter bit (TEN) set or with a value that can't be followed;
- a store of a write-type SPI flash command (write enable 0x06, program 0x02, erases 0x20 / 0x52 / 0xD8 / 0xC7 /
  0x60, status write 0x01) to SPI2's data register; any store to SPI2's data register outside the flash guard
  (`flash::Guard::transfer`, which refuses every command but read, IDs, status read and wake); w25q's write
  functions present at all;
- the bootloader jump (firmware/src/board/rm08_boot.rs: stock's, with VTOR reset and interrupts unmasked) not in the
  image exactly once, instruction for instruction.
It also fails when the follow-through found too little to be a check (each UART's CTRL1 must be seen written, the
SPI data register seen, VTOR seen set to 0x08004000): a check that sees nothing proves nothing.

Exit 0 and "explore_check: ok" when every check passes.
"""
import re
import struct
import subprocess
import sys
import tempfile

APP = 0x08004000
TAG = b"C8000       "
FLASH_CTRL = (0x40022000, 0x40022400)
OPTION_BYTES = (0x1FFFF800, 0x20000000)
MCU_FLASH = (0x08000000, 0x08100000)
FPEC_KEYS = (0x45670123, 0xCDEF89AB)
UARTS = {"UART4 (mic)": 0x40004C00, "USART1 (Bluetooth)": 0x40013800, "USART3 (GPS)": 0x40004800}
DT, CTRL1, TEN = 0x04, 0x0C, 1 << 3
MIC_SEND = 0x2008  # UART4 CTRL1 = UEN | TEN while the mic's reply goes out (listen::mic_reply)
SPI2_DT = 0x4000380C
SPI_WRITE_OPS = {0x06: "write enable", 0x02: "page program", 0x20: "sector erase", 0x52: "32 KB erase",
                 0xD8: "64 KB erase", 0xC7: "chip erase", 0x60: "chip erase", 0x01: "status write"}
VTOR = 0xE000ED08
OBJDUMP = "arm-none-eabi-objdump"
OBJCOPY = "arm-none-eabi-objcopy"

REGS = {f"r{i}": f"r{i}" for i in range(13)}
REGS.update({"sb": "r9", "sl": "r10", "fp": "r11", "ip": "r12", "sp": "sp", "lr": "lr", "pc": "pc"})
CALL_KILLS = ("r0", "r1", "r2", "r3", "r12", "lr")
NO_DEST = re.compile(r"^(str|stm|cmp|cmn|tst|teq|b|bl|blx|bx|cb|tb|it|nop|dsb|dmb|isb|cps|msr|bkpt|udf|svc|wf|sev|push|"
                     r"vstr|vpush|pld|\.)")


def fail(msgs, m):
    msgs.append(m)


def reg(s):
    return REGS.get(s.strip().rstrip("!").lower())


def imm(s):
    s = s.strip()
    if not s.startswith("#"):
        return None
    try:
        return int(s[1:], 0) & 0xFFFFFFFF
    except ValueError:
        return None


def split_ops(s):
    out, depth, cur = [], 0, ""
    for c in s:
        if c in "[{":
            depth += 1
        elif c in "]}":
            depth -= 1
        if c == "," and depth == 0:
            out.append(cur.strip())
            cur = ""
        else:
            cur += c
    if cur.strip():
        out.append(cur.strip())
    return out


def reglist(s):
    s = s.strip().strip("{}")
    out = []
    for part in s.split(","):
        part = part.strip()
        if "-" in part:
            a, b = part.split("-")
            a, b = reg(a), reg(b)
            if a and b and a[1:].isdigit() and b[1:].isdigit():
                out += [f"r{i}" for i in range(int(a[1:]), int(b[1:]) + 1)]
        elif reg(part):
            out.append(reg(part))
    return out


def word(img, addr):
    o = addr - APP
    if 0 <= o <= len(img) - 4:
        return struct.unpack_from("<I", img, o)[0]
    return None


def parse(elf):
    """Functions as (name, [(addr, mnemonic, operands, comment)])."""
    out = subprocess.run([OBJDUMP, "-d", "-C", "--no-show-raw-insn", elf], capture_output=True, text=True,
                         check=True).stdout
    funcs, cur = [], None
    head = re.compile(r"^([0-9a-f]{8}) <(.*)>:$")
    ins = re.compile(r"^\s*([0-9a-f]+):\s+(\S+)\s*(.*)$")
    for line in out.splitlines():
        m = head.match(line)
        if m:
            cur = (m.group(2), [])
            funcs.append(cur)
            continue
        m = ins.match(line)
        if m and cur is not None:
            text = m.group(3)
            comment = ""
            if "@" in text:
                text, comment = text.split("@", 1)
            elif ";" in text:
                text, comment = text.split(";", 1)
            cur[1].append((int(m.group(1), 16), m.group(2).lower(), text.strip(), comment.strip()))
    return funcs


COND = "(eq|ne|cs|cc|mi|pl|vs|vc|hi|ls|ge|lt|gt|le|hs|lo)"
TERMINAL = re.compile(r"^(b|b\.w|b\.n|bx|tbb|tbh)$")


def branch_target(mn, ops):
    if mn.startswith(("bl", "bx", "bic", "bfi", "bfc", "bkpt")) or not mn.startswith(("b", "cb")):
        return None
    m = re.search(r"\b([0-9a-f]{7,8})\b", ops)
    return int(m.group(1), 16) if m else None


def ends_flow(mn, ops):
    """No fall-through: an unconditional branch, a return, a table branch."""
    if TERMINAL.match(mn):
        return True
    if mn in ("pop", "pop.w") or mn.startswith("ldm"):
        return "pc" in ops
    if mn.startswith("ldr") and ops.split(",")[0].strip() == "pc":
        return True
    return mn == "udf" or mn == "udf.w"


def addr_of(op, k):
    """The address an [..] operand names, its base register, and the base's new value after write-back (None:
    no write-back or unknown)."""
    m = re.match(r"^\[([^\]]*)\](!?)\s*(?:,\s*(#[-\w]+))?$", op)
    if not m:
        return None, None, None
    parts = split_ops(m.group(1))
    base = reg(parts[0])
    if base is None or base not in k:
        return None, base, None
    off = 0
    if len(parts) > 1:
        o = imm(parts[1])
        if o is None:
            r = reg(parts[1])
            if r is None or r not in k or len(parts) > 2:
                return None, base, None
            o = k[r]
        off = o
    a = (k[base] + off) & 0xFFFFFFFF
    wb = None
    if m.group(2) == "!":
        wb = a
    elif m.group(3):
        post = imm(m.group(3))
        wb = None if post is None else (k[base] + post) & 0xFFFFFFFF
        a = k[base]
    return a, base, wb


def step(k, ins, img, stores):
    """One instruction on the known registers `k` (changed in place); stores with a known address go to `stores`
    as (instruction address, store address, value or None, mnemonic)."""
    addr, mn, ops, comment = ins
    base_mn = re.sub(r"(\.w|\.n)$", "", mn)
    o = split_ops(ops)
    d = reg(o[0]) if o else None
    sm = re.match(r"^(strd|strh|strb|str|stmia|stmdb|stm)(" + COND + r")?$", base_mn)
    if sm:
        kind = sm.group(1)
        if kind.startswith("stm"):
            regs = reglist(o[1]) if len(o) > 1 else []
            if d in k:
                for i, r in enumerate(regs):
                    a = k[d] + 4 * i if kind != "stmdb" else k[d] - 4 * (len(regs) - i)
                    stores.append((addr, a & 0xFFFFFFFF, k.get(r), kind))
                if o[0].endswith("!"):
                    k[d] = (k[d] + (4 if kind != "stmdb" else -4) * len(regs)) & 0xFFFFFFFF
            elif o and o[0].endswith("!"):
                k.pop(d, None)
            return
        nv = 2 if kind == "strd" else 1
        vals = o[:nv]
        rest = ", ".join(o[nv:])
        a, b, wb = addr_of(rest, k)
        if a is not None:
            for i, v in enumerate(vals):
                stores.append((addr, (a + 4 * i) & 0xFFFFFFFF, k.get(reg(v)), kind))
        if b and (rest.endswith("!") or re.search(r"\],\s*#", rest)):
            if wb is not None:
                k[b] = wb
            else:
                k.pop(b, None)
        return
    if re.match(r"^(mov|movs|movw|movt|mvn|mvns|add|adds|addw|sub|subs|subw|orr|orrs)" + COND + "$", base_mn):
        k.pop(d, None)
        return
    if base_mn in ("bl", "blx"):
        for r in CALL_KILLS:
            k.pop(r, None)
        return
    if base_mn == "pop" or base_mn.startswith("ldm"):
        for r in reglist(o[-1] if o else ""):
            k.pop(r, None)
        if base_mn.startswith("ldm") and o and o[0].endswith("!"):
            k.pop(d, None)
        return
    if base_mn == "ldr" and len(o) == 2 and o[1].startswith("[pc"):
        m = re.search(r"\(?([0-9a-f]{7,8})", comment)
        v = word(img, int(m.group(1), 16)) if m else None
        if d:
            if v is None:
                k.pop(d, None)
            else:
                k[d] = v
        return
    if base_mn in ("mov", "movs", "movw", "mvn", "mvns") and len(o) == 2:
        v = imm(o[1])
        if v is not None:
            k[d] = (~v & 0xFFFFFFFF) if base_mn.startswith("mvn") else v
        elif reg(o[1]) in k:
            k[d] = k[reg(o[1])]
        else:
            k.pop(d, None)
        return
    if base_mn == "movt" and len(o) == 2:
        v = imm(o[1])
        if d in k and v is not None:
            k[d] = (k[d] & 0xFFFF) | (v << 16)
        else:
            k.pop(d, None)
        return
    if base_mn in ("add", "adds", "addw", "sub", "subs", "subw", "orr", "orrs") and d:
        src, arg = (o[1], o[2]) if len(o) == 3 else (o[0], o[1]) if len(o) == 2 else (None, None)
        sr = reg(src) if src else None
        v = imm(arg) if arg else None
        if v is None and arg and reg(arg) in k:
            v = k[reg(arg)]
        if sr in k and v is not None and sr not in ("sp", "pc"):
            x = k[sr]
            k[d] = (x + v if base_mn.startswith("add") else x - v if base_mn.startswith("sub") else x | v) & 0xFFFFFFFF
        else:
            k.pop(d, None)
        return
    if NO_DEST.match(base_mn):
        return
    if base_mn.startswith("ldrd") and len(o) >= 2:
        k.pop(reg(o[0]), None)
        k.pop(reg(o[1]), None)
        rest = ", ".join(o[2:])
    else:
        if d:
            k.pop(d, None)
        rest = ", ".join(o[1:])
    if base_mn.startswith("ldr"):
        _, b, wb = addr_of(rest, k)
        if b and (rest.endswith("!") or re.search(r"\],\s*#", rest)):
            if wb is not None:
                k[b] = wb
            else:
                k.pop(b, None)


def flow(body, img):
    """Known registers at each instruction (a forward data flow: values kept where every way in agrees)."""
    n = len(body)
    index = {ins[0]: i for i, ins in enumerate(body)}
    succ = []
    for i, (addr, mn, ops, _) in enumerate(body):
        s = []
        t = branch_target(re.sub(r"(\.w|\.n)$", "", mn), ops) if not mn.startswith(".") else None
        if t is not None and t in index:
            s.append(index[t])
        if not ends_flow(mn, ops) and i + 1 < n:
            s.append(i + 1)
        succ.append(s)
    state = [None] * n
    pending = list(range(n))
    while pending:
        # entries: the first instruction, and any instruction nothing reaches (a table branch's cases)
        for i in pending:
            if state[i] is None:
                state[i] = {}
                work = [i]
                break
        else:
            break
        pending = [i for i in pending if state[i] is None]
        while work:
            i = work.pop()
            k = dict(state[i])
            step(k, body[i], img, [])
            for s in succ[i]:
                if state[s] is None:
                    state[s] = dict(k)
                    work.append(s)
                else:
                    merged = {r: v for r, v in state[s].items() if k.get(r) == v}
                    if merged != state[s]:
                        state[s] = merged
                        work.append(s)
        pending = [i for i in range(n) if state[i] is None]
    return state


def scan(funcs, img, msgs, seen):
    for name, body in funcs:
        state = flow(body, img)
        for i, ins in enumerate(body):
            stores = []
            step(dict(state[i]), ins, img, stores)
            for at, a, v, kind in stores:
                check_store(name, at, a, v, msgs, seen, kind)


def check_store(fn, at, a, v, msgs, seen, size="str"):
    a &= 0xFFFFFFFF
    where = f"{at:#010x} in {fn}"
    if FLASH_CTRL[0] <= a < FLASH_CTRL[1]:
        fail(msgs, f"store to the flash controller {a:#010x} at {where}")
    if OPTION_BYTES[0] <= a < OPTION_BYTES[1]:
        fail(msgs, f"store to the option bytes {a:#010x} at {where}")
    if MCU_FLASH[0] <= a < MCU_FLASH[1]:
        fail(msgs, f"store into the MCU's flash {a:#010x} at {where}")
    # The one exception (explore only): the mic's 3-byte reply, UART4 only, inside listen::mic_reply only, with the
    # transmitter on as UEN | TEN (0x2008) and the receiver off, as stock's half duplex.
    reply = "listen::mic_reply" in fn
    for name, base in UARTS.items():
        mic_ok = reply and base == UARTS["UART4 (mic)"]
        if a == base + DT and not mic_ok:
            fail(msgs, f"store to {name}'s transmit data register at {where}")
        if a == base + CTRL1:
            seen.setdefault(name, []).append(v)
            if v is None:
                fail(msgs, f"{name} CTRL1 written with a value that can't be followed at {where}")
            elif v & TEN and not (mic_ok and v == MIC_SEND):
                fail(msgs, f"{name} CTRL1 = {v:#x} turns the transmitter on at {where}")
    if a == SPI2_DT:
        seen.setdefault("spi2", []).append(fn)
        if v is not None and v & 0xFF in SPI_WRITE_OPS:
            fail(msgs, f"SPI2 data register gets {v & 0xFF:#04x} ({SPI_WRITE_OPS[v & 0xFF]}) at {where}")
    if a == VTOR:
        seen.setdefault("vtor", []).append(v)


def check_bin(img, elf, msgs):
    if len(img) < 0x800:
        fail(msgs, "image shorter than its header")
        return
    for off in (0x3E0, 0x7E0):
        if img[off:off + 16] != TAG + bytes(4):
            fail(msgs, f"model tag at {off:#x} is {img[off:off + 16]!r}")
    sp, reset = struct.unpack_from("<II", img, 0)
    if not 0x20000000 < sp <= 0x20018000:
        fail(msgs, f"initial SP {sp:#x} not in RAM")
    if not (reset & 1 and APP + 0x800 <= reset < APP + len(img)):
        fail(msgs, f"reset vector {reset:#x} not Thumb code in the image")
    for i in range(2, 16 + 96):
        v = struct.unpack_from("<I", img, 4 * i)[0]
        if v and not (v & 1 and APP <= v < APP + len(img)):
            if not (i in (7, 8, 9, 10, 13) and v == 0):
                fail(msgs, f"vector {i} = {v:#x} points outside the image")
    hdr = subprocess.run([OBJDUMP, "-h", elf], capture_output=True, text=True, check=True).stdout
    if not re.search(r"\.vector_table\s+\S+\s+08004000", hdr):
        fail(msgs, ".vector_table is not at 0x08004000")


# Stock V0.14's jump to the bootloader (0x08010F82): cpsid i; mov.w r2, #0x08000000; ldr r0, [r2, #4]; movs r1, #0;
# msr CONTROL, r1; ldr r1, [r2]; msr MSP, r1; blx r0. The image's exit must be these exact instructions.
STOCK_JUMP = bytes.fromhex("72b6 4ff00062 5068 0021 81f31488 1168 81f30888 8047".replace(" ", ""))


def check_jump(img, msgs):
    n = img.count(STOCK_JUMP)
    if n != 1:
        fail(msgs, f"stock's bootloader jump found {n} times (want exactly once)")

# The RM-08 images' way into the bootloader (firmware/src/board/rm08_boot.rs), stock's jump (explore_check.STOCK_JUMP)
# with what a power-on leaves: VTOR at 0x08000000 and interrupts unmasked. cpsid i; mov.w r2, #0x08000000;
# ldr r3, =0xE000ED08; str r2, [r3]; dsb; isb; ldr r0, [r2, #4]; movs r1, #0; msr CONTROL, r1; ldr r1, [r2];
# msr MSP, r1; cpsie i; blx r0. The one free byte is the literal's offset, checked to load 0xE000ED08.
BOOT_JUMP = re.compile(re.escape(bytes.fromhex("72b64ff00062")) + b"(.)" + re.escape(bytes.fromhex(
    "4b1a60bff34f8fbff36f8f5068002181f314881168" "81f3088862b68047")), re.S)


def check_boot_jump(img, msgs):
    found = list(BOOT_JUMP.finditer(img))
    if len(found) != 1:
        fail(msgs, f"the bootloader jump found {len(found)} times (want exactly once)")
        return
    m = found[0]
    at = m.start() + 6                                   # the ldr r3, [pc, #imm8 * 4]
    lit = ((at + 4) & ~3) + m.group(1)[0] * 4
    if img[lit:lit + 4] != (0xE000ED08).to_bytes(4, "little"):
        fail(msgs, f"the bootloader jump's VTOR literal at {lit:#x} is {img[lit:lit + 4].hex()}, not 0xE000ED08")


def check_words(img, elf, msgs):
    """Constants anywhere: the flash controller, its keys, option bytes; UART bases outside code."""
    for o in range(0, len(img) - 3, 2):
        v = struct.unpack_from("<I", img, o)[0]
        if FLASH_CTRL[0] <= v < FLASH_CTRL[1] or v in FPEC_KEYS or OPTION_BYTES[0] <= v < OPTION_BYTES[0] + 0x10:
            fail(msgs, f"constant {v:#010x} (flash controller, its keys or option bytes) at image offset {o:#x}")
    hdr = subprocess.run([OBJDUMP, "-h", elf], capture_output=True, text=True, check=True).stdout
    for m in re.finditer(r"^\s*\d+\s+(\.\S+)\s+([0-9a-f]+)\s+[0-9a-f]+\s+([0-9a-f]+)", hdr, re.M):
        name, size, lma = m.group(1), int(m.group(2), 16), int(m.group(3), 16)
        if name in (".text", ".vector_table") or not APP <= lma < APP + len(img):
            continue
        data = img[lma - APP:lma - APP + size]
        for o in range(0, len(data) - 3, 4):
            v = struct.unpack_from("<I", data, o)[0]
            for un, base in UARTS.items():
                if base <= v < base + 0x20:
                    fail(msgs, f"{un} address {v:#x} in {name} (a table the follow-through can't see)")


def check_symbols(elf, msgs):
    syms = subprocess.run([OBJDUMP, "-t", "-C", elf], capture_output=True, text=True, check=True).stdout
    for line in syms.splitlines():
        low = line.lower()
        if "w25q" in low and re.search(r"program|erase|write_enable|check_writable", low):
            fail(msgs, f"w25q write code in the image: {line.strip()}")
        if re.search(r"bk4829.*(::tx::|key_on|tx_on)", low):
            fail(msgs, f"BK4829 transmit code in the image: {line.strip()}")
        if re.search(r"hal::uart::(write|init|send)", low):
            fail(msgs, f"the firmware's UART driver in the image: {line.strip()}")


def main(argv):
    if len(argv) not in (2, 3):
        sys.exit(__doc__)
    elf = argv[1]
    if len(argv) == 3:
        img = open(argv[2], "rb").read()
    else:
        with tempfile.NamedTemporaryFile(suffix=".bin") as t:
            subprocess.run([OBJCOPY, "-O", "binary", elf, t.name], check=True)
            img = open(t.name, "rb").read()
    msgs, seen = [], {}
    check_bin(img, elf, msgs)
    check_words(img, elf, msgs)
    check_symbols(elf, msgs)
    check_boot_jump(img, msgs)
    funcs = parse(elf)
    scan(funcs, img, msgs, seen)
    for name in UARTS:
        if not seen.get(name):
            fail(msgs, f"{name}: no CTRL1 write found: the follow-through saw nothing, so it proves nothing")
    spi_fns = set(seen.get("spi2", []))
    if not spi_fns:
        fail(msgs, "SPI2's data register: no store found, so the guard check proves nothing")
    for f in spi_fns:
        if "Guard" not in f:
            fail(msgs, f"SPI2's data register written outside flash::Guard: {f}")
    if APP not in [v for v in seen.get("vtor", []) if v is not None]:
        fail(msgs, "VTOR is never seen set to 0x08004000")
    stores = sum(len(b) for _, b in funcs)
    if msgs:
        print("explore_check: FAILED")
        for m in msgs:
            print("  " + m)
        return 1
    print(f"explore_check: ok ({len(funcs)} functions, {stores} instructions; UART CTRL1 writes "
          + ", ".join(f"{n} {['%#x' % v for v in seen[n]]}" for n in UARTS)
          + f"; SPI2 data only in {sorted(spi_fns)}; VTOR 0x08004000; the bootloader jump (VTOR reset, unmasked); tags and vectors ok)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))

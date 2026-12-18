"""The restorer's requests from the PC (`STOCK_RESTORE`, BACKUP-7, BACKUP-13, BACKUP-16): put a whole-chip backup back into
Ferrite's writable ranges, or erase Ferrite's own data for a clean install (BACKUP-2.2), then `FINISH`. The same
requests Ferrite Console sends; `tools/rm08.py restore` and `erase-ferrite` run them over the RM-08's USB.

`ask(type, payload)` returns (status, payload), as ferrite_link's `Link.ask`. Every sector is compared by CRC first
and written only when it differs, then read back by CRC. Calibration (0x00F000-0x00FFFF), the stock bootloader's fonts
(0x0E0000-0x15CFFF) and the update area (0x300000 up) are left out here whatever ranges the radio names, on top of the
radio's own refusal (`ferrite_core::restore::allowed`, its guard over `layout::WRITABLE`).
"""
import struct
import zlib

STOCK_RESTORE = 0x60  # ferrite_core::link::msg::STOCK_RESTORE
START, ERASE, PROGRAM, CRC, FINISH = range(5)
OK, BUSY = 0, 7
SECTOR, CHUNK = 0x1000, 128
CALIBRATION = (0x00F000, 0x010000)
NEVER = [("calibration", CALIBRATION), ("the bootloader's fonts", (0x0E0000, 0x15D000)),
         ("the update area", (0x300000, 0x1000000))]
# BACKUP-2.2: Ferrite's own data, erased for a clean install (layout 3): the layout header and settings, the presets,
# HF state and satellites, the pager names, the migration mark, channels through waypoints, the event log and the
# scratch ring. Kept: the trims (0x003000), the SSB patch (0x008000), the text pack and every other part's region.
FERRITE_DATA = [(0x000000, 0x003000), (0x004000, 0x008000), (0x00C000, 0x00D000), (0x00E000, 0x00F000),
                (0x010000, 0x090000), (0x2C0000, 0x300000)]


class RestoreError(Exception):
    pass


def never(addr):
    return next((w for w, (a, b) in NEVER if a <= addr < b), None)


class Restorer:
    def __init__(self, ask, say=print, tries=2000):
        self.ask, self.say, self.tries = ask, say, tries

    def go(self, op, payload=b""):
        """One request, again while the radio says busy; its answer's payload."""
        for _ in range(self.tries):
            st, rest = self.ask(STOCK_RESTORE, bytes([op]) + payload)
            if st == OK:
                return rest
            if st != BUSY:
                raise RestoreError(f"STOCK_RESTORE op {op}: status {st}")
        raise RestoreError("the radio stayed busy")

    def start(self):
        """START's answer: the chip's size, calibration's CRC-32, the ranges it writes, the MCU's unique ID."""
        a = self.go(START)
        chip, cal, n = struct.unpack_from("<IIB", a)
        ranges = [struct.unpack_from("<II", a, 9 + 8 * i) for i in range(n)]
        uid = a[9 + 8 * n:9 + 8 * n + 12]
        return {"chip": chip, "cal_crc": cal, "ranges": ranges, "uid": uid.hex()}

    def crc(self, addr, n=SECTOR):
        return struct.unpack("<I", self.go(CRC, struct.pack("<II", addr, n)))[0]

    def write_sector(self, addr, want):
        self.go(ERASE, struct.pack("<I", addr))
        for o in range(0, SECTOR, CHUNK):
            chunk = want[o:o + CHUNK]
            if chunk.count(0xFF) != len(chunk):
                self.go(PROGRAM, struct.pack("<I", addr + o) + chunk)
        got = self.crc(addr)
        if got != zlib.crc32(want):
            raise RestoreError(f"0x{addr:06X}: read back with CRC {got:08X}, want {zlib.crc32(want):08X}")

    def sectors(self, ranges, limit):
        for lo, hi in ranges:
            for s in range(lo - lo % SECTOR, min(hi, limit), SECTOR):
                if s + SECTOR <= hi and never(s) is None:
                    yield s

    def restore(self, backup, info, uid=None):
        """BACKUP-7: the backup back into the radio's ranges, sector by sector where it differs. Refused, nothing
        written, when the backup isn't this chip's size, its calibration isn't the radio's, or the radio's ID isn't
        the one given (the backup's). Returns (written, already right)."""
        if len(backup) != info["chip"]:
            raise RestoreError(f"the backup is {len(backup)} bytes, the radio's chip {info['chip']}")
        if zlib.crc32(backup[CALIBRATION[0]:CALIBRATION[1]]) != info["cal_crc"]:
            raise RestoreError("the backup's calibration isn't this radio's (BACKUP-7.2): nothing written")
        if uid is not None and uid.lower() != info["uid"]:
            raise RestoreError(f"the radio's ID is {info['uid']}, the backup's {uid} (BACKUP-7.4): nothing written")
        written = same = 0
        for s in self.sectors(info["ranges"], len(backup)):
            want = backup[s:s + SECTOR]
            if self.crc(s) == zlib.crc32(want):
                same += 1
                continue
            self.write_sector(s, want)
            written += 1
            if written % 16 == 0:
                self.say(f"  0x{s:06X} ({written} sectors written)")
        return written, same

    def erase_ferrite(self, info):
        """BACKUP-2.2: Ferrite's own data erased (FERRITE_DATA, inside the radio's ranges), each sector read back blank.
        Returns (erased, already blank)."""
        blank = zlib.crc32(b"\xff" * SECTOR)
        mine = [(max(a, lo), min(b, hi)) for a, b in FERRITE_DATA for lo, hi in info["ranges"] if max(a, lo) < min(b, hi)]
        erased = same = 0
        for s in self.sectors(mine, info["chip"]):
            if self.crc(s) == blank:
                same += 1
                continue
            self.write_sector(s, b"\xff" * SECTOR)
            erased += 1
        return erased, same

    def finish(self):
        """FINISH: the restorer goes to the bootloader (the RM-08's: no reset), saving nothing."""
        self.go(FINISH)

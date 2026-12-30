#!/bin/sh
# Build and pack a Ferrite image for the RM-08's stock bootloader (.binX, Radtel's USB HID flasher's file), the sibling
# of tools/mkbtf.sh (the RT-950 Pro's .btf). The RM-08's tx build TRANSMITS
# (since Dec 15, 2026). Only tx-ui is dry (TX-48, `ferrite_core::model::DRY_ONLY`): there the whole transmit flow runs,
# but the transmit enable (PE6) and the TX selects never go high and no BK4829 enters transmit.
#
#   tools/mkbinx.sh            # target/ferrite-rm08.binX, the receive build (`cargo fw --no-default-features --features
#                              # radio-rm08,sat-predict`: no vt100 pages on the RM-08, decided Dec 8, 2026, for flash)
#   tools/mkbinx.sh bringup    # target/ferrite-rm08-bringup.binX: the bring-up build (bench commands, key test)
#   tools/mkbinx.sh reader     # target/ferrite-rm08-reader.binX: the reader (read only, its console over USB HID,
#                              # `tools/rm08.py dump-mcu` / `dump-spi`); checked by tools/reader_check.py, and it
#                              # must end below the stock app's end (0x0806E378), so installing it overwrites only
#                              # bytes we already have (RM08_V0.14_decoded.bin)
#   tools/mkbinx.sh restorer   # target/ferrite-rm08-restorer.binX: the restorer (BACKUP-16: the way back to stock's
#                              # SPI data and the clean install's erase, over USB HID); checked by
#                              # tools/restorer_check.py (SPI writes only behind the guard over WRITABLE, no MCU flash
#                              # write, no UART), and under the stock app's end as the reader
#   tools/mkbinx.sh tx         # target/ferrite-rm08-tx.binX: the transmit build: it transmits
#   tools/mkbinx.sh tx-bench   # target/ferrite-rm08-txbench.binX: the RM-08's tx-bench: the transmit build
#                              # with the cable log on USB's console (the key-up's steps, the path selects held back).
#                              # The full bench set (`tx-bench`: the bench commands, line commands) is 76 KB past the
#                              # RM-08's 944 KB, so it carries the cable log only (6.8 KB spare, Dec 8, 2026)
#   tools/mkbinx.sh tx-ui      # target/ferrite-rm08-txui.binX: the screen test build: tx with the screen's readback for
#                              # tools/camera.py and tools/uitest.py, never able to transmit (dry only, TX-48)
#   just image receive rm08    # the same through just (`just image bringup rm08`, `just image reader rm08`)
#
# Every RM-08 build writes the SPI flash only inside ferrite_core::layout::WRITABLE (the RT-950 Pro's layout 3; the
# reader writes nothing), never sends on the mic's line (UART4) and powers the Bluetooth module only with 0 3 9 1 (0 9 2 1) on, never sending it a
# command that changes its rate, firmware or pairings (hardware-rm08.md rule 6).
# The receive and bring-up builds also write their SPI parts (target/parts/NAME, ferrite-mkparts for the RM-08) for
# the combined update file (tools/mkffw.sh, UPD-32).
#
# The .binX: the flat image (load at 0x08004000), padded with at least 1 KB of 0xFF (tools/binx.py: the encoding never
# changes 0xFF, so the stock file's plain tail, whatever its rule, is covered), then encoded with tools/binx.py (the
# operation is its own inverse). Checked before it is written: the model tag "C8000       " at 0x3E0 and 0x7E0 (the
# bootloader's check), the reset vector inside the image, and a decode of the file gives the padded image back.
# Nothing here sends anything to a radio.
set -e
cd "$(dirname "$0")/.."
name=ferrite-rm08
# The RM-08's app builds leave out the vt100 pages (the terminal's full-screen UI; decided Dec 8, 2026, to win back
# flash: about 11.5 KB). The line terminal, the link, KISS and the screen mirror stay, and the line commands are in
# (decided Dec 9, 2026: the terminal's `bt` and the rest, in every RM-08 build).
rm08="radio-rm08,sat-predict,line-cmds --no-default-features"
build="fw --features $rm08"
elf=target/thumbv7em-none-eabihf/release/ferrite
# The highest address the packed image may reach (0: any): the reader stays inside the stock app's own bytes.
limit=0
case "$1" in
    ""|receive) ;;
    bringup) name=ferrite-rm08-bringup build="fw-bringup --features $rm08" ;;
    reader) name=ferrite-rm08-reader build="fw-reader --features radio-rm08" limit=0x0806E378
            elf=target/thumbv7em-none-eabihf/release/ferrite-reader ;;
    restorer) name=ferrite-rm08-restorer build="fw-restorer --features radio-rm08" limit=0x0806E378
            elf=target/thumbv7em-none-eabihf/release/ferrite-restorer ;;
    tx) name=ferrite-rm08-tx build="fw --features tx,$rm08" ;;
    tx-bench) name=ferrite-rm08-txbench build="fw --features tx,cable-log,$rm08" ;;
    tx-ui) name=ferrite-rm08-txui build="fw --features tx,screen-test,$rm08" ;;
    *) echo "usage: $0 [receive | bringup | tx | tx-bench | tx-ui | reader | restorer]" >&2; exit 2 ;;
esac
cargo $build
bin=$(rustc --print sysroot)/lib/rustlib/$(rustc -vV | sed -n 's/host: //p')/bin
if [ "$1" = reader ] || [ "$1" = restorer ]; then
    # Static RAM leaves the stack at least 16 KB of the 96 KB (the reader's deepest path is fdumpz's coder).
    used=$("$bin/llvm-size" -A "$elf" | awk '$1==".data"||$1==".bss"||$1==".uninit"{s+=$2} END{print s+0}')
    [ $((96 * 1024 - used)) -ge $((16 * 1024)) ] || { echo "$name: static RAM $used leaves under 16 KB of stack" >&2; exit 1; }
else
    check=$(python3 tools/slowcheck.py "$elf") || { echo "$check"; exit 1; }
    echo "$check" | tail -1
    check=$(python3 tools/stackcheck.py "$elf" 2>&1) || { echo "$check"; exit 1; }
    echo "$check" | tail -1
fi
"$bin/llvm-objcopy" -O binary "$elf" "target/$name.bin"
# Console reads the version from its marker (ferrite#518): there, once, and this tree's
python3 tools/btf.py version "target/$name.bin" "v$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)" > /dev/null
# its own ELF beside the image, for the build report (tools/buildreport.py --rm08, ferrite#674)
case "$1" in reader|restorer) ;; *) cp "$elf" "target/$name.elf" ;; esac
if [ "$1" = reader ]; then
    python3 tools/reader_check.py "$elf" "target/$name.bin"
elif [ "$1" = restorer ]; then
    python3 tools/restorer_check.py "$elf" "target/$name.bin"
fi
python3 - "target/$name.bin" "target/$name.binX" "$limit" <<'EOF'
import struct, sys
sys.path.insert(0, "tools")
import binx
src, dst, limit = sys.argv[1], sys.argv[2], int(sys.argv[3], 0)
img = open(src, "rb").read()
TAG = b"C8000       \0\0\0\0"
for off in (0x3E0, 0x7E0):
    if img[off:off + 16] != TAG:
        sys.exit(f"{src}: model tag at {off:#x} is {img[off:off + 16]!r}, not {TAG!r}")
sp, reset = struct.unpack_from("<II", img, 0)
if not (binx.APP_BASE <= reset & ~1 < binx.APP_BASE + len(img)) or not 0x2000_0000 < sp <= 0x2001_8000:
    sys.exit(f"{src}: vectors look wrong (sp {sp:#x}, reset {reset:#x}) for an image at {binx.APP_BASE:#x}")
bad = binx.check_image(img)  # the end of the 960 KB flash, the bootloader's staged-update magic, tags, vectors
if bad:
    sys.exit(f"{src}: " + "; ".join(bad))
pad = 1024 + (-(len(img) + 1024)) % 56  # at least 1 KB of 0xFF, to a whole 56-byte flasher packet
padded = img + b"\xff" * pad
enc = binx.crypt(padded)
if binx.crypt(enc) != padded or enc[-pad:] != b"\xff" * pad:
    sys.exit("binx round trip failed")
end = binx.APP_BASE + len(enc)
if limit and end > limit:
    sys.exit(f"{src}: the packed image ends at {end:#010x}, past {limit:#010x}")
open(dst, "wb").write(enc)
print(f"{dst}: {len(enc)} bytes ({len(img)} image + {pad} 0xFF), load at {binx.APP_BASE:#010x}, reset {reset:#010x}, "
      f"ends at {end:#010x}" + (f" ({limit - end} bytes below {limit:#010x})" if limit else ""))
EOF
shasum -a 256 "target/$name.binX"
# The SPI parts this build reads (decision 335): the RM-08's own text pack and the rest, each naming the image's build
# ID, for the combined update file (tools/mkffw.sh). Not for the reader or the restorer.
case "$1" in reader|restorer) ;; *)
    bid=$(python3 tools/ffw.py build-id "target/$name.bin")
    rm -rf "target/parts/$name"
    CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-target}/rm08 cargo run -q -p ferrite-sim --features ferrite-sim/radio-rm08 \
        --bin ferrite-mkparts -- --build "$bid" "target/parts/$name" > /dev/null
    echo "target/parts/$name: the RM-08's SPI parts for build $bid" ;;
esac
# SAFE-8's watchdog is off on the RM-08 while it is developed (firmware/src/board/rm08.rs WATCHDOG): never ship that
if [ "$1" != reader ] && [ "$1" != restorer ] && grep -q '^pub const WATCHDOG: bool = false;' firmware/src/board/rm08.rs; then
    echo "WARNING: $name is a development build: SAFE-8's watchdog is OFF (board/rm08.rs WATCHDOG). Not for release." >&2
fi

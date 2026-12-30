#!/bin/sh
# Build and pack a Ferrite image for the stock bootloader, then check it with the flasher's dry run.
#
#   tools/mkbtf.sh            # target/ferrite.btf, the normal receive-only build (a user build: no bench commands)
#   tools/mkbtf.sh bringup    # target/ferrite-bringup.btf: no SPI flash writes, key test on a held key, cable log,
#                             #   the bench commands
#   tools/mkbtf.sh tx         # target/ferrite-tx.btf: the transmit build (a user build: no bench commands)
#   tools/mkbtf.sh tx-bench clock-240   # any build at another fixed core clock (clock-24/48/96/144/192/240, power
#                             #   bench): target/ferrite-txbench-240.btf
#   tools/mkbtf.sh tx-bench   # target/ferrite-txbench.btf: the full-power transmit build with the bench commands
#                             #   (txtest, bk, si, mem, gpio, rx, mic, bt, gps query/nmea/standby), starting every
#                             #   power-on with Dry TX on (TX-48.1; decision 193 replaced the tx-dry build). To fit
#                             #   in 948 KB (ferrite#523) it has no bench-extra tests (TERM-38.1: fsk, synthfsk)
#   tools/mkbtf.sh tx-bench bench-extra   # target/ferrite-txbench-extra.btf: tx-bench with fsk and synthfsk
#   tools/mkbtf.sh reader     # target/ferrite-reader.btf: the read-only reader image Ferrite Console backs a radio
#                             #   up with (reader/, decision 264; replaced fw/apps/hwtest's). All of it runs from the
#                             #   zero-wait flash (reader/memory.x checks), so no fast-flash audit.
#   tools/mkbtf.sh restorer   # target/ferrite-restorer.btf: Back to stock for a radio not running Ferrite
#                             #   (restorer/, BACKUP-13): writes the backup back inside WRITABLE only.
#
# The bench commands are the `bench` cargo feature (decision 151, TERM-38): the firmware's `bringup` and `tx-bench`
# features turn it on (firmware/Cargo.toml). The receive and tx images leave them out; their terminal says "not in
# this build: a bench build has it".
#
# Each Ferrite build also packs target/NAME.ffw (decision 335): the .btf and its SPI parts (text pack, logo, words,
# name fonts, airline table), unsigned. Flash with: python3 tools/flash.py PORT target/ferrite-tx.ffw --backup flash.bin --dev-unsigned
set -e
cd "$(dirname "$0")/.."
tools/target-trim.sh # the host build cache, capped (it grew to 211 GB)
name=ferrite
build="fw"
elf=ferrite
case "$1" in
    "") ;;
    bringup) name=ferrite-bringup build="fw-bringup" ;;
    tx) name=ferrite-tx build="fw --features tx" ;;
    tx-bench) name=ferrite-txbench build="fw --features tx-bench" ;; # tx + bench, Dry TX on at power-on
    reader) name=ferrite-reader build="fw-reader" elf=ferrite-reader ;;
    restorer) name=ferrite-restorer build="fw-restorer" elf=ferrite-restorer ;; # Back to stock without Ferrite (BACKUP-13)
    *) echo "usage: $0 [bringup | tx | tx-bench | reader | restorer] [clock-24 | clock-48 | clock-96 | clock-144 | clock-192 | clock-240 | bench-extra | xl | hiram | hiram-exp | hiram-sat]" >&2; exit 2 ;;
esac
[ $# -gt 0 ] && shift # the variants after the build (POSIX sh: CI runs it under dash)
for v in "$@"; do
case "$v" in
    "") ;;
    clock-24|clock-48|clock-96|clock-144|clock-192|clock-240)
        name="$name-${v#clock-}"
        case "$build" in *--features*) build="$build,$v" ;; *) build="$build --features $v" ;; esac ;;
    xl)
        # Ferrite XL (ui/UI-LAYERS.md): the RT-950 Pro in 16 px text, its parts (the XL text pack) built with it:
        # target/ferrite-xl-tx.btf and .ffw
        name="ferrite-xl${name#ferrite}" xl=1
        case "$build" in *--features*) build="$build,ui-rt950xl" ;; *) build="$build --features ui-rt950xl" ;; esac ;;
    hiram)
        # Hiram flavour: HF weak-signal/CW/SSB/FT8/WSPR/Scatter/Satellites + full APRS on RT-950 Pro
        name="ferrite-hiram${name#ferrite}" hiram=1
        case "$build" in *--features*) build="$build,flavour-hiram" ;; *) build="$build --features flavour-hiram" ;; esac ;;
    hiram-exp)
        # Hiram experimental variant: drops APRS to include RAD950 (urad950), Hiram Lab, and RFI Hunter
        name="ferrite-hiram-exp${name#ferrite}" hiram=1
        case "$build" in *--features*) build="$build,hiram-exp" ;; *) build="$build --features hiram-exp" ;; esac ;;
    hiram-sat)
        # HIRAM-SAT flight build: boots straight into HIRAM-SAT mode with terrestrial-only UI cleared for experiments
        name="ferrite-hiramsat${name#ferrite}" hiram=1
        case "$build" in *--features*) build="$build,hiram-sat-flight" ;; *) build="$build --features hiram-sat-flight" ;; esac ;;
    bench-extra)
        # TERM-38.1: a bench build with the tests no tool calls (fsk, synthfsk); may not fit in 948 KB
        name="$name-extra"
        case "$build" in *--features*) build="$build,bench-extra" ;; *) build="$build --features bench-extra" ;; esac ;;
    *) echo "unknown clock or variant: $v" >&2; exit 2 ;;
esac
done
[ "$elf" != ferrite ] && [ -n "$1" ] && { echo "the reader and the restorer have no clock builds" >&2; exit 2; }
cargo $build
if [ "$elf" = ferrite ]; then
    # The fast-flash audit must pass: its last line, or the whole report and a stop when it fails.
    check=$(python3 tools/slowcheck.py) || { echo "$check"; exit 1; }
    echo "$check" | tail -1
    # SAFE-8.3 (ferrite#73): the interrupt tasks' stack budgets, the same way.
    check=$(python3 tools/stackcheck.py --nested 2>&1) || { echo "$check"; exit 1; }
    echo "$check" | tail -1
    # DEC-7.2 (ferrite#583): no wait in the Radio task longer than the chip decoders' FIFO allows, unless named.
    check=$(python3 tools/stallcheck.py 2>&1) || { echo "$check"; exit 1; }
    echo "$check" | tail -1
    # APRS-56.7 (ferrite#566): registers changed at more than one priority go through modify_shared.
    check=$(python3 tools/regcheck.py 2>&1) || { echo "$check"; exit 1; }
    echo "$check" | tail -1
fi
bin=$(rustc --print sysroot)/lib/rustlib/$(rustc -vV | sed -n 's/host: //p')/bin
if [ "$elf" != ferrite ]; then
    # BACKUP-9.6: the reader's stack is what static memory leaves of the 96 KB. Too little and it faults at start-up,
    # and a radio stuck there needs its battery pulled to reach the bootloader (Oct 23). Keep 20 KB at least.
    used=$("$bin/llvm-size" -A "target/thumbv7em-none-eabihf/release/$elf" | awk '$1==".data"||$1==".bss"||$1==".uninit"{s+=$2} END{print s+0}')
    left=$((96 * 1024 - used))
    [ "$left" -ge $((20 * 1024)) ] || { echo "$elf: static RAM $used bytes leaves $left for the stack (need 20480)" >&2; exit 1; }
    echo "$elf RAM: $used static, $left stack"
fi
"$bin/llvm-objcopy" -O binary "target/thumbv7em-none-eabihf/release/$elf" "target/$name.bin"
# Each build keeps its own ELF beside its image: the builds share cargo's one output, and the build report
# (tools/buildreport.py) reads each one's flash and RAM from its own (ferrite#674).
if [ "$elf" = ferrite ]; then cp "target/thumbv7em-none-eabihf/release/$elf" "target/$name.elf"; fi
# flash.py and Console tell a Ferrite image by "Ferrite terminal" in it (btf.FERRITE_MARK; ferrite_app::term::GONE).
if [ "$elf" = ferrite ] && ! grep -q "Ferrite terminal" "target/$name.bin"; then
    echo "target/$name.bin: no \"Ferrite terminal\" mark: flash.py and Console would not take it as Ferrite" >&2; exit 1
fi
# Console reads the version from its marker (ferrite#518): there, once, and this tree's
ver=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
python3 tools/btf.py version "target/$name.bin" "v$ver" > /dev/null
python3 tools/btf.py pack "target/$name.bin" "target/$name.btf"
python3 tools/flash.py --dry-run - "target/$name.btf"
shasum -a 256 "target/$name.btf"
# The update file (decision 335, UPD-20): the image and its SPI parts in one .ffw beside the .btf, unsigned (CI
# signs releases). The parts carry the image's build ID, read back from the image itself.
if [ "$elf" = ferrite ]; then
    bid=$(python3 tools/ffw.py build-id "target/$name.bin")
    rm -rf "target/parts/$name"
    if [ -n "${xl:-}" ]; then
        # (the XL parts: its text pack's wordings; its own target directory, as `just test rt950xl`)
        CARGO_TARGET_DIR=target/rt950xl cargo run -q -p ferrite-sim --features ferrite-ui/ui-rt950xl,ferrite-sim/ui-rt950xl --bin ferrite-mkparts -- --build "$bid" "target/parts/$name" > /dev/null
        # its own boot logo (ferrite#672, UPD-37): the fatter ring with "XL" on it, only in this part
        python3 tools/xllogo.py part "$bid" "target/parts/$name/logo.bin"
    elif [ -n "${hiram:-}" ]; then
        CARGO_TARGET_DIR=target/hiram cargo run -q -p ferrite-sim --features ferrite-sim/flavour-hiram --bin ferrite-mkparts -- --build "$bid" "target/parts/$name" > /dev/null
        if [ -f tools/hiramlogo.py ]; then
            python3 tools/hiramlogo.py part "$bid" "target/parts/$name/logo.bin"
        fi
    else
        cargo run -q -p ferrite-sim --bin ferrite-mkparts -- --build "$bid" "target/parts/$name" > /dev/null
    fi
    kind=${name#ferrite}; kind=${kind#-xl}; kind=${kind#-hiram-exp}; kind=${kind#-hiram}; kind=${kind#-}
    if [ -n "${xl:-}" ]; then
        # UPD-37: a flavour is its own format 2 file, its entry naming the flavour (ui xl); the standard file stays
        # as every Console reads it
        python3 tools/ffw.py combine "target/$name.ffw" --model rt950 "target/$name.btf" "target/parts/$name" \
            "${kind:-rx}" --release "$bid" --version "$ver" --ui xl > /dev/null
    elif [ -n "${hiram:-}" ]; then
        # UPD-37: Hiram flavour format-2 update file (`ui hiram`)
        python3 tools/ffw.py combine "target/$name.ffw" --model rt950 "target/$name.btf" "target/parts/$name" \
            "${kind:-rx}" --release "$bid" --version "$ver" --ui hiram > /dev/null
    else
        python3 tools/ffw.py pack "target/$name.ffw" --btf "target/$name.btf" --parts "target/parts/$name" \
            --kind "${kind:-rx}" --build "$bid" --version "$ver"
    fi
    python3 tools/ffw.py check "target/$name.ffw" --dev-unsigned > /dev/null
fi
# The size against the last recorded build; on a clean main it records this one (tools/size-history.tsv).
if [ "$elf" = ferrite ]; then python3 tools/sizelog.py "$name"; fi

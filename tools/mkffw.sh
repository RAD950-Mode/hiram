#!/bin/sh
# The combined update file (UPD-32, format ferrite-update-2): every radio's image and SPI parts in one .ffw, each part
# stored once (a part both radios use is shared and names the release). Builds both radios from this commit, so their
# build IDs are the release's.
#
#   tools/mkffw.sh            # target/ferrite-all-tx.ffw: the RT-950 Pro's transmit build, the RM-08's receive build
#   tools/mkffw.sh receive    # target/ferrite-all.ffw: both receive builds
#   RM08=tx tools/mkffw.sh    # target/ferrite-all-tx.ffw with the RM-08's transmit build (it transmits)
#   RM08=tx-ui tools/mkffw.sh # the same with the RM-08's screen test build (never transmits, TX-48): never for a user
#   just update-file [receive]
#
# Unsigned (CI signs releases: tools/ffw.py manifest / add-sig, one signature over the manifest). Install with
# tools/flash.py (the RT-950 Pro's entry) or tools/rm08.py install (the RM-08's), each with --dev-unsigned.
# Language packs: LANGUAGES=DIR (a languages.json and the packs) adds them to every radio's entry.
set -e
cd "$(dirname "$0")/.."
case "${1:-tx}" in
    tx) rt=ferrite-tx rtkind=tx out=target/ferrite-all-tx.ffw; tools/mkbtf.sh tx ;;
    receive) rt=ferrite rtkind=rx out=target/ferrite-all.ffw; tools/mkbtf.sh ;;
    *) echo "usage: $0 [tx | receive]" >&2; exit 2 ;;
esac
case "${RM08:-rx}" in
    rx) rm=ferrite-rm08 rmkind=rx; tools/mkbinx.sh ;;
    tx) rm=ferrite-rm08-tx rmkind=tx; tools/mkbinx.sh tx ;;
    tx-ui) rm=ferrite-rm08-txui rmkind=tx; tools/mkbinx.sh tx-ui ;;
    *) echo "RM08=rx, RM08=tx or RM08=tx-ui" >&2; exit 2 ;;
esac
rt_id=$(python3 tools/ffw.py build-id "target/$rt.bin")
rm_id=$(python3 tools/ffw.py build-id "target/$rm.bin")
[ "$rt_id" = "$rm_id" ] || { echo "the two images carry builds $rt_id and $rm_id: build both from one commit" >&2; exit 1; }
ver=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
python3 tools/ffw.py combine "$out" --release "$rt_id" --version "$ver" \
    --model rt950 "target/$rt.btf" "target/parts/$rt" "$rtkind" \
    --model rm08 "target/$rm.binX" "target/parts/$rm" "$rmkind" \
    ${LANGUAGES:+--languages "$LANGUAGES"}
shasum -a 256 "$out"

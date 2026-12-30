# Ferrite's everyday commands: `just --list`. First time: `just setup`.
# The recipes call the scripts in tools/ and cargo; CI calls those scripts directly.

set dotenv-load
set positional-arguments
set shell := ["bash", "-euo", "pipefail", "-c"]

# The maintainers' bench and release recipes (personal.just.example), when present
import? 'personal.just'

py := if path_exists(justfile_directory() / ".venv/bin/python") == "true" { justfile_directory() / ".venv/bin/python" } else { "python3" }

# The radio for keys, ui and term: a port or a name from radios.toml (`just radio=bench ui`); auto: FERRITE_PORT, the default, the only cable
radio := "auto"

_default:
    @just --list

# Make the in-repo .venv, install the pinned toolchain and cargo-nextest, report the optional parts
setup:
    tools/setup.sh

# Check the installed versions against the pins (installs nothing)
doctor:
    tools/setup.sh --check

# More arguments go to nextest. Then the drivers with every feature and the tools' Python tests, which don't depend
# on the radio. Summaries; full log target/just/test-<radio>.log. Each radio builds in its own target dir.
# Host tests for one radio: `just test` or `just test rt950` (the RT-950 Pro), `just test rm08`
test *args:
    #!/usr/bin/env bash
    set -uo pipefail
    radio=rt950; if [ -n "${1:-}" ] && {{just_executable()}} _radio_features "$1" >/dev/null 2>&1; then radio=$1; shift; fi
    feat=$({{just_executable()}} _radio_features $radio); export CARGO_TARGET_DIR=$({{just_executable()}} _radio_dir $radio)
    mkdir -p target/just; log=target/just/test-$radio.log; : > $log; bad=0
    echo "radio: $radio"
    cargo nextest run $feat "$@" 2>&1 | tee -a $log | grep -E "^ *Summary|FAIL \[|^error" || bad=1
    if [ $# -eq 0 ]; then
        cargo test -p uradio-bus -p bk4829 -p si4732 -p st7789 -p w25q -p keypad -p nmea --all-features >> $log 2>&1 \
            && echo "drivers: ok" || { echo "drivers: FAILED"; grep -E "FAILED|panicked|^error" $log | tail -n 20; bad=1; }
        # the reader's and restorer's built-in fonts and logo (ferrite-ui's name-fonts, logo-builtin; BACKUP-13.2)
        cargo nextest run -p ferrite-ui --features name-fonts,logo-builtin >> $log 2>&1 \
            && echo "image features: ok" || { echo "image features: FAILED"; grep -E "FAIL \[|panicked|^error" $log | tail -n 20; bad=1; }
        {{py}} -m unittest -q tools/test_ffw.py >> $log 2>&1 && {{py}} -m unittest discover -q -s tools/tests >> $log 2>&1 \
            && echo "tools: ok" || { echo "tools: FAILED"; bad=1; }
        # The RM-08's bench test image: its pages' tests, then the image itself built, checked and packed; then the
        # reader and restorer images the same way (tools/reader_check.py, tools/restorer_check.py, under the stock app's end)
        if [ $radio = rm08 ]; then
            cargo test -q -p ferrite-explore >> $log 2>&1 && {{just_executable()}} explore >> $log 2>&1 \
                && echo "explore: ok" || { echo "explore: FAILED"; grep -E "FAILED|panicked|^error|leaves under" $log | tail -n 20; bad=1; }
            (unset CARGO_TARGET_DIR; tools/mkbinx.sh reader) >> $log 2>&1 \
                && echo "reader: ok" || { echo "reader: FAILED"; grep -E "FAILED|^error|leaves under|past 0x|^  " $log | tail -n 20; bad=1; }
            (unset CARGO_TARGET_DIR; tools/mkbinx.sh restorer) >> $log 2>&1 \
                && echo "restorer: ok" || { echo "restorer: FAILED"; grep -E "FAILED|^error|leaves under|past 0x|^  " $log | tail -n 20; bad=1; }
        fi
    fi
    [ $bad -eq 0 ] || echo "failed: $log"
    exit $bad

# The cargo features that pick a radio and its UI (ferrite_core::model, ferrite_ui::fonts; screens/UI-LAYERS.md): none
# for the RT-950 Pro, the default. A new UI is one arm here; `just test <ui>` and `just golden <ui>` then take it.
[private]
_radio_features radio:
    @case "{{radio}}" in rt950) ;; rm08) echo "--features ferrite-core/radio-rm08,ferrite-ui/radio-rm08,ferrite-app/radio-rm08,ferrite-sim/radio-rm08" ;; rt950xl) echo "--features ferrite-ui/ui-rt950xl,ferrite-sim/ui-rt950xl" ;; hiram) echo "--features ferrite-sim/flavour-hiram" ;; *) echo "unknown radio {{radio}}: rt950, rm08, rt950xl or hiram" >&2; exit 1 ;; esac

# Each radio's own target dir, so switching radios never rebuilds the other: target/ for the RT-950 Pro
[private]
_radio_dir radio:
    @case "{{radio}}" in rt950) echo target ;; *) echo target/{{radio}} ;; esac

# Clippy on the host crates, the radio's build and the reader, warnings as errors
lint:
    cargo clippy -q --all-targets -- -D warnings
    cargo fw-clippy -q -- -D warnings
    cargo fw-clippy -q --features tx -- -D warnings
    cargo fw-clippy -q --features tx-bench -- -D warnings
    cargo fw-clippy -q --features bench -- -D warnings
    cargo fw-reader-clippy -q -- -D warnings
    cargo fw-restorer-clippy -q -- -D warnings
    cargo fw-reader-clippy -q --features radio-rm08 -- -D warnings
    cargo fw-restorer-clippy -q --features radio-rm08 -- -D warnings
    @echo "lint: ok"

# The RM-08's: `just image receive rm08`, `just image bringup rm08`, `just image tx-bench rm08` (dry only) or `just image reader rm08` -> target/ferrite-rm08*.binX (tools/mkbinx.sh)
# Ferrite XL's (the RT-950 Pro in 16 px text): `just image tx rt950xl` -> target/ferrite-xl-tx.btf and .ffw
# Build an image: receive, tx, tx-bench, reader (more: tools/mkbtf.sh's usage) -> target/*.btf and .ffw
image kind="tx" *extra:
    mkdir -p target/just
    if [ "{{extra}}" = rm08 ]; then tools/mkbinx.sh {{kind}} 2>&1 | tee target/just/image.log | tail -n 4; \
    else tools/mkbtf.sh {{ if kind == "receive" { "" } else { kind } }} {{ if extra == "rt950xl" { "xl" } else { extra } }} 2>&1 | tee target/just/image.log | tail -n 4; fi

# settings.json (LINK-85): both radios' settings records described for Ferrite Pocket -> target/settings.json
settings-json:
    @tools/mksettings.sh

# The combined update file for both radios (UPD-32): `just update-file` -> target/ferrite-all-tx.ffw; `receive` -> ferrite-all.ffw
update-file kind="tx":
    mkdir -p target/just
    tools/mkffw.sh {{kind}} 2>&1 | tee target/just/update-file.log | tail -n 6

# rm08-explore, the RM-08's first test image (read only; explore/README.md): checked, packed -> target/rm08-explore.binX and .bin
explore:
    #!/usr/bin/env bash
    set -euo pipefail
    t=${CARGO_TARGET_DIR:-target}; elf=$t/thumbv7em-none-eabihf/release/ferrite-explore
    cargo fw-explore -q
    bin=$(rustc --print sysroot)/lib/rustlib/$(rustc -vV | sed -n 's/host: //p')/bin
    used=$("$bin/llvm-size" -A "$elf" | awk '$1==".data"||$1==".bss"||$1==".uninit"{s+=$2} END{print s+0}')
    [ $((96 * 1024 - used)) -ge $((20 * 1024)) ] || { echo "rm08-explore: static RAM $used leaves under 20 KB of stack" >&2; exit 1; }
    "$bin/llvm-objcopy" -O binary "$elf" "$t/rm08-explore.bin"
    {{py}} tools/explore_check.py "$elf" "$t/rm08-explore.bin"
    {{py}} tools/binx.py pack "$t/rm08-explore.bin" "$t/rm08-explore.binX"
    sha256sum "$t/rm08-explore.binX" "$t/rm08-explore.bin"

# rm08-explore's pages drawn on the PC with its own code -> target/explore/*.png (and its tests)
explore-pages:
    CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-target}/rm08 cargo test -q -p ferrite-explore

# Build a radio's image and flash it with its backup (radios.toml; no name: FERRITE_PORT, the default, the only cable)
flash name=radio:
    {{py}} tools/radios.py flash {{name}}

# Your radios (radios.toml), their links, which answer now (--scan: Bluetooth too)
radios *args:
    {{py}} tools/radios.py list "$@"

# Connect to a radio (PORT, else as the tools pick one), read its callsign and version, add it to radios.toml
radio-add name *port:
    {{py}} tools/radios.py add "$@"

# Press keys on the radio over the link: just keys MENU 0 7
keys +seq:
    {{py}} tools/ferrite_link.py {{radio}} keys "$@"

# What the radio's screen shows, as text
ui:
    {{py}} tools/ferrite_link.py {{radio}} ui

# Terminal command lines over the link: just term slot "get squelch"
term +lines:
    {{py}} tools/ferrite_link.py {{radio}} term "$@"

# The UI tests; no arguments: on simulators, in parallel (tools/uitest.py --help for the radio). A radio first
# (`just uitest rm08`, `just uitest rt950xl` for Ferrite XL, more arguments after it) runs them on that radio's
# simulator; the RT-950's by default.
uitest *args:
    #!/usr/bin/env bash
    set -uo pipefail
    radio=()
    case "${1:-}" in rt950|rm08|rt950xl) radio=(--radio "$1"); shift ;; esac
    [ $# -gt 0 ] || set -- --sim auto -j "$( (nproc || sysctl -n hw.ncpu) 2>/dev/null)"
    set -- "${radio[@]}" "$@"
    {{py}} tools/uitest.py "$@" 2>&1 | grep -E "^ui tests:|^results:|FAIL|ERROR|^[^ ].*(error|Error)"

# The build report for a release: target/build-report-KIND.html (with the newest UI results, when there are some)
report kind="tx":
    #!/usr/bin/env bash
    set -uo pipefail
    ui=$(ls -t ../bench-results/*/ui/results.json 2>/dev/null | head -1)
    [ -n "$ui" ] || echo "no UI results (just uitest): the report goes without them"
    {{py}} tools/buildreport.py {{kind}} ${ui:+--ui "$ui"} 2>&1 | tail -n 5

# Regenerate the test plan from the manual's rules (needs ../docs)
testplan *args:
    @if [ ! -d ../docs/manual ]; then echo "skipped: ../docs not found"; else {{py}} tools/testplan.py "$@"; fi

# The manual as HTML (needs ../docs)
manual:
    @if [ ! -d ../docs/manual ]; then echo "skipped: ../docs not found"; else cd .. && {{py}} docs/tools/mkmanual.py; fi

# The decoders' measurements on recordings (ignored tests): the test data is TESTDATA, ../testdata-private or ../testdata
# (tools/testdata.sh); a recording that is missing is skipped
decoder-reports:
    @td=$(tools/testdata.sh); if [ ! -d "$td" ]; then echo "skipped: $td not found (FerriteFW/testdata beside ferrite)"; else cargo nextest run --run-ignored only -E 'binary(report)' --no-capture; fi

# A new release's flash image for the upgrade tests (before the tag: `just upgrade-image v0.9.19 --ref HEAD`)
upgrade-image version *args:
    {{py}} tools/upgrade_image.py {{version}} {{args}}

# The simulator as wasm for sim-web/
simweb:
    cargo simweb 2>&1 | tail -n 2

# Screens in target/sim/ for the RT-950, target/sim-rm08/ for the RM-08. More arguments go to the simulator.
# The simulator for a radio: `just sim rm08` renders its screens, `just sim rm08 --window` opens the window
sim radio="rt950" *args:
    CARGO_TARGET_DIR=$({{just_executable()}} _radio_dir {{radio}}) cargo run -q -p ferrite-sim $({{just_executable()}} _radio_features {{radio}}) -- {{args}}

# Goldens in sim/golden/, the RM-08's in sim/golden/rm08/; FERRITE_BLESS=1 writes them.
# A radio's golden test: `just golden` or `just golden rm08`
golden radio="rt950":
    CARGO_TARGET_DIR=$({{just_executable()}} _radio_dir {{radio}}) cargo test -q -p ferrite-sim $({{just_executable()}} _radio_features {{radio}}) --test golden

# `just screens` compares origin/main with the working tree; `just screens v0.9.17 HEAD` two refs; --all --radios: every screen, by radio
# The golden screens that changed, before and after: target/screens/index.html and contact sheets
screens *args:
    @{{py}} tools/screens.py {{args}}

# Size change of the last built image against a saved base: `just size-diff save` first, change, rebuild, `just size-diff`
size-diff what="diff":
    @if [ "{{what}}" = save ]; then {{py}} tools/sizemap.py --json target/size-base.json > /dev/null && echo "saved target/size-base.json"; \
    else {{py}} tools/sizemap.py --json target/size-new.json --diff target/size-base.json; fi

# Run a recipe on FERRITE_REMOTE (.env): copies the checkout (and ../docs, ../testdata-private, ../testdata) there first
remote +args:
    tools/remote.sh "$@"

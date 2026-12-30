#!/bin/sh
# settings.json (LINK-85, decision 641): every radio's settings record (LINK-3's what 1) described for apps that
# can't run Ferrite's code (Ferrite Pocket), found by ferrite's own menu, terminal and link code
# (crates/ferrite-settings-json). Each radio's build writes its part; the parts go in one file.
#
#   tools/mksettings.sh       # target/settings.json
#   just settings-json
#
# The release job attaches it to the release as settings.json, a fixed name (Pocket fetches
# releases/download/<tag>/settings.json).
set -e
cd "$(dirname "$0")/.."
t=${CARGO_TARGET_DIR:-target}
mkdir -p target/settings
CARGO_TARGET_DIR=$t cargo run -q -p ferrite-settings-json -- part target/settings/rt950pro.part
# the RM-08's build in its own target dir (as `just sim rm08`), so neither rebuilds the other
CARGO_TARGET_DIR=$t/rm08 cargo run -q -p ferrite-settings-json --features radio-rm08 -- part target/settings/rm08.part
CARGO_TARGET_DIR=$t cargo run -q -p ferrite-settings-json -- merge target/settings.json target/settings/rt950pro.part target/settings/rm08.part

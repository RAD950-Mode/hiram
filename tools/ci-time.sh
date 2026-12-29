#!/bin/sh
# Runs a command and adds its name and seconds to target/ci/step-times.txt (ferrite#895), whatever its result:
#   tools/ci-time.sh NAME COMMAND [ARGS...]
name=$1
shift
mkdir -p target/ci
start=$(date +%s)
"$@"
rc=$?
echo "$name $(($(date +%s) - start)) s$([ $rc = 0 ] || echo " (failed, $rc)")" | tee -a target/ci/step-times.txt >&2
exit $rc

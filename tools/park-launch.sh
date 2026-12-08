#!/usr/bin/env bash
# Single-command offline park launcher for Hiram 5-element BLE phased array + HackRF One.
#
# Usage:
#   ./tools/park-launch.sh                    # Auto-discover BLE radios, connect @ 115200, launch hiram-phased on 20m (14.030 MHz)
#   ./tools/park-launch.sh --freq 7030000     # Start on 40m CW (7.030 MHz)
#   ./tools/park-launch.sh --freq 10000000    # Start on WWV (10.000 MHz)
#   ./tools/park-launch.sh --scan-only        # Just scan & print RSSIs of nearby RT-950 Pros (while placing circle)
#   ./tools/park-launch.sh --rate 500         # Override IQ sample rate (default 250 sps for zero-drop BLE)
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PY="${HIRAM_BLE_PYTHON:-$HOME/.local/share/hiram-ble-venv/bin/python}"
BIN="$ROOT/target/release/hiram-phased"
BRIDGE="$ROOT/tools/hiram_ble_bridge.py"

FREQ="14030000"
RATE="250"
SCAN_SECS="7"
MIN_RSSI="-96"
SCAN_ONLY="0"
ADAPTER_ARGS=()

while [[ $# -gt 0 ]]; do
  case "$1" in
    --freq) FREQ="$2"; shift 2 ;;
    --rate) RATE="$2"; shift 2 ;;
    --scan-secs) SCAN_SECS="$2"; shift 2 ;;
    --min-rssi) MIN_RSSI="$2"; shift 2 ;;
    --adapter) ADAPTER_ARGS=(--adapter "$2"); shift 2 ;;
    --scan-only) SCAN_ONLY="1"; shift ;;
    -h|--help)
      sed -n '2,10p' "$0"
      exit 0
      ;;
    *) echo "Unknown arg: $1"; exit 1 ;;
  esac
done

if [[ ! -x "$PY" ]]; then
  echo "ERROR: Offline bleak venv not found at $PY"
  echo "Create it with: uv venv ~/.local/share/hiram-ble-venv && uv pip install --python ~/.local/share/hiram-ble-venv/bin/python bleak"
  exit 1
fi

if [[ "$SCAN_ONLY" == "1" ]]; then
  "$PY" -c "
import asyncio
from bleak import BleakScanner
async def main():
    print('Scanning for RT-950 Pro BLE radios (${SCAN_SECS}s)...')
    devs = await BleakScanner.discover(timeout=float(${SCAN_SECS}), return_adv=True)
    found = []
    for addr, (d, adv) in devs.items():
        r = adv.rssi if adv.rssi is not None else -999
        name = (d.name or adv.local_name or '')
        uuids = [u.lower() for u in (adv.service_uuids or [])]
        if 'walkie' in name.lower() or any('ffe0' in u for u in uuids):
            found.append((r, addr, name))
    found.sort(key=lambda x: -x[0])
    for i, (r, addr, name) in enumerate(found, 1):
        qual = 'GREAT' if r >= -75 else ('OK' if r >= -86 else 'WEAK')
        print(f'  #{i}  RSSI={r:4d} dBm [{qual:5s}]  {addr}  ({name or \"FFE0\"})')
    print(f'Total RT-950 Pros seen: {len(found)}')
asyncio.run(main())
"
  exit 0
fi

if [[ ! -x "$BIN" ]]; then
  echo "ERROR: Release binary not found at $BIN"
  echo "Build with: (cd $ROOT/tools/hiram-phased && CARGO_TARGET_DIR=$ROOT/target cargo +stable build --release)"
  exit 1
fi

echo "=== Hiram Park Field Check ==="
if command -v hackrf_info >/dev/null 2>&1; then
  if hackrf_info 2>/dev/null | grep -q "Found HackRF"; then
    echo "HackRF One: DETECTED (ready for Settings -> REF BEACON)"
  else
    echo "HackRF One: not plugged in yet (you can plug it in anytime and enable in Settings -> REF BEACON)"
  fi
fi

READY_FILE="/tmp/hiram-park-ports.$$.txt"
rm -f "$READY_FILE"
BRIDGE_PID=""

cleanup() {
  rm -f "$READY_FILE"
  if [[ -n "$BRIDGE_PID" ]] && kill -0 "$BRIDGE_PID" 2>/dev/null; then
    echo ""
    echo "Stopping BLE bridge cleanly (disconnecting all radios)..."
    kill -TERM "$BRIDGE_PID" 2>/dev/null || true
    wait "$BRIDGE_PID" 2>/dev/null || true
  fi
}
trap cleanup EXIT INT TERM

"$PY" -u "$BRIDGE" \
  --bind 127.0.0.1 \
  --base-port 9500 \
  --scan-secs "$SCAN_SECS" \
  --min-rssi "$MIN_RSSI" \
  --ready-file "$READY_FILE" \
  "${ADAPTER_ARGS[@]}" &
BRIDGE_PID=$!

# Wait until bridge writes the live ports file (or exits)
while [[ ! -f "$READY_FILE" ]]; do
  if ! kill -0 "$BRIDGE_PID" 2>/dev/null; then
    echo "BLE bridge exited before connecting any radios."
    exit 1
  fi
  sleep 0.3
done

PORTS=()
while IFS= read -r line; do
  [[ -n "$line" ]] && PORTS+=("$line")
done < "$READY_FILE"

if [[ ${#PORTS[@]} -eq 0 ]]; then
  echo "No radios connected — exiting."
  exit 1
fi

echo "Launching hiram-phased (${#PORTS[@]} node(s), ${FREQ} Hz, ${RATE} sps)..."
"$BIN" --freq "$FREQ" --rate "$RATE" --ports "${PORTS[@]}"

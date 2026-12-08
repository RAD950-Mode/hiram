#!/usr/bin/env python3
"""Auto-discovering BT513 BLE -> TCP bridge for Hiram RT-950 Pro phased-array nodes.

Works offline on macOS (CoreBluetooth) and Linux (BlueZ):
- Discovers all nearby RT-950 Pro nodes ('walkie-talkie' / GATT service 0xFFE0)
- Connects sequentially strongest-RSSI-first with retries
- Upgrades each BT513 to 115,200 baud (LINK-15.1 FF31 unlock)
- Verifies HELLO, reads radio UID (INFO) and 3D PNT fix (0x67 [4])
- Exposes each radio on TCP 127.0.0.1:9500, 9501, ... for tools/hiram-phased
- Cleanly disconnects every BLE link on Ctrl-C / SIGTERM so radios resume advertising
"""
import argparse
import asyncio
import os
import signal
import struct
import sys
import time
from bleak import BleakClient, BleakScanner

TOOLS_DIR = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, TOOLS_DIR)
import ferrite_link as fl  # noqa: E402

BLE_DATA = fl.BLE_DATA
BLE_FF31 = fl.BLE_FF31


class BleNodeBridge:
    def __init__(self, idx: int, tcp_port: int, dev, rssi: int):
        self.idx = idx
        self.tcp_port = tcp_port
        self.dev = dev
        self.addr = dev.address
        self.rssi = rssi
        self.label = f"R{idx}"
        self.uid = "?"
        self.client = None
        self.fast = False
        self.tcp_writer = None
        self.rx_buf = bytearray()
        self.rx_ev = asyncio.Event()
        self.seq = 1
        self.write_lock = asyncio.Lock()
        self.ready = False
        self.tx_acc = bytearray()
        self.last_tune_wire: bytes | None = None

    def _inspect_client_tx(self, data: bytes):
        """Cache last 0x67 [2]/[1] tune/stream frame so BLE reconnects auto-resume IQ streaming."""
        self.tx_acc.extend(data)
        while b"\x00" in self.tx_acc:
            idx = self.tx_acc.index(0)
            raw = bytes(self.tx_acc[:idx])
            del self.tx_acc[: idx + 1]
            if not raw:
                continue
            try:
                dec = fl.cobs_decode(raw)
            except Exception:
                continue
            if len(dec) < 5:
                continue
            fbody, fcrc = dec[:-2], struct.unpack("<H", dec[-2:])[0]
            if fl.crc16(fbody) != fcrc:
                continue
            if fbody[0] == 0x67 and len(fbody) >= 3:
                if fbody[2] in (1, 2):
                    self.last_tune_wire = b"\x00" + raw + b"\x00"
                elif fbody[2] == 0:
                    self.last_tune_wire = None

    def _on_notify(self, _char, data: bytearray):
        if self.tcp_writer is not None and not self.tcp_writer.is_closing():
            try:
                self.tcp_writer.write(data)
            except Exception:
                pass
        else:
            self.rx_buf.extend(data)
            self.rx_ev.set()

    def _on_disconnect(self, _client):
        if self.ready:
            print(f"[{self.label} :{self.tcp_port} {self.uid}] BLE disconnected!", flush=True)
        self.ready = False
        self.fast = False

    async def write_ble(self, data: bytes):
        pace = 0.005 if self.fast else 0.025
        async with self.write_lock:
            if not self.client or not self.client.is_connected:
                return
            for i in range(0, len(data), 20):
                await self.client.write_gatt_char(BLE_DATA, data[i : i + 20], response=False)
                if pace > 0:
                    await asyncio.sleep(pace)

    async def ask_frame(self, ty: int, payload: bytes = b"", timeout: float = 4.0):
        seq = self.seq
        self.seq = (self.seq + 1) & 0xFF
        body = bytes([ty, seq]) + payload
        crc = fl.crc16(body)
        wire = b"\x00" + fl.cobs_encode(body + struct.pack("<H", crc)) + b"\x00"
        self.rx_buf.clear()
        self.rx_ev.clear()
        await self.write_ble(wire)
        deadline = time.monotonic() + timeout
        raw = bytearray()
        while time.monotonic() < deadline:
            rem = max(0.05, deadline - time.monotonic())
            try:
                await asyncio.wait_for(self.rx_ev.wait(), timeout=min(0.25, rem))
            except asyncio.TimeoutError:
                pass
            self.rx_ev.clear()
            if self.rx_buf:
                raw.extend(self.rx_buf)
                self.rx_buf.clear()
            while b"\x00" in raw:
                idx = raw.index(0)
                chunk = bytes(raw[:idx])
                del raw[: idx + 1]
                if not chunk:
                    continue
                try:
                    dec = fl.cobs_decode(chunk)
                except Exception:
                    continue
                if len(dec) < 5:
                    continue
                fbody, fcrc = dec[:-2], struct.unpack("<H", dec[-2:])[0]
                if fl.crc16(fbody) != fcrc:
                    continue
                if fbody[0] == (ty | 0x80) and fbody[1] == seq:
                    return fbody[2], fbody[3:]
        raise TimeoutError(f"timeout waiting for 0x{ty:02X}")

    async def connect_once(self) -> bool:
        self.ready = False
        self.fast = False
        try:
            client = BleakClient(self.dev, disconnected_callback=self._on_disconnect, timeout=15.0)
            await client.connect()
            await client.start_notify(BLE_DATA, self._on_notify)
            self.client = client
            await asyncio.sleep(0.25)
        except Exception as e:
            print(f"[{self.label} :{self.tcp_port}] connect failed: {e}", flush=True)
            return False

        hello_pl = bytes([1, 0, 0, 0, 0, 0, 0, 0, 0]) + b"hiram_ble"
        try:
            s, _ = await self.ask_frame(fl.HELLO, hello_pl, timeout=5.0)
            if s != 0:
                print(f"[{self.label}] HELLO@9600 status={s}", flush=True)
                await client.disconnect()
                return False
        except Exception as e:
            print(f"[{self.label}] HELLO@9600 err: {e}", flush=True)
            try:
                await client.disconnect()
            except Exception:
                pass
            return False

        # Upgrade BT513 UART to 115,200 baud (LINK-15.1)
        try:
            s, _ = await self.ask_frame(fl.BAUD, struct.pack("<I", 115_200), timeout=4.0)
            if s == 0:
                await asyncio.sleep(0.18)
                self.rx_buf.clear()
                self.rx_ev.clear()
                await self.client.write_gatt_char(
                    BLE_FF31, bytes([0x3F, 0x3F, 0x3F, 0x3F, 0x02]) + os.urandom(15), response=True
                )
                t0 = time.monotonic()
                got = bytearray()
                while time.monotonic() - t0 < 1.5 and not (got.startswith(b"!!!!") and len(got) >= 20):
                    try:
                        await asyncio.wait_for(self.rx_ev.wait(), timeout=0.2)
                    except asyncio.TimeoutError:
                        pass
                    self.rx_ev.clear()
                    if self.rx_buf:
                        got.extend(self.rx_buf)
                        self.rx_buf.clear()
                if got.startswith(b"!!!!"):
                    self.fast = True
                    for _ in range(3):
                        try:
                            s2, _ = await self.ask_frame(fl.HELLO, hello_pl, timeout=3.0)
                            if s2 == 0:
                                break
                        except TimeoutError:
                            await asyncio.sleep(0.25)
        except Exception as e:
            print(f"[{self.label}] 115200 upgrade err: {e}", flush=True)

        # Read radio UID via INFO
        try:
            si, ri = await self.ask_frame(fl.INFO, b"", timeout=4.0)
            if si == 0:
                ver, r = fl.text(ri)
                # Skip chans(2), zones(2), presets(1), slen(2), region(1) = 8 B, then callsign text, then build, then uid
                _, r2 = fl.text(r[8:])
                # UID is last 12 bytes if present
                if len(r2) >= 12:
                    self.uid = fl.uid_text(r2[-12:]) if hasattr(fl, "uid_text") else r2[-12:].hex()[:12]
        except Exception:
            pass

        # Read 3D PNT fix via PHASED_IQ [4]
        pnt_str = "no-fix"
        try:
            sp, rp = await self.ask_frame(0x67, bytes([4]), timeout=4.0)
            if sp == 0 and len(rp) == 18:
                kind, sats, hdop, lat, lon, alt_dm, age = struct.unpack("<BBHiiiH", rp)
                alt_s = f"{alt_dm/10:.1f}m" if alt_dm != -2147483648 else "?"
                if kind >= 2:
                    pnt_str = f"{kind}D {sats}sat hdop={hdop/10:.1f} ({lat/1e7:.5f},{lon/1e7:.5f}) alt={alt_s}"
                else:
                    pnt_str = f"kind={kind} sats={sats}"
        except Exception as e:
            pnt_str = f"err:{e}"

        self.ready = True
        rate_str = "115200" if self.fast else "9600"
        if self.tcp_writer is not None and not self.tcp_writer.is_closing() and self.last_tune_wire:
            await asyncio.sleep(0.1)
            await self.write_ble(self.last_tune_wire)
            print(f"  [RESUMED] {self.label} :{self.tcp_port}  @{rate_str}  (replayed 0x67 tune/stream)", flush=True)
        else:
            print(
                f"  [OK] {self.label} :{self.tcp_port}  RSSI={self.rssi:4d} dBm  @{rate_str}  "
                f"addr={self.addr}  PNT={pnt_str}",
                flush=True,
            )
        return True

    async def disconnect_clean(self):
        self.ready = False
        if self.client and self.client.is_connected:
            try:
                await self.client.disconnect()
            except Exception:
                pass

    async def handle_tcp(self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter):
        peer = writer.get_extra_info("peername")
        print(f"[{self.label} :{self.tcp_port}] client connected ({peer})", flush=True)
        if self.tcp_writer is not None and not self.tcp_writer.is_closing():
            self.tcp_writer.close()
        self.rx_buf.clear()
        self.tx_acc.clear()
        self.last_tune_wire = None
        self.tcp_writer = writer
        try:
            while True:
                data = await reader.read(256)
                if not data:
                    break
                self._inspect_client_tx(data)
                if self.ready:
                    await self.write_ble(data)
        except Exception:
            pass
        finally:
            if self.tcp_writer is writer:
                self.tcp_writer = None
                self.last_tune_wire = None
            try:
                writer.close()
                await writer.wait_closed()
            except Exception:
                pass
            print(f"[{self.label} :{self.tcp_port}] client closed ({peer})", flush=True)


async def discover_rt950(timeout: float, adapter: str | None, min_rssi: int):
    kwargs = {"timeout": timeout, "return_adv": True}
    if adapter:
        kwargs["adapter"] = adapter
    devs = await BleakScanner.discover(**kwargs)
    found = []
    for addr, (dev, adv) in devs.items():
        rssi = adv.rssi if adv.rssi is not None else -999
        if rssi < min_rssi or rssi == 127:
            continue
        name = (dev.name or adv.local_name or "").lower()
        uuids = [u.lower() for u in (adv.service_uuids or [])]
        if "walkie" in name or any("ffe0" in u for u in uuids):
            found.append((rssi, dev))
    found.sort(key=lambda x: -x[0])
    return found


async def run(args):
    stop_event = asyncio.Event()
    loop = asyncio.get_running_loop()
    for sig in (signal.SIGTERM, signal.SIGINT):
        try:
            loop.add_signal_handler(sig, stop_event.set)
        except NotImplementedError:
            pass

    print(f"Scanning for Hiram RT-950 Pro BLE nodes ({args.scan_secs:.0f}s)...", flush=True)
    found = await discover_rt950(args.scan_secs, args.adapter, args.min_rssi)
    if args.max_radios and len(found) > args.max_radios:
        found = found[: args.max_radios]

    if not found:
        print("No RT-950 Pro BLE nodes found. Check power, BLE (MENU 0 9 2 1), and Low Power Mode Off.", flush=True)
        if args.ready_file:
            with open(args.ready_file, "w") as f:
                f.write("")
        return 1

    print(f"Discovered {len(found)} radio(s):", flush=True)
    for i, (rssi, dev) in enumerate(found, 1):
        print(f"  #{i}  RSSI={rssi:4d} dBm  {dev.address}  ({dev.name or 'walkie-talkie'})", flush=True)

    await asyncio.sleep(0.5)

    bridges: list[BleNodeBridge] = []
    servers = []
    for i, (rssi, dev) in enumerate(found):
        port = args.base_port + i
        b = BleNodeBridge(i + 1, port, dev, rssi)
        bridges.append(b)
        servers.append(await asyncio.start_server(b.handle_tcp, args.bind, port))

    print("Connecting sequentially & unlocking 115,200 baud...", flush=True)
    for b in bridges:
        if stop_event.is_set():
            break
        for attempt in range(1, args.retries + 1):
            if await b.connect_once():
                break
            if attempt < args.retries:
                await asyncio.sleep(1.2)
        await asyncio.sleep(0.3)

    live_ports = [f"tcp:{args.bind}:{b.tcp_port}" for b in bridges if b.ready]
    print(f"\n=== BRIDGE READY: {len(live_ports)}/{len(bridges)} radios online ===", flush=True)
    if live_ports:
        print("Launch hiram-phased with:", flush=True)
        print(f"  ./target/release/hiram-phased --rate 250 --ports {' '.join(live_ports)}\n", flush=True)

    if args.ready_file:
        with open(args.ready_file, "w") as f:
            f.write("\n".join(live_ports) + ("\n" if live_ports else ""))

    if not live_ports:
        for s in servers:
            s.close()
        return 1

    # Gentle background reconnect for any dropped node
    while not stop_event.is_set():
        try:
            await asyncio.wait_for(stop_event.wait(), timeout=8.0)
            break
        except asyncio.TimeoutError:
            pass
        for b in bridges:
            if stop_event.is_set():
                break
            if not b.ready:
                print(f"[{b.label} :{b.tcp_port}] attempting reconnect...", flush=True)
                await b.connect_once()
                await asyncio.sleep(1.0)

    print("\nDisconnecting BLE links cleanly...", flush=True)
    for b in bridges:
        await b.disconnect_clean()
    for s in servers:
        s.close()
    print("Bridge stopped.", flush=True)
    return 0


def main():
    ap = argparse.ArgumentParser(description="Auto-discovering BT513 BLE -> TCP bridge for Hiram phased-array nodes")
    ap.add_argument("--bind", default="127.0.0.1", help="TCP bind address (default 127.0.0.1)")
    ap.add_argument("--base-port", type=int, default=9500, help="Starting TCP port (default 9500)")
    ap.add_argument("--scan-secs", type=float, default=7.0, help="BLE discovery scan duration in seconds")
    ap.add_argument("--max-radios", type=int, default=8, help="Max radios to connect (default 8)")
    ap.add_argument("--min-rssi", type=int, default=-96, help="Ignore radios weaker than this RSSI (default -96 dBm)")
    ap.add_argument("--retries", type=int, default=3, help="Connection retries per radio (default 3)")
    ap.add_argument("--adapter", default=None, help="Linux BlueZ adapter (e.g. hci1); ignored on macOS")
    ap.add_argument("--ready-file", default=None, help="Write connected tcp:host:port list here once ready")
    args = ap.parse_args()
    sys.exit(asyncio.run(run(args)))


if __name__ == "__main__":
    main()

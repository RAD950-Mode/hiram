/*
 * Hiram Phased RX — XIAO ESP32-S3 BLE-to-Wi-Fi TCP Bridge
 * Target: Seeed Studio XIAO ESP32-S3 (8 MB Flash, 8 MB OPI PSRAM, external U.FL antenna)
 *
 * Bridges one nearby Radtel RT-950 Pro (stock BLE 0xFFE0/0xFFE1 + 0xFF30/0xFF31 speed unlock)
 * to a raw Ferrite/Hiram Link TCP socket on port 9500 over Wi-Fi, with mDNS discovery
 * (`hiram-node-<mac4>.local` / `_hiram-node._tcp.local`), NVS-persisted radio pinning,
 * a captive Wi-Fi setup portal, a live dark-themed web status/config UI on port 80, and a
 * USB CDC serial CLI (`wifi`, `pin`, `unpin`, `rescan`, `status`, `reboot`).
 *
 * Compile with Arduino CLI (esp32:esp32@3.3.13):
 *   arduino-cli compile --fqbn esp32:esp32:XIAO_ESP32S3:PSRAM=opi,PartitionScheme=default_8MB \
 *     --output-dir target/hiram_xiao_bridge tools/hiram_xiao_bridge
 *
 * Note: Do NOT pass CDCOnBoot=cdc on esp32@3.3.13 — the board's default already enables USB CDC.
 */

#include <Arduino.h>
#include <WiFi.h>
#include <WebServer.h>
#include <DNSServer.h>
#include <ESPmDNS.h>
#include <Preferences.h>
#include <BLEDevice.h>
#include <BLEUtils.h>
#include <BLEScan.h>
#include <BLEClient.h>
#include <esp_mac.h>
#include <esp_random.h>

#if __has_include("secrets.h")
#include "secrets.h"
#endif

// -----------------------------------------------------------------------------
// Constants & Protocol Definitions
// -----------------------------------------------------------------------------
static constexpr uint16_t TCP_BRIDGE_PORT = 9500;
static constexpr uint16_t HTTP_UI_PORT    = 80;
static constexpr uint8_t  LED_PIN         = LED_BUILTIN; // GPIO 21 (active LOW on XIAO ESP32-S3)

static const BLEUUID SVC_UART_UUID("0000ffe0-0000-1000-8000-00805f9b34fb");
static const BLEUUID CHR_UART_UUID("0000ffe1-0000-1000-8000-00805f9b34fb");
static const BLEUUID SVC_CTRL_UUID("0000ff30-0000-1000-8000-00805f9b34fb");
static const BLEUUID CHR_CTRL_UUID("0000ff31-0000-1000-8000-00805f9b34fb");

static constexpr uint8_t FRAME_HELLO     = 0x01;
static constexpr uint8_t FRAME_INFO      = 0x02;
static constexpr uint8_t FRAME_BAUD      = 0x20;
static constexpr uint8_t FRAME_PHASED_IQ = 0x67;

static constexpr uint32_t BT_BAUD_SLOW = 9600;
static constexpr uint32_t BT_BAUD_FAST = 115200;

static constexpr size_t BLE_RING_SIZE   = 16384;
static constexpr size_t MAX_SCAN_RADIOS = 12;

// -----------------------------------------------------------------------------
// Global State
// -----------------------------------------------------------------------------
static Preferences g_prefs;
static WebServer   g_http(HTTP_UI_PORT);
static DNSServer   g_dns;
static WiFiServer  g_tcpServer(TCP_BRIDGE_PORT);
static WiFiClient  g_tcpClient;

static String g_mac4;          // e.g. "a7d0"
static String g_hostname;      // e.g. "hiram-node-a7d0"
static String g_apSsid;        // e.g. "HIRAM-NODE-A7D0"
static String g_wifiSsid;
static String g_wifiPass;
static bool   g_apMode      = false;
static bool   g_mdnsStarted = false;
static uint32_t g_lastWifiCheckMs = 0;

// BLE state
static BLEClient*               g_bleClient = nullptr;
static BLERemoteCharacteristic* g_uartChar  = nullptr;
static BLERemoteCharacteristic* g_ctrlChar  = nullptr;

static String   g_pinnedMac;         // lowercase "aa:bb:cc:dd:ee:ff" or empty for auto strongest
static String   g_bleConnectedMac;
static String   g_bleConnectedName;
static String   g_radioUidHex;       // 12-byte UID from INFO (0x02) or empty
static int      g_bleRssi            = -127;
static bool     g_bleConnected       = false;
static bool     g_bleReady           = false;
static bool     g_bleFast            = false;
static bool     g_bleHandshaking     = false;
static bool     g_rescanRequested    = false;
static bool     g_reconnectRequested = false;
static String   g_bleStatusText      = "Booting";
static uint32_t g_nextBleActionMs    = 500;
static uint8_t  g_linkSeq            = 1;

// Traffic counters
static uint64_t g_bytesBleToTcp = 0;
static uint64_t g_bytesTcpToBle = 0;
static uint32_t g_bleDrops      = 0;
static uint32_t g_lastTrafficMs = 0;

// Lock-free-style spinlock-protected ring buffer: BLE Notify -> TCP TX
static uint8_t      g_bleRing[BLE_RING_SIZE];
static volatile size_t g_ringHead = 0;
static volatile size_t g_ringTail = 0;
static portMUX_TYPE g_ringMux = portMUX_INITIALIZER_UNLOCKED;

// Handshake RX buffer (only written during g_bleHandshaking)
static uint8_t      g_hsBuf[1024];
static volatile size_t g_hsLen = 0;
static volatile bool g_bt513AckSeen = false;

// Last 0x67 subcmd=2 tune frame sent by TCP client (replayed on BLE reconnect)
static uint8_t g_lastTuneWire[64];
static size_t  g_lastTuneLen = 0;
static uint8_t g_tcpFrameAcc[256];
static size_t  g_tcpFrameLen = 0;

// Recently scanned RT-950 Pro radios
struct ScannedRadio {
  String   mac;
  String   name;
  int      rssi;
  uint32_t seenMs;
};
static ScannedRadio g_scanned[MAX_SCAN_RADIOS];
static size_t       g_scannedCount = 0;

// Serial CLI line buffer
static String g_cliLine;

// -----------------------------------------------------------------------------
// Ring Buffer Helpers
// -----------------------------------------------------------------------------
static inline void ringClear() {
  portENTER_CRITICAL(&g_ringMux);
  g_ringHead = 0;
  g_ringTail = 0;
  portEXIT_CRITICAL(&g_ringMux);
}

static inline void ringPush(const uint8_t* data, size_t len) {
  portENTER_CRITICAL(&g_ringMux);
  for (size_t i = 0; i < len; i++) {
    size_t next = (g_ringHead + 1) % BLE_RING_SIZE;
    if (next == g_ringTail) {
      g_bleDrops++;
      // Drop oldest byte so live stream never wedges
      g_ringTail = (g_ringTail + 1) % BLE_RING_SIZE;
    }
    g_bleRing[g_ringHead] = data[i];
    g_ringHead = next;
  }
  portEXIT_CRITICAL(&g_ringMux);
}

static inline size_t ringPop(uint8_t* out, size_t maxLen) {
  size_t count = 0;
  portENTER_CRITICAL(&g_ringMux);
  while (count < maxLen && g_ringTail != g_ringHead) {
    out[count++] = g_bleRing[g_ringTail];
    g_ringTail = (g_ringTail + 1) % BLE_RING_SIZE;
  }
  portEXIT_CRITICAL(&g_ringMux);
  return count;
}

// -----------------------------------------------------------------------------
// Ferrite Link Framing (CRC-16/CCITT-FALSE + COBS)
// -----------------------------------------------------------------------------
static uint16_t crc16_ccitt(const uint8_t* data, size_t len) {
  uint16_t crc = 0xFFFF;
  for (size_t i = 0; i < len; i++) {
    crc ^= (uint16_t)data[i] << 8;
    for (int b = 0; b < 8; b++) {
      crc = (crc & 0x8000) ? ((crc << 1) ^ 0x1021) : (crc << 1);
    }
  }
  return crc;
}

static size_t cobs_encode(const uint8_t* in, size_t len, uint8_t* out) {
  size_t readIdx = 0, writeIdx = 1, codeIdx = 0;
  uint8_t code = 1;
  while (readIdx < len) {
    if (in[readIdx] == 0) {
      out[codeIdx] = code;
      code = 1;
      codeIdx = writeIdx++;
      readIdx++;
    } else {
      out[writeIdx++] = in[readIdx++];
      if (++code == 0xFF) {
        out[codeIdx] = code;
        code = 1;
        codeIdx = writeIdx++;
      }
    }
  }
  out[codeIdx] = code;
  return writeIdx;
}

static size_t cobs_decode(const uint8_t* in, size_t len, uint8_t* out, size_t outMax) {
  size_t i = 0, o = 0;
  while (i < len) {
    uint8_t code = in[i++];
    if (code == 0) return 0;
    size_t copyLen = (size_t)(code - 1);
    if (i + copyLen > len) return 0;
    if (o + copyLen > outMax) return 0;
    for (size_t k = 0; k < copyLen; k++) {
      out[o++] = in[i++];
    }
    if (code < 0xFF && i < len) {
      if (o >= outMax) return 0;
      out[o++] = 0;
    }
  }
  return o;
}

static size_t buildLinkFrame(uint8_t msgType, uint8_t seq, const uint8_t* payload, size_t payloadLen, uint8_t* wireOut) {
  uint8_t body[160];
  if (payloadLen + 4 > sizeof(body)) return 0;
  body[0] = msgType;
  body[1] = seq;
  if (payloadLen > 0) {
    memcpy(body + 2, payload, payloadLen);
  }
  uint16_t crc = crc16_ccitt(body, 2 + payloadLen);
  body[2 + payloadLen]     = (uint8_t)(crc & 0xFF);
  body[2 + payloadLen + 1] = (uint8_t)(crc >> 8);
  wireOut[0] = 0x00; // leading sync delimiter
  size_t encLen = cobs_encode(body, 4 + payloadLen, wireOut + 1);
  wireOut[1 + encLen] = 0x00;
  return 2 + encLen;
}

// -----------------------------------------------------------------------------
// BLE Notify Callback & Paced Write
// -----------------------------------------------------------------------------
static void onBleNotify(BLERemoteCharacteristic*, uint8_t* data, size_t len, bool) {
  if (!data || len == 0) return;

  if (g_bleHandshaking) {
    if (len >= 4 && data[0] == '!' && data[1] == '!' && data[2] == '!' && data[3] == '!') {
      g_bt513AckSeen = true;
    }
    portENTER_CRITICAL(&g_ringMux);
    for (size_t i = 0; i < len && g_hsLen < sizeof(g_hsBuf); i++) {
      g_hsBuf[g_hsLen++] = data[i];
    }
    portEXIT_CRITICAL(&g_ringMux);
    return;
  }

  ringPush(data, len);
  g_lastTrafficMs = millis();
}

static bool bleWritePaced(const uint8_t* data, size_t len) {
  if (!g_uartChar || !g_bleClient || !g_bleClient->isConnected()) return false;
  // At 9600 baud (resting BT513 rate), 20 bytes take 21 ms on the wire; match BtPace::DEFAULT (50 ms)
  // so ESP32-S3's fast 15 ms BLE connection interval never overruns the BT513 UART buffer.
  // Once unlocked to 115,200 baud, 20 bytes take 1.7 ms so 5 ms pacing is rock-solid.
  uint32_t paceMs = g_bleFast ? 5 : 50;
  for (size_t off = 0; off < len; off += 20) {
    if (!g_bleClient->isConnected()) return false;
    size_t chunk = min((size_t)20, len - off);
    g_uartChar->writeValue((uint8_t*)(data + off), chunk, false);
    delay(paceMs);
  }
  return true;
}

// Wait for a Ferrite Link reply frame during BLE handshake
static bool askLinkFrame(uint8_t msgType, const uint8_t* payload, size_t payloadLen,
                         uint8_t* statusOut, uint8_t* replyOut, size_t* replyLenOut,
                         size_t replyMax, uint32_t timeoutMs) {
  uint8_t seq = g_linkSeq++;
  if (g_linkSeq == 0) g_linkSeq = 1;

  uint8_t wire[180];
  size_t wireLen = buildLinkFrame(msgType, seq, payload, payloadLen, wire);
  if (wireLen == 0) return false;

  portENTER_CRITICAL(&g_ringMux);
  g_hsLen = 0;
  portEXIT_CRITICAL(&g_ringMux);

  if (!bleWritePaced(wire, wireLen)) return false;

  uint8_t wantType = (uint8_t)(msgType | 0x80);
  uint32_t deadline = millis() + timeoutMs;
  uint8_t localBuf[1024];
  size_t localLen = 0;

  while ((int32_t)(millis() - deadline) < 0) {
    if (!g_bleClient || !g_bleClient->isConnected()) return false;

    // Drain handshake bytes into localBuf
    portENTER_CRITICAL(&g_ringMux);
    if (g_hsLen > 0) {
      size_t copy = min((size_t)g_hsLen, sizeof(localBuf) - localLen);
      memcpy(localBuf + localLen, g_hsBuf, copy);
      localLen += copy;
      g_hsLen = 0;
    }
    portEXIT_CRITICAL(&g_ringMux);

    // Parse 0x00-delimited COBS frames
    size_t start = 0;
    for (size_t i = 0; i < localLen; i++) {
      if (localBuf[i] == 0x00) {
        size_t encLen = i - start;
        if (encLen > 0) {
          uint8_t dec[200];
          size_t decLen = cobs_decode(localBuf + start, encLen, dec, sizeof(dec));
          if (decLen >= 5) {
            uint16_t gotCrc = (uint16_t)dec[decLen - 2] | ((uint16_t)dec[decLen - 1] << 8);
            if (crc16_ccitt(dec, decLen - 2) == gotCrc) {
              if (dec[0] == wantType && dec[1] == seq) {
                if (statusOut) *statusOut = dec[2];
                size_t pl = decLen - 5;
                if (replyOut && replyLenOut) {
                  size_t cpy = min(pl, replyMax);
                  memcpy(replyOut, dec + 3, cpy);
                  *replyLenOut = cpy;
                }
                return true;
              }
            }
          }
        }
        start = i + 1;
      }
    }
    if (start > 0) {
      memmove(localBuf, localBuf + start, localLen - start);
      localLen -= start;
    }
    delay(5);
  }
  return false;
}

// Inspect outgoing TCP -> BLE bytes to cache the latest 0x67 subcmd=2 atomic tune frame
static void inspectClientTx(const uint8_t* data, size_t len) {
  for (size_t i = 0; i < len; i++) {
    uint8_t b = data[i];
    if (b == 0x00) {
      if (g_tcpFrameLen > 0 && g_tcpFrameLen + 2 <= sizeof(g_lastTuneWire)) {
        uint8_t dec[160];
        size_t decLen = cobs_decode(g_tcpFrameAcc, g_tcpFrameLen, dec, sizeof(dec));
        if (decLen >= 5) {
          uint16_t gotCrc = (uint16_t)dec[decLen - 2] | ((uint16_t)dec[decLen - 1] << 8);
          if (crc16_ccitt(dec, decLen - 2) == gotCrc && dec[0] == FRAME_PHASED_IQ) {
            uint8_t sub = dec[2];
            if (sub == 2) {
              g_lastTuneWire[0] = 0x00;
              memcpy(g_lastTuneWire + 1, g_tcpFrameAcc, g_tcpFrameLen);
              g_lastTuneWire[1 + g_tcpFrameLen] = 0x00;
              g_lastTuneLen = g_tcpFrameLen + 2;
            } else if (sub == 0) {
              g_lastTuneLen = 0;
            }
          }
        }
      }
      g_tcpFrameLen = 0;
    } else {
      if (g_tcpFrameLen < sizeof(g_tcpFrameAcc)) {
        g_tcpFrameAcc[g_tcpFrameLen++] = b;
      } else {
        g_tcpFrameLen = 0;
      }
    }
  }
}

// -----------------------------------------------------------------------------
// BLE Scan, Connect, and 115,200-Baud Unlock
// -----------------------------------------------------------------------------
static void upsertScannedRadio(const String& mac, const String& name, int rssi) {
  String low = mac;
  low.toLowerCase();
  for (size_t i = 0; i < g_scannedCount; i++) {
    if (g_scanned[i].mac == low) {
      g_scanned[i].rssi = rssi;
      if (name.length() > 0) g_scanned[i].name = name;
      g_scanned[i].seenMs = millis();
      return;
    }
  }
  if (g_scannedCount < MAX_SCAN_RADIOS) {
    g_scanned[g_scannedCount++] = {low, name, rssi, millis()};
  } else {
    // Replace weakest entry if stronger
    size_t worst = 0;
    for (size_t i = 1; i < MAX_SCAN_RADIOS; i++) {
      if (g_scanned[i].rssi < g_scanned[worst].rssi) worst = i;
    }
    if (rssi > g_scanned[worst].rssi) {
      g_scanned[worst] = {low, name, rssi, millis()};
    }
  }
}

static void disconnectBleClean() {
  g_bleReady = false;
  g_bleConnected = false;
  g_bleFast = false;
  g_bleHandshaking = false;
  g_uartChar = nullptr;
  g_ctrlChar = nullptr;
  g_radioUidHex = "";
  if (g_bleClient && g_bleClient->isConnected()) {
    g_bleClient->disconnect();
  }
  ringClear();
}

static bool scanAndConnectBle(bool scanOnly = false) {
  if (!scanOnly) {
    disconnectBleClean();
    g_bleStatusText = "Scanning BLE...";
  }

  BLEScan* scan = BLEDevice::getScan();
  scan->setActiveScan(true);
  scan->setInterval(100);
  scan->setWindow(60);

  Serial.println("[BLE] Scanning 4s for RT-950 Pro (walkie-talkie / 0xFFE0)...");
  BLEScanResults* res = scan->start(4, false);
  if (!res) {
    g_bleStatusText = "Scan failed";
    return false;
  }

  int count = res->getCount();
  int bestIdx = -1;
  int bestRssi = -999;
  g_scannedCount = 0;

  for (int i = 0; i < count; i++) {
    BLEAdvertisedDevice dev = res->getDevice(i);
    String name = dev.haveName() ? String(dev.getName().c_str()) : String("");
    String nameLow = name;
    nameLow.toLowerCase();
    bool matchName = (nameLow.indexOf("walkie") >= 0);
    bool matchUuid = dev.isAdvertisingService(SVC_UART_UUID);
    if (!matchName && !matchUuid) continue;

    String mac = String(dev.getAddress().toString().c_str());
    mac.toLowerCase();
    int rssi = dev.getRSSI();
    upsertScannedRadio(mac, name.length() ? name : "RT-950 Pro", rssi);
    Serial.printf("[BLE]  candidate %s  RSSI=%d dBm  name='%s'\n", mac.c_str(), rssi, name.c_str());

    if (g_pinnedMac.length() > 0) {
      if (mac == g_pinnedMac) {
        bestIdx = i;
        bestRssi = rssi;
      }
    } else if (rssi > bestRssi) {
      bestIdx = i;
      bestRssi = rssi;
    }
  }

  if (scanOnly) {
    scan->clearResults();
    Serial.printf("[BLE] Scan complete: %u RT-950 Pro radio(s) seen\n", (unsigned)g_scannedCount);
    return g_scannedCount > 0;
  }

  if (bestIdx < 0) {
    scan->clearResults();
    if (g_pinnedMac.length() > 0) {
      g_bleStatusText = "Pinned radio " + g_pinnedMac + " not found";
    } else {
      g_bleStatusText = "No RT-950 Pro found (enable BLE MENU 0 9 2 1)";
    }
    Serial.printf("[BLE] %s\n", g_bleStatusText.c_str());
    return false;
  }

  BLEAdvertisedDevice target = res->getDevice(bestIdx);
  String targetMac = String(target.getAddress().toString().c_str());
  targetMac.toLowerCase();
  String targetName = target.haveName() ? String(target.getName().c_str()) : String("RT-950 Pro");
  g_bleRssi = bestRssi;
  scan->clearResults();

  g_bleStatusText = "Connecting " + targetMac + "...";
  Serial.printf("[BLE] Connecting to %s (RSSI=%d dBm)...\n", targetMac.c_str(), bestRssi);

  if (!g_bleClient) {
    g_bleClient = BLEDevice::createClient();
  }
  if (!g_bleClient->connect(&target)) {
    g_bleStatusText = "Connect failed (" + targetMac + ")";
    Serial.printf("[BLE] %s\n", g_bleStatusText.c_str());
    return false;
  }

  g_bleConnected = true;
  g_bleConnectedMac = targetMac;
  g_bleConnectedName = targetName;

  BLERemoteService* uartSvc = g_bleClient->getService(SVC_UART_UUID);
  if (!uartSvc) {
    g_bleStatusText = "Missing 0xFFE0 service";
    Serial.println("[BLE] Missing 0xFFE0 service");
    disconnectBleClean();
    return false;
  }
  g_uartChar = uartSvc->getCharacteristic(CHR_UART_UUID);
  if (!g_uartChar) {
    g_bleStatusText = "Missing 0xFFE1 char";
    Serial.println("[BLE] Missing 0xFFE1 characteristic");
    disconnectBleClean();
    return false;
  }

  // Locate 0xFF31 control characteristic (check 0xFFE0 and known BT513 vendor services without
  // enumerating every standard GATT service, which can stall/disconnect the BT513).
  g_ctrlChar = uartSvc->getCharacteristic(CHR_CTRL_UUID);
  if (g_ctrlChar) {
    Serial.println("[BLE] Found 0xFF31 in 0xFFE0");
  } else {
    static const uint16_t kCtrlSvcs[] = {0xFF30, 0xFF00, 0xFFF0, 0xFEE0, 0xFF10, 0xFF20};
    for (uint16_t sid : kCtrlSvcs) {
      BLERemoteService* s = g_bleClient->getService(BLEUUID(sid));
      if (!s) continue;
      BLERemoteCharacteristic* ch = s->getCharacteristic(CHR_CTRL_UUID);
      if (ch) {
        g_ctrlChar = ch;
        Serial.printf("[BLE] Found 0xFF31 in service 0x%04X\n", sid);
        break;
      }
    }
  }
  if (!g_ctrlChar) {
    auto* svcMap = g_bleClient->getServices();
    if (svcMap) {
      Serial.print("[BLE] Services present:");
      for (auto& kv : *svcMap) {
        Serial.printf(" %s", kv.first.c_str());
      }
      Serial.println();
    }
    Serial.println("[BLE] 0xFF31 speed-unlock char not found — will run at 9600 bps");
  }

  g_bleHandshaking = true;
  g_bt513AckSeen = false;
  g_bleFast = false;

  if (g_uartChar->canNotify()) {
    g_uartChar->registerForNotify(onBleNotify);
  }
  delay(250);

  // Step 1: HELLO at 9600 baud (13-byte payload -> 20-byte COBS frame fits in 1 BLE write)
  static const uint8_t helloPl[] = {1, 0, 0, 0, 0, 0, 0, 0, 0, 'x', 'i', 'a', 'o'};
  uint8_t st = 0xFF;
  uint8_t rep[96];
  size_t repLen = 0;

  g_bleStatusText = "HELLO @ 9600...";
  bool helloOk = askLinkFrame(FRAME_HELLO, helloPl, sizeof(helloPl), &st, rep, &repLen, sizeof(rep), 2500);
  if (!helloOk || st != 0) {
    // Retry once with short settle in case radio UART was mid-byte
    delay(200);
    helloOk = askLinkFrame(FRAME_HELLO, helloPl, sizeof(helloPl), &st, rep, &repLen, sizeof(rep), 2500);
  }
  if (!helloOk || st != 0) {
    Serial.printf("[BLE] HELLO failed (ok=%d st=%u) — continuing in raw passthrough @ 9600\n", helloOk, st);
  } else {
    Serial.printf("[BLE] HELLO OK @ 9600 (reply %u B)\n", (unsigned)repLen);
  }

  // Step 2: LINK-15.1 BT513 115,200-baud speed unlock (BAUD 0x20 -> 180ms -> FF31 magic -> "!!!!")
  if (helloOk && st == 0 && g_ctrlChar != nullptr) {
    g_bleStatusText = "Unlocking 115,200 bps...";
    uint8_t baudPl[4] = {
      (uint8_t)(BT_BAUD_FAST & 0xFF),
      (uint8_t)((BT_BAUD_FAST >> 8) & 0xFF),
      (uint8_t)((BT_BAUD_FAST >> 16) & 0xFF),
      (uint8_t)((BT_BAUD_FAST >> 24) & 0xFF),
    };
    uint8_t bst = 0xFF;
    size_t brepLen = 0;
    if (askLinkFrame(FRAME_BAUD, baudPl, 4, &bst, rep, &brepLen, sizeof(rep), 2500) && bst == 0) {
      Serial.println("[BLE] Radio accepted BAUD 115200; writing BT513 0xFF31 magic...");
      delay(180);
      g_bt513AckSeen = false;
      uint8_t magic[20];
      magic[0] = 0x3F;
      magic[1] = 0x3F;
      magic[2] = 0x3F;
      magic[3] = 0x3F;
      magic[4] = 0x02; // selector 02 -> 115,200 bps
      esp_fill_random(magic + 5, 15);
      g_ctrlChar->writeValue(magic, sizeof(magic), true); // response=true required by BT513!

      uint32_t ackDeadline = millis() + 1500;
      while (!g_bt513AckSeen && (int32_t)(millis() - ackDeadline) < 0) {
        delay(10);
      }
      if (g_bt513AckSeen) {
        g_bleFast = true;
        delay(120);
        uint8_t hst = 0xFF;
        size_t hlen = 0;
        if (askLinkFrame(FRAME_HELLO, helloPl, sizeof(helloPl), &hst, rep, &hlen, sizeof(rep), 2000) && hst == 0) {
          Serial.println("[BLE] *** 115,200 bps UNLOCKED & VERIFIED (!!!! + HELLO OK) ***");
        } else {
          Serial.println("[BLE] BT513 !!!! seen, switched to 115,200 bps fast pace");
        }
      } else {
        Serial.println("[BLE] No BT513 !!!! ack; staying at 9600 bps");
      }
    } else {
      Serial.printf("[BLE] BAUD 115200 rejected (st=%u); staying at 9600 bps\n", bst);
    }
  }

  // Step 3: Read radio UID via INFO (0x02) for status UI & mDNS TXT
  // In Ferrite Link INFO reply payload, the 12-byte UID sits at [ilen - 14 .. ilen - 2].
  uint8_t ist = 0xFF;
  size_t ilen = 0;
  if (askLinkFrame(FRAME_INFO, nullptr, 0, &ist, rep, &ilen, sizeof(rep), 1500) && ist == 0 && ilen >= 14) {
    const uint8_t* u = rep + (ilen - 14);
    // Exact MSB-first Crockford Base32 matching ferrite_core::uid::text()
    static const char B32[] = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    char shortId[6];
    for (int i = 0; i < 5; i++) {
      int bit = 5 * i;
      uint8_t v = 0;
      for (int k = 0; k < 5; k++) {
        int n = bit + k;
        uint8_t on = (n < 96 && (u[n / 8] & (0x80 >> (n % 8)))) ? 1 : 0;
        v = (uint8_t)((v << 1) | on);
      }
      shortId[i] = B32[v & 0x1F];
    }
    shortId[5] = '\0';
    g_radioUidHex = String(shortId);
    Serial.printf("[BLE] Radio ID: %s (INFO %u B)\n", g_radioUidHex.c_str(), (unsigned)ilen);
  }

  // Hand off notifications directly to the TCP ring buffer
  ringClear();
  g_bleHandshaking = false;
  g_bleReady = true;
  g_bleStatusText = g_bleFast ? "Connected @ 115,200 bps" : "Connected @ 9,600 bps";

  // Update mDNS TXT metadata if mDNS is running
  if (g_mdnsStarted) {
    MDNS.addServiceTxt("hiram-node", "tcp", "ble", g_bleConnectedMac.c_str());
    MDNS.addServiceTxt("hiram-node", "tcp", "rate", g_bleFast ? "115200" : "9600");
    if (g_radioUidHex.length()) {
      MDNS.addServiceTxt("hiram-node", "tcp", "uid", g_radioUidHex.c_str());
    }
  }

  // Replay last active 0x67 Phased RX tune command if TCP client is already connected
  if (g_tcpClient && g_tcpClient.connected() && g_lastTuneLen > 0) {
    delay(100);
    bleWritePaced(g_lastTuneWire, g_lastTuneLen);
    Serial.println("[BLE] Replayed cached 0x67 Phased RX tune frame to resumed link");
  }

  return true;
}

// -----------------------------------------------------------------------------
// Wi-Fi & mDNS Management
// -----------------------------------------------------------------------------
static void startMdns() {
  if (g_mdnsStarted) MDNS.end();
  if (MDNS.begin(g_hostname.c_str())) {
    MDNS.addService("hiram-node", "tcp", TCP_BRIDGE_PORT);
    MDNS.addServiceTxt("hiram-node", "tcp", "ver", "1");
    MDNS.addServiceTxt("hiram-node", "tcp", "mac", g_mac4.c_str());
    MDNS.addServiceTxt("hiram-node", "tcp", "ble", g_bleConnected ? g_bleConnectedMac.c_str() : "none");
    MDNS.addServiceTxt("hiram-node", "tcp", "rate", g_bleFast ? "115200" : "9600");
    MDNS.addService("http", "tcp", HTTP_UI_PORT);
    g_mdnsStarted = true;
    Serial.printf("[NET] mDNS active: %s.local (TCP :%u, HTTP :%u)\n",
                  g_hostname.c_str(), TCP_BRIDGE_PORT, HTTP_UI_PORT);
  } else {
    Serial.println("[NET] mDNS start failed");
  }
}

static void startSetupAp() {
  WiFi.disconnect(true);
  WiFi.mode(WIFI_AP);
  WiFi.softAP(g_apSsid.c_str());
  delay(150);
  IPAddress apIp = WiFi.softAPIP();
  g_dns.start(53, "*", apIp);
  g_apMode = true;
  Serial.printf("[NET] Captive Setup AP active: SSID='%s' IP=%s (http://%s/)\n",
                g_apSsid.c_str(), apIp.toString().c_str(), apIp.toString().c_str());
}

static bool connectWifiSta() {
  if (g_wifiSsid.length() == 0) {
    startSetupAp();
    return false;
  }
  g_dns.stop();
  g_apMode = false;
  WiFi.mode(WIFI_STA);
  WiFi.setHostname(g_hostname.c_str());
  WiFi.setSleep(WIFI_PS_MIN_MODEM); // Required for ESP32-S3 Wi-Fi + BLE coexistence
  WiFi.begin(g_wifiSsid.c_str(), g_wifiPass.c_str());

  Serial.printf("[NET] Connecting to Wi-Fi SSID '%s'", g_wifiSsid.c_str());
  uint32_t startMs = millis();
  while (WiFi.status() != WL_CONNECTED && millis() - startMs < 14000) {
    delay(250);
    Serial.print(".");
  }
  Serial.println();

  if (WiFi.status() == WL_CONNECTED) {
    Serial.printf("[NET] Wi-Fi connected! IP=%s  RSSI=%d dBm\n",
                  WiFi.localIP().toString().c_str(), WiFi.RSSI());
    startMdns();
    return true;
  }

  Serial.println("[NET] Wi-Fi STA connect timed out — starting Captive Setup AP");
  startSetupAp();
  return false;
}

// -----------------------------------------------------------------------------
// HTTP Status & Configuration UI (Port 80)
// -----------------------------------------------------------------------------
static String jsonEscape(const String& s) {
  String out;
  out.reserve(s.length() + 4);
  for (size_t i = 0; i < s.length(); i++) {
    char c = s[i];
    if (c == '"' || c == '\\') { out += '\\'; out += c; }
    else if (c == '\n') out += "\\n";
    else if (c >= 0x20) out += c;
  }
  return out;
}

static const char INDEX_HTML[] PROGMEM = R"HTML(<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>Hiram Phased Node Bridge</title>
<style>
  :root{--bg:#0b0f14;--card:#121922;--line:#223041;--fg:#e7edf5;--mut:#8ba0b8;--acc:#f5b731;--ok:#22c55e;--warn:#f59e0b;--bad:#ef4444;}
  *{box-sizing:border-box}
  body{margin:0;padding:18px;background:var(--bg);color:var(--fg);font:14px/1.45 -apple-system,BlinkMacSystemFont,Segoe UI,Roboto,sans-serif;}
  .wrap{max-width:760px;margin:0 auto;}
  h1{margin:0 0 4px;font-size:20px;letter-spacing:.02em;color:var(--acc);}
  .sub{color:var(--mut);margin:0 0 16px;font-size:13px;}
  .grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(280px,1fr));gap:12px;margin-bottom:12px;}
  .card{background:var(--card);border:1px solid var(--line);border-radius:10px;padding:14px;}
  .card h2{margin:0 0 10px;font-size:13px;text-transform:uppercase;letter-spacing:.08em;color:var(--mut);}
  .kv{display:flex;justify-content:space-between;gap:12px;padding:4px 0;border-bottom:1px solid #1b2532;}
  .kv:last-child{border-bottom:0}
  .k{color:var(--mut)}
  .v{font-family:ui-monospace,SFMono-Regular,Menlo,monospace;text-align:right;word-break:break-all;}
  .pill{display:inline-block;padding:2px 8px;border-radius:999px;font-size:12px;font-weight:600;}
  .ok{background:#123822;color:var(--ok);border:1px solid #1e5b37;}
  .warn{background:#3a2a10;color:var(--warn);border:1px solid #6b4c14;}
  .bad{background:#3c1618;color:var(--bad);border:1px solid #6e2227;}
  .cmd{display:flex;gap:8px;align-items:center;background:#080c11;border:1px solid var(--line);border-radius:8px;padding:8px 10px;margin-bottom:14px;font-family:ui-monospace,Menlo,monospace;font-size:13px;}
  .cmd code{flex:1;overflow:auto;color:var(--acc);}
  button,.btn{background:#1c2939;color:var(--fg);border:1px solid #2e4259;border-radius:7px;padding:7px 12px;font-size:13px;cursor:pointer;font-weight:600;}
  button:hover{background:#24354a;}
  button.primary{background:var(--acc);color:#111;border-color:var(--acc);}
  button.primary:hover{filter:brightness(1.06);}
  .row{display:flex;flex-wrap:wrap;gap:8px;margin-top:10px;}
  input{width:100%;background:#080c11;color:var(--fg);border:1px solid var(--line);border-radius:7px;padding:8px 10px;margin:4px 0 10px;font-size:14px;}
  table{width:100%;border-collapse:collapse;font-size:13px;margin-top:8px;}
  th,td{padding:6px;border-bottom:1px solid #1b2532;text-align:left;}
  th{color:var(--mut);font-weight:600;}
  .msg{margin-top:8px;color:var(--acc);min-height:18px;font-size:13px;}
</style>
</head>
<body>
<div class="wrap">
  <h1>HIRAM PHASED NODE BRIDGE</h1>
  <p class="sub" id="sub">Loading node telemetry...</p>

  <div class="cmd">
    <code id="tcpUri">tcp:hiram-node.local:9500</code>
    <button onclick="copyUri()">Copy</button>
  </div>

  <div class="grid">
    <div class="card">
      <h2>RT-950 Pro BLE Link</h2>
      <div class="kv"><span class="k">Status</span><span class="v" id="bleState">-</span></div>
      <div class="kv"><span class="k">Speed</span><span class="v" id="bleRate">-</span></div>
      <div class="kv"><span class="k">Radio MAC</span><span class="v" id="bleMac">-</span></div>
      <div class="kv"><span class="k">Radio UID</span><span class="v" id="bleUid">-</span></div>
      <div class="kv"><span class="k">BLE RSSI</span><span class="v" id="bleRssi">-</span></div>
      <div class="kv"><span class="k">Pinned MAC</span><span class="v" id="pinMac">-</span></div>
      <div class="row">
        <button class="primary" onclick="pinCurrent()">Pin This Radio</button>
        <button onclick="pinMac('')">Unpin (Auto)</button>
        <button onclick="rescan()">Rescan BLE</button>
      </div>
    </div>

    <div class="card">
      <h2>Wi-Fi &amp; TCP :9500 Bridge</h2>
      <div class="kv"><span class="k">Mode</span><span class="v" id="netMode">-</span></div>
      <div class="kv"><span class="k">SSID</span><span class="v" id="netSsid">-</span></div>
      <div class="kv"><span class="k">IP Address</span><span class="v" id="netIp">-</span></div>
      <div class="kv"><span class="k">Wi-Fi RSSI</span><span class="v" id="netRssi">-</span></div>
      <div class="kv"><span class="k">TCP Client</span><span class="v" id="tcpState">-</span></div>
      <div class="kv"><span class="k">BLE &rarr; TCP</span><span class="v" id="rxBytes">0 B</span></div>
      <div class="kv"><span class="k">TCP &rarr; BLE</span><span class="v" id="txBytes">0 B</span></div>
    </div>
  </div>

  <div class="card" style="margin-bottom:12px;">
    <h2>Nearby RT-950 Pro Radios (Last Scan)</h2>
    <table>
      <thead><tr><th>MAC Address</th><th>Name</th><th>RSSI</th><th>Action</th></tr></thead>
      <tbody id="scanBody"><tr><td colspan="4" style="color:var(--mut)">Click "Rescan BLE" to refresh</td></tr></tbody>
    </table>
    <div class="msg" id="bleMsg"></div>
  </div>

  <div class="card">
    <h2>Wi-Fi Configuration (Saved in Flash)</h2>
    <form onsubmit="saveWifi(event)">
      <label class="k">Wi-Fi Network Name (SSID)</label>
      <input id="inSsid" name="ssid" required placeholder="Your 2.4 GHz Wi-Fi SSID">
      <label class="k">Wi-Fi Password</label>
      <input id="inPass" name="pass" type="password" placeholder="Wi-Fi Password">
      <div class="row">
        <button class="primary" type="submit">Save &amp; Connect</button>
        <button type="button" onclick="rebootNode()">Reboot Node</button>
      </div>
    </form>
    <div class="msg" id="wifiMsg"></div>
  </div>
</div>

<script>
let lastStatus = null;
function fmtBytes(n){if(n<1024)return n+' B';if(n<1048576)return (n/1024).toFixed(1)+' KB';return (n/1048576).toFixed(2)+' MB';}
function copyUri(){navigator.clipboard.writeText(document.getElementById('tcpUri').textContent);}
async function refresh(){
  try{
    const r = await fetch('/api/status');
    const s = await r.json();
    lastStatus = s;
    document.getElementById('sub').textContent = s.hostname + '.local · XIAO ESP32-S3 · up ' + s.uptime_s + 's';
    document.getElementById('tcpUri').textContent = 'tcp:' + (s.ap_mode ? s.ip : (s.hostname + '.local')) + ':' + s.tcp_port;
    document.getElementById('bleState').innerHTML = s.ble_ready
      ? '<span class="pill ok">READY</span>'
      : '<span class="pill warn">' + s.ble_status + '</span>';
    document.getElementById('bleRate').innerHTML = s.ble_ready
      ? (s.ble_fast ? '<span class="pill ok">115,200 bps</span>' : '<span class="pill warn">9,600 bps</span>')
      : '-';
    document.getElementById('bleMac').textContent = s.ble_mac || '-';
    document.getElementById('bleUid').textContent = s.radio_uid || '-';
    document.getElementById('bleRssi').textContent = s.ble_connected ? (s.ble_rssi + ' dBm') : '-';
    document.getElementById('pinMac').textContent = s.pinned_mac || 'Auto (strongest)';
    document.getElementById('netMode').innerHTML = s.ap_mode
      ? '<span class="pill warn">Setup AP</span>'
      : '<span class="pill ok">Wi-Fi STA</span>';
    document.getElementById('netSsid').textContent = s.ssid || s.ap_ssid;
    document.getElementById('netIp').textContent = s.ip;
    document.getElementById('netRssi').textContent = s.ap_mode ? '-' : (s.wifi_rssi + ' dBm');
    document.getElementById('tcpState').innerHTML = s.tcp_connected
      ? '<span class="pill ok">' + s.tcp_peer + '</span>'
      : '<span class="pill">Idle</span>';
    document.getElementById('rxBytes').textContent = fmtBytes(s.bytes_ble_to_tcp);
    document.getElementById('txBytes').textContent = fmtBytes(s.bytes_tcp_to_ble);
    if (!document.getElementById('inSsid').value && s.saved_ssid) {
      document.getElementById('inSsid').value = s.saved_ssid;
    }
    const tb = document.getElementById('scanBody');
    if (s.scanned && s.scanned.length) {
      tb.innerHTML = s.scanned.map(d =>
        `<tr><td><code>${d.mac}</code></td><td>${d.name}</td><td>${d.rssi} dBm</td>` +
        `<td><button onclick="pinMac('${d.mac}')">Pin &amp; Connect</button></td></tr>`
      ).join('');
    }
  }catch(e){}
}
async function pinCurrent(){
  if (!lastStatus || !lastStatus.ble_mac) { document.getElementById('bleMsg').textContent='No radio currently connected.'; return; }
  await pinMac(lastStatus.ble_mac);
}
async function pinMac(mac){
  const body = new URLSearchParams({mac});
  const r = await fetch('/api/pin', {method:'POST', body});
  document.getElementById('bleMsg').textContent = await r.text();
  refresh();
}
async function rescan(){
  document.getElementById('bleMsg').textContent = 'Scanning BLE (4s)...';
  const r = await fetch('/api/rescan', {method:'POST'});
  document.getElementById('bleMsg').textContent = await r.text();
  setTimeout(refresh, 4500);
}
async function saveWifi(ev){
  ev.preventDefault();
  const body = new URLSearchParams({
    ssid: document.getElementById('inSsid').value.trim(),
    pass: document.getElementById('inPass').value
  });
  document.getElementById('wifiMsg').textContent = 'Saving and connecting...';
  const r = await fetch('/api/wifi', {method:'POST', body});
  document.getElementById('wifiMsg').textContent = await r.text();
}
async function rebootNode(){
  await fetch('/api/reboot', {method:'POST'});
  document.getElementById('wifiMsg').textContent = 'Rebooting...';
}
refresh();
setInterval(refresh, 2000);
</script>
</body>
</html>)HTML";

static void handleApiStatus() {
  String ip = g_apMode ? WiFi.softAPIP().toString() : WiFi.localIP().toString();
  String tcpPeer = (g_tcpClient && g_tcpClient.connected())
                     ? g_tcpClient.remoteIP().toString()
                     : String("");
  String j = "{";
  j += "\"hostname\":\"" + jsonEscape(g_hostname) + "\",";
  j += "\"ap_mode\":" + String(g_apMode ? "true" : "false") + ",";
  j += "\"ap_ssid\":\"" + jsonEscape(g_apSsid) + "\",";
  j += "\"ssid\":\"" + jsonEscape(g_apMode ? g_apSsid : WiFi.SSID()) + "\",";
  j += "\"saved_ssid\":\"" + jsonEscape(g_wifiSsid) + "\",";
  j += "\"ip\":\"" + jsonEscape(ip) + "\",";
  j += "\"wifi_rssi\":" + String(g_apMode ? 0 : WiFi.RSSI()) + ",";
  j += "\"tcp_port\":" + String(TCP_BRIDGE_PORT) + ",";
  j += "\"tcp_connected\":" + String((g_tcpClient && g_tcpClient.connected()) ? "true" : "false") + ",";
  j += "\"tcp_peer\":\"" + jsonEscape(tcpPeer) + "\",";
  j += "\"ble_connected\":" + String(g_bleConnected ? "true" : "false") + ",";
  j += "\"ble_ready\":" + String(g_bleReady ? "true" : "false") + ",";
  j += "\"ble_fast\":" + String(g_bleFast ? "true" : "false") + ",";
  j += "\"ble_status\":\"" + jsonEscape(g_bleStatusText) + "\",";
  j += "\"ble_mac\":\"" + jsonEscape(g_bleConnected ? g_bleConnectedMac : String("")) + "\",";
  j += "\"ble_name\":\"" + jsonEscape(g_bleConnected ? g_bleConnectedName : String("")) + "\",";
  j += "\"radio_uid\":\"" + jsonEscape(g_radioUidHex) + "\",";
  j += "\"ble_rssi\":" + String(g_bleRssi) + ",";
  j += "\"pinned_mac\":\"" + jsonEscape(g_pinnedMac) + "\",";
  j += "\"bytes_ble_to_tcp\":" + String((unsigned long long)g_bytesBleToTcp) + ",";
  j += "\"bytes_tcp_to_ble\":" + String((unsigned long long)g_bytesTcpToBle) + ",";
  j += "\"ble_drops\":" + String(g_bleDrops) + ",";
  j += "\"uptime_s\":" + String(millis() / 1000UL) + ",";
  j += "\"scanned\":[";
  for (size_t i = 0; i < g_scannedCount; i++) {
    if (i > 0) j += ",";
    j += "{\"mac\":\"" + jsonEscape(g_scanned[i].mac) + "\",";
    j += "\"name\":\"" + jsonEscape(g_scanned[i].name) + "\",";
    j += "\"rssi\":" + String(g_scanned[i].rssi) + "}";
  }
  j += "]}";
  g_http.send(200, "application/json", j);
}

static void handleApiPin() {
  String mac = g_http.arg("mac");
  mac.trim();
  mac.toLowerCase();
  g_pinnedMac = mac;
  g_prefs.putString("pin_mac", g_pinnedMac);
  if (g_pinnedMac.length() > 0) {
    Serial.printf("[CFG] Pinned BLE radio to %s\n", g_pinnedMac.c_str());
    if (!g_bleConnected || g_bleConnectedMac != g_pinnedMac) {
      g_reconnectRequested = true;
    }
    g_http.send(200, "text/plain", "Pinned to " + g_pinnedMac);
  } else {
    Serial.println("[CFG] Cleared BLE pin (auto strongest RSSI)");
    g_http.send(200, "text/plain", "Cleared pin — auto-selecting strongest RT-950 Pro");
  }
}

static void handleApiRescan() {
  g_rescanRequested = true;
  g_http.send(200, "text/plain", "BLE rescan scheduled");
}

static void handleApiWifi() {
  String ssid = g_http.arg("ssid");
  String pass = g_http.arg("pass");
  ssid.trim();
  if (ssid.length() == 0) {
    g_http.send(400, "text/plain", "SSID required");
    return;
  }
  g_wifiSsid = ssid;
  g_wifiPass = pass;
  g_prefs.putString("ssid", g_wifiSsid);
  g_prefs.putString("pass", g_wifiPass);
  Serial.printf("[CFG] Saved Wi-Fi SSID '%s' to NVS — reconnecting...\n", g_wifiSsid.c_str());
  g_http.send(200, "text/plain", "Saved! Connecting to " + g_wifiSsid + " (" + g_hostname + ".local)...");
  delay(250);
  connectWifiSta();
}

static void handleApiReboot() {
  g_http.send(200, "text/plain", "Rebooting...");
  delay(200);
  ESP.restart();
}

static void setupHttpServer() {
  g_http.on("/", HTTP_GET, []() { g_http.send_P(200, "text/html", INDEX_HTML); });
  g_http.on("/api/status", HTTP_GET, handleApiStatus);
  g_http.on("/api/pin", HTTP_POST, handleApiPin);
  g_http.on("/api/rescan", HTTP_POST, handleApiRescan);
  g_http.on("/api/wifi", HTTP_POST, handleApiWifi);
  g_http.on("/api/reboot", HTTP_POST, handleApiReboot);
  // Captive portal redirect for unknown paths
  g_http.onNotFound([]() {
    g_http.sendHeader("Location", String("http://") + (g_apMode ? WiFi.softAPIP().toString() : WiFi.localIP().toString()) + "/", true);
    g_http.send(302, "text/plain", "");
  });
  g_http.begin();
}

// -----------------------------------------------------------------------------
// USB CDC Serial CLI (Fast bench provisioning without switching Wi-Fi)
// -----------------------------------------------------------------------------
static void printStatusLine() {
  String ip = g_apMode ? WiFi.softAPIP().toString() : WiFi.localIP().toString();
  Serial.printf(
    "[STATUS] host=%s.local mode=%s ip=%s wifi_rssi=%d ble=%s mac=%s uid=%s rate=%u rssi=%d pin=%s tcp=%s rx=%llu tx=%llu\n",
    g_hostname.c_str(),
    g_apMode ? "AP" : "STA",
    ip.c_str(),
    g_apMode ? 0 : WiFi.RSSI(),
    g_bleReady ? "READY" : g_bleStatusText.c_str(),
    g_bleConnected ? g_bleConnectedMac.c_str() : "none",
    g_radioUidHex.length() ? g_radioUidHex.c_str() : "none",
    g_bleFast ? 115200 : 9600,
    g_bleRssi,
    g_pinnedMac.length() ? g_pinnedMac.c_str() : "auto",
    (g_tcpClient && g_tcpClient.connected()) ? g_tcpClient.remoteIP().toString().c_str() : "idle",
    (unsigned long long)g_bytesBleToTcp,
    (unsigned long long)g_bytesTcpToBle
  );
}

static void handleCliCommand(String line) {
  line.trim();
  if (line.length() == 0) return;

  if (line == "status" || line == "?") {
    printStatusLine();
  } else if (line == "help") {
    Serial.println("Commands: status | wifi <ssid> <pass> | wifi \"<ssid>\" \"<pass>\" | clearwifi | pin <mac|current> | unpin | rescan | reboot");
  } else if (line.startsWith("wifi ")) {
    String rest = line.substring(5);
    rest.trim();
    String ssid, pass;
    if (rest.startsWith("\"")) {
      int q2 = rest.indexOf('"', 1);
      if (q2 > 1) {
        ssid = rest.substring(1, q2);
        String rem = rest.substring(q2 + 1);
        rem.trim();
        if (rem.startsWith("\"") && rem.endsWith("\"") && rem.length() >= 2) {
          pass = rem.substring(1, rem.length() - 1);
        } else {
          pass = rem;
        }
      }
    } else {
      int sp = rest.indexOf(' ');
      if (sp > 0) {
        ssid = rest.substring(0, sp);
        pass = rest.substring(sp + 1);
      } else {
        ssid = rest;
        pass = "";
      }
    }
    if (ssid.length() == 0) {
      Serial.println("[CLI] Usage: wifi <ssid> <pass>");
      return;
    }
    g_wifiSsid = ssid;
    g_wifiPass = pass;
    g_prefs.putString("ssid", g_wifiSsid);
    g_prefs.putString("pass", g_wifiPass);
    Serial.printf("[CLI] Saved Wi-Fi SSID '%s' — connecting...\n", g_wifiSsid.c_str());
    connectWifiSta();
    printStatusLine();
  } else if (line == "clearwifi") {
    g_wifiSsid = "";
    g_wifiPass = "";
    g_prefs.remove("ssid");
    g_prefs.remove("pass");
    Serial.println("[CLI] Cleared Wi-Fi creds — entering Setup AP");
    startSetupAp();
  } else if (line.startsWith("pin ")) {
    String arg = line.substring(4);
    arg.trim();
    arg.toLowerCase();
    if (arg == "current") {
      if (!g_bleConnected) {
        Serial.println("[CLI] Not connected to a BLE radio");
        return;
      }
      arg = g_bleConnectedMac;
    }
    g_pinnedMac = arg;
    g_prefs.putString("pin_mac", g_pinnedMac);
    Serial.printf("[CLI] Pinned BLE MAC = %s\n", g_pinnedMac.c_str());
    if (!g_bleConnected || g_bleConnectedMac != g_pinnedMac) {
      g_reconnectRequested = true;
    }
  } else if (line == "unpin") {
    g_pinnedMac = "";
    g_prefs.remove("pin_mac");
    Serial.println("[CLI] Unpinned BLE MAC (auto strongest RSSI)");
  } else if (line == "rescan") {
    g_rescanRequested = true;
    Serial.println("[CLI] Rescan scheduled");
  } else if (line == "reboot") {
    Serial.println("[CLI] Rebooting...");
    delay(100);
    ESP.restart();
  } else {
    Serial.printf("[CLI] Unknown command '%s' (type 'help')\n", line.c_str());
  }
}

static void pollSerialCli() {
  while (Serial.available()) {
    char c = (char)Serial.read();
    if (c == '\r' || c == '\n') {
      if (g_cliLine.length() > 0) {
        handleCliCommand(g_cliLine);
        g_cliLine = "";
      }
    } else if (g_cliLine.length() < 192) {
      g_cliLine += c;
    }
  }
}

// -----------------------------------------------------------------------------
// Status LED
// -----------------------------------------------------------------------------
static void updateLed() {
  uint32_t now = millis();
  bool on = false;
  if (g_apMode) {
    on = ((now / 150) % 2) == 0; // Fast blink in setup AP mode
  } else if (!g_bleReady) {
    on = ((now / 700) % 2) == 0; // Slow blink while scanning/connecting BLE
  } else if (now - g_lastTrafficMs < 60) {
    on = ((now / 30) % 2) == 0;  // Subtle flicker on active traffic
  } else {
    on = true;                   // Solid ON when Wi-Fi + BLE ready
  }
  digitalWrite(LED_PIN, on ? LOW : HIGH); // Active LOW on XIAO ESP32-S3
}

// -----------------------------------------------------------------------------
// Setup & Main Loop
// -----------------------------------------------------------------------------
void setup() {
  pinMode(LED_PIN, OUTPUT);
  digitalWrite(LED_PIN, LOW);

  Serial.begin(115200);
  delay(800);

  uint8_t baseMac[6] = {0};
  esp_read_mac(baseMac, ESP_MAC_WIFI_STA);
  char mac4Buf[8];
  snprintf(mac4Buf, sizeof(mac4Buf), "%02x%02x", baseMac[4], baseMac[5]);
  g_mac4 = String(mac4Buf);
  g_hostname = "hiram-node-" + g_mac4;
  String mac4Up = g_mac4;
  mac4Up.toUpperCase();
  g_apSsid = "HIRAM-NODE-" + mac4Up;

  Serial.println();
  Serial.println("===================================================");
  Serial.printf(" Hiram Phased RX — XIAO BLE-to-Wi-Fi TCP Bridge\n");
  Serial.printf(" Node: %s.local  TCP: :%u  HTTP: :%u\n", g_hostname.c_str(), TCP_BRIDGE_PORT, HTTP_UI_PORT);
  Serial.println("===================================================");

  g_prefs.begin("hiram-node", false);
  g_wifiSsid  = g_prefs.getString("ssid", "");
  g_wifiPass  = g_prefs.getString("pass", "");
  g_pinnedMac = g_prefs.getString("pin_mac", "");
  g_pinnedMac.toLowerCase();

#if defined(WIFI_SSID) && defined(WIFI_PASS)
  if (g_wifiSsid.length() == 0) {
    g_wifiSsid = String(WIFI_SSID);
    g_wifiPass = String(WIFI_PASS);
  }
#endif

  // Init BLE first, then Wi-Fi (clean ESP32-S3 coexistence init order)
  BLEDevice::init(g_hostname.c_str());
  BLEDevice::setMTU(185);

  connectWifiSta();
  setupHttpServer();
  g_tcpServer.begin();
  g_tcpServer.setNoDelay(true);

  Serial.println("[CLI] Ready. Type 'help', 'status', or 'wifi <ssid> <pass>'.");
  g_nextBleActionMs = millis() + 400;
}

void loop() {
  uint32_t now = millis();

  pollSerialCli();
  if (g_apMode) {
    g_dns.processNextRequest();
  }
  g_http.handleClient();
  updateLed();

  // Wi-Fi STA reconnect watchdog
  if (!g_apMode && now - g_lastWifiCheckMs > 15000) {
    g_lastWifiCheckMs = now;
    if (WiFi.status() != WL_CONNECTED) {
      Serial.println("[NET] Wi-Fi STA dropped — attempting reconnect...");
      WiFi.reconnect();
    }
  }

  // Handle explicit BLE rescan / reconnect requests (from Web UI or CLI)
  if (g_reconnectRequested) {
    g_reconnectRequested = false;
    scanAndConnectBle(false);
    g_nextBleActionMs = millis() + 3000;
  } else if (g_rescanRequested) {
    g_rescanRequested = false;
    if (g_bleConnected) {
      // Passive scan while disconnected gives cleanest results; if idle TCP, briefly disconnect & rescan
      if (!g_tcpClient || !g_tcpClient.connected()) {
        scanAndConnectBle(false);
      } else {
        scanAndConnectBle(true);
      }
    } else {
      scanAndConnectBle(false);
    }
    g_nextBleActionMs = millis() + 3000;
  }

  // Detect BLE disconnect and reconnect automatically
  if (g_bleConnected && (!g_bleClient || !g_bleClient->isConnected())) {
    Serial.println("[BLE] Disconnected from RT-950 Pro — scheduling reconnect...");
    disconnectBleClean();
    g_bleStatusText = "Reconnecting...";
    g_nextBleActionMs = now + 1500;
  }

  if (!g_bleConnected && (int32_t)(now - g_nextBleActionMs) >= 0) {
    if (!scanAndConnectBle(false)) {
      g_nextBleActionMs = millis() + 4000;
    }
  }

  // Accept incoming TCP :9500 bridge client (latest client wins, matching hiram_ble_bridge.py)
  if (g_tcpServer.hasClient()) {
    WiFiClient incoming = g_tcpServer.available();
    if (incoming) {
      if (g_tcpClient && g_tcpClient.connected()) {
        Serial.println("[TCP] Replacing existing client with new connection");
        g_tcpClient.stop();
      }
      g_tcpClient = incoming;
      g_tcpClient.setNoDelay(true);
      ringClear();
      g_tcpFrameLen = 0;
      g_lastTuneLen = 0;
      Serial.printf("[TCP] Client connected from %s\n", g_tcpClient.remoteIP().toString().c_str());
    }
  }

  // Forward BLE -> TCP
  if (g_bleReady && g_tcpClient && g_tcpClient.connected()) {
    uint8_t outBuf[512];
    size_t n = ringPop(outBuf, sizeof(outBuf));
    if (n > 0) {
      size_t written = g_tcpClient.write(outBuf, n);
      g_bytesBleToTcp += written;
      g_lastTrafficMs = now;
    }
  } else {
    // Discard unsolicited BLE data when no TCP client is attached
    if (g_ringHead != g_ringTail) {
      ringClear();
    }
  }

  // Forward TCP -> BLE
  if (g_tcpClient && g_tcpClient.connected()) {
    int avail = g_tcpClient.available();
    if (avail > 0) {
      uint8_t inBuf[256];
      size_t toRead = min((size_t)avail, sizeof(inBuf));
      int got = g_tcpClient.read(inBuf, toRead);
      if (got > 0) {
        inspectClientTx(inBuf, (size_t)got);
        if (g_bleReady) {
          if (bleWritePaced(inBuf, (size_t)got)) {
            g_bytesTcpToBle += (size_t)got;
            g_lastTrafficMs = now;
          }
        }
      }
    }
  } else if (g_tcpClient) {
    Serial.println("[TCP] Client disconnected");
    g_tcpClient.stop();
    g_lastTuneLen = 0;
    g_tcpFrameLen = 0;
  }

  delay(1);
}

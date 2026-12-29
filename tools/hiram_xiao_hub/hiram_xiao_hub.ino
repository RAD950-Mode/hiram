/*
 * Hiram Phased RX — Standalone XIAO ESP32-S3 Array Hub (Wi-Fi AP + Beamformer + TCI 1.9 Server)
 * Target: Seeed Studio XIAO ESP32-S3 (240 MHz Dual-Core LX7 FPU, 8 MB Flash, 8 MB OPI PSRAM)
 *
 * Turns a single $10 XIAO ESP32-S3 into a complete pocket-sized Phased-Array SDR controller:
 *   1. Networking: Joins your Lab Wi-Fi / Phone Hotspot (up to 6 saved 2.4 GHz profiles in NVS)
 *      OR automatically hosts the `HIRAM-ARRAY` 2.4 GHz Field AP (192.168.4.1, up to 8 stations)
 *      so XIAO radio nodes auto-join with zero external router or PC!
 *   2. Node Aggregation: Auto-discovers `hiram_xiao_bridge` nodes via UDP :9501 beacons, connects
 *      TCP :9500 to up to 6 RT-950 Pro nodes, decodes 64-sample BFP4 & 32-sample 8-bit I/Q, and
 *      atomically retunes all nodes together. (Includes built-in 4-element simulator when 0 live
 *      nodes are connected so you can test TCI clients anytime.)
 *   3. Real-Time DSP Beamformer: Manual NCC-2, Auto-Null MVDR (N×N complex Gauss-Jordan),
 *      Steer+Null MVDR, SNR-maximizing MRC, Delay-and-Sum Beam Steering (Az/El), Radio A/B,
 *      plus one-shot array phase calibration and 48 kHz float32 audio upsampling.
 *   4. TCI 1.9 WebSocket Server on `:50001`: Matches `tools/hiram-phased/TCI-PROTOCOL.md`
 *      (standard TCI `vfo`, `modulation`, `rx_smeter`, binary `RX_AUDIO_STREAM` & `IQ_STREAM`
 *      plus `hiram_mode`, `hiram_steer`, `hiram_null`, `hiram_cal`, `hiram_status`, `hiram_nodes`).
 *   5. Web Control Dashboard on `:80` + USB CDC Serial CLI (`115200` baud).
 *
 * Compile with Arduino CLI (esp32:esp32@3.3.13):
 *   arduino-cli compile --fqbn esp32:esp32:XIAO_ESP32S3:PSRAM=opi,PartitionScheme=default_8MB \
 *     --output-dir target/hiram_xiao_hub tools/hiram_xiao_hub
 */

#include <Arduino.h>
#include <WiFi.h>
#include <WiFiUdp.h>
#include <WebServer.h>
#include <DNSServer.h>
#include <ESPmDNS.h>
#include <Preferences.h>
#include <esp_mac.h>
#include <math.h>
#include <mbedtls/sha1.h>
#include <mbedtls/base64.h>
#include "hub_types.h"
#include "hub_ui.h"

#if __has_include("secrets.h")
#include "secrets.h"
#endif

// -----------------------------------------------------------------------------
// Constants
// -----------------------------------------------------------------------------
static constexpr uint16_t TCI_WS_PORT           = 50001;
static constexpr uint16_t HTTP_UI_PORT          = 80;
static constexpr uint16_t UDP_BEACON_PORT       = 9501;
static constexpr uint8_t  LED_PIN               = LED_BUILTIN;

static constexpr size_t   MAX_WIFI_NETS         = 6;
static constexpr size_t   MAX_NODES             = 6;
static constexpr size_t   MAX_TCI_CLIENTS       = 6;
static constexpr size_t   DSP_BLOCK_N           = 32;  // 32 ms @ 1000 sps
static constexpr size_t   FFT_N                 = 128;
static constexpr uint32_t TCI_AUDIO_RATE        = 48000;
static constexpr size_t   TCI_AUDIO_CHUNK       = 512; // stereo frames per binary WS pkt (10.67 ms)
static constexpr size_t   TCI_IQ_CHUNK          = 64;  // complex samples per binary WS pkt

static constexpr uint32_t TCI_STREAM_IQ         = 0;
static constexpr uint32_t TCI_STREAM_RX_AUDIO   = 1;
static constexpr uint32_t TCI_FMT_FLOAT32       = 3;

static constexpr uint8_t  FRAME_HELLO           = 0x01;
static constexpr uint8_t  FRAME_INFO            = 0x02;
static constexpr uint8_t  FRAME_EVENT           = 0x51;
static constexpr uint8_t  FRAME_PHASED_IQ       = 0x67;
static constexpr size_t   IQ_PACKET_BYTES       = 76;

static constexpr float    PI_F                  = 3.14159265358979323846f;
static constexpr float    C_LIGHT               = 299792458.0f;

static const char* modeToTci(CombineMode m) {
  switch (m) {
    case MODE_MANUAL:     return "manual";
    case MODE_AUTO_NULL:  return "auto_null";
    case MODE_STEER_NULL: return "steer_null";
    case MODE_MRC_CURSOR: return "mrc_cursor";
    case MODE_MRC_AZ:     return "mrc_az";
    case MODE_RADIO_A:    return "radio_a";
    case MODE_RADIO_B:    return "radio_b";
  }
  return "manual";
}

static const char* layoutToTci(ArrayLayout l) {
  switch (l) {
    case LAYOUT_LINE:    return "line";
    case LAYOUT_POLYGON: return "polygon";
    case LAYOUT_GPS:     return "gps";
  }
  return "polygon";
}

// -----------------------------------------------------------------------------
// Global State
// -----------------------------------------------------------------------------
static Preferences g_prefs;
static WebServer   g_http(HTTP_UI_PORT);
static DNSServer   g_dns;
static WiFiUDP     g_udp;
static WiFiServer  g_wsServer(TCI_WS_PORT);

static WifiCred g_wifiNets[MAX_WIFI_NETS];
static size_t   g_wifiCount = 0;

static String   g_mac4;
static String   g_hostname;     // "hiram-array"
static String   g_apSsid        = "HIRAM-ARRAY";
static String   g_apPass        = ""; // empty = open field AP (or set via CLI/UI)
static bool     g_apOnly        = false;
static bool     g_apMode        = false;
static bool     g_mdnsStarted   = false;
static bool     g_wifiReconnReq = false;
static uint32_t g_lastWifiChkMs = 0;

// Fleet Adopt Mode (WIFI_AP_STA temporary HIRAM-ARRAY AP to pull new nodes onto Hub's Wi-Fi!)
static bool     g_adoptActive    = false;
static uint32_t g_adoptEndsMs    = 0;
static uint32_t g_adoptCount     = 0;
static String   g_adoptLastMsg   = "Idle";
static String   g_adoptedIps[8];
static uint32_t g_adoptedAtMs[8];
static size_t   g_adoptedSlot    = 0;

// Array configuration
static uint32_t    g_freqHz        = 14074000;
static uint16_t    g_centerHz      = 1200;
static uint16_t    g_rateHz        = 500; // 500 sps BFP4 = ~648 B/s -> fits cleanly under Ferrite RATE_BT_FAST (1000 B/s) with 0 drops!
static CombineMode g_mode          = MODE_MRC_CURSOR;
static ArrayLayout g_layout        = LAYOUT_POLYGON;
static bool        g_mode3d        = false;
static float       g_steerAzDeg    = 45.0f;
static float       g_steerElDeg    = 15.0f;
static float       g_nullAzDeg     = 155.0f;
static float       g_nullElDeg     = 0.0f;
static float       g_spacingM      = 40.0f;
static float       g_manualPhase   = 0.0f;
static float       g_manualGainDb  = 0.0f;
static String      g_modulation    = "usb";
static bool        g_forceSim      = false;
static float       g_floorDeltaDb  = 0.0f;
static float       g_smeterDbm     = -110.0f;
static bool        g_calActive     = false;
static bool        g_calLocked     = false;
static uint32_t    g_calFreqHz     = 0;
static uint32_t    g_calSamples    = 0;
static String      g_calStatus     = "Auto-Cal: Idle";
static float       g_coherence     = 0.0f;
static float       g_refSnrDb      = 0.0f;
static bool        g_refLocked     = false;

// Flea-Power Calibration Beacon TX configuration (PA=0V hardware-safe, persisted in NVS)
// g_fleaSrc: 0=Off/External, 1..6=Connected Node R1..R6 (subcmd 8 Flea 0V, >=18 MHz), 7=External Si5351/HackRF URL
static uint8_t     g_fleaSrc       = 0;
static int16_t     g_fleaOffsetHz  = 0;
static uint8_t     g_fleaGain      = 24;
static bool        g_fleaAutoCal   = true;
static String      g_fleaUrl       = "";
static bool        g_fleaTxOn      = false;
static uint32_t    g_fleaTxEndsMs  = 0;
static String      g_fleaStatus    = "Off";

// Calibration & adaptive DSP weights
static Cf32  g_calW[MAX_NODES];
static Cf32  g_calAcc[MAX_NODES];
static Cf32  g_mrcAcc[MAX_NODES];
static Cf32  g_covR[MAX_NODES][MAX_NODES];
static Cf32  g_weights[MAX_NODES];
static float g_audioPhase = 0.0f;
static float g_agcGain    = 1.0f;
static Cf32  g_prevIq(0.0f, 0.0f);
static float g_simPhaseSig = 0.0f;
static float g_simPhaseQrm = 0.0f;
static uint32_t g_simSeed  = 0x13579BDF;
static uint32_t g_lastDspMs = 0;
static uint32_t g_lastSmeterMs = 0;
static uint32_t g_lastSpecPushMs = 0;
static uint32_t g_lastPolarPushMs = 0;

// 128-point Hann-windowed FFT history & Polar/RDF telemetry buffers
static Cf32   g_histRaw[FFT_N];
static Cf32   g_histOut[FFT_N];
static size_t g_histPos = 0;
static float  g_hannWin[FFT_N];
static int8_t g_specRawDb[FFT_N];
static int8_t g_specOutDb[FFT_N];
static int8_t g_patDb[72];
static uint8_t g_rdfNorm[72];
static int8_t g_elPatDb[19];
static uint8_t g_elRdfNorm[19];
static float  g_sigAzDeg = -1.0f;
static size_t g_lastNAnt = 4;

// Connected XIAO radio nodes
static RadioNode g_nodes[MAX_NODES];

// TCI WebSocket clients
static TciClient g_tci[MAX_TCI_CLIENTS];

// Streaming accumulators for TCI binary packets
static float g_tciAudioAcc[TCI_AUDIO_CHUNK * 2]; // mono accumulator
static size_t g_tciAudioLen = 0;
static float g_tciIqAcc[TCI_IQ_CHUNK * 4]; // interleaved I,Q
static size_t g_tciIqLen = 0;

static String g_cliLine;

// -----------------------------------------------------------------------------
// Utility & JSON Helpers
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

static String sanitizeTci(const String& s) {
  String out;
  out.reserve(s.length());
  for (size_t i = 0; i < s.length(); i++) {
    char c = s[i];
    if (c == ';' || c == ',' || c == '\r' || c == '\n') out += ' ';
    else out += c;
  }
  return out;
}

static bool extractJsonStr(const String& j, const char* key, String& out) {
  String pat = String("\"") + key + "\":\"";
  int p = j.indexOf(pat);
  if (p < 0) return false;
  int s = p + pat.length();
  int e = j.indexOf('"', s);
  if (e < 0) return false;
  out = j.substring(s, e);
  return true;
}

static bool extractJsonInt(const String& j, const char* key, long& out) {
  String pat = String("\"") + key + "\":";
  int p = j.indexOf(pat);
  if (p < 0) return false;
  int s = p + pat.length();
  out = j.substring(s).toInt();
  return true;
}

static bool extractJsonBool(const String& j, const char* key, bool& out) {
  String pat = String("\"") + key + "\":";
  int p = j.indexOf(pat);
  if (p < 0) return false;
  int s = p + pat.length();
  if (j.startsWith("true", s)) { out = true; return true; }
  if (j.startsWith("false", s)) { out = false; return true; }
  return false;
}

// -----------------------------------------------------------------------------
// NVS Multi-Wi-Fi Storage
// -----------------------------------------------------------------------------
static void saveWifiNets() {
  g_prefs.putUChar("w_cnt", (uint8_t)g_wifiCount);
  for (size_t i = 0; i < MAX_WIFI_NETS; i++) {
    char ks[8], kp[8];
    snprintf(ks, sizeof(ks), "w_s%u", (unsigned)i);
    snprintf(kp, sizeof(kp), "w_p%u", (unsigned)i);
    if (i < g_wifiCount) {
      g_prefs.putString(ks, g_wifiNets[i].ssid);
      g_prefs.putString(kp, g_wifiNets[i].pass);
    } else {
      g_prefs.remove(ks);
      g_prefs.remove(kp);
    }
  }
}

static void addOrUpdateWifiNet(const String& ssid, const String& pass, bool persist = true) {
  if (ssid.length() == 0) return;
  for (size_t i = 0; i < g_wifiCount; i++) {
    if (g_wifiNets[i].ssid == ssid) {
      g_wifiNets[i].pass = pass;
      if (persist) saveWifiNets();
      return;
    }
  }
  if (g_wifiCount < MAX_WIFI_NETS) g_wifiNets[g_wifiCount++] = {ssid, pass};
  else g_wifiNets[MAX_WIFI_NETS - 1] = {ssid, pass};
  if (persist) saveWifiNets();
}

static bool removeWifiNet(size_t idx) {
  if (idx >= g_wifiCount) return false;
  for (size_t i = idx; i + 1 < g_wifiCount; i++) g_wifiNets[i] = g_wifiNets[i + 1];
  g_wifiCount--;
  saveWifiNets();
  return true;
}

static void loadConfigFromNvs() {
  g_apOnly = g_prefs.getBool("ap_only", false);
  g_apSsid = g_prefs.getString("ap_ssid", "HIRAM-ARRAY");
  g_apPass = g_prefs.getString("ap_pass", "");
  g_fleaSrc      = g_prefs.getUChar("fl_src", 0);
  g_fleaOffsetHz = (int16_t)g_prefs.getShort("fl_off", 0);
  g_fleaGain     = constrain((int)g_prefs.getUChar("fl_gain", 24), 1, 127);
  g_fleaAutoCal  = g_prefs.getBool("fl_acal", true);
  g_fleaUrl      = g_prefs.getString("fl_url", "");
  g_wifiCount = 0;
  uint8_t cnt = min((uint8_t)MAX_WIFI_NETS, g_prefs.getUChar("w_cnt", 0));
  for (uint8_t i = 0; i < cnt; i++) {
    char ks[8], kp[8];
    snprintf(ks, sizeof(ks), "w_s%u", (unsigned)i);
    snprintf(kp, sizeof(kp), "w_p%u", (unsigned)i);
    String s = g_prefs.getString(ks, "");
    String p = g_prefs.getString(kp, "");
    if (s.length() > 0 && g_wifiCount < MAX_WIFI_NETS) g_wifiNets[g_wifiCount++] = {s, p};
  }
#if defined(WIFI_NETWORKS)
  if (g_wifiCount == 0) {
    struct StaticCred { const char* s; const char* p; };
    static const StaticCred kDefs[] = WIFI_NETWORKS;
    for (const auto& c : kDefs) {
      if (c.s && c.s[0]) addOrUpdateWifiNet(String(c.s), String(c.p ? c.p : ""), false);
    }
  }
#elif defined(WIFI_SSID) && defined(WIFI_PASS)
  if (g_wifiCount == 0) addOrUpdateWifiNet(String(WIFI_SSID), String(WIFI_PASS), false);
#endif
}

// -----------------------------------------------------------------------------
// Ferrite Link Framing (CRC-16/CCITT-FALSE + COBS + BFP4 Decode)
// -----------------------------------------------------------------------------
static uint16_t crc16_ccitt(const uint8_t* data, size_t len) {
  uint16_t crc = 0xFFFF;
  for (size_t i = 0; i < len; i++) {
    crc ^= (uint16_t)data[i] << 8;
    for (int b = 0; b < 8; b++) crc = (crc & 0x8000) ? ((crc << 1) ^ 0x1021) : (crc << 1);
  }
  return crc;
}

static size_t cobs_encode(const uint8_t* in, size_t len, uint8_t* out) {
  size_t r = 0, w = 1, codeIdx = 0;
  uint8_t code = 1;
  while (r < len) {
    if (in[r] == 0) {
      out[codeIdx] = code;
      code = 1;
      codeIdx = w++;
      r++;
    } else {
      out[w++] = in[r++];
      if (++code == 0xFF) {
        out[codeIdx] = code;
        code = 1;
        codeIdx = w++;
      }
    }
  }
  out[codeIdx] = code;
  return w;
}

static size_t cobs_decode(const uint8_t* in, size_t len, uint8_t* out, size_t outMax) {
  size_t i = 0, o = 0;
  while (i < len) {
    uint8_t code = in[i++];
    if (code == 0) return 0;
    size_t copyLen = (size_t)(code - 1);
    if (i + copyLen > len || o + copyLen > outMax) return 0;
    for (size_t k = 0; k < copyLen; k++) out[o++] = in[i++];
    if (code < 0xFF && i < len) {
      if (o >= outMax) return 0;
      out[o++] = 0;
    }
  }
  return o;
}

static void sendNodeFrame(RadioNode& n, uint8_t ty, const uint8_t* pl, size_t plLen) {
  if (!n.tcp.connected()) return;
  uint8_t body[96];
  if (plLen + 4 > sizeof(body)) return;
  body[0] = ty;
  body[1] = n.seq++;
  if (n.seq == 0) n.seq = 1;
  if (plLen > 0) memcpy(body + 2, pl, plLen);
  uint16_t crc = crc16_ccitt(body, 2 + plLen);
  body[2 + plLen]     = (uint8_t)(crc & 0xFF);
  body[2 + plLen + 1] = (uint8_t)(crc >> 8);
  uint8_t wire[112];
  wire[0] = 0x00;
  size_t enc = cobs_encode(body, 4 + plLen, wire + 1);
  wire[1 + enc] = 0x00;
  n.tcp.write(wire, 2 + enc);
}

static void sendNodeKeepalive(RadioNode& n) {
  if (!n.tcp.connected()) return;
  // subcmd 3: [3, flags, df_01hz_lo, df_01hz_hi, snr_db, ble_rssi_neg]
  // Keeps radio's BT_IDLE_MS (120 s) watchdog alive and updates its Phased Node screen.
  uint8_t flags = (g_calActive ? 2 : 0) | ((g_refLocked || g_calLocked) ? 1 : 0);
  uint8_t snrByte = (uint8_t)constrain((int)roundf(g_refSnrDb), 0, 99);
  int rssiNeg = constrain(-n.bleRssi, 0, 127);
  uint8_t pl[6] = { 3, flags, 0, 0, snrByte, (uint8_t)rssiNeg };
  sendNodeFrame(n, FRAME_PHASED_IQ, pl, sizeof(pl));
  n.lastKeepaliveMs = millis();
}

static void sendNodeTune(RadioNode& n, bool stopFirst = false) {
  if (!n.tcp.connected()) return;
  if (stopFirst) {
    // Give the radio UI/DSP task >=120 ms to process 0x67 [0] (Claim::None) before 0x67 [2]
    // arrives so older firmware (without live rate reconfigure) cleanly switches sample rate.
    uint8_t stopPl[1] = { 0 };
    sendNodeFrame(n, FRAME_PHASED_IQ, stopPl, sizeof(stopPl));
    n.tcp.flush();
    delay(150);
  }
  // subcmd 2: atomic_tune_start(freq_hz, center_hz, rate_hz, agc=1, flags=3 [mute + BFP4])
  uint8_t pl[11];
  pl[0] = 2;
  pl[1] = (uint8_t)(g_freqHz & 0xFF);
  pl[2] = (uint8_t)((g_freqHz >> 8) & 0xFF);
  pl[3] = (uint8_t)((g_freqHz >> 16) & 0xFF);
  pl[4] = (uint8_t)((g_freqHz >> 24) & 0xFF);
  pl[5] = (uint8_t)(g_centerHz & 0xFF);
  pl[6] = (uint8_t)(g_centerHz >> 8);
  pl[7] = (uint8_t)(g_rateHz & 0xFF);
  pl[8] = (uint8_t)(g_rateHz >> 8);
  pl[9] = 1; // Fixed AGC
  pl[10] = 3; // bit0=mute, bit1=BFP4
  sendNodeFrame(n, FRAME_PHASED_IQ, pl, sizeof(pl));
  n.tuned = true;
  n.lastKeepaliveMs = millis();
}

static void saveFleaConfigToNvs() {
  g_prefs.putUChar("fl_src", g_fleaSrc);
  g_prefs.putShort("fl_off", g_fleaOffsetHz);
  g_prefs.putUChar("fl_gain", g_fleaGain);
  g_prefs.putBool("fl_acal", g_fleaAutoCal);
  g_prefs.putString("fl_url", g_fleaUrl);
}

static bool sendHttpBeaconCmd(const String& urlStr, uint32_t freqHz, bool on, uint8_t gain) {
  if (!urlStr.startsWith("http://")) return false;
  String rest = urlStr.substring(7);
  int slash = rest.indexOf('/');
  String hostPort = (slash >= 0) ? rest.substring(0, slash) : rest;
  String path = (slash >= 0) ? rest.substring(slash) : "/api/beacon";
  int colon = hostPort.indexOf(':');
  String host = (colon >= 0) ? hostPort.substring(0, colon) : hostPort;
  uint16_t port = (colon >= 0) ? (uint16_t)hostPort.substring(colon + 1).toInt() : 80;
  if (!host.length() || !port) return false;
  WiFiClient cli;
  if (!cli.connect(host.c_str(), port, 500)) return false;
  String body = "on=" + String(on ? 1 : 0) + "&freq=" + String((unsigned long)freqHz) + "&gain=" + String((unsigned)gain);
  cli.print("POST " + path + " HTTP/1.1\r\nHost: " + host + "\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: "
            + String(body.length()) + "\r\nConnection: close\r\n\r\n" + body);
  uint32_t t0 = millis();
  while (cli.connected() && !cli.available() && millis() - t0 < 400) delay(5);
  cli.stop();
  return true;
}

static void stopFleaBeacon() {
  if (g_fleaSrc >= 1 && g_fleaSrc <= MAX_NODES) {
    RadioNode& n = g_nodes[g_fleaSrc - 1];
    if (n.active && n.tcp.connected()) {
      uint8_t pl[2] = { 8, 0 }; // PHASED_IQ subcmd 8 stop
      sendNodeFrame(n, FRAME_PHASED_IQ, pl, sizeof(pl));
    }
  } else if (g_fleaSrc == 7 && g_fleaUrl.length()) {
    sendHttpBeaconCmd(g_fleaUrl, g_freqHz, false, 0);
  }
  g_fleaTxOn = false;
  g_fleaTxEndsMs = 0;
  g_fleaStatus = "Off";
}

static bool startFleaBeacon(uint32_t maxSec = 15) {
  if (g_fleaSrc == 0) {
    g_fleaStatus = "External / Off";
    return false;
  }
  int64_t f64 = (int64_t)g_freqHz + (int64_t)g_centerHz + (int64_t)g_fleaOffsetHz;
  uint32_t txHz = (uint32_t)max((int64_t)100000, min((int64_t)520000000, f64));
  if (g_fleaSrc >= 1 && g_fleaSrc <= MAX_NODES) {
    RadioNode& n = g_nodes[g_fleaSrc - 1];
    if (!n.active || !n.tcp.connected()) {
      g_fleaStatus = "Node R" + String((unsigned)g_fleaSrc) + " offline";
      return false;
    }
    if (txHz < 18000000UL) {
      g_fleaStatus = "RT-950 Flea >=18 MHz (use Si5351/HackRF for <18 MHz)";
      return false;
    }
    // PHASED_IQ subcmd 8: [8, freq_u32_le, m=0, gain, pa=0, flags=2 (FLEA 0V)]
    uint8_t pl[9];
    pl[0] = 8;
    pl[1] = (uint8_t)(txHz & 0xFF);
    pl[2] = (uint8_t)((txHz >> 8) & 0xFF);
    pl[3] = (uint8_t)((txHz >> 16) & 0xFF);
    pl[4] = (uint8_t)((txHz >> 24) & 0xFF);
    pl[5] = 0;
    pl[6] = constrain((int)g_fleaGain, 1, 127);
    pl[7] = 0;    // PA = 0V (hardware safe)
    pl[8] = 0x02; // bit1 = FLEA 0V
    sendNodeFrame(n, FRAME_PHASED_IQ, pl, sizeof(pl));
    g_fleaTxOn = true;
    g_fleaTxEndsMs = millis() + min((uint32_t)30, max((uint32_t)2, maxSec)) * 1000UL;
    g_fleaStatus = "Flea 0V ON (R" + String((unsigned)g_fleaSrc) + " @ " + String((double)txHz / 1e6, 6) + " MHz)";
    return true;
  } else if (g_fleaSrc == 7 && g_fleaUrl.length()) {
    if (sendHttpBeaconCmd(g_fleaUrl, txHz, true, g_fleaGain)) {
      g_fleaTxOn = true;
      g_fleaTxEndsMs = millis() + min((uint32_t)30, max((uint32_t)2, maxSec)) * 1000UL;
      g_fleaStatus = "External Beacon ON @ " + String((double)txHz / 1e6, 6) + " MHz";
      return true;
    }
    g_fleaStatus = "Beacon URL unreachable";
    return false;
  }
  return false;
}

static void retuneAllNodes(uint32_t newFreqHz, bool stopFirst = false) {
  uint32_t prevFreq = g_freqHz;
  g_freqHz = constrain(newFreqHz, 100000UL, 500000000UL);
  if (g_calLocked && abs((int64_t)g_freqHz - (int64_t)g_calFreqHz) > 250000LL) {
    g_calLocked = false;
    g_calStatus = "Auto-Cal: Band changed (re-cal)";
  }
  (void)prevFreq;
  for (size_t i = 0; i < MAX_NODES; i++) {
    if (g_nodes[i].active && g_nodes[i].tcp.connected()) {
      g_nodes[i].hasPrevSeq = false;
      sendNodeTune(g_nodes[i], stopFirst);
    }
  }
}

static inline int8_t sext4(uint8_t nib) {
  int8_t v = (int8_t)(nib & 0x0F);
  return (v >= 8) ? (v - 16) : v;
}

static void handleNodeDecodedFrame(RadioNode& n, const uint8_t* dec, size_t decLen) {
  if (decLen < 5) return;
  uint16_t gotCrc = (uint16_t)dec[decLen - 2] | ((uint16_t)dec[decLen - 1] << 8);
  if (crc16_ccitt(dec, decLen - 2) != gotCrc) return;

  // Event frame: dec[0]==0x51, dec[2]==0x67, dec[3..79]==76-byte IqPacket/BFP4
  if (dec[0] == FRAME_EVENT && dec[2] == FRAME_PHASED_IQ && decLen >= 3 + IQ_PACKET_BYTES + 2) {
    const uint8_t* p = dec + 3;
    uint16_t seq      = (uint16_t)p[0] | ((uint16_t)p[1] << 8);
    uint16_t rateWord = (uint16_t)p[8] | ((uint16_t)p[9] << 8);
    uint16_t flags    = (uint16_t)p[10] | ((uint16_t)p[11] << 8);

    if (n.hasPrevSeq) {
      uint16_t expected = (uint16_t)(n.prevSeq + 1);
      if (seq != expected) {
        uint16_t gap = (uint16_t)(seq - expected);
        if (gap < 100) n.drops += gap;
      }
    }
    n.prevSeq = seq;
    n.hasPrevSeq = true;
    n.packets++;
    n.lastPktMs = millis();
    n.pntFix  = (uint8_t)(flags & 0x03);
    n.battPct = (uint8_t)(((flags >> 12) & 0x0F) * 100 / 15);

    float sumSq = 0.0f;
    size_t count = 0;
    if (rateWord & 0x8000) {
      // 64-sample BFP4
      int sc = (int)((rateWord >> 8) & 0x7F);
      if (sc < 1) sc = 1;
      for (size_t k = 0; k < 64; k++) {
        uint8_t b = p[12 + k];
        int qi = sext4(b >> 4);
        int qq = sext4(b & 0x0F);
        int ri = (qi * sc + (qi >= 0 ? 3 : -3)) / 7;
        int rq = (qq * sc + (qq >= 0 ? 3 : -3)) / 7;
        float fi = constrain(ri, -127, 127) / 127.0f;
        float fq = constrain(rq, -127, 127) / 127.0f;
        n.iqPush(Cf32(fi, fq));
        sumSq += fi * fi + fq * fq;
      }
      count = 64;
    } else {
      // 32-sample uncompressed 8-bit
      for (size_t k = 0; k < 32; k++) {
        float fi = ((int8_t)p[12 + 2 * k]) / 127.0f;
        float fq = ((int8_t)p[12 + 2 * k + 1]) / 127.0f;
        n.iqPush(Cf32(fi, fq));
        sumSq += fi * fi + fq * fq;
      }
      count = 32;
    }
    if (count > 0) n.rms = sqrtf(sumSq / (float)count);
  } else if (dec[0] == (FRAME_INFO | 0x80) && dec[2] == 0 && decLen >= 5 + 14) {
    size_t plLen = decLen - 5;
    const uint8_t* u = dec + 3 + (plLen - 14);
    static const char B32[] = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    char id[6];
    for (int i = 0; i < 5; i++) {
      uint8_t v = 0;
      for (int k = 0; k < 5; k++) {
        int nb = 5 * i + k;
        uint8_t on = (nb < 96 && (u[nb / 8] & (0x80 >> (nb % 8)))) ? 1 : 0;
        v = (uint8_t)((v << 1) | on);
      }
      id[i] = B32[v & 0x1F];
    }
    id[5] = '\0';
    n.uid = String(id);
  }
}

// -----------------------------------------------------------------------------
// UDP :9501 Node Auto-Discovery & TCP :9500 Polling
// -----------------------------------------------------------------------------
static int upsertDiscoveredNode(const String& ip, uint16_t port, const String& host,
                                const String& uid, const String& bleMac, bool bleReady,
                                uint32_t rate, int bleRssi) {
  for (size_t i = 0; i < MAX_NODES; i++) {
    if (g_nodes[i].active && g_nodes[i].ip == ip && g_nodes[i].port == port) {
      g_nodes[i].host = host;
      if (uid.length()) g_nodes[i].uid = uid;
      g_nodes[i].bleMac = bleMac;
      g_nodes[i].bleReady = bleReady;
      g_nodes[i].bleRate = rate;
      g_nodes[i].bleRssi = bleRssi;
      g_nodes[i].lastBeaconMs = millis();
      return (int)i;
    }
  }
  for (size_t i = 0; i < MAX_NODES; i++) {
    if (!g_nodes[i].active) {
      g_nodes[i] = RadioNode();
      g_nodes[i].active = true;
      g_nodes[i].ip = ip;
      g_nodes[i].port = port;
      g_nodes[i].host = host;
      g_nodes[i].uid = uid;
      g_nodes[i].bleMac = bleMac;
      g_nodes[i].bleReady = bleReady;
      g_nodes[i].bleRate = rate;
      g_nodes[i].bleRssi = bleRssi;
      g_nodes[i].lastBeaconMs = millis();
      g_nodes[i].nextReconnMs = millis() + 200;
      Serial.printf("[NODE] Discovered R%u: %s:%u (%s uid=%s rate=%u)\n",
                    (unsigned)(i + 1), ip.c_str(), port, host.c_str(), uid.c_str(), (unsigned)rate);
      return (int)i;
    }
  }
  return -1;
}

static String urlEncode(const String& s) {
  static const char HEXC[] = "0123456789ABCDEF";
  String out;
  out.reserve(s.length() * 2);
  for (size_t i = 0; i < s.length(); i++) {
    uint8_t c = (uint8_t)s[i];
    if (isalnum(c) || c == '-' || c == '_' || c == '.' || c == '~') {
      out += (char)c;
    } else {
      out += '%';
      out += HEXC[(c >> 4) & 0x0F];
      out += HEXC[c & 0x0F];
    }
  }
  return out;
}

// Push one Wi-Fi credential to a XIAO Node Bridge over HTTP POST /api/wifi
static bool pushWifiCredToNode(const String& ip, const String& ssid, const String& pass, bool defer) {
  WiFiClient cli;
  if (!cli.connect(ip.c_str(), HTTP_UI_PORT, 600)) {
    Serial.printf("[FLEET] Could not reach node HTTP %s:80\n", ip.c_str());
    return false;
  }
  String body = "ssid=" + urlEncode(ssid) + "&pass=" + urlEncode(pass);
  if (defer) body += "&defer=1";
  String req = "POST /api/wifi HTTP/1.1\r\n"
               "Host: " + ip + "\r\n"
               "Content-Type: application/x-www-form-urlencoded\r\n"
               "Content-Length: " + String(body.length()) + "\r\n"
               "Connection: close\r\n\r\n" + body;
  cli.print(req);
  uint32_t t0 = millis();
  while (cli.connected() && !cli.available() && millis() - t0 < 800) delay(5);
  bool ok = false;
  if (cli.available()) {
    String statusLine = cli.readStringUntil('\n');
    ok = (statusLine.indexOf("200") >= 0);
  }
  cli.stop();
  return ok;
}

// Push all saved Hub Wi-Fi profiles (preferring currently connected STA SSID first!) to one node
static bool provisionNodeWithHubWifi(const String& ip, const String& hostLabel) {
  if (g_wifiCount == 0) return false;
  String activeSsid = (!g_apMode && WiFi.status() == WL_CONNECTED) ? WiFi.SSID() : String("");
  bool anyOk = false;

  // Send non-active saved networks first (with defer=1), then active/primary network last (triggers reconnect)
  int primaryIdx = 0;
  for (size_t i = 0; i < g_wifiCount; i++) {
    if (activeSsid.length() && g_wifiNets[i].ssid == activeSsid) {
      primaryIdx = (int)i;
      break;
    }
  }
  // Push primary network first in priority list if node has multiple slots, or push in priority order
  for (size_t i = 0; i < g_wifiCount; i++) {
    bool isLast = (i + 1 == g_wifiCount);
    if (pushWifiCredToNode(ip, g_wifiNets[i].ssid, g_wifiNets[i].pass, !isLast)) {
      anyOk = true;
    }
    delay(60);
  }
  if (!anyOk && primaryIdx >= 0 && (size_t)primaryIdx < g_wifiCount) {
    anyOk = pushWifiCredToNode(ip, g_wifiNets[primaryIdx].ssid, g_wifiNets[primaryIdx].pass, false);
  }
  if (anyOk) {
    Serial.printf("[ADOPT] Provisioned %s (%s) with %u Wi-Fi network(s)!\n",
                  hostLabel.c_str(), ip.c_str(), (unsigned)g_wifiCount);
  }
  return anyOk;
}

// Push a newly added Wi-Fi network to all currently discovered nodes before Hub switches
static void syncNewWifiToAllNodes(const String& ssid, const String& pass) {
  size_t pushed = 0;
  for (size_t i = 0; i < MAX_NODES; i++) {
    if (!g_nodes[i].active) continue;
    if (pushWifiCredToNode(g_nodes[i].ip, ssid, pass, false)) {
      pushed++;
      Serial.printf("[FLEET] Synced Wi-Fi '%s' -> R%u (%s)\n",
                    ssid.c_str(), (unsigned)(i + 1), g_nodes[i].ip.c_str());
    }
  }
  if (pushed > 0) delay(250);
}

static void startAdoptMode(uint32_t durationSec = 60) {
  if (g_apMode || WiFi.status() != WL_CONNECTED || g_wifiCount == 0) {
    g_adoptLastMsg = "Connect Hub to a Wi-Fi network first";
    return;
  }
  int ch = WiFi.channel();
  if (ch < 1 || ch > 13) ch = 6;
  WiFi.mode(WIFI_AP_STA);
  if (g_apPass.length() >= 8) {
    WiFi.softAP(g_apSsid.c_str(), g_apPass.c_str(), ch, 0, 8);
  } else {
    WiFi.softAP(g_apSsid.c_str(), nullptr, ch, 0, 8);
  }
  g_adoptActive = true;
  g_adoptEndsMs = millis() + durationSec * 1000UL;
  g_adoptCount = 0;
  for (size_t i = 0; i < 8; i++) { g_adoptedIps[i] = ""; g_adoptedAtMs[i] = 0; }
  g_adoptLastMsg = "Broadcasting " + g_apSsid + " (ch " + String(ch) + ") for " + String(durationSec) + "s...";
  Serial.printf("[ADOPT] Started WIFI_AP_STA Adopt Mode on '%s' ch=%d (%us)\n",
                g_apSsid.c_str(), ch, (unsigned)durationSec);
}

static void stopAdoptMode() {
  if (!g_adoptActive) return;
  g_adoptActive = false;
  WiFi.softAPdisconnect(true);
  if (!g_apMode) {
    WiFi.mode(WIFI_STA);
  }
  g_adoptLastMsg = "Finished (" + String((unsigned)g_adoptCount) + " node(s) adopted)";
  Serial.printf("[ADOPT] %s\n", g_adoptLastMsg.c_str());
}

static bool recentlyAdoptedIp(const String& ip) {
  uint32_t now = millis();
  for (size_t i = 0; i < 8; i++) {
    if (g_adoptedIps[i] == ip && (now - g_adoptedAtMs[i] < 12000)) return true;
  }
  return false;
}

static void markAdoptedIp(const String& ip) {
  g_adoptedIps[g_adoptedSlot] = ip;
  g_adoptedAtMs[g_adoptedSlot] = millis();
  g_adoptedSlot = (g_adoptedSlot + 1) % 8;
}

static void pollUdpBeacons() {
  int pktSize = g_udp.parsePacket();
  while (pktSize > 0) {
    char buf[512];
    int n = g_udp.read(buf, min((int)sizeof(buf) - 1, pktSize));
    if (n > 0) {
      buf[n] = '\0';
      String j(buf);
      if (j.indexOf("\"type\":\"hiram-node\"") >= 0) {
        String ip, host, uid, ble;
        long port = DEFAULT_NODE_TCP_PORT, rate = 9600, rssi = -127;
        bool ready = false;
        extractJsonStr(j, "ip", ip);
        if (ip.length() == 0) ip = g_udp.remoteIP().toString();
        extractJsonStr(j, "host", host);
        extractJsonStr(j, "uid", uid);
        extractJsonStr(j, "ble", ble);
        extractJsonInt(j, "port", port);
        extractJsonInt(j, "rate", rate);
        extractJsonInt(j, "ble_rssi", rssi);
        extractJsonBool(j, "ble_ready", ready);

        // If Adopt Mode is active and this beacon came from our temporary 192.168.4.x AP subnet,
        // provision the node with the Hub's Wi-Fi list so it migrates over to the STA network!
        if (g_adoptActive && ip.startsWith("192.168.4.")) {
          if (!recentlyAdoptedIp(ip)) {
            markAdoptedIp(ip);
            String label = host.length() ? host : ip;
            if (provisionNodeWithHubWifi(ip, label)) {
              g_adoptCount++;
              g_adoptLastMsg = "Adopted " + label + " (" + uid + ") -> moving to " + WiFi.SSID();
            }
          }
        } else {
          upsertDiscoveredNode(ip, (uint16_t)port, host, uid, ble, ready, (uint32_t)rate, (int)rssi);
        }
      }
    }
    pktSize = g_udp.parsePacket();
  }
}

static void pollNodes() {
  uint32_t now = millis();
  for (size_t i = 0; i < MAX_NODES; i++) {
    RadioNode& n = g_nodes[i];
    if (!n.active) continue;

    if (!n.tcp.connected()) {
      n.tuned = false;
      if ((int32_t)(now - n.nextReconnMs) >= 0) {
        n.nextReconnMs = now + 4000;
        if (n.tcp.connect(n.ip.c_str(), n.port, 350)) {
          n.tcp.setNoDelay(true);
          n.rxAccLen = 0;
          n.hasPrevSeq = false;
          n.lastPktMs = now;
          n.lastKeepaliveMs = now;
          n.iqClear();
          // Stop any leftover radio stream first so BT_OUT drains before HELLO/INFO/tune
          uint8_t stopPl[1] = { 0 };
          sendNodeFrame(n, FRAME_PHASED_IQ, stopPl, sizeof(stopPl));
          n.tcp.flush();
          delay(150);
          static const uint8_t helloPl[] = {1, 0, 0, 0, 0, 0, 0, 0, 0, 'h', 'u', 'b'};
          sendNodeFrame(n, FRAME_HELLO, helloPl, sizeof(helloPl));
          delay(80);
          sendNodeFrame(n, FRAME_INFO, nullptr, 0);
          delay(80);
          sendNodeTune(n, false);
          Serial.printf("[NODE] Connected TCP R%u (%s:%u) and started %u sps BFP4 I/Q\n",
                        (unsigned)(i + 1), n.ip.c_str(), n.port, (unsigned)g_rateHz);
        }
      }
      continue;
    }

    // Periodic 25s telemetry keepalive (well inside radio's BT_IDLE_MS = 120 s timeout)
    if (n.tuned && (now - n.lastKeepaliveMs >= 25000)) {
      sendNodeKeepalive(n);
    }

    // Auto-heal half-open TCP or stalled radio stream (no IQ packets for 7 s)
    if (n.tuned && (now - n.lastPktMs > 7000)) {
      Serial.printf("[NODE] R%u (%s) stalled >7s — reconnecting TCP...\n",
                    (unsigned)(i + 1), n.ip.c_str());
      n.tcp.stop();
      n.tuned = false;
      n.nextReconnMs = now + 500;
      continue;
    }

    int avail = n.tcp.available();
    size_t budget = 2048;
    while (avail > 0 && budget > 0) {
      uint8_t tmp[256];
      int got = n.tcp.read(tmp, min((int)min((size_t)sizeof(tmp), budget), avail));
      if (got <= 0) break;
      budget -= (size_t)got;
      for (int k = 0; k < got; k++) {
        uint8_t b = tmp[k];
        if (b == 0x00) {
          if (n.rxAccLen > 0) {
            uint8_t dec[200];
            size_t decLen = cobs_decode(n.rxAcc, n.rxAccLen, dec, sizeof(dec));
            if (decLen >= 5) handleNodeDecodedFrame(n, dec, decLen);
          }
          n.rxAccLen = 0;
        } else if (n.rxAccLen < sizeof(n.rxAcc)) {
          n.rxAcc[n.rxAccLen++] = b;
        } else {
          n.rxAccLen = 0;
        }
      }
      avail = n.tcp.available();
    }
  }
}

static size_t countLiveConnectedNodes() {
  size_t c = 0;
  for (size_t i = 0; i < MAX_NODES; i++) {
    if (g_nodes[i].active && g_nodes[i].tcp.connected()) c++;
  }
  return c;
}

// -----------------------------------------------------------------------------
// Real-Time Phased-Array DSP Engine (Manual, MVDR, Steer+Null, MRC, DAS)
// -----------------------------------------------------------------------------
static void resetDspState() {
  for (size_t k = 0; k < FFT_N; k++) {
    g_hannWin[k] = 0.5f * (1.0f - cosf(2.0f * PI_F * (float)k / (float)(FFT_N - 1)));
    g_histRaw[k] = Cf32(0.0f, 0.0f);
    g_histOut[k] = Cf32(0.0f, 0.0f);
    g_specRawDb[k] = -95;
    g_specOutDb[k] = -95;
  }
  for (size_t b = 0; b < 72; b++) { g_patDb[b] = -20; g_rdfNorm[b] = 0; }
  for (size_t b = 0; b < 19; b++) { g_elPatDb[b] = -20; g_elRdfNorm[b] = 0; }
  for (size_t i = 0; i < MAX_NODES; i++) {
    g_calW[i]    = Cf32(1.0f, 0.0f);
    g_calAcc[i]  = Cf32(0.0f, 0.0f);
    g_mrcAcc[i]  = Cf32(1.0f, 0.0f);
    g_weights[i] = (i == 0) ? Cf32(1.0f, 0.0f) : Cf32(0.0f, 0.0f);
    for (size_t j = 0; j < MAX_NODES; j++) {
      g_covR[i][j] = (i == j) ? Cf32(1e-3f, 0.0f) : Cf32(0.0f, 0.0f);
    }
  }
}

// Element coordinates (East, North, Up in meters) for Line or Polygon geometry
static void getElementPos(size_t idx, size_t nAnt, float& ex, float& ey, float& ez) {
  ez = 0.0f;
  if (g_layout == LAYOUT_LINE || nAnt <= 2) {
    float center = 0.5f * (float)(nAnt - 1);
    ex = ((float)idx - center) * g_spacingM;
    ey = 0.0f;
  } else {
    float r = g_spacingM / (2.0f * sinf(PI_F / (float)nAnt));
    float ang = 2.0f * PI_F * (float)idx / (float)nAnt;
    ex = r * cosf(ang);
    ey = r * sinf(ang);
  }
}

// Compute steering vector a(az, el) for nAnt elements
static void steeringVector(size_t nAnt, float azDeg, float elDeg, Cf32* aOut) {
  float lam = C_LIGHT / max(100000.0f, (float)g_freqHz);
  float az  = azDeg * PI_F / 180.0f;
  float el  = g_mode3d ? (elDeg * PI_F / 180.0f) : 0.0f;
  float kx  = sinf(az) * cosf(el);
  float ky  = cosf(az) * cosf(el);
  float kz  = sinf(el);
  for (size_t i = 0; i < nAnt; i++) {
    float ex, ey, ez;
    getElementPos(i, nAnt, ex, ey, ez);
    float phase = 2.0f * PI_F * (kx * ex + ky * ey + kz * ez) / lam;
    aOut[i] = Cf32::fromPolar(1.0f, phase);
  }
}

// Solve linear system A * x = b for small N×N complex Hermitian positive-definite A (Gauss-Jordan)
static bool solveComplexLinear(size_t n, Cf32 A[MAX_NODES][MAX_NODES], Cf32 b[MAX_NODES], Cf32 x[MAX_NODES]) {
  Cf32 M[MAX_NODES][MAX_NODES + 1];
  for (size_t i = 0; i < n; i++) {
    for (size_t j = 0; j < n; j++) M[i][j] = A[i][j];
    M[i][n] = b[i];
  }
  for (size_t col = 0; col < n; col++) {
    size_t piv = col;
    float best = M[col][col].norm2();
    for (size_t r = col + 1; r < n; r++) {
      float v = M[r][col].norm2();
      if (v > best) { best = v; piv = r; }
    }
    if (best < 1e-14f) return false;
    if (piv != col) {
      for (size_t c = col; c <= n; c++) {
        Cf32 t = M[col][c]; M[col][c] = M[piv][c]; M[piv][c] = t;
      }
    }
    Cf32 invP = M[col][col].conj() * (1.0f / M[col][col].norm2());
    for (size_t c = col; c <= n; c++) M[col][c] = M[col][c] * invP;
    for (size_t r = 0; r < n; r++) {
      if (r == col) continue;
      Cf32 f = M[r][col];
      for (size_t c = col; c <= n; c++) M[r][c] = M[r][c] - f * M[col][c];
    }
  }
  for (size_t i = 0; i < n; i++) x[i] = M[i][n];
  return true;
}

static inline float simRandGauss() {
  // Fast LCG sum-of-uniforms approx Gaussian
  float acc = 0.0f;
  for (int i = 0; i < 4; i++) {
    g_simSeed = g_simSeed * 1664525UL + 1013904223UL;
    acc += ((float)((g_simSeed >> 16) & 0xFFFF) / 32768.0f) - 1.0f;
  }
  return acc * 0.5f;
}

// Forward declarations for TCI streaming
static void tciPushAudio(const float* mono, size_t n);
static void tciPushIq(const Cf32* iq, size_t n);
static void tciBroadcastText(const String& line);

static void stepDspBlock() {
  size_t liveIdx[MAX_NODES];
  size_t liveN = 0;
  if (!g_forceSim) {
    for (size_t i = 0; i < MAX_NODES; i++) {
      if (g_nodes[i].active && g_nodes[i].tcp.connected()) {
        liveIdx[liveN++] = i;
      }
    }
  }

  bool usingSim = (liveN == 0);
  size_t nAnt = usingSim ? 4 : liveN;

  Cf32 xBlk[MAX_NODES][DSP_BLOCK_N];
  if (usingSim) {
    // Rate-limit simulator to 1000 sps (32 samples every 32 ms)
    uint32_t now = millis();
    if (now - g_lastDspMs < 32) return;
    g_lastDspMs = now;

    Cf32 aSig[MAX_NODES], aQrm[MAX_NODES];
    steeringVector(nAnt, 45.0f, 15.0f, aSig);
    steeringVector(nAnt, 155.0f, 0.0f, aQrm);
    float dSig = 2.0f * PI_F * 120.0f / (float)g_rateHz;
    float dQrm = 2.0f * PI_F * (-210.0f) / (float)g_rateHz;
    for (size_t k = 0; k < DSP_BLOCK_N; k++) {
      Cf32 s = Cf32::fromPolar(0.22f, g_simPhaseSig);
      Cf32 q = Cf32::fromPolar(0.45f, g_simPhaseQrm);
      g_simPhaseSig += dSig; if (g_simPhaseSig > 2.0f * PI_F) g_simPhaseSig -= 2.0f * PI_F;
      g_simPhaseQrm += dQrm; if (g_simPhaseQrm > 2.0f * PI_F) g_simPhaseQrm -= 2.0f * PI_F;
      for (size_t i = 0; i < nAnt; i++) {
        xBlk[i][k] = aSig[i] * s + aQrm[i] * q + Cf32(simRandGauss() * 0.04f, simRandGauss() * 0.04f);
      }
    }
  } else {
    // Wait until every connected live node has at least DSP_BLOCK_N samples ready
    for (size_t i = 0; i < nAnt; i++) {
      if (g_nodes[liveIdx[i]].iqAvail() < DSP_BLOCK_N) return;
    }
    for (size_t i = 0; i < nAnt; i++) {
      RadioNode& rn = g_nodes[liveIdx[i]];
      for (size_t k = 0; k < DSP_BLOCK_N; k++) {
        xBlk[i][k] = rn.iqPop();
      }
    }
  }

  // Apply static calibration weights to input samples
  for (size_t i = 0; i < nAnt; i++) {
    for (size_t k = 0; k < DSP_BLOCK_N; k++) {
      xBlk[i][k] = xBlk[i][k] * g_calW[i];
    }
  }

  // If calibration is running, accumulate cross-correlation vs element 0 for 256 samples (~256 ms)
  if (g_calActive) {
    for (size_t k = 0; k < DSP_BLOCK_N; k++) {
      Cf32 ref = xBlk[0][k];
      for (size_t i = 0; i < nAnt; i++) {
        g_calAcc[i] = g_calAcc[i] + xBlk[i][k] * ref.conj();
      }
    }
    g_calSamples += DSP_BLOCK_N;
    if (g_calSamples >= 256) {
      g_calW[0] = Cf32(1.0f, 0.0f);
      for (size_t i = 1; i < nAnt; i++) {
        float mag = g_calAcc[i].abs();
        if (mag > 1e-6f) {
          // Rotate element i to align phase with element 0
          g_calW[i] = g_calW[i] * Cf32::fromPolar(1.0f, -g_calAcc[i].arg());
        }
      }
      g_calActive = false;
      g_calLocked = (nAnt >= 2);
      g_calFreqHz = g_freqHz;
      if (g_fleaTxOn && g_fleaAutoCal) stopFleaBeacon();
      g_calStatus = "Auto-Cal: Locked (" + String((unsigned)nAnt) + " nodes)";
      Serial.printf("[DSP] %s\n", g_calStatus.c_str());
      tciBroadcastText("hiram_cal:idle," + sanitizeTci(g_calStatus) + ";");
    }
  }

  // Update exponential covariance matrix R and MRC correlation vector
  const float alpha = 0.08f;
  for (size_t i = 0; i < nAnt; i++) {
    for (size_t j = 0; j < nAnt; j++) {
      Cf32 acc(0.0f, 0.0f);
      for (size_t k = 0; k < DSP_BLOCK_N; k++) acc = acc + xBlk[i][k] * xBlk[j][k].conj();
      acc = acc * (1.0f / (float)DSP_BLOCK_N);
      g_covR[i][j] = g_covR[i][j] * (1.0f - alpha) + acc * alpha;
    }
  }

  // Estimate live cross-channel coherence (|R_01| / sqrt(R_00 * R_11)) -> ref SNR & beacon lock
  if (nAnt >= 2) {
    float p00 = max(1e-9f, g_covR[0][0].re);
    float p11 = max(1e-9f, g_covR[1][1].re);
    float coh = constrain(g_covR[0][1].abs() / sqrtf(p00 * p11), 0.0f, 0.9995f);
    g_coherence = 0.85f * g_coherence + 0.15f * coh;
    float snrLin = g_coherence / max(1e-4f, 1.0f - g_coherence);
    g_refSnrDb = constrain(10.0f * log10f(max(0.1f, snrLin)), -10.0f, 35.0f);
    g_refLocked = (g_fleaTxOn && g_refSnrDb >= 5.0f) || (g_calLocked && g_refSnrDb >= 6.0f);
  } else {
    g_coherence = 0.0f;
    g_refSnrDb = 0.0f;
    g_refLocked = false;
  }

  // Compute beamformer weights g_weights[0..nAnt]
  Cf32 steerA[MAX_NODES];
  steeringVector(nAnt, g_steerAzDeg, g_steerElDeg, steerA);

  switch (g_mode) {
    case MODE_RADIO_A:
      for (size_t i = 0; i < nAnt; i++) g_weights[i] = (i == 0) ? Cf32(1.0f, 0.0f) : Cf32(0.0f, 0.0f);
      break;
    case MODE_RADIO_B:
      for (size_t i = 0; i < nAnt; i++) g_weights[i] = (i == min((size_t)1, nAnt - 1)) ? Cf32(1.0f, 0.0f) : Cf32(0.0f, 0.0f);
      break;
    case MODE_MANUAL: {
      float gLin = powf(10.0f, g_manualGainDb / 20.0f);
      float ph = g_manualPhase * PI_F / 180.0f;
      g_weights[0] = Cf32(1.0f, 0.0f);
      for (size_t i = 1; i < nAnt; i++) {
        g_weights[i] = Cf32::fromPolar(gLin / (float)(nAnt - 1), ph * (float)i);
      }
      break;
    }
    case MODE_MRC_AZ: {
      float invN = 1.0f / (float)nAnt;
      for (size_t i = 0; i < nAnt; i++) g_weights[i] = steerA[i] * invN;
      break;
    }
    case MODE_MRC_CURSOR: {
      // SNR-maximizing blind MRC: align each element coherently to element 0 weighted by amplitude
      g_mrcAcc[0] = Cf32(1.0f, 0.0f);
      float normSum = 1.0f;
      for (size_t i = 1; i < nAnt; i++) {
        Cf32 c = g_covR[i][0];
        g_mrcAcc[i] = g_mrcAcc[i] * 0.85f + c * 0.15f;
        normSum += g_mrcAcc[i].abs();
      }
      float invNorm = 1.0f / max(1e-4f, normSum);
      for (size_t i = 0; i < nAnt; i++) g_weights[i] = g_mrcAcc[i] * invNorm;
      break;
    }
    case MODE_AUTO_NULL:
    case MODE_STEER_NULL: {
      // MVDR: w = R^{-1} a / (a^H R^{-1} a) with diagonal loading
      Cf32 A[MAX_NODES][MAX_NODES];
      Cf32 b[MAX_NODES], sol[MAX_NODES];
      float tr = 0.0f;
      for (size_t i = 0; i < nAnt; i++) tr += g_covR[i][i].re;
      float diagLoad = max(1e-4f, 0.02f * tr / (float)nAnt);
      for (size_t i = 0; i < nAnt; i++) {
        for (size_t j = 0; j < nAnt; j++) A[i][j] = g_covR[i][j];
        A[i][i].re += diagLoad;
        b[i] = (g_mode == MODE_STEER_NULL) ? steerA[i] : ((i == 0) ? Cf32(1.0f, 0.0f) : Cf32(0.0f, 0.0f));
      }
      if (solveComplexLinear(nAnt, A, b, sol)) {
        Cf32 denom(0.0f, 0.0f);
        for (size_t i = 0; i < nAnt; i++) denom = denom + b[i].conj() * sol[i];
        float dMag = max(1e-6f, denom.re);
        for (size_t i = 0; i < nAnt; i++) g_weights[i] = sol[i] * (1.0f / dMag);
      } else {
        for (size_t i = 0; i < nAnt; i++) g_weights[i] = steerA[i] * (1.0f / (float)nAnt);
      }
      break;
    }
  }

  // Combine block: y[k] = sum_i conj(w_i) * x_i[k]
  Cf32 yBlk[DSP_BLOCK_N];
  float pRaw = 0.0f, pOut = 0.0f;
  for (size_t k = 0; k < DSP_BLOCK_N; k++) {
    Cf32 y(0.0f, 0.0f);
    for (size_t i = 0; i < nAnt; i++) {
      y = y + g_weights[i].conj() * xBlk[i][k];
    }
    yBlk[k] = y;
    g_histRaw[g_histPos] = xBlk[0][k];
    g_histOut[g_histPos] = y;
    g_histPos = (g_histPos + 1) % FFT_N;
    pRaw += xBlk[0][k].norm2();
    pOut += y.norm2();
  }
  g_lastNAnt = nAnt;
  pRaw = max(1e-9f, pRaw / (float)DSP_BLOCK_N);
  pOut = max(1e-9f, pOut / (float)DSP_BLOCK_N);
  g_floorDeltaDb = 0.85f * g_floorDeltaDb + 0.15f * (10.0f * log10f(pOut / pRaw));
  g_smeterDbm    = 0.80f * g_smeterDbm + 0.20f * constrain(10.0f * log10f(pOut) - 45.0f, -135.0f, -10.0f);

  // Forward complex baseband I/Q to any subscribed TCI IQ clients
  tciPushIq(yBlk, DSP_BLOCK_N);

  // Demodulate baseband (mix up to 700 Hz audio pitch) and linear-interpolate to 48 kHz for TCI Audio
  bool anyAudio = false;
  for (size_t c = 0; c < MAX_TCI_CLIENTS; c++) {
    if (g_tci[c].active && g_tci[c].handshaked && g_tci[c].audioOn) { anyAudio = true; break; }
  }
  if (anyAudio) {
    float targetGain = 0.25f / max(0.02f, sqrtf(pOut));
    targetGain = constrain(targetGain, 0.1f, 8.0f);
    g_agcGain = 0.9f * g_agcGain + 0.1f * targetGain;

    size_t upFactor = max((size_t)1, (size_t)(TCI_AUDIO_RATE / max((uint16_t)250, g_rateHz)));
    // Exact Weaver up-conversion AFTER upsampling complex (I, Q) to 48 kHz:
    // PhasedDdc mixed down by exp(-j*2*pi*g_centerHz*t), so Re(z * exp(+j*2*pi*g_centerHz*t))
    // restores every signal to its true audio Hz (zero aliasing, exact FT8/WSPR/CW alignment!).
    float dPhi = 2.0f * PI_F * (float)g_centerHz / (float)TCI_AUDIO_RATE;
    float cStep = cosf(dPhi);
    float sStep = sinf(dPhi);
    float cOsc = cosf(g_audioPhase);
    float sOsc = sinf(g_audioPhase);
    // Sized for up to 250 sps -> 48 kHz (upFactor=192) so 500 sps (upFactor=96) never truncates!
    static float audioBlock[DSP_BLOCK_N * 192];
    size_t outN = 0;
    float invUp = 1.0f / (float)upFactor;
    for (size_t k = 0; k < DSP_BLOCK_N; k++) {
      Cf32 curIq = yBlk[k];
      float di = (curIq.re - g_prevIq.re) * invUp;
      float dq = (curIq.im - g_prevIq.im) * invUp;
      float zi = g_prevIq.re;
      float zq = g_prevIq.im;
      for (size_t u = 0; u < upFactor && outN < sizeof(audioBlock) / sizeof(float); u++) {
        zi += di;
        zq += dq;
        float re = (zi * cOsc - zq * sOsc) * g_agcGain;
        audioBlock[outN++] = tanhf(re);
        float nc = cOsc * cStep - sOsc * sStep;
        float ns = sOsc * cStep + cOsc * sStep;
        cOsc = nc;
        sOsc = ns;
      }
      g_prevIq = curIq;
      // Keep phase accumulator exact & drift-free
      g_audioPhase = fmodf(g_audioPhase + dPhi * (float)upFactor, 2.0f * PI_F);
      cOsc = cosf(g_audioPhase);
      sOsc = sinf(g_audioPhase);
    }
    tciPushAudio(audioBlock, outN);
  }
}

// -----------------------------------------------------------------------------
// RFC 6455 WebSocket + TCI 1.9 Server (`:50001`)
// -----------------------------------------------------------------------------
static bool wsSendFrame(WiFiClient& cli, uint8_t opcode, const uint8_t* payload, size_t len) {
  if (!cli.connected()) return false;
  uint8_t hdr[4];
  size_t hlen = 0;
  hdr[0] = 0x80 | (opcode & 0x0F);
  if (len <= 125) {
    hdr[1] = (uint8_t)len;
    hlen = 2;
  } else if (len <= 65535) {
    hdr[1] = 126;
    hdr[2] = (uint8_t)(len >> 8);
    hdr[3] = (uint8_t)(len & 0xFF);
    hlen = 4;
  } else {
    return false;
  }
  if (cli.write(hdr, hlen) != hlen) return false;
  if (len > 0 && cli.write(payload, len) != len) return false;
  return true;
}

static void wsSendText(TciClient& c, const String& s) {
  if (!c.active || !c.handshaked) return;
  if (!wsSendFrame(c.tcp, 0x01, (const uint8_t*)s.c_str(), s.length())) {
    c.tcp.stop();
    c.active = false;
  }
}

static void tciBroadcastText(const String& line) {
  for (size_t i = 0; i < MAX_TCI_CLIENTS; i++) {
    if (g_tci[i].active && g_tci[i].handshaked) wsSendText(g_tci[i], line);
  }
}

static void writeTciHeader(uint8_t* out, uint32_t rx, uint32_t srate, uint32_t fmt,
                           uint32_t lenFloats, uint32_t stype, uint32_t chans) {
  uint32_t hdr[16] = {rx, srate, fmt, 0, 0, lenFloats, stype, chans, 0, 0, 0, 0, 0, 0, 0, 0};
  memcpy(out, hdr, 64);
}

static void tciPushAudio(const float* mono, size_t n) {
  for (size_t i = 0; i < n; i++) {
    g_tciAudioAcc[g_tciAudioLen++] = mono[i];
    if (g_tciAudioLen >= TCI_AUDIO_CHUNK) {
      static uint8_t pkt[64 + TCI_AUDIO_CHUNK * 2 * 4];
      writeTciHeader(pkt, 0, TCI_AUDIO_RATE, TCI_FMT_FLOAT32, TCI_AUDIO_CHUNK * 2, TCI_STREAM_RX_AUDIO, 2);
      float* dst = (float*)(pkt + 64);
      for (size_t k = 0; k < TCI_AUDIO_CHUNK; k++) {
        float s = constrain(g_tciAudioAcc[k], -1.0f, 1.0f);
        dst[2 * k]     = s;
        dst[2 * k + 1] = s;
      }
      for (size_t c = 0; c < MAX_TCI_CLIENTS; c++) {
        if (g_tci[c].active && g_tci[c].handshaked && g_tci[c].audioOn) {
          if (!wsSendFrame(g_tci[c].tcp, 0x02, pkt, sizeof(pkt))) {
            g_tci[c].tcp.stop();
            g_tci[c].active = false;
          }
        }
      }
      g_tciAudioLen = 0;
    }
  }
}

static void tciPushIq(const Cf32* iq, size_t n) {
  bool anyIq = false;
  for (size_t c = 0; c < MAX_TCI_CLIENTS; c++) {
    if (g_tci[c].active && g_tci[c].handshaked && g_tci[c].iqOn) { anyIq = true; break; }
  }
  if (!anyIq) return;

  for (size_t i = 0; i < n; i++) {
    g_tciIqAcc[g_tciIqLen++] = iq[i].re;
    g_tciIqAcc[g_tciIqLen++] = iq[i].im;
    if (g_tciIqLen >= TCI_IQ_CHUNK * 2) {
      static uint8_t pkt[64 + TCI_IQ_CHUNK * 2 * 4];
      writeTciHeader(pkt, 0, g_rateHz, TCI_FMT_FLOAT32, TCI_IQ_CHUNK * 2, TCI_STREAM_IQ, 2);
      memcpy(pkt + 64, g_tciIqAcc, TCI_IQ_CHUNK * 2 * 4);
      for (size_t c = 0; c < MAX_TCI_CLIENTS; c++) {
        if (g_tci[c].active && g_tci[c].handshaked && g_tci[c].iqOn) {
          if (!wsSendFrame(g_tci[c].tcp, 0x02, pkt, sizeof(pkt))) {
            g_tci[c].tcp.stop();
            g_tci[c].active = false;
          }
        }
      }
      g_tciIqLen = 0;
    }
  }
}

static const char* computeArrayHealth() {
  size_t liveN = countLiveConnectedNodes();
  if (liveN == 0 || g_forceSim) return "sim";
  if (g_fleaTxOn) return "beacon";
  bool degraded = false;
  for (size_t i = 0; i < MAX_NODES; i++) {
    if (!g_nodes[i].active) continue;
    if (!g_nodes[i].tcp.connected()) { degraded = true; break; }
    if (g_nodes[i].battPct > 0 && g_nodes[i].battPct <= 15) { degraded = true; break; }
    uint64_t tot = g_nodes[i].packets + g_nodes[i].drops;
    if (tot > 40 && (g_nodes[i].drops * 100ULL) > (tot * 12ULL)) { degraded = true; break; }
  }
  if (degraded) return "warn";
  return g_calLocked ? "ok" : "uncal";
}

static String formatHiramStatus() {
  size_t liveN = countLiveConnectedNodes();
  size_t nAnt = (liveN == 0 || g_forceSim) ? 4 : liveN;
  char buf[384];
  snprintf(buf, sizeof(buf),
           "hiram_status:freq=%lu,center_hz=%u,mode=%s,az=%.1f,el=%.1f,null_az=%.1f,null_el=%.1f,"
           "manual_phase=%.1f,manual_gain=%.1f,layout=%s,spacing=%.2f,mode3d=%s,floor_delta_db=%.1f,"
           "ref_locked=%s,ref_snr_db=%.1f,cal_active=%s,cal_locked=%s,flea_on=%s,health=%s,nodes=%u;",
           (unsigned long)g_freqHz, (unsigned)g_centerHz, modeToTci(g_mode), g_steerAzDeg, g_steerElDeg,
           g_nullAzDeg, g_nullElDeg, g_manualPhase, g_manualGainDb, layoutToTci(g_layout), g_spacingM,
           g_mode3d ? "true" : "false", g_floorDeltaDb,
           g_refLocked ? "true" : "false", g_refSnrDb,
           g_calActive ? "true" : "false", g_calLocked ? "true" : "false",
           g_fleaTxOn ? "true" : "false", computeArrayHealth(), (unsigned)nAnt);
  return String(buf);
}

static String formatHiramNodes() {
  String out = "hiram_nodes:";
  bool first = true;
  for (size_t i = 0; i < MAX_NODES; i++) {
    if (!g_nodes[i].active) continue;
    if (!first) out += ",";
    first = false;
    out += "R" + String((unsigned)(i + 1)) + "|";
    out += (g_nodes[i].uid.length() ? g_nodes[i].uid : String("-")) + "|";
    out += g_nodes[i].ip + ":" + String(g_nodes[i].port) + "|";
    out += "pkts=" + String((unsigned long long)g_nodes[i].packets) + "|";
    out += "drops=" + String((unsigned long long)g_nodes[i].drops) + "|";
    out += "batt=" + String(g_nodes[i].battPct) + "|";
    out += "pnt=" + String(g_nodes[i].pntFix);
  }
  if (first) {
    out += "R1|SIM|sim:1|pkts=0|drops=0|batt=100|pnt=3,R2|SIM|sim:2|pkts=0|drops=0|batt=100|pnt=3,"
           "R3|SIM|sim:3|pkts=0|drops=0|batt=100|pnt=3,R4|SIM|sim:4|pkts=0|drops=0|batt=100|pnt=3";
  }
  out += ";";
  return out;
}

static String formatHiramMap() {
  size_t nAnt = max((size_t)1, min((size_t)MAX_NODES, g_lastNAnt));
  String out = "hiram_map:";
  for (size_t i = 0; i < nAnt; i++) {
    if (i > 0) out += "|";
    float ex, ey, ez;
    getElementPos(i, nAnt, ex, ey, ez);
    char b[40];
    snprintf(b, sizeof(b), "%.2f,%.2f,%.2f", ex, ey, ez);
    out += b;
  }
  out += ";";
  return out;
}

static void computePowerSpectrum128(const Cf32* ring, int8_t* outDb) {
  static Cf32 buf[FFT_N];
  for (size_t i = 0; i < FFT_N; i++) {
    size_t idx = (g_histPos + i) % FFT_N;
    buf[i] = ring[idx] * g_hannWin[i];
  }
  // Bit-reversal permutation
  for (size_t i = 1, j = 0; i < FFT_N; i++) {
    size_t bit = FFT_N >> 1;
    for (; j & bit; bit >>= 1) j ^= bit;
    j ^= bit;
    if (i < j) { Cf32 t = buf[i]; buf[i] = buf[j]; buf[j] = t; }
  }
  // Iterative radix-2 Cooley-Tukey
  for (size_t len = 2; len <= FFT_N; len <<= 1) {
    float ang = -2.0f * PI_F / (float)len;
    Cf32 wlen(cosf(ang), sinf(ang));
    for (size_t i = 0; i < FFT_N; i += len) {
      Cf32 w(1.0f, 0.0f);
      for (size_t j = 0; j < len / 2; j++) {
        Cf32 u = buf[i + j];
        Cf32 v = buf[i + j + len / 2] * w;
        buf[i + j] = u + v;
        buf[i + j + len / 2] = u - v;
        w = w * wlen;
      }
    }
  }
  const float invN2 = 1.0f / (float)(FFT_N * FFT_N);
  for (size_t k = 0; k < FFT_N; k++) {
    size_t sk = (k + FFT_N / 2) & (FFT_N - 1);
    float p = max(1e-12f, buf[sk].norm2() * invN2);
    float db = 10.0f * log10f(p);
    outDb[k] = (int8_t)constrain((int)roundf(db), -110, 0);
  }
}

static void computePolarAndElevation() {
  size_t nAnt = max((size_t)2, min((size_t)MAX_NODES, g_lastNAnt));
  // Invert regularized covariance R^{-1} once for Capon RDF
  Cf32 Rreg[MAX_NODES][MAX_NODES];
  Cf32 Rinv[MAX_NODES][MAX_NODES];
  float tr = 0.0f;
  for (size_t i = 0; i < nAnt; i++) tr += g_covR[i][i].re;
  float diagLoad = max(1e-4f, 0.03f * tr / (float)nAnt);
  for (size_t i = 0; i < nAnt; i++) {
    for (size_t j = 0; j < nAnt; j++) Rreg[i][j] = g_covR[i][j];
    Rreg[i][i].re += diagLoad;
  }
  bool invOk = true;
  for (size_t col = 0; col < nAnt; col++) {
    Cf32 e[MAX_NODES], sol[MAX_NODES];
    for (size_t r = 0; r < nAnt; r++) e[r] = (r == col) ? Cf32(1.0f, 0.0f) : Cf32(0.0f, 0.0f);
    if (!solveComplexLinear(nAnt, Rreg, e, sol)) { invOk = false; break; }
    for (size_t r = 0; r < nAnt; r++) Rinv[r][col] = sol[r];
  }

  float patPow[72], rdfPow[72];
  float patMax = 1e-12f, rdfMin = 1e30f, rdfMax = 1e-12f;
  int bestBin = -1;
  for (size_t b = 0; b < 72; b++) {
    Cf32 a[MAX_NODES];
    steeringVector(nAnt, (float)(b * 5), g_steerElDeg, a);
    Cf32 resp(0.0f, 0.0f);
    for (size_t i = 0; i < nAnt; i++) resp = resp + g_weights[i].conj() * a[i];
    patPow[b] = max(1e-12f, resp.norm2());
    if (patPow[b] > patMax) patMax = patPow[b];

    float cap = 1.0f;
    if (invOk) {
      float denom = 0.0f;
      for (size_t i = 0; i < nAnt; i++) {
        Cf32 tmp(0.0f, 0.0f);
        for (size_t j = 0; j < nAnt; j++) tmp = tmp + Rinv[i][j] * a[j];
        denom += (a[i].conj() * tmp).re;
      }
      cap = 1.0f / max(1e-9f, denom);
    }
    rdfPow[b] = cap;
    if (cap < rdfMin) rdfMin = cap;
    if (cap > rdfMax) { rdfMax = cap; bestBin = (int)b; }
  }
  float rdfSpan = max(1e-9f, rdfMax - rdfMin);
  for (size_t b = 0; b < 72; b++) {
    float db = 10.0f * log10f(patPow[b] / patMax);
    g_patDb[b] = (int8_t)constrain((int)roundf(db), -40, 0);
    g_rdfNorm[b] = (uint8_t)constrain((int)roundf(100.0f * (rdfPow[b] - rdfMin) / rdfSpan), 0, 100);
  }
  g_sigAzDeg = (bestBin >= 0 && nAnt >= 3) ? (float)(bestBin * 5) : -1.0f;

  // 19-bin Elevation slice (0..90 deg) at steer azimuth
  float elPat[19], elRdf[19];
  float epMax = 1e-12f, erMin = 1e30f, erMax = 1e-12f;
  for (size_t b = 0; b < 19; b++) {
    Cf32 a[MAX_NODES];
    steeringVector(nAnt, g_steerAzDeg, (float)(b * 5), a);
    Cf32 resp(0.0f, 0.0f);
    for (size_t i = 0; i < nAnt; i++) resp = resp + g_weights[i].conj() * a[i];
    elPat[b] = max(1e-12f, resp.norm2());
    if (elPat[b] > epMax) epMax = elPat[b];
    float cap = 1.0f;
    if (invOk) {
      float denom = 0.0f;
      for (size_t i = 0; i < nAnt; i++) {
        Cf32 tmp(0.0f, 0.0f);
        for (size_t j = 0; j < nAnt; j++) tmp = tmp + Rinv[i][j] * a[j];
        denom += (a[i].conj() * tmp).re;
      }
      cap = 1.0f / max(1e-9f, denom);
    }
    elRdf[b] = cap;
    if (cap < erMin) erMin = cap;
    if (cap > erMax) erMax = cap;
  }
  float erSpan = max(1e-9f, erMax - erMin);
  for (size_t b = 0; b < 19; b++) {
    g_elPatDb[b] = (int8_t)constrain((int)roundf(10.0f * log10f(elPat[b] / epMax)), -40, 0);
    g_elRdfNorm[b] = (uint8_t)constrain((int)roundf(100.0f * (elRdf[b] - erMin) / erSpan), 0, 100);
  }
}

static String formatHiramSpec() {
  String out;
  out.reserve(1050);
  out = "hiram_spec:";
  for (size_t i = 0; i < FFT_N; i++) {
    if (i > 0) out += ",";
    out += String((int)g_specRawDb[i]);
  }
  out += "|";
  for (size_t i = 0; i < FFT_N; i++) {
    if (i > 0) out += ",";
    out += String((int)g_specOutDb[i]);
  }
  out += ";";
  return out;
}

static String formatHiramPolar() {
  String out;
  out.reserve(620);
  out = "hiram_polar:";
  for (size_t i = 0; i < 72; i++) {
    if (i > 0) out += ",";
    out += String((int)g_patDb[i]);
  }
  out += "|";
  for (size_t i = 0; i < 72; i++) {
    if (i > 0) out += ",";
    out += String((int)g_rdfNorm[i]);
  }
  out += "|" + String(g_sigAzDeg, 1) + ";";
  return out;
}

static String formatHiramEl() {
  String out;
  out.reserve(180);
  out = "hiram_el:";
  for (size_t i = 0; i < 19; i++) {
    if (i > 0) out += ",";
    out += String((int)g_elPatDb[i]);
  }
  out += "|";
  for (size_t i = 0; i < 19; i++) {
    if (i > 0) out += ",";
    out += String((int)g_elRdfNorm[i]);
  }
  out += ";";
  return out;
}

static void sendTciHandshake(TciClient& c) {
  wsSendText(c, "protocol:HiramPhasedArray,1.9;");
  wsSendText(c, "device:Hiram XIAO Array Hub;");
  wsSendText(c, "receive_only:true;");
  wsSendText(c, "trx_count:1;");
  wsSendText(c, "channels_count:1;");
  wsSendText(c, "vfo_limits:100000,500000000;");
  wsSendText(c, "if_limits:-24000,24000;");
  wsSendText(c, "modulations_list:usb,lsb,cw,am,digu,digl;");
  wsSendText(c, "iq_samplerate:" + String(g_rateHz) + ";");
  wsSendText(c, "audio_samplerate:" + String(TCI_AUDIO_RATE) + ";");
  wsSendText(c, "start;");
  wsSendText(c, "rx_enable:0,true;");
  wsSendText(c, "vfo:0,0," + String((unsigned long)g_freqHz) + ";");
  wsSendText(c, "modulation:0," + g_modulation + ";");
  wsSendText(c, "hiram_mode:" + String(modeToTci(g_mode)) + ";");
  wsSendText(c, "hiram_steer:" + String(g_steerAzDeg, 1) + "," + String(g_steerElDeg, 1) + ";");
  wsSendText(c, "hiram_null:" + String(g_nullAzDeg, 1) + "," + String(g_nullElDeg, 1) + ";");
  wsSendText(c, "hiram_layout:" + String(layoutToTci(g_layout)) + "," + String(g_spacingM, 2) + ";");
  wsSendText(c, "hiram_3d:" + String(g_mode3d ? "true" : "false") + ";");
  wsSendText(c, "hiram_cal:" + String(g_calActive ? "active," : "idle,") + sanitizeTci(g_calStatus) + ";");
  wsSendText(c, formatHiramStatus());
  wsSendText(c, formatHiramNodes());
  wsSendText(c, formatHiramMap());
  wsSendText(c, "ready;");
}

static void handleTciCommand(TciClient& c, const String& rawCmd) {
  String cmd = rawCmd;
  cmd.trim();
  if (cmd.length() == 0) return;

  String name = cmd;
  String argsStr = "";
  int colon = cmd.indexOf(':');
  if (colon >= 0) {
    name = cmd.substring(0, colon);
    argsStr = cmd.substring(colon + 1);
  }
  name.trim();
  name.toLowerCase();
  argsStr.trim();

  // Split comma args (up to 6)
  String args[6];
  size_t argc = 0;
  if (argsStr.length() > 0) {
    int start = 0;
    while (argc < 6) {
      int comma = argsStr.indexOf(',', start);
      if (comma < 0) {
        args[argc] = argsStr.substring(start);
        args[argc].trim();
        argc++;
        break;
      }
      args[argc] = argsStr.substring(start, comma);
      args[argc].trim();
      argc++;
      start = comma + 1;
    }
  }

  if (name == "vfo") {
    if (argc >= 3) {
      uint32_t hz = (uint32_t)strtoul(args[2].c_str(), nullptr, 10);
      if (hz >= 100000UL && hz <= 500000000UL) {
        retuneAllNodes(hz);
        tciBroadcastText("vfo:0,0," + String((unsigned long)g_freqHz) + ";");
        return;
      }
    }
    wsSendText(c, "vfo:0,0," + String((unsigned long)g_freqHz) + ";");
  } else if (name == "dds") {
    if (argc >= 2) {
      uint32_t hz = (uint32_t)strtoul(args[1].c_str(), nullptr, 10);
      if (hz >= 100000UL && hz <= 500000000UL) {
        retuneAllNodes(hz);
        tciBroadcastText("dds:0," + String((unsigned long)g_freqHz) + ";");
        tciBroadcastText("vfo:0,0," + String((unsigned long)g_freqHz) + ";");
        return;
      }
    }
    wsSendText(c, "dds:0," + String((unsigned long)g_freqHz) + ";");
  } else if (name == "modulation") {
    if (argc >= 2) {
      g_modulation = args[1];
      g_modulation.toLowerCase();
      tciBroadcastText("modulation:0," + g_modulation + ";");
    } else {
      wsSendText(c, "modulation:0," + g_modulation + ";");
    }
  } else if (name == "rx_enable") {
    wsSendText(c, "rx_enable:0,true;");
  } else if (name == "start") {
    wsSendText(c, "start;");
  } else if (name == "audio_start") {
    c.audioOn = true;
    wsSendText(c, "audio_start:0;");
  } else if (name == "audio_stop") {
    c.audioOn = false;
    wsSendText(c, "audio_stop:0;");
  } else if (name == "iq_start") {
    c.iqOn = true;
    wsSendText(c, "iq_start:0;");
  } else if (name == "iq_stop") {
    c.iqOn = false;
    wsSendText(c, "iq_stop:0;");
  } else if (name == "rx_smeter") {
    wsSendText(c, "rx_smeter:0,0," + String((int)roundf(g_smeterDbm)) + ";");
  } else if (name == "hiram_center") {
    if (argc >= 1) {
      uint16_t c = (uint16_t)constrain(args[0].toInt(), 300, 2500);
      if (c != g_centerHz) {
        g_centerHz = c;
        retuneAllNodes(g_freqHz, true);
      }
      tciBroadcastText("hiram_center:" + String((unsigned)g_centerHz) + ";");
    } else {
      wsSendText(c, "hiram_center:" + String((unsigned)g_centerHz) + ";");
    }
  } else if (name == "hiram_mode") {
    if (argc >= 1) {
      String m = args[0];
      m.toLowerCase();
      if (m == "manual" || m == "ncc2") g_mode = MODE_MANUAL;
      else if (m == "auto_null" || m == "autonull" || m == "mvdr") g_mode = MODE_AUTO_NULL;
      else if (m == "steer_null" || m == "steernull" || m == "lcmv") g_mode = MODE_STEER_NULL;
      else if (m == "mrc" || m == "snr" || m == "mrc_cursor" || m == "max_snr") g_mode = MODE_MRC_CURSOR;
      else if (m == "mrc_az" || m == "beam" || m == "das") g_mode = MODE_MRC_AZ;
      else if (m == "radio_a" || m == "a") g_mode = MODE_RADIO_A;
      else if (m == "radio_b" || m == "b") g_mode = MODE_RADIO_B;
      tciBroadcastText("hiram_mode:" + String(modeToTci(g_mode)) + ";");
    } else {
      wsSendText(c, "hiram_mode:" + String(modeToTci(g_mode)) + ";");
    }
  } else if (name == "hiram_steer") {
    if (argc >= 1) {
      float az = fmodf(args[0].toFloat(), 360.0f);
      if (az < 0.0f) az += 360.0f;
      g_steerAzDeg = az;
      if (argc >= 2) g_steerElDeg = constrain(args[1].toFloat(), 0.0f, 90.0f);
      tciBroadcastText("hiram_steer:" + String(g_steerAzDeg, 1) + "," + String(g_steerElDeg, 1) + ";");
    } else {
      wsSendText(c, "hiram_steer:" + String(g_steerAzDeg, 1) + "," + String(g_steerElDeg, 1) + ";");
    }
  } else if (name == "hiram_null") {
    if (argc >= 1) {
      float az = fmodf(args[0].toFloat(), 360.0f);
      if (az < 0.0f) az += 360.0f;
      g_nullAzDeg = az;
      if (argc >= 2) g_nullElDeg = constrain(args[1].toFloat(), 0.0f, 90.0f);
      tciBroadcastText("hiram_null:" + String(g_nullAzDeg, 1) + "," + String(g_nullElDeg, 1) + ";");
    } else {
      wsSendText(c, "hiram_null:" + String(g_nullAzDeg, 1) + "," + String(g_nullElDeg, 1) + ";");
    }
  } else if (name == "hiram_manual") {
    if (argc >= 2) {
      g_mode = MODE_MANUAL;
      g_manualPhase = args[0].toFloat();
      g_manualGainDb = constrain(args[1].toFloat(), -24.0f, 24.0f);
      tciBroadcastText("hiram_manual:" + String(g_manualPhase, 1) + "," + String(g_manualGainDb, 1) + ";");
    }
  } else if (name == "hiram_cal") {
    if (argc >= 1) {
      String act = args[0];
      act.toLowerCase();
      if (act == "start" || act == "autocal") {
        if (g_fleaAutoCal && g_fleaSrc != 0) startFleaBeacon(8);
        for (size_t i = 0; i < MAX_NODES; i++) g_calAcc[i] = Cf32(0.0f, 0.0f);
        g_calSamples = 0;
        g_calActive = true;
        g_calStatus = "Auto-Cal: Acquiring phases...";
        tciBroadcastText("hiram_cal:active," + sanitizeTci(g_calStatus) + ";");
      } else if (act == "stop" || act == "cancel") {
        g_calActive = false;
        if (g_fleaTxOn) stopFleaBeacon();
        g_calStatus = "Auto-Cal: Cancelled";
        tciBroadcastText("hiram_cal:idle,Cancelled;");
      } else if (act == "clear") {
        g_calActive = false;
        g_calLocked = false;
        if (g_fleaTxOn) stopFleaBeacon();
        for (size_t i = 0; i < MAX_NODES; i++) g_calW[i] = Cf32(1.0f, 0.0f);
        g_calStatus = "Auto-Cal: Cleared";
        tciBroadcastText("hiram_cal:idle,Static bearing cal cleared;");
      }
    } else {
      wsSendText(c, "hiram_cal:" + String(g_calActive ? "active," : "idle,") + sanitizeTci(g_calStatus) + ";");
    }
  } else if (name == "hiram_layout") {
    if (argc >= 1) {
      String l = args[0];
      l.toLowerCase();
      if (l == "line") g_layout = LAYOUT_LINE;
      else if (l == "polygon" || l == "poly" || l == "2x2") g_layout = LAYOUT_POLYGON;
      else if (l == "gps") g_layout = LAYOUT_GPS;
      if (argc >= 2 && args[1].toFloat() > 0.05f) g_spacingM = args[1].toFloat();
      tciBroadcastText("hiram_layout:" + String(layoutToTci(g_layout)) + "," + String(g_spacingM, 2) + ";");
      tciBroadcastText(formatHiramMap());
    } else {
      wsSendText(c, "hiram_layout:" + String(layoutToTci(g_layout)) + "," + String(g_spacingM, 2) + ";");
    }
  } else if (name == "hiram_3d") {
    if (argc >= 1) {
      String v = args[0]; v.toLowerCase();
      g_mode3d = (v == "true" || v == "1" || v == "on");
      tciBroadcastText("hiram_3d:" + String(g_mode3d ? "true" : "false") + ";");
    } else {
      wsSendText(c, "hiram_3d:" + String(g_mode3d ? "true" : "false") + ";");
    }
  } else if (name == "hiram_status") {
    wsSendText(c, formatHiramStatus());
  } else if (name == "hiram_nodes") {
    wsSendText(c, formatHiramNodes());
  }
}

static bool completeWsHandshake(TciClient& c) {
  int idx = c.httpBuf.indexOf("\r\n\r\n");
  if (idx < 0) return false;
  int kpos = c.httpBuf.indexOf("Sec-WebSocket-Key:");
  if (kpos < 0) kpos = c.httpBuf.indexOf("sec-websocket-key:");
  if (kpos < 0) { c.tcp.stop(); c.active = false; return false; }
  int lineEnd = c.httpBuf.indexOf("\r\n", kpos);
  String key = c.httpBuf.substring(kpos + 18, lineEnd);
  key.trim();

  String concat = key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
  uint8_t sha[20];
  mbedtls_sha1((const unsigned char*)concat.c_str(), concat.length(), sha);
  unsigned char b64[64];
  size_t b64Len = 0;
  mbedtls_base64_encode(b64, sizeof(b64), &b64Len, sha, 20);
  b64[b64Len] = '\0';

  String resp = "HTTP/1.1 101 Switching Protocols\r\n"
                "Upgrade: websocket\r\n"
                "Connection: Upgrade\r\n"
                "Sec-WebSocket-Accept: " + String((char*)b64) + "\r\n\r\n";
  c.tcp.print(resp);
  c.handshaked = true;
  c.httpBuf = "";
  c.wsLen = 0;
  Serial.printf("[TCI] Client connected (%s)\n", c.tcp.remoteIP().toString().c_str());
  sendTciHandshake(c);
  return true;
}

static void pollTciServer() {
  // Accept incoming WebSocket connections
  if (g_wsServer.hasClient()) {
    WiFiClient incoming = g_wsServer.available();
    if (incoming) {
      incoming.setNoDelay(true);
      bool placed = false;
      for (size_t i = 0; i < MAX_TCI_CLIENTS; i++) {
        if (!g_tci[i].active) {
          g_tci[i] = TciClient();
          g_tci[i].active = true;
          g_tci[i].tcp = incoming;
          g_tci[i].connectedMs = millis();
          placed = true;
          break;
        }
      }
      if (!placed) incoming.stop();
    }
  }

  for (size_t i = 0; i < MAX_TCI_CLIENTS; i++) {
    TciClient& c = g_tci[i];
    if (!c.active) continue;
    if (!c.tcp.connected()) {
      c.tcp.stop();
      c.active = false;
      continue;
    }

    int avail = c.tcp.available();
    if (!c.handshaked) {
      while (avail-- > 0 && c.httpBuf.length() < 1024) {
        c.httpBuf += (char)c.tcp.read();
      }
      if (c.httpBuf.indexOf("\r\n\r\n") >= 0) {
        completeWsHandshake(c);
      } else if (millis() - c.connectedMs > 3000) {
        c.tcp.stop();
        c.active = false;
      }
      continue;
    }

    if (avail > 0) {
      size_t space = sizeof(c.wsBuf) - c.wsLen;
      if (space > 0) {
        int got = c.tcp.read(c.wsBuf + c.wsLen, min((int)space, avail));
        if (got > 0) c.wsLen += (size_t)got;
      }
    }

    // Parse complete RFC 6455 frames from c.wsBuf
    while (c.wsLen >= 2) {
      uint8_t b0 = c.wsBuf[0];
      uint8_t b1 = c.wsBuf[1];
      uint8_t opcode = b0 & 0x0F;
      bool masked = (b1 & 0x80) != 0;
      size_t payLen = b1 & 0x7F;
      size_t hdrLen = 2;
      if (payLen == 126) {
        if (c.wsLen < 4) break;
        payLen = ((size_t)c.wsBuf[2] << 8) | c.wsBuf[3];
        hdrLen = 4;
      } else if (payLen == 127) {
        c.tcp.stop(); c.active = false; break;
      }
      if (masked) hdrLen += 4;
      if (hdrLen + payLen > sizeof(c.wsBuf)) {
        c.wsLen = 0;
        break;
      }
      if (c.wsLen < hdrLen + payLen) break;

      uint8_t mask[4] = {0, 0, 0, 0};
      if (masked) memcpy(mask, c.wsBuf + hdrLen - 4, 4);
      uint8_t* pay = c.wsBuf + hdrLen;
      if (masked) {
        for (size_t k = 0; k < payLen; k++) pay[k] ^= mask[k & 3];
      }

      if (opcode == 0x01) { // Text frame
        String txt;
        txt.reserve(payLen + 1);
        for (size_t k = 0; k < payLen; k++) txt += (char)pay[k];
        int start = 0;
        while (start < (int)txt.length()) {
          int semi = txt.indexOf(';', start);
          if (semi < 0) {
            handleTciCommand(c, txt.substring(start));
            break;
          }
          handleTciCommand(c, txt.substring(start, semi));
          start = semi + 1;
        }
      } else if (opcode == 0x08) { // Close
        wsSendFrame(c.tcp, 0x08, nullptr, 0);
        c.tcp.stop();
        c.active = false;
        break;
      } else if (opcode == 0x09) { // Ping -> Pong
        wsSendFrame(c.tcp, 0x0A, pay, payLen);
      }

      size_t consumed = hdrLen + payLen;
      if (consumed < c.wsLen) memmove(c.wsBuf, c.wsBuf + consumed, c.wsLen - consumed);
      c.wsLen -= consumed;
    }
  }

  // Periodic telemetry pushes to all connected TCI clients (when >=1 client is attached)
  uint32_t now = millis();
  if (countTciClients() > 0) {
    if (now - g_lastSpecPushMs >= 160) {
      g_lastSpecPushMs = now;
      computePowerSpectrum128(g_histRaw, g_specRawDb);
      computePowerSpectrum128(g_histOut, g_specOutDb);
      tciBroadcastText(formatHiramSpec());
    }
    if (now - g_lastPolarPushMs >= 250) {
      g_lastPolarPushMs = now;
      computePolarAndElevation();
      tciBroadcastText(formatHiramPolar());
      tciBroadcastText(formatHiramEl());
    }
    if (now - g_lastSmeterMs >= 500) {
      g_lastSmeterMs = now;
      tciBroadcastText("rx_smeter:0,0," + String((int)roundf(g_smeterDbm)) + ";");
      tciBroadcastText(formatHiramStatus());
      tciBroadcastText(formatHiramNodes());
    }
  }
}

static size_t countTciClients() {
  size_t c = 0;
  for (size_t i = 0; i < MAX_TCI_CLIENTS; i++) {
    if (g_tci[i].active && g_tci[i].handshaked) c++;
  }
  return c;
}

// -----------------------------------------------------------------------------
// Wi-Fi AP / STA Management & mDNS
// -----------------------------------------------------------------------------
static void startMdns() {
  if (g_mdnsStarted) MDNS.end();
  if (MDNS.begin(g_hostname.c_str())) {
    MDNS.addService("tci", "tcp", TCI_WS_PORT);
    MDNS.addServiceTxt("tci", "tcp", "device", "Hiram XIAO Array Hub");
    MDNS.addServiceTxt("tci", "tcp", "ver", "1.9");
    MDNS.addService("http", "tcp", HTTP_UI_PORT);
    g_mdnsStarted = true;
    Serial.printf("[NET] mDNS active: %s.local (TCI ws://%s.local:%u, HTTP :%u)\n",
                  g_hostname.c_str(), g_hostname.c_str(), TCI_WS_PORT, HTTP_UI_PORT);
  }
}

static void startFieldAp() {
  WiFi.disconnect(true);
  WiFi.mode(WIFI_AP);
  // Up to 8 stations: e.g. 6 XIAO radio nodes + phone + laptop!
  if (g_apPass.length() >= 8) {
    WiFi.softAP(g_apSsid.c_str(), g_apPass.c_str(), 6, 0, 8);
  } else {
    WiFi.softAP(g_apSsid.c_str(), nullptr, 6, 0, 8);
  }
  delay(150);
  IPAddress apIp = WiFi.softAPIP();
  g_dns.start(53, "*", apIp);
  g_apMode = true;
  startMdns();
  Serial.printf("[NET] Field AP active: SSID='%s' IP=%s (TCI ws://%s:%u, max 8 STAs)\n",
                g_apSsid.c_str(), apIp.toString().c_str(), apIp.toString().c_str(), TCI_WS_PORT);
}

static bool connectWifiSta() {
  if (g_apOnly || g_wifiCount == 0) {
    startFieldAp();
    return false;
  }
  g_dns.stop();
  WiFi.mode(WIFI_STA);
  WiFi.disconnect(false);
  delay(80);
  Serial.printf("[NET] Scanning 2.4 GHz Wi-Fi for %u saved network(s)...\n", (unsigned)g_wifiCount);
  int found = WiFi.scanNetworks(false, false, false, 180);
  if (found > 0) {
    for (size_t i = 0; i < g_wifiCount; i++) {
      bool vis = false;
      for (int k = 0; k < found; k++) {
        if (WiFi.SSID(k) == g_wifiNets[i].ssid) { vis = true; break; }
      }
      if (!vis) continue;
      WiFi.scanDelete();
      WiFi.setHostname(g_hostname.c_str());
      WiFi.setSleep(false); // Zero BLE on the Hub -> full-speed Wi-Fi!
      WiFi.begin(g_wifiNets[i].ssid.c_str(), g_wifiNets[i].pass.c_str());
      Serial.printf("[NET] Joining '%s'", g_wifiNets[i].ssid.c_str());
      uint32_t t0 = millis();
      while (WiFi.status() != WL_CONNECTED && millis() - t0 < 11000) {
        delay(250); Serial.print(".");
      }
      Serial.println();
      if (WiFi.status() == WL_CONNECTED) {
        g_apMode = false;
        Serial.printf("[NET] Connected to '%s'! IP=%s  TCI=ws://%s:%u\n",
                      g_wifiNets[i].ssid.c_str(), WiFi.localIP().toString().c_str(),
                      WiFi.localIP().toString().c_str(), TCI_WS_PORT);
        startMdns();
        return true;
      }
      WiFi.disconnect(true);
      found = WiFi.scanNetworks(false, false, false, 180);
    }
    WiFi.scanDelete();
  }
  Serial.println("[NET] No saved STA visible — launching HIRAM-ARRAY Field AP");
  startFieldAp();
  return false;
}

// -----------------------------------------------------------------------------
// Web Dashboard UI (`:80`, HTML served from hub_ui.h)
// -----------------------------------------------------------------------------
static void handleApiStatus() {
  String ip = g_apMode ? WiFi.softAPIP().toString() : WiFi.localIP().toString();
  size_t liveN = countLiveConnectedNodes();
  String j = "{";
  j += "\"hostname\":\"" + jsonEscape(g_hostname) + "\",";
  j += "\"ap_mode\":" + String(g_apMode ? "true" : "false") + ",";
  j += "\"ap_only\":" + String(g_apOnly ? "true" : "false") + ",";
  j += "\"ssid\":\"" + jsonEscape(g_apMode ? g_apSsid : WiFi.SSID()) + "\",";
  j += "\"ip\":\"" + jsonEscape(ip) + "\",";
  j += "\"ap_stas\":" + String(g_apMode ? WiFi.softAPgetStationNum() : 0) + ",";
  j += "\"tci_port\":" + String(TCI_WS_PORT) + ",";
  j += "\"tci_clients\":" + String((unsigned)countTciClients()) + ",";
  j += "\"freq_hz\":" + String((unsigned long)g_freqHz) + ",";
  j += "\"center_hz\":" + String((unsigned)g_centerHz) + ",";
  j += "\"rate_hz\":" + String((unsigned)g_rateHz) + ",";
  j += "\"flea_src\":" + String((unsigned)g_fleaSrc) + ",";
  j += "\"flea_offset_hz\":" + String((int)g_fleaOffsetHz) + ",";
  j += "\"flea_gain\":" + String((unsigned)g_fleaGain) + ",";
  j += "\"flea_autocal\":" + String(g_fleaAutoCal ? "true" : "false") + ",";
  j += "\"flea_url\":\"" + jsonEscape(g_fleaUrl) + "\",";
  j += "\"flea_tx_on\":" + String(g_fleaTxOn ? "true" : "false") + ",";
  j += "\"flea_status\":\"" + jsonEscape(g_fleaStatus) + "\",";
  j += "\"cal_locked\":" + String(g_calLocked ? "true" : "false") + ",";
  j += "\"ref_locked\":" + String(g_refLocked ? "true" : "false") + ",";
  j += "\"ref_snr_db\":" + String(g_refSnrDb, 1) + ",";
  j += "\"health\":\"" + String(computeArrayHealth()) + "\",";
  j += "\"mode\":\"" + String(modeToTci(g_mode)) + "\",";
  j += "\"steer_az\":" + String(g_steerAzDeg, 1) + ",";
  j += "\"steer_el\":" + String(g_steerElDeg, 1) + ",";
  j += "\"floor_delta_db\":" + String(g_floorDeltaDb, 1) + ",";
  j += "\"smeter_dbm\":" + String(g_smeterDbm, 1) + ",";
  j += "\"cal_status\":\"" + jsonEscape(g_calStatus) + "\",";
  j += "\"using_sim\":" + String((liveN == 0 || g_forceSim) ? "true" : "false") + ",";
  j += "\"live_nodes\":" + String((unsigned)liveN) + ",";
  uint32_t adoptLeft = (g_adoptActive && (int32_t)(g_adoptEndsMs - millis()) > 0)
                         ? ((g_adoptEndsMs - millis()) / 1000UL)
                         : 0;
  j += "\"adopt_active\":" + String(g_adoptActive ? "true" : "false") + ",";
  j += "\"adopt_left_s\":" + String((unsigned long)adoptLeft) + ",";
  j += "\"adopt_count\":" + String((unsigned long)g_adoptCount) + ",";
  j += "\"adopt_msg\":\"" + jsonEscape(g_adoptLastMsg) + "\",";
  j += "\"uptime_s\":" + String(millis() / 1000UL) + ",";
  j += "\"nodes\":[";
  bool first = true;
  for (size_t i = 0; i < MAX_NODES; i++) {
    if (!g_nodes[i].active) continue;
    if (!first) j += ",";
    first = false;
    j += "{\"idx\":" + String((unsigned)(i + 1)) + ",";
    j += "\"uid\":\"" + jsonEscape(g_nodes[i].uid) + "\",";
    j += "\"ip\":\"" + jsonEscape(g_nodes[i].ip) + "\",";
    j += "\"port\":" + String(g_nodes[i].port) + ",";
    j += "\"connected\":" + String(g_nodes[i].tcp.connected() ? "true" : "false") + ",";
    j += "\"packets\":" + String((unsigned long long)g_nodes[i].packets) + ",";
    j += "\"drops\":" + String((unsigned long long)g_nodes[i].drops) + ",";
    j += "\"batt\":" + String(g_nodes[i].battPct) + "}";
  }
  j += "],\"wifi_nets\":[";
  for (size_t i = 0; i < g_wifiCount; i++) {
    if (i > 0) j += ",";
    j += "\"" + jsonEscape(g_wifiNets[i].ssid) + "\"";
  }
  j += "]}";
  g_http.send(200, "application/json", j);
}

static void handleApiCtrl() {
  if (g_http.hasArg("rate")) {
    uint16_t r = (uint16_t)g_http.arg("rate").toInt();
    if (r == 250 || r == 500 || r == 1000) {
      g_rateHz = r;
      retuneAllNodes(g_freqHz, true);
    }
  }
  if (g_http.hasArg("freq")) {
    uint32_t hz = (uint32_t)strtoul(g_http.arg("freq").c_str(), nullptr, 10);
    if (hz >= 100000UL && hz <= 500000000UL) {
      retuneAllNodes(hz);
      tciBroadcastText("vfo:0,0," + String((unsigned long)g_freqHz) + ";");
    }
  }
  if (g_http.hasArg("mode")) {
    String m = g_http.arg("mode");
    m.toLowerCase();
    if (m == "manual") g_mode = MODE_MANUAL;
    else if (m == "auto_null" || m == "mvdr") g_mode = MODE_AUTO_NULL;
    else if (m == "steer_null") g_mode = MODE_STEER_NULL;
    else if (m == "mrc_cursor" || m == "snr") g_mode = MODE_MRC_CURSOR;
    else if (m == "mrc_az" || m == "beam") g_mode = MODE_MRC_AZ;
    else if (m == "radio_a") g_mode = MODE_RADIO_A;
    else if (m == "radio_b") g_mode = MODE_RADIO_B;
    tciBroadcastText("hiram_mode:" + String(modeToTci(g_mode)) + ";");
  }
  if (g_http.hasArg("az")) {
    g_steerAzDeg = fmodf(g_http.arg("az").toFloat() + 360.0f, 360.0f);
    if (g_http.hasArg("el")) g_steerElDeg = constrain(g_http.arg("el").toFloat(), 0.0f, 90.0f);
    tciBroadcastText("hiram_steer:" + String(g_steerAzDeg, 1) + "," + String(g_steerElDeg, 1) + ";");
  }
  if (g_http.hasArg("cal")) {
    String c = g_http.arg("cal");
    if (c == "start") {
      for (size_t i = 0; i < MAX_NODES; i++) g_calAcc[i] = Cf32(0.0f, 0.0f);
      g_calSamples = 0;
      g_calActive = true;
      g_calStatus = "Auto-Cal: Acquiring phases...";
      tciBroadcastText("hiram_cal:active," + sanitizeTci(g_calStatus) + ";");
    } else if (c == "clear") {
      g_calActive = false;
      for (size_t i = 0; i < MAX_NODES; i++) g_calW[i] = Cf32(1.0f, 0.0f);
      g_calStatus = "Auto-Cal: Cleared";
      tciBroadcastText("hiram_cal:idle,Cleared;");
    }
  }
  if (g_http.hasArg("sim")) g_forceSim = !g_forceSim;
  if (g_http.hasArg("add_node")) {
    String nip = g_http.arg("add_node"); nip.trim();
    if (nip.length()) upsertDiscoveredNode(nip, DEFAULT_NODE_TCP_PORT, nip, "", "", true, 115200, -50);
  }
  if (g_http.hasArg("aponly")) {
    g_apOnly = !g_apOnly;
    g_prefs.putBool("ap_only", g_apOnly);
    g_wifiReconnReq = true;
  }
  g_http.send(200, "text/plain", "OK");
}

static void setupHttpServer() {
  g_http.on("/", HTTP_GET, []() { g_http.send_P(200, "text/html", HUB_HTML); });
  g_http.on("/api/status", HTTP_GET, handleApiStatus);
  g_http.on("/api/ctrl", HTTP_POST, handleApiCtrl);
  g_http.on("/api/wifi", HTTP_POST, []() {
    String s = g_http.arg("ssid"); s.trim();
    String p = g_http.arg("pass");
    if (s.length()) {
      // Fleet sync: push new Wi-Fi credentials to all currently connected Node Bridges BEFORE Hub switches!
      syncNewWifiToAllNodes(s, p);
      addOrUpdateWifiNet(s, p, true);
      g_apOnly = false;
      g_prefs.putBool("ap_only", false);
      g_wifiReconnReq = true;
    }
    g_http.send(200, "text/plain", "Synced to nodes & switching Hub...");
  });
  g_http.on("/api/adopt", HTTP_POST, []() {
    if (g_http.arg("stop") == "1") {
      stopAdoptMode();
    } else {
      uint32_t sec = (uint32_t)g_http.arg("sec").toInt();
      if (sec < 10 || sec > 180) sec = 60;
      startAdoptMode(sec);
    }
    g_http.send(200, "text/plain", g_adoptLastMsg);
  });
  g_http.on("/api/flea", HTTP_POST, []() {
    if (g_http.hasArg("src")) {
      g_fleaSrc = (uint8_t)constrain(g_http.arg("src").toInt(), 0, 7);
    }
    if (g_http.hasArg("offset")) {
      g_fleaOffsetHz = (int16_t)constrain(g_http.arg("offset").toInt(), -250, 250);
    }
    if (g_http.hasArg("gain")) {
      g_fleaGain = (uint8_t)constrain(g_http.arg("gain").toInt(), 1, 127);
    }
    if (g_http.hasArg("autocal")) {
      g_fleaAutoCal = (g_http.arg("autocal") == "1" || g_http.arg("autocal") == "true");
    }
    if (g_http.hasArg("url")) {
      g_fleaUrl = g_http.arg("url");
      g_fleaUrl.trim();
    }
    saveFleaConfigToNvs();
    if (g_http.hasArg("tx")) {
      String tx = g_http.arg("tx");
      if (tx == "1" || tx == "on") startFleaBeacon(15);
      else stopFleaBeacon();
    }
    g_http.send(200, "text/plain", g_fleaStatus);
  });
  g_http.on("/api/wifi/del", HTTP_POST, []() {
    removeWifiNet((size_t)g_http.arg("idx").toInt());
    g_http.send(200, "text/plain", "Removed");
  });
  g_http.on("/api/reboot", HTTP_POST, []() {
    g_http.send(200, "text/plain", "Rebooting...");
    delay(200);
    ESP.restart();
  });
  g_http.onNotFound([]() {
    g_http.sendHeader("Location", String("http://") + (g_apMode ? WiFi.softAPIP().toString() : WiFi.localIP().toString()) + "/", true);
    g_http.send(302, "text/plain", "");
  });
  g_http.begin();
}

// -----------------------------------------------------------------------------
// USB Serial CLI
// -----------------------------------------------------------------------------
static void printStatus() {
  String ip = g_apMode ? WiFi.softAPIP().toString() : WiFi.localIP().toString();
  Serial.printf(
    "[HUB] host=%s.local mode=%s ssid=%s ip=%s tci=ws://%s:%u clients=%u live_nodes=%u freq=%lu dsp=%s az=%.1f floor=%.1fdB\n",
    g_hostname.c_str(), g_apMode ? "AP" : "STA",
    (g_apMode ? g_apSsid : WiFi.SSID()).c_str(), ip.c_str(), ip.c_str(), TCI_WS_PORT,
    (unsigned)countTciClients(), (unsigned)countLiveConnectedNodes(),
    (unsigned long)g_freqHz, modeToTci(g_mode), g_steerAzDeg, g_floorDeltaDb
  );
}

static void handleCli(String line) {
  line.trim();
  if (line.length() == 0) return;
  if (line == "status" || line == "?") {
    printStatus();
  } else if (line == "help") {
    Serial.println("Commands: status | wifi list | wifi add \"<ssid>\" \"<pass>\" | adopt [stop] | aponly <on|off> | node add <ip> | tune <hz> | mode <snr|mvdr|manual|beam> | cal | sim <on|off> | reboot");
  } else if (line == "adopt") {
    startAdoptMode(60);
    printStatus();
  } else if (line == "adopt stop") {
    stopAdoptMode();
    printStatus();
  } else if (line == "wifi list") {
    for (size_t i = 0; i < g_wifiCount; i++) Serial.printf("  %u. %s\n", (unsigned)(i + 1), g_wifiNets[i].ssid.c_str());
  } else if (line.startsWith("wifi add ")) {
    String rest = line.substring(9); rest.trim();
    String s, p;
    if (rest.startsWith("\"")) {
      int q2 = rest.indexOf('"', 1);
      if (q2 > 1) {
        s = rest.substring(1, q2);
        String rem = rest.substring(q2 + 1); rem.trim();
        if (rem.startsWith("\"") && rem.endsWith("\"") && rem.length() >= 2) p = rem.substring(1, rem.length() - 1);
        else p = rem;
      }
    } else {
      int sp = rest.indexOf(' ');
      s = (sp > 0) ? rest.substring(0, sp) : rest;
      p = (sp > 0) ? rest.substring(sp + 1) : "";
    }
    if (s.length()) {
      syncNewWifiToAllNodes(s, p);
      addOrUpdateWifiNet(s, p, true);
      g_apOnly = false; g_prefs.putBool("ap_only", false);
      connectWifiSta();
      printStatus();
    }
  } else if (line.startsWith("aponly ")) {
    String v = line.substring(7); v.trim();
    g_apOnly = (v == "on" || v == "1" || v == "true");
    g_prefs.putBool("ap_only", g_apOnly);
    connectWifiSta();
    printStatus();
  } else if (line.startsWith("node add ")) {
    String ip = line.substring(9); ip.trim();
    upsertDiscoveredNode(ip, DEFAULT_NODE_TCP_PORT, ip, "", "", true, 115200, -50);
  } else if (line.startsWith("tune ")) {
    uint32_t hz = (uint32_t)strtoul(line.substring(5).c_str(), nullptr, 10);
    if (hz >= 100000UL) {
      retuneAllNodes(hz);
      tciBroadcastText("vfo:0,0," + String((unsigned long)g_freqHz) + ";");
      printStatus();
    }
  } else if (line == "cal") {
    for (size_t i = 0; i < MAX_NODES; i++) g_calAcc[i] = Cf32(0.0f, 0.0f);
    g_calSamples = 0; g_calActive = true;
    g_calStatus = "Auto-Cal: Acquiring phases...";
    tciBroadcastText("hiram_cal:active," + sanitizeTci(g_calStatus) + ";");
  } else if (line.startsWith("sim ")) {
    String v = line.substring(4); v.trim();
    g_forceSim = (v == "on" || v == "1" || v == "true");
    printStatus();
  } else if (line == "reboot") {
    ESP.restart();
  }
}

static void pollCli() {
  while (Serial.available()) {
    char c = (char)Serial.read();
    if (c == '\r' || c == '\n') {
      if (g_cliLine.length()) { handleCli(g_cliLine); g_cliLine = ""; }
    } else if (g_cliLine.length() < 192) {
      g_cliLine += c;
    }
  }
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
  g_hostname = "hiram-array";

  Serial.println();
  Serial.println("=======================================================");
  Serial.println(" Hiram Phased RX — Standalone XIAO ESP32-S3 Array Hub");
  Serial.printf(" Host: %s.local  TCI: :%u  UDP: :%u  HTTP: :%u\n",
                g_hostname.c_str(), TCI_WS_PORT, UDP_BEACON_PORT, HTTP_UI_PORT);
  Serial.println("=======================================================");

  g_prefs.begin("hiram-hub", false);
  loadConfigFromNvs();
  resetDspState();

  connectWifiSta();
  setupHttpServer();
  g_udp.begin(UDP_BEACON_PORT);
  g_wsServer.begin();
  g_wsServer.setNoDelay(true);

  printStatus();
}

void loop() {
  uint32_t now = millis();
  pollCli();
  if (g_apMode) g_dns.processNextRequest();
  g_http.handleClient();

  if (g_wifiReconnReq) {
    g_wifiReconnReq = false;
    delay(200);
    connectWifiSta();
  }

  if (!g_apMode && now - g_lastWifiChkMs > 15000) {
    g_lastWifiChkMs = now;
    if (WiFi.status() != WL_CONNECTED) {
      Serial.println("[NET] STA dropped — re-scanning...");
      connectWifiSta();
    }
  }

  if (g_adoptActive && (int32_t)(now - g_adoptEndsMs) >= 0) {
    stopAdoptMode();
  }
  if (g_fleaTxOn && (int32_t)(now - g_fleaTxEndsMs) >= 0) {
    stopFleaBeacon();
  }

  pollUdpBeacons();
  pollNodes();
  stepDspBlock();
  pollTciServer();

  // Status LED: fast blink while adopting new nodes, solid ON when TCI client connected, slow blink idle
  bool ledOn = g_adoptActive ? (((now / 120) % 2) == 0)
                             : ((countTciClients() > 0) ? true : (((now / (g_apMode ? 350 : 900)) % 2) == 0));
  digitalWrite(LED_PIN, ledOn ? LOW : HIGH);
  delay(1);
}

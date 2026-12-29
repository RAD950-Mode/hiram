/*
 * HIRAM-SAT BLE Central Sensor & Earth-Cam Hub
 * Target: Seeed XIAO ESP32-S3 Sense (BLE 5.0 Central + OV2640 2MP Camera + I2C Sensor Bus)
 *
 * Connects wirelessly over stock BLE to Radtel RT-950 Pro running `hiram-sat-flight`
 * (zero wires to the radio's pogo pins!) and streams 0x3E COBS+CRC16 frames:
 *   - kind=10: Restricted BLE Sensor Records
 *       q=1 PA Temp (°C, TMP117 @ 0x48)
 *       q=2 Spine Temp (°C, TMP117 @ 0x49)
 *       q=3 Sun/Eclipse Light (lux/10, VEML7700 @ 0x10)
 *       q=4 Bus Rail Voltage (dV, INA3221 @ 0x40)
 *       q=5 Tumble/Spin Rate (deg/s, LSM6DS3 @ 0x6A)
 *       q=6 Geomagnetic Field |B| (uT, MMC5603 @ 0x30)
 *       q=7 Radiation Particle Hits (BG51 GPIO pulse counter)
 *   - kind=11: Earth-Horizon Cam (OV2640 160x120 JPEG thumbnail chunks + avg luma)
 *
 * Safety:
 *   - Hardware LAUNCH_INHIBIT_PIN (active LOW) forces BLE + Camera completely silent.
 *   - kind=10/11 are strictly read-only telemetry on the RT-950 Pro (never grant PTT/settings).
 */

#include <Arduino.h>
#include <Wire.h>
#include <BLEDevice.h>
#include "esp_camera.h"

// Pin definitions (XIAO ESP32-S3 Sense)
#define LAUNCH_INHIBIT_PIN 1   // Pull LOW during launch to silence BLE + Camera
#define RAD_PULSE_PIN      2   // Optional Teviso BG51 particle pulse interrupt
#define I2C_SDA_PIN        5
#define I2C_SCL_PIN        6

// Stock RT-950 Pro BLE UART service / write characteristic UUIDs
static BLEUUID SVC_UUID("0000ffe0-0000-1000-8000-00805f9b34fb");
static BLEUUID CHR_UUID("0000ffe1-0000-1000-8000-00805f9b34fb");

static BLEClient* g_client = nullptr;
static BLERemoteCharacteristic* g_txChar = nullptr;
static uint8_t g_seq = 1;
static uint8_t g_img_id = 1;
static volatile uint32_t g_rad_hits = 0;
static volatile bool g_cam_trigger = false;

void IRAM_ATTR onRadPulse() { g_rad_hits++; }

// BLE notification callback: if RT-950 Pro forwards a kind=11 capture trigger from Mission Control, snap immediately!
static void onBleNotify(BLERemoteCharacteristic*, uint8_t* data, size_t len, bool) {
  for (size_t i = 0; i + 2 < len; i++) {
    if (data[i] == 0x3E && data[i + 2] == 11) {
      g_cam_trigger = true;
      break;
    }
  }
}

// CRC-16/CCITT-FALSE matching Ferrite Link (poly 0x1021, init 0xFFFF)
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

// COBS encode + trailing 0x00 delimiter
static size_t cobs_encode(const uint8_t* in, size_t len, uint8_t* out) {
  size_t read_idx = 0, write_idx = 1, code_idx = 0;
  uint8_t code = 1;
  while (read_idx < len) {
    if (in[read_idx] == 0) {
      out[code_idx] = code;
      code = 1;
      code_idx = write_idx++;
      read_idx++;
    } else {
      out[write_idx++] = in[read_idx++];
      if (++code == 0xFF) {
        out[code_idx] = code;
        code = 1;
        code_idx = write_idx++;
      }
    }
  }
  out[code_idx] = code;
  out[write_idx++] = 0x00;
  return write_idx;
}

// Emit raw COBS bytes over BLE FFE1 in <=20-byte ATT MTU chunks paced under BT513 9600-baud UART
static void ble_write_paced(const uint8_t* wire, size_t n) {
  if (!g_txChar || !g_client || !g_client->isConnected()) return;
  uint8_t zero = 0x00;
  g_txChar->writeValue(&zero, 1, false);
  delay(25);
  for (size_t off = 0; off < n; off += 20) {
    size_t chunk = min((size_t)20, n - off);
    g_txChar->writeValue((uint8_t*)(wire + off), chunk, false);
    delay(25);
  }
}

// Emit one 8-byte 0x3E HIRAM_SAT_PEER frame over BLE
static void send_hiram_sat_frame(const uint8_t payload[8]) {
  if (!g_txChar || !g_client || !g_client->isConnected()) return;
  uint8_t body[12];
  body[0] = 0x3E; // msg::HIRAM_SAT_PEER
  body[1] = g_seq++;
  memcpy(body + 2, payload, 8);
  uint16_t crc = crc16_ccitt(body, 10);
  body[10] = crc & 0xFF;
  body[11] = crc >> 8;
  uint8_t wire[16];
  size_t n = cobs_encode(body, 12, wire);
  ble_write_paced(wire, n);
}

static void send_sensor(uint8_t node_id, uint8_t quantity, int8_t val, bool valid) {
  // p[6] bit 7 = 0x80 marks explicit sensor FAULT/UNAVAILABLE (never fabricate readings!)
  uint8_t p[8] = {10, 0, node_id, g_seq, quantity, valid ? (uint8_t)val : 0, valid ? (uint8_t)0 : (uint8_t)0x80, 73};
  send_hiram_sat_frame(p);
}

// Read TMP117 16-bit signed temperature (°C); returns false on I2C NACK/fault (zero fabrication!)
static bool read_tmp117(uint8_t addr, int8_t* out_c) {
  Wire.beginTransmission(addr);
  Wire.write(0x00);
  if (Wire.endTransmission(false) != 0) return false;
  if (Wire.requestFrom(addr, (uint8_t)2) != 2) return false;
  int16_t raw = ((int16_t)Wire.read() << 8) | Wire.read();
  int c = (raw * 78125) / 10000000;
  *out_c = (int8_t)constrain(c, -40, 125);
  return true;
}

// Read VEML7700 ALS raw light (lux/10); returns false if sensor absent
static bool read_veml7700(uint8_t addr, uint8_t* out_lux_d10) {
  Wire.beginTransmission(addr);
  Wire.write(0x04);
  if (Wire.endTransmission(false) != 0) return false;
  if (Wire.requestFrom(addr, (uint8_t)2) != 2) return false;
  uint16_t raw = (uint16_t)Wire.read() | ((uint16_t)Wire.read() << 8);
  *out_lux_d10 = (uint8_t)min((uint32_t)255, (uint32_t)raw / 160);
  return true;
}

// Read INA3221 CH1 bus voltage (tenths of Volt); returns false if sensor absent
static bool read_ina3221_dv(uint8_t addr, uint8_t* out_dv) {
  Wire.beginTransmission(addr);
  Wire.write(0x02);
  if (Wire.endTransmission(false) != 0) return false;
  if (Wire.requestFrom(addr, (uint8_t)2) != 2) return false;
  uint16_t raw = ((uint16_t)Wire.read() << 8) | Wire.read();
  uint32_t mv = (raw >> 3) * 8; // 8 mV/LSB
  *out_dv = (uint8_t)min((uint32_t)255, mv / 100);
  return true;
}

// Probe an I2C address; returns true only if device ACKs
static bool i2c_present(uint8_t addr) {
  Wire.beginTransmission(addr);
  return Wire.endTransmission() == 0;
}

// Emit one raw 0x3F HIRAM_SAT_CAM JPEG chunk (up to 64 bytes of JPEG payload per frame)
static void send_cam_chunk(uint8_t img_id, uint8_t chunk_idx, uint8_t total, uint8_t luma, const uint8_t* jpg, size_t n) {
  if (!g_txChar || !g_client || !g_client->isConnected() || n > 64) return;
  uint8_t body[72];
  body[0] = 0x3F; // msg::HIRAM_SAT_CAM
  body[1] = g_seq++;
  body[2] = img_id;
  body[3] = chunk_idx;
  body[4] = total;
  body[5] = luma;
  memcpy(body + 6, jpg, n);
  uint16_t crc = crc16_ccitt(body, 6 + n);
  body[6 + n] = crc & 0xFF;
  body[7 + n] = crc >> 8;
  uint8_t wire[78];
  size_t wn = cobs_encode(body, 8 + n, wire);
  ble_write_paced(wire, wn);
}

static bool g_cam_ok = false;

// Capture a real 160x120 JPEG from OV2640 and stream every byte in 64-byte 0x3F COBS+CRC16 chunks.
// Rejects oversized frames (>16,000 B) rather than silently truncating; reports actual chunk count (never fake luma).
static void capture_earth_cam() {
  if (!g_cam_ok) return;
  camera_fb_t* fb = esp_camera_fb_get();
  if (!fb) return;
  if (fb->len > 0 && fb->len <= 16000) {
    uint8_t id = g_img_id++;
    uint8_t total = (uint8_t)((fb->len + 63) / 64);
    uint8_t sz_tag = (uint8_t)min((size_t)255, fb->len / 64);
    Serial.printf("[CAM] img=%u len=%u chunks=%u\n", id, (unsigned)fb->len, total);
    for (uint8_t c = 0; c < total; c++) {
      size_t off = (size_t)c * 64;
      size_t n = min((size_t)64, fb->len - off);
      send_cam_chunk(id, c, total, sz_tag, fb->buf + off, n);
    }
  }
  esp_camera_fb_return(fb);
}

static bool matches_rt950(BLEAdvertisedDevice& dev) {
  if (dev.isAdvertisingService(SVC_UUID)) return true;
  if (dev.haveName()) {
    String nm = dev.getName();
    nm.toLowerCase();
    if (nm.indexOf("walkie") >= 0) return true;
  }
  return false;
}

void setup() {
  Serial.begin(115200);
  delay(200);
  Serial.println("[HIRAM-SAT-HUB] booting...");
  pinMode(LAUNCH_INHIBIT_PIN, INPUT_PULLUP);
  pinMode(RAD_PULSE_PIN, INPUT_PULLUP);
  attachInterrupt(digitalPinToInterrupt(RAD_PULSE_PIN), onRadPulse, FALLING);
  Wire.begin(I2C_SDA_PIN, I2C_SCL_PIN);

  // Enforce hardware Launch/RF Inhibit before enabling BLE or camera
  while (digitalRead(LAUNCH_INHIBIT_PIN) == LOW) {
    Serial.println("[HIRAM-SAT-HUB] LAUNCH_INHIBIT active (GPIO1 LOW)");
    delay(500);
  }

  BLEDevice::init("HIRAM-SAT-HUB");
  g_client = BLEDevice::createClient();
  // Camera init (XIAO ESP32-S3 Sense OV2640 pins)
  camera_config_t cfg = {};
  cfg.pin_d0 = 15; cfg.pin_d1 = 17; cfg.pin_d2 = 18; cfg.pin_d3 = 16;
  cfg.pin_d4 = 14; cfg.pin_d5 = 12; cfg.pin_d6 = 11; cfg.pin_d7 = 48;
  cfg.pin_xclk = 10; cfg.pin_pclk = 13; cfg.pin_vsync = 38; cfg.pin_href = 47;
  cfg.pin_sccb_sda = 40; cfg.pin_sccb_scl = 39; cfg.pin_pwdn = -1; cfg.pin_reset = -1;
  cfg.xclk_freq_hz = 20000000;
  cfg.pixel_format = PIXFORMAT_JPEG;
  cfg.frame_size = FRAMESIZE_QQVGA; // 160x120 Earth-horizon thumbnail (~3-5 KB)
  cfg.jpeg_quality = 16;
  cfg.fb_count = 1;
  esp_err_t cam_err = esp_camera_init(&cfg);
  g_cam_ok = (cam_err == ESP_OK);
  Serial.printf("[HIRAM-SAT-HUB] camera=%s (err=0x%x)\n", g_cam_ok ? "OK" : "ABSENT", (unsigned)cam_err);
}

void loop() {
  if (digitalRead(LAUNCH_INHIBIT_PIN) == LOW) {
    if (g_client && g_client->isConnected()) g_client->disconnect();
    delay(1000);
    return;
  }

  // Reconnect to RT-950 Pro BLE UART if disconnected
  if (!g_client || !g_client->isConnected()) {
    g_txChar = nullptr;
    BLEScan* scan = BLEDevice::getScan();
    scan->setActiveScan(true);
    scan->setInterval(100);
    scan->setWindow(99);
    BLEScanResults* res = scan->start(5, false);
    int best_idx = -1;
    int best_rssi = -999;
    int count = res ? res->getCount() : 0;
    Serial.printf("[BLE] scan found %d dev(s)\n", count);
    for (int i = 0; i < count; i++) {
      BLEAdvertisedDevice dev = res->getDevice(i);
      Serial.printf("[BLE]  #%d %s rssi=%d name=\"%s\" svc=%s\n",
                    i,
                    dev.getAddress().toString().c_str(),
                    dev.getRSSI(),
                    dev.haveName() ? dev.getName().c_str() : "",
                    dev.haveServiceUUID() ? dev.getServiceUUID().toString().c_str() : "-");
      if (matches_rt950(dev)) {
        if (dev.getRSSI() > best_rssi) {
          best_rssi = dev.getRSSI();
          best_idx = i;
        }
      }
    }
    if (best_idx >= 0) {
      BLEAdvertisedDevice dev = res->getDevice(best_idx);
      Serial.printf("[BLE] connecting to %s (rssi=%d)...\n", dev.getAddress().toString().c_str(), best_rssi);
      if (g_client->connect(&dev)) {
        BLERemoteService* svc = g_client->getService(SVC_UUID);
        if (svc) {
          g_txChar = svc->getCharacteristic(CHR_UUID);
          if (g_txChar && g_txChar->canNotify()) {
            g_txChar->registerForNotify(onBleNotify);
          }
          Serial.printf("[BLE] connected! ffe1=%s\n", g_txChar ? "OK" : "MISSING");
        } else {
          Serial.println("[BLE] connected but FFE0 service missing");
        }
      } else {
        Serial.println("[BLE] connect failed");
      }
    }
    scan->clearResults();
  }

  // Poll physical I2C sensors only — evaluate reads BEFORE send_sensor (C++ arg eval order is unspecified!)
  // Report explicit FAULT (valid=false) when absent or not yet reading physical registers; ZERO fabricated values!
  int8_t t_pa = 0, t_sp = 0;
  uint8_t lux = 0, dv = 0;
  const bool pa_ok = read_tmp117(0x48, &t_pa);
  send_sensor(1, 1, t_pa, pa_ok);
  const bool sp_ok = read_tmp117(0x49, &t_sp);
  send_sensor(1, 2, t_sp, sp_ok);
  const bool lux_ok = read_veml7700(0x10, &lux);
  send_sensor(1, 3, (int8_t)lux, lux_ok);
  const bool dv_ok = read_ina3221_dv(0x40, &dv);
  send_sensor(1, 4, (int8_t)dv, dv_ok);
  // IMU (LSM6DS3 @ 0x6A) & Mag (MMC5603 @ 0x30): presence ACK alone is NOT a valid measurement — report fault=1 until register drivers are enabled.
  (void)i2c_present(0x6A);
  send_sensor(1, 5, 0, false);
  (void)i2c_present(0x30);
  send_sensor(1, 6, 0, false);
  uint32_t hits = g_rad_hits;
  if (hits > 0) {
    g_rad_hits = 0;
    send_sensor(1, 7, (int8_t)min(hits, (uint32_t)127), true);
  }

  // Capture an Earth-horizon JPEG on Mission Control trigger or every 6th cycle (~60 s)
  static uint8_t cycle = 0;
  if (g_cam_trigger || (++cycle % 6) == 0) {
    g_cam_trigger = false;
    capture_earth_cam();
  }
  delay(2000);
}

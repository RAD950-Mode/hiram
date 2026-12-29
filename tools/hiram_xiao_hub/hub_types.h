#pragma once

#include <Arduino.h>
#include <WiFi.h>
#include <math.h>

static constexpr uint16_t DEFAULT_NODE_TCP_PORT = 9500;
static constexpr size_t   NODE_IQ_RING          = 512;

struct Cf32 {
  float re;
  float im;
  inline Cf32() : re(0.0f), im(0.0f) {}
  inline Cf32(float r, float i) : re(r), im(i) {}
  inline Cf32 conj() const { return Cf32(re, -im); }
  inline float norm2() const { return re * re + im * im; }
  inline float abs() const { return sqrtf(norm2()); }
  inline float arg() const { return atan2f(im, re); }
  inline Cf32 operator+(const Cf32& o) const { return Cf32(re + o.re, im + o.im); }
  inline Cf32 operator-(const Cf32& o) const { return Cf32(re - o.re, im - o.im); }
  inline Cf32 operator*(const Cf32& o) const { return Cf32(re * o.re - im * o.im, re * o.im + im * o.re); }
  inline Cf32 operator*(float s) const { return Cf32(re * s, im * s); }
  static inline Cf32 fromPolar(float r, float th) { return Cf32(r * cosf(th), r * sinf(th)); }
};

enum CombineMode : uint8_t {
  MODE_MANUAL = 0,
  MODE_AUTO_NULL,
  MODE_STEER_NULL,
  MODE_MRC_CURSOR,
  MODE_MRC_AZ,
  MODE_RADIO_A,
  MODE_RADIO_B,
};

enum ArrayLayout : uint8_t {
  LAYOUT_LINE = 0,
  LAYOUT_POLYGON,
  LAYOUT_GPS,
};

struct WifiCred {
  String ssid;
  String pass;
};

struct RadioNode {
  bool       active        = false;
  String     ip;
  uint16_t   port          = DEFAULT_NODE_TCP_PORT;
  String     host;
  String     uid;
  String     bleMac;
  bool       bleReady      = false;
  uint32_t   bleRate       = 9600;
  int        bleRssi       = -127;
  uint32_t   lastBeaconMs  = 0;
  uint32_t   lastPktMs     = 0;
  uint32_t   lastKeepaliveMs = 0;
  uint32_t   nextReconnMs  = 0;
  WiFiClient tcp;
  bool       tuned         = false;
  uint8_t    seq           = 1;
  uint8_t    rxAcc[256];
  size_t     rxAccLen      = 0;
  uint64_t   packets       = 0;
  uint64_t   drops         = 0;
  bool       hasPrevSeq    = false;
  uint16_t   prevSeq       = 0;
  uint8_t    battPct       = 0;
  uint8_t    pntFix        = 0;
  float      rms           = 0.0f;
  Cf32       iqBuf[NODE_IQ_RING];
  size_t     iqHead        = 0;
  size_t     iqTail        = 0;

  inline size_t iqAvail() const {
    return (iqHead + NODE_IQ_RING - iqTail) % NODE_IQ_RING;
  }
  inline void iqPush(Cf32 s) {
    size_t next = (iqHead + 1) % NODE_IQ_RING;
    if (next == iqTail) iqTail = (iqTail + 1) % NODE_IQ_RING;
    iqBuf[iqHead] = s;
    iqHead = next;
  }
  inline Cf32 iqPop() {
    if (iqTail == iqHead) return Cf32(0.0f, 0.0f);
    Cf32 s = iqBuf[iqTail];
    iqTail = (iqTail + 1) % NODE_IQ_RING;
    return s;
  }
  inline void iqClear() { iqHead = iqTail = 0; }
};

struct TciClient {
  bool       active      = false;
  bool       handshaked  = false;
  WiFiClient tcp;
  bool       audioOn     = false;
  bool       iqOn        = false;
  String     httpBuf;
  uint8_t    wsBuf[1024];
  size_t     wsLen       = 0;
  uint32_t   connectedMs = 0;
};

//! Physics-informed real-time 12 kHz Polar EER SSB modulator & Digital Predistortion.
//!
//! Built from coherent complex-IQ hardware plant identification of the RT-950 Pro RF transmit chain:
//! - Absolute-voltage 33-point inverse AM-AM LUT driving continuous 12-bit `DAC2` (`EN2=1, D2OBDIS=0`),
//!   preserving the physical MOSFET turn-on knee across Low, Mid, and High power (`cap_pa <= high_pa`).
//! - 3-pole Bessel-like `PA5` envelope network digital twin at `12 kHz` driving a 33-point static AM-PM LUT.
//! - Band-limited `320 Hz` lead pre-emphasis with matched `REG_40` phase delay.
//! - Exact `BK4829` `REG_40` (`exp = 8, m0 = 128`) closed-loop wrapped phase tracker (`22.567 Hz/LSB`
//!   at nominal `slope_1e4 = 3612`, reconciled to `< 0.1 Hz` against multi-mantissa RF captures).
//! - Dual production modes:
//!   - [`PolarMode::Linear`] (V5): 31-tap linear-phase real `[240..2400 Hz]` voice BPF ->
//!     15-tap Half-Band 2x -> 47-tap Blackman Hilbert -> 12 kHz Physics-DPD (zero compression,
//!     `±0.03 dB` flat passband across `700..1900 Hz`, `-55..-80 dB` brickwall above `2.7 kHz`
//!     so broadband live-mic speech cannot alias through `HB15` while `Hilb12` kills `-4.1 kHz` images).
//!   - [`PolarMode::DxVoice`] (V11): 300 Hz HPF -> 4-stage All-Pass phase disperser -> 31-tap Hilbert ->
//!     soft-knee analytic CESSB (`2.2x / 0.50`) -> 31-tap flat-passband Kaiser complex USB filter ->
//!     15-tap complex Half-Band 2x -> 12 kHz Physics-DPD.
//! - Dual selectable hardware calibration profiles ([`PolarProfile::W1Lab`] reference and
//!   [`PolarProfile::Midpoint`] dual-radio model) for cross-radio qualification.

use core::sync::atomic::AtomicU32;

/// Published in `uistate.rs` when non-zero (`physdpd run=...`) to confirm active mode, profile,
/// active `cap_pa`, and band `high_pa` on-radio during bench verification.
pub static PHYS_RUN: AtomicU32 = AtomicU32::new(0);

/// Active Polar EER speech processing mode (both execute at `12 kHz`, `REG_40 exp = 8`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum PolarMode {
    /// Natural / Linear (V5): transparent 12 kHz Hilbert + Physics-DPD.
    Linear = 0,
    /// DX Voice (V11): zero-FFT causal all-pass + soft-knee CESSB + Kaiser USB + 12 kHz Physics-DPD.
    DxVoice = 1,
}

/// Hardware transmitter physics profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum PolarProfile {
    /// Exact Stage 2 verified `W1LAB` reference calibration (`fc1=129.9 Hz, Q=0.616, fc2=198.5 Hz`).
    W1Lab = 1,
    /// Dual-radio (`W1LAB` + `rt950-5`) midpoint calibration (`fc1=175.6 Hz, Q=0.730, fc2=136.7 Hz`).
    Midpoint = 2,
}

impl PolarProfile {
    /// Production default profile (selected after cross-radio verification on `rt950-5` and `W1LAB`).
    pub const DEFAULT: Self = Self::W1Lab;

    /// Decode an optional bench profile override (`0` -> default, `1` -> `W1Lab`, `2` -> `Midpoint`).
    #[inline]
    pub const fn from_override(code: u8) -> Self {
        match code {
            1 => Self::W1Lab,
            2 => Self::Midpoint,
            _ => Self::DEFAULT,
        }
    }
}

struct ProfileParams {
    inv_amam_q12: &'static [u16; 33],
    ampm_rad: &'static [f32; 33],
    // 12 kHz bilinear 3-pole PA5 digital twin (DF2T biquad + 1-pole)
    b0: f32,
    b1: f32,
    a1: f32,
    a2: f32,
    p0: f32,
    pa1: f32,
    delay_ticks: usize,
    lead_alpha: f32,
    ampm_k: f32,
}

/// 33-point W1LAB measured inverse AM-AM LUT (`v_abs` in `0.0..=1.0` -> `DAC2` fraction `0..=4095`).
const W1LAB_INV_AMAM_Q12: [u16; 33] = [
       0,  268,  535,  803, 1070, 1338, 1459, 1577,
    1901, 2186, 2380, 2511, 2681, 2978, 3092, 3180,
    3266, 3341, 3412, 3479, 3544, 3603, 3656, 3709,
    3759, 3803, 3845, 3880, 3914, 3946, 3980, 4016,
    4095,
];

/// 33-point W1LAB measured static AM-PM LUT (`u_filt` in `0.0..=1.0` -> PA phase shift in radians).
const W1LAB_AMPM_RAD: [f32; 33] = [
    0.36386, 0.36386, 0.36386, 0.36386, 0.36386, 0.36386,
    0.36386, 0.39270, 0.47365, 0.57400, 0.68030, 0.83793,
    1.01763, 1.10588, 1.10306, 1.01966, 0.82324, 0.59513,
    0.40747, 0.26343, 0.16030, 0.08670, 0.03167, -0.01143,
    -0.04086, -0.05551, -0.06206, -0.06334, -0.05795, -0.04803,
    -0.03253, -0.01323, 0.00000,
];

/// 33-point dual-radio (`W1LAB` + `rt950-5`) midpoint inverse AM-AM LUT (`0..=4095`).
const MID_INV_AMAM_Q12: [u16; 33] = [
       0,  300,  600,  900, 1199, 1479, 1603, 1852,
    1951, 2231, 2340, 2439, 2636, 2748, 2835, 3079,
    3168, 3250, 3323, 3394, 3459, 3526, 3592, 3648,
    3703, 3756, 3805, 3852, 3897, 3941, 3983, 4030,
    4095,
];

/// 33-point dual-radio (`W1LAB` + `rt950-5`) midpoint static AM-PM LUT (radians).
const MID_AMPM_RAD: [f32; 33] = [
    0.57825, 0.57825, 0.57825, 0.57825, 0.57825, 0.57825,
    0.57815, 0.58186, 0.60420, 0.66400, 0.76418, 0.88991,
    1.01127, 1.07198, 0.98150, 0.73974, 0.48544, 0.29324,
    0.15234, 0.05928, 0.00222, -0.03345, -0.05798, -0.07664,
    -0.08953, -0.09776, -0.10121, -0.09708, -0.08560, -0.06810,
    -0.04489, -0.02094, 0.00000,
];

const PROFILE_W1LAB: ProfileParams = ProfileParams {
    inv_amam_q12: &W1LAB_INV_AMAM_Q12,
    ampm_rad: &W1LAB_AMPM_RAD,
    b0: 1.094_818_2e-3,
    b1: 2.189_636_4e-3,
    a1: -1.891_097_3,
    a2: 0.895_476_60,
    p0: 4.940_000_0e-2,
    pa1: -0.901_200_0,
    delay_ticks: 22,
    lead_alpha: 2.5,
    ampm_k: 1.0,
};

const PROFILE_MIDPOINT: ProfileParams = ProfileParams {
    inv_amam_q12: &MID_INV_AMAM_Q12,
    ampm_rad: &MID_AMPM_RAD,
    b0: 1.984_268_7e-3,
    b1: 3.968_537_5e-3,
    a1: -1.873_809_3,
    a2: 0.881_746_37,
    p0: 3.455_145_0e-2,
    pa1: -0.930_897_10,
    delay_ticks: 20,
    lead_alpha: 2.0,
    ampm_k: 0.80,
};

#[inline]
const fn profile_params(profile: PolarProfile) -> &'static ProfileParams {
    match profile {
        PolarProfile::W1Lab => &PROFILE_W1LAB,
        PolarProfile::Midpoint => &PROFILE_MIDPOINT,
    }
}

/// 31-tap Blackman Hilbert odd taps at 6 kHz (`k = 1, 3, ..., 15`).
const HILBERT6_ODD: [f32; 8] = [
    0.628_286_9, 0.188_925_0, 0.090_313_0, 0.045_488_5,
    0.021_240_9, 0.008_175_2, 0.002_028_0, 0.000_000_0,
];

/// 47-tap Blackman Hilbert odd taps at 12 kHz (`k = 1, 3, ..., 23`).
const HILBERT12_ODD: [f32; 12] = [
    0.631_766_4, 0.198_033_3, 0.104_931_8, 0.061_984_0,
    0.037_163_2, 0.021_695_2, 0.011_992_7, 0.006_104_5,
    0.002_743_6, 0.000_991_6, 0.000_209_0, 0.000_000_0,
];

/// 31-tap linear-phase Kaiser(4.5) real voice BPF `[240..2400 Hz]` at 6 kHz (`k = 0..=15`, symmetric).
/// Flat `±0.03 dB` across `700..1900 Hz` and `-55..-80 dB` across `2700..3000 Hz` to prevent Half-Band
/// upsampler aliasing on live handheld mic speech without altering frozen V5 two-tone response.
const LINEAR_BPF31: [f32; 16] = [
     0.718_937_7,  0.106_832_6, -0.219_794_3,  0.026_067_2,
    -0.098_628_1, -0.048_249_5, -0.015_646_9, -0.055_780_9,
     0.001_005_6, -0.022_028_3, -0.006_978_5,  0.001_859_7,
    -0.006_265_3,  0.004_090_4, -0.000_504_1,  0.000_712_5,
];

/// 15-tap Half-Band 2x upsampler odd symmetric taps (6 kHz -> 12 kHz, Kaiser beta=5.5).
const HB15_ODD: [f32; 4] = [0.604_547_7, -0.131_632_1, 0.029_580_9, -0.002_128_6];

/// 4-stage IIR All-Pass phase disperser coefficients `(a1, r^2)` at 6 kHz (`420, 760, 1280, 1950 Hz`).
const AP4_COEFFS: [(f32, f32); 4] = [
    (-1.447_723_3, 0.640_000_0),
    (-1.147_447_9, 0.672_400_0),
    (-0.374_495_4, 0.672_400_0),
    ( 0.726_384_8, 0.640_000_0),
];

/// 31-tap flat-passband Kaiser(3.5) complex USB bandpass filter `[225..2475 Hz]` @ 6 kHz
/// (`k = 0..=15`; conjugate symmetric `h[-k] = conj(h[+k])`, `-49.8 dB` image stopband).
const CESSB_USB31: [(f32, f32); 16] = [
    ( 0.375_808_9,  0.000_000_0),
    ( 0.045_802_6,  0.289_186_2),
    (-0.104_482_4,  0.033_948_4),
    ( 0.017_409_2,  0.034_167_4),
    (-0.058_019_6,  0.042_153_7),
    (-0.014_604_8, -0.014_604_8),
    (-0.017_323_6,  0.023_843_8),
    (-0.026_820_5, -0.013_665_7),
    ( 0.000_000_0,  0.000_000_0),
    (-0.018_223_8, -0.002_886_4),
    ( 0.000_000_0, -0.010_936_9),
    (-0.004_460_8,  0.000_706_5),
    (-0.002_723_6, -0.008_382_4),
    ( 0.002_177_7, -0.001_109_6),
    (-0.001_842_4, -0.002_535_9),
    ( 0.001_883_0, -0.001_883_0),
];

#[inline(always)]
fn sqrt_f32(x: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    #[cfg(all(target_arch = "arm", target_feature = "vfp2sp"))]
    {
        let out: f32;
        unsafe {
            core::arch::asm!(
                "vsqrt.f32 {out}, {x}",
                x = in(sreg) x,
                out = out(sreg) out,
                options(pure, nomem, nostack),
            );
        }
        return out;
    }
    #[cfg(not(all(target_arch = "arm", target_feature = "vfp2sp")))]
    {
        let mut y = f32::from_bits((x.to_bits() >> 1) + 0x1FC0_0000);
        y = 0.5 * (y + x / y);
        y = 0.5 * (y + x / y);
        0.5 * (y + x / y)
    }
}

#[inline]
fn atan2_f32(y: f32, x: f32) -> f32 {
    const PI: f32 = core::f32::consts::PI;
    const HALF_PI: f32 = core::f32::consts::FRAC_PI_2;
    if x == 0.0 {
        return if y > 0.0 { HALF_PI } else if y < 0.0 { -HALF_PI } else { 0.0 };
    }
    let ax = if x < 0.0 { -x } else { x };
    let ay = if y < 0.0 { -y } else { y };
    let swap = ay > ax;
    let z = if swap { ax / ay } else { ay / ax };
    let z2 = z * z;
    let mut a = z * (0.999_866_0 + z2 * (-0.330_299_5 + z2 * (0.180_141_0 + z2 * -0.085_133_0)));
    if swap {
        a = HALF_PI - a;
    }
    if x < 0.0 {
        a = PI - a;
    }
    if y < 0.0 { -a } else { a }
}

/// Piecewise-linear interpolation on a 33-point `[0.0, 1.0]` Q12 table.
#[inline]
fn interp_u16_33(lut: &[u16; 33], x01: f32) -> f32 {
    let x = x01.clamp(0.0, 1.0) * 32.0;
    let i = (x as usize).min(31);
    let f = x - (i as f32);
    let y0 = lut[i] as f32;
    let y1 = lut[i + 1] as f32;
    (y0 + (y1 - y0) * f) * (1.0 / 4095.0)
}

#[inline]
fn interp_f32_33(lut: &[f32; 33], x01: f32) -> f32 {
    let x = x01.clamp(0.0, 1.0) * 32.0;
    let i = (x as usize).min(31);
    let f = x - (i as f32);
    let y0 = lut[i];
    let y1 = lut[i + 1];
    y0 + (y1 - y0) * f
}

/// Production 12 kHz Physics-DPD Polar EER SSB state (Radio-task static `.bss`, `~640 B`, `0 B` stack).
pub struct PolarPhysDpd {
    mode: PolarMode,
    profile: PolarProfile,
    usb: bool,
    gate_f: f32,
    cap_pa: u8,
    high_pa: u8,
    /// `cap_pa / high_pa` (`0.0..=1.0`): scales commanded `DAC2` into absolute High-power voltage units
    /// for the 3-pole `PA5` digital twin & physical AM-PM lookup across Low, Mid, and High power.
    u_cap: f32,

    // 6 kHz input HPF + 4-stage All-Pass state (DX Voice mode)
    hpf_x1: f32,
    hpf_x2: f32,
    hpf_y1: f32,
    hpf_y2: f32,
    ap_x1: [f32; 4],
    ap_x2: [f32; 4],
    ap_y1: [f32; 4],
    ap_y2: [f32; 4],

    // Shared Hilbert input ring (`[f32; 64]` = 256 B; uses 32 slots in DxVoice 6 kHz, 64 slots in Linear 12 kHz)
    h_ring: [f32; 64],
    h_pos: usize,

    // 6 kHz 31-tap Complex USB CESSB re-filter ring (`i16`, ±27000 full scale -> 128 B total)
    cusb_i: [i16; 32],
    cusb_q: [i16; 32],
    cusb_pos: usize,

    // 15-tap Half-Band 2x upsampler rings (`i16`, 32 B total)
    hb_i: [i16; 8],
    hb_q: [i16; 8],
    hb_pos: usize,

    // Analytic phase differentiator
    prev_i: f32,
    prev_q: f32,

    // Envelope VOX gate + band-limited lead + 3-pole PA5 digital twin
    vox: f32,
    u_sm: f32,
    prev_u_sm: f32,
    active_prev: bool,
    tw_s1: f32,
    tw_s2: f32,
    tw_p1: f32,
    prev_pm_rad: f32,

    // Phase delay ring (`df_hz` in 0.25 Hz Q2 units, `±8191 Hz` -> 64 B)
    df_ring: [i16; 32],
    df_pos: usize,
}

impl PolarPhysDpd {
    pub const fn new_zeroed() -> Self {
        Self {
            mode: PolarMode::DxVoice,
            profile: PolarProfile::DEFAULT,
            usb: true,
            gate_f: 0.0,
            cap_pa: 0,
            high_pa: 0,
            u_cap: 1.0,
            hpf_x1: 0.0,
            hpf_x2: 0.0,
            hpf_y1: 0.0,
            hpf_y2: 0.0,
            ap_x1: [0.0; 4],
            ap_x2: [0.0; 4],
            ap_y1: [0.0; 4],
            ap_y2: [0.0; 4],
            h_ring: [0.0; 64],
            h_pos: 0,
            cusb_i: [0; 32],
            cusb_q: [0; 32],
            cusb_pos: 0,
            hb_i: [0; 8],
            hb_q: [0; 8],
            hb_pos: 0,
            prev_i: 0.0,
            prev_q: 0.0,
            vox: 0.0,
            u_sm: 0.0,
            prev_u_sm: 0.0,
            active_prev: false,
            tw_s1: 0.0,
            tw_s2: 0.0,
            tw_p1: 0.0,
            prev_pm_rad: W1LAB_AMPM_RAD[0],
            df_ring: [0; 32],
            df_pos: 0,
        }
    }

    /// Reset all DSP state in-place (0 B stack temporary) and precompute `u_cap = cap_pa / high_pa`
    /// so the 3-pole twin and AM-PM LUT operate in true physical `DAC2` voltage units at all power levels.
    #[inline(never)]
    pub fn reset(
        &mut self,
        mode: PolarMode,
        profile: PolarProfile,
        usb: bool,
        gate: u8,
        cap_pa: u8,
        high_pa: u8,
    ) {
        let p = profile_params(profile);
        let eff_high = high_pa.max(cap_pa).max(1);
        let u_cap = if cap_pa == 0 {
            0.0
        } else {
            (cap_pa as f32) / (eff_high as f32)
        };

        self.mode = mode;
        self.profile = profile;
        self.usb = usb;
        self.gate_f = (gate as f32) * (1.0 / 255.0);
        self.cap_pa = cap_pa;
        self.high_pa = eff_high;
        self.u_cap = u_cap;

        self.hpf_x1 = 0.0;
        self.hpf_x2 = 0.0;
        self.hpf_y1 = 0.0;
        self.hpf_y2 = 0.0;
        self.ap_x1.fill(0.0);
        self.ap_x2.fill(0.0);
        self.ap_y1.fill(0.0);
        self.ap_y2.fill(0.0);
        self.h_ring.fill(0.0);
        self.h_pos = 0;
        self.cusb_i.fill(0);
        self.cusb_q.fill(0);
        self.cusb_pos = 0;
        self.hb_i.fill(0);
        self.hb_q.fill(0);
        self.hb_pos = 0;
        self.prev_i = 0.0;
        self.prev_q = 0.0;
        self.vox = 0.0;
        self.u_sm = 0.0;
        self.prev_u_sm = 0.0;
        self.active_prev = false;
        self.tw_s1 = 0.0;
        self.tw_s2 = 0.0;
        self.tw_p1 = 0.0;
        self.prev_pm_rad = p.ampm_rad[0];
        self.df_ring.fill(0);
        self.df_pos = 0;
    }

    /// Current smoothed voice-activity envelope (`0..=255`) for the live RTSSB TX mic meter.
    #[inline]
    pub fn level(&self) -> u8 {
        (self.vox * 255.0).clamp(0.0, 255.0) as u8
    }

    /// Active power-ceiling ratio `cap_pa / high_pa` (`0.0..=1.0`) for diagnostics and tests.
    #[inline]
    pub const fn u_cap(&self) -> f32 {
        self.u_cap
    }

    /// 6 kHz 31-tap Blackman Hilbert FIR -> analytic `(I, Q)`.
    #[inline]
    fn hilbert_6k(&mut self, x: f32) -> (f32, f32) {
        self.h_ring[self.h_pos] = x;
        let c = (self.h_pos + 32 - 15) & 31;
        let i_val = self.h_ring[c];
        let mut q_val = 0.0f32;
        for (idx, &hk) in HILBERT6_ODD.iter().enumerate() {
            if hk == 0.0 {
                continue;
            }
            let k = idx * 2 + 1;
            let xm = self.h_ring[(c + 32 - k) & 31];
            let xp = self.h_ring[(c + k) & 31];
            q_val += (xm - xp) * hk;
        }
        self.h_pos = (self.h_pos + 1) & 31;
        (i_val, q_val)
    }

    /// 12 kHz 47-tap Blackman Hilbert FIR -> analytic `(I, Q)`.
    #[inline]
    fn hilbert_12k(&mut self, x: f32) -> (f32, f32) {
        self.h_ring[self.h_pos] = x;
        let c = (self.h_pos + 64 - 23) & 63;
        let i_val = self.h_ring[c];
        let mut q_val = 0.0f32;
        for (idx, &hk) in HILBERT12_ODD.iter().enumerate() {
            if hk == 0.0 {
                continue;
            }
            let k = idx * 2 + 1;
            let xm = self.h_ring[(c + 64 - k) & 63];
            let xp = self.h_ring[(c + k) & 63];
            q_val += (xm - xp) * hk;
        }
        self.h_pos = (self.h_pos + 1) & 63;
        (i_val, q_val)
    }

    /// 6 kHz 31-tap linear-phase real voice BPF `[240..2400 Hz]` (`cusb_i` ring reused, 0 B extra RAM).
    #[inline]
    fn linear_bpf_6k(&mut self, pcm: i16) -> f32 {
        self.cusb_i[self.cusb_pos] = pcm;
        let c = (self.cusb_pos + 32 - 15) & 31;
        let mut acc = (self.cusb_i[c] as f32) * LINEAR_BPF31[0];
        for k in 1..=15usize {
            let im = self.cusb_i[(c + 32 - k) & 31] as f32;
            let ip = self.cusb_i[(c + k) & 31] as f32;
            acc += LINEAR_BPF31[k] * (im + ip);
        }
        self.cusb_pos = (self.cusb_pos + 1) & 31;
        acc
    }

    /// 6 kHz DX Voice front-end: 300 Hz HPF + 4-stage All-Pass + Hilbert + Soft-Knee CESSB + 31-tap USB FIR.
    #[inline]
    fn dx_voice_6k(&mut self, pcm: i16) -> (f32, f32) {
        const B0: f32 = 0.772_321_5;
        const B1: f32 = -1.544_643_0;
        const B2: f32 = 0.772_321_5;
        const A1: f32 = -1.491_517_8;
        const A2: f32 = 0.597_768_2;
        const CEIL: f32 = 27_000.0;
        const DRIVE: f32 = 2.2;
        const KNEE_RATIO: f32 = 0.50;

        // 1. 300 Hz 2nd-order HPF
        let x0 = pcm as f32;
        let mut y = B0 * x0 + B1 * self.hpf_x1 + B2 * self.hpf_x2 - A1 * self.hpf_y1 - A2 * self.hpf_y2;
        self.hpf_x2 = self.hpf_x1;
        self.hpf_x1 = x0;
        self.hpf_y2 = self.hpf_y1;
        self.hpf_y1 = y;

        // 2. 4-stage IIR All-Pass Phase Disperser (cuts speech crest factor ~2-3 dB with zero IMD)
        for s in 0..4usize {
            let (a1, r2) = AP4_COEFFS[s];
            let out = r2 * y + a1 * self.ap_x1[s] + self.ap_x2[s] - a1 * self.ap_y1[s] - r2 * self.ap_y2[s];
            self.ap_x2[s] = self.ap_x1[s];
            self.ap_x1[s] = y;
            self.ap_y2[s] = self.ap_y1[s];
            self.ap_y1[s] = out;
            y = out;
        }

        // 3. Analytic signal via 31-tap Blackman Hilbert
        let (hi, hq) = self.hilbert_6k(y);

        // 4. Soft-knee analytic complex limiter (zero opposite-sideband foldback)
        let di = hi * DRIVE;
        let dq = hq * DRIVE;
        let m = sqrt_f32(di * di + dq * dq);
        let knee = KNEE_RATIO * CEIL;
        let (ci, cq) = if m > knee && m > 1.0 {
            let span = CEIL - knee;
            let u = (m - knee) / span;
            let m_out = knee + span * (u / (1.0 + u));
            let sc = m_out / m;
            (di * sc, dq * sc)
        } else {
            (di, dq)
        };

        // 5. 31-tap flat-passband Kaiser complex USB re-filter (conjugate symmetric: 16 tap pairs)
        self.cusb_i[self.cusb_pos] = ci.clamp(-32_767.0, 32_767.0) as i16;
        self.cusb_q[self.cusb_pos] = cq.clamp(-32_767.0, 32_767.0) as i16;
        let c = (self.cusb_pos + 32 - 15) & 31;
        let mut fi = (self.cusb_i[c] as f32) * CESSB_USB31[0].0;
        let mut fq = (self.cusb_q[c] as f32) * CESSB_USB31[0].0;
        for k in 1..=15usize {
            let (hr, hi_c) = CESSB_USB31[k];
            if hr == 0.0 && hi_c == 0.0 {
                continue;
            }
            let im = self.cusb_i[(c + 32 - k) & 31] as f32;
            let qm = self.cusb_q[(c + 32 - k) & 31] as f32;
            let ip = self.cusb_i[(c + k) & 31] as f32;
            let qp = self.cusb_q[(c + k) & 31] as f32;
            fi += hr * (im + ip) - hi_c * (qm - qp);
            fq += hr * (qm + qp) + hi_c * (im - ip);
        }
        self.cusb_pos = (self.cusb_pos + 1) & 31;

        // 6. Final overshoot guard
        let fm = sqrt_f32(fi * fi + fq * fq);
        if fm > CEIL {
            let sc = CEIL / fm;
            (fi * sc, fq * sc)
        } else {
            (fi, fq)
        }
    }

    /// 15-tap Half-Band 2x upsampler step (`odd == false` pushes a new 6 kHz sample and emits the
    /// delayed exact sample; `odd == true` emits the interpolated mid-sample).
    #[inline]
    fn halfband_step(&mut self, odd: bool, new_i: f32, new_q: f32) -> (f32, f32) {
        if !odd {
            self.hb_i[self.hb_pos] = new_i.clamp(-32_767.0, 32_767.0) as i16;
            self.hb_q[self.hb_pos] = new_q.clamp(-32_767.0, 32_767.0) as i16;
            let c = (self.hb_pos + 8 - 4) & 7;
            let oi = self.hb_i[c] as f32;
            let oq = self.hb_q[c] as f32;
            self.hb_pos = (self.hb_pos + 1) & 7;
            (oi, oq)
        } else {
            let last = (self.hb_pos + 7) & 7;
            let mut oi = 0.0f32;
            let mut oq = 0.0f32;
            for (k, &hk) in HB15_ODD.iter().enumerate() {
                let a = (last + 8 - (3 - k)) & 7;
                let b = (last + 8 - (4 + k)) & 7;
                oi += (self.hb_i[a] as f32 + self.hb_i[b] as f32) * hk;
                oq += (self.hb_q[a] as f32 + self.hb_q[b] as f32) * hk;
            }
            (oi, oq)
        }
    }

    /// Convert 12 kHz analytic `(I, Q)` into `(env_01, df_hz)`.
    #[inline]
    fn iq_to_polar(&mut self, i_val: f32, q_val: f32) -> (f32, f32) {
        let mag = sqrt_f32(i_val * i_val + q_val * q_val);
        let env_01 = (mag * (1.0 / 28_000.0)).clamp(0.0, 1.0);
        let dphi = if mag > 16.0 {
            let dot = self.prev_i * i_val + self.prev_q * q_val;
            let cross = self.prev_i * q_val - self.prev_q * i_val;
            let had = self.prev_i != 0.0 || self.prev_q != 0.0;
            self.prev_i = i_val;
            self.prev_q = q_val;
            if had { atan2_f32(cross, dot) } else { 0.0 }
        } else {
            0.0
        };
        let sign = if self.usb { 1.0f32 } else { -1.0f32 };
        // 12,000 / (2 * pi) = 1909.8593 Hz/rad
        (env_01, sign * dphi * 1909.859_3)
    }

    /// Run downstream 12 kHz absolute-voltage Physics-DPD on one `(env_01, df_hz)` tick.
    /// Returns `(pa_12bit, df_compensated_hz, is_muted)` where `pa_12bit <= (cap_pa << 4)`.
    #[inline]
    fn dpd_finish(&mut self, env_01: f32, df_hz: f32) -> (u16, i16, bool) {
        let p = profile_params(self.profile);
        // Fast attack (~0.7 ms) / smooth ~43 ms hang VOX envelope at 12 kHz
        if env_01 >= self.vox {
            self.vox += (env_01 - self.vox) * 0.125;
        } else {
            self.vox += (env_01 - self.vox) * (1.0 / 512.0);
        }

        let flea = self.cap_pa == 0;
        let muted = flea || self.vox <= self.gate_f || env_01 <= 0.012;
        let u_norm = if muted {
            self.u_sm = 0.0;
            self.prev_u_sm = 0.0;
            self.active_prev = false;
            0.0f32
        } else {
            // Keep AM-AM inversion normalized to active ceiling so lower power never stretches the
            // sub-threshold MOSFET dead zone across active speech, while feeding true physical
            // `u_dac = u_norm * u_cap` into the 3-pole twin & AM-PM LUT below.
            let u_raw = interp_u16_33(p.inv_amam_q12, env_01);
            const A_LP_12K: f32 = 0.154_236_2;
            if !self.active_prev {
                self.u_sm = u_raw;
                self.prev_u_sm = u_raw;
                self.active_prev = true;
            } else {
                self.prev_u_sm = self.u_sm;
                self.u_sm += A_LP_12K * (u_raw - self.u_sm);
            }
            let du = self.u_sm - self.prev_u_sm;
            (u_raw + (p.lead_alpha * 2.0) * du).clamp(0.0, 1.0)
        };
        // Physical DAC2 drive fraction relative to calibrated High-power ceiling (`0.0..=u_cap`).
        let u_dac = u_norm * self.u_cap;

        // 3-pole 12 kHz PA5 digital twin in true physical DAC2 voltage units (`0.0..=u_cap`)
        let y1 = p.b0 * u_dac + self.tw_s1;
        self.tw_s1 = p.b1 * u_dac - p.a1 * y1 + self.tw_s2;
        self.tw_s2 = p.b0 * u_dac - p.a2 * y1;
        let y2 = p.p0 * y1 + self.tw_p1;
        self.tw_p1 = p.p0 * y1 - p.pa1 * y2;
        let u_est = y2.clamp(0.0, 1.0);

        // Phase delay alignment matching PA5 group delay (0.25 Hz Q2 precision)
        self.df_ring[self.df_pos] = (df_hz * 4.0).clamp(-32_767.0, 32_767.0) as i16;
        let read_idx = (self.df_pos + 32 - p.delay_ticks) & 31;
        let mut df_out = (self.df_ring[read_idx] as f32) * 0.25;
        self.df_pos = (self.df_pos + 1) & 31;

        // Active AM-PM predistortion driven by true-voltage 3-pole twin (disabled in flea mode)
        let pm_rad = interp_f32_33(p.ampm_rad, u_est);
        if !flea && p.ampm_k != 0.0 {
            let dpm = pm_rad - self.prev_pm_rad;
            // 12,000 / (2 * pi) = 1909.8593 Hz/rad
            df_out -= p.ampm_k * dpm * 1909.859_3;
        }
        self.prev_pm_rad = pm_rad;

        // Convert `u_norm` in `[0, 1]` to 12-bit DAC2 strictly <= `cap_pa << 4`
        let cap12 = u16::from(self.cap_pa) << 4;
        let pa12 = if muted {
            0
        } else {
            ((u_norm * (cap12 as f32) + 0.5) as u16).min(cap12)
        };
        let df_i16 = (df_out + if df_out >= 0.0 { 0.5 } else { -0.5 }).clamp(-7000.0, 7000.0) as i16;
        (pa12, df_i16, muted)
    }

    /// Step one `12 kHz` tick (`odd_tick` alternates `false, true`; `pcm_6k` is supplied on `odd_tick == false`).
    /// Returns `(pa12, df_hz, is_muted)`.
    #[inline(never)]
    pub fn step_pcm(&mut self, pcm_6k: i16, odd_tick: bool) -> (u16, i16, bool) {
        let (i_val, q_val) = match self.mode {
            PolarMode::Linear => {
                let x6 = if !odd_tick { self.linear_bpf_6k(pcm_6k) } else { 0.0 };
                let (x12, _) = self.halfband_step(odd_tick, x6, 0.0);
                self.hilbert_12k(x12)
            }
            PolarMode::DxVoice => {
                let (i6, q6) = if !odd_tick {
                    self.dx_voice_6k(pcm_6k)
                } else {
                    (0.0, 0.0)
                };
                self.halfband_step(odd_tick, i6, q6)
            }
        };
        let (env_01, df_hz) = self.iq_to_polar(i_val, q_val);
        self.dpd_finish(env_01, df_hz)
    }
}

/// Exact BK4829 `REG_40 exp = 8` frequency step in `1e-4 Hz/LSB` from calibrated `exp = 2` `slope_1e4`.
///
/// Reconciled on both `W1LAB` (`11.2837 Hz/LSB` at `exp=7`) and `rt950-5` (`11.2830 Hz/LSB` at `exp=7`)
/// plus `exp=8` vs `exp=7` pilot separation (`5336.9 Hz`): exact normalized-mantissa silicon law is
/// `df(exp, m) = (256 + m) * 2^(exp - 2) * 0.35261 Hz/LSB`, giving `22.5670 Hz/LSB` at `exp = 8`
/// (`62.478x` default `slope_1e4 = 3612`).
#[inline]
pub const fn polar_exp8_step_1e4(slope_1e4: u16) -> i32 {
    ((slope_1e4 as i32) * 6_248 + 50) / 100
}

/// Exact PLL downward pre-shift in `10 Hz` units (`Freq10`) so `REG_40` at `(exp = 8, m0)` lands
/// dead-on the requested suppressed carrier (`df = (256 + m0) * polar_exp8_step_1e4(slope_1e4)`).
#[inline]
pub const fn polar_exp8_shift_10hz(m0: u8, slope_1e4: u16) -> u32 {
    let step_1e4 = polar_exp8_step_1e4(slope_1e4) as u64;
    let off_hz = ((256u64 + m0 as u64) * step_1e4 + 5_000) / 10_000;
    ((off_hz + 5) / 10) as u32
}

/// Exact BK4829 PLL target frequency (`Freq10`) for a desired suppressed carrier `rf_freq10`
/// while `REG_40` (`exp = 8, m0`) modulation is active. Used identically on initial key-up and
/// on keyed satellite Doppler retunes so PLL updates never jump by `+8.67 kHz`.
#[inline]
pub const fn polar_exp8_pll_freq(rf_freq10: u32, m0: u8, slope_1e4: u16) -> u32 {
    rf_freq10.saturating_sub(polar_exp8_shift_10hz(m0, slope_1e4))
}

/// Linear PA ceiling (`DAC2` 8-bit) for HF Polar EER SSB across the 5 MHz factory calibration
/// slots (`18..=63 MHz`, `idx = (mhz - 15) / 5`). Matches factory-trimmed RT-950 Pro units
/// (`W1LAB`, `rt950-3/4/5`, `K2LAB`) with zero count reduction, while preventing untrimmed
/// all-`250` factory HF batches (e.g. `NQ6N`, `rt950-6`) and `17m` (`18 MHz`) from saturating
/// the PA MOSFET against the drain rail (`-14 dB` clipped IMD3 vs `-30..-37 dB` linear at `155`).
const HF_POLAR_LINEAR_CEIL: [u8; 10] = [
    155, // 18-19 MHz (17m; untrimmed 250 on all units)
    145, // 20-24 MHz (15m / 12m)
    155, // 25-29 MHz (10m)
    172, // 30-34 MHz
    190, // 35-39 MHz
    165, // 40-44 MHz
    145, // 45-49 MHz
    110, // 50-54 MHz (6m)
    105, // 55-59 MHz
    155, // 60-63 MHz
];

/// Clamp an HF Polar EER SSB `DAC2` ceiling strictly at or below both the radio's own factory
/// calibration `cal_dac` and the HF PA linear envelope ceiling (`18..=63 MHz`). Leaves VHF/UHF
/// (`>= 64 MHz`), non-polar modes, and factory-trimmed HF units completely untouched.
#[inline]
pub const fn polar_hf_linear_cap(freq_10hz: u32, cal_dac: u8) -> u8 {
    let mhz = freq_10hz / 100_000;
    if mhz < 18 || mhz > 63 {
        return cal_dac;
    }
    let idx = ((mhz - 15) / 5) as usize;
    if idx < HF_POLAR_LINEAR_CEIL.len() {
        let ceil = HF_POLAR_LINEAR_CEIL[idx];
        if cal_dac > ceil { ceil } else { cal_dac }
    } else {
        cal_dac
    }
}

/// Wrap `x` (`1e-4 Hz` per tick) into `(-fs_1e4/2, +fs_1e4/2]`.
#[inline]
const fn wrap_half_fs(x: i32, fs_1e4: i32) -> i32 {
    let half = fs_1e4 / 2;
    let mut r = x % fs_1e4;
    if r > half {
        r -= fs_1e4;
    } else if r <= -half {
        r += fs_1e4;
    }
    r
}

/// Closed-loop wrapped phase-tracking `REG_40` modulator at `12 kHz` (`exp = 8`, `m0 = 128`).
/// Never discards clipped phase error on rail hits (e.g. 2-tick `±180°` flips at `12 kHz`).
#[inline]
pub fn polar_reg40_step_12k_exp8(
    df_hz: i16,
    m0: u8,
    slope_1e4: u16,
    phase_err_1e4: &mut i32,
    hold_m: Option<u8>,
) -> u8 {
    assert!(slope_1e4 > 0);
    const FS_1E4: i32 = 12_000 * 10_000;
    let step_1e4 = polar_exp8_step_1e4(slope_1e4);
    let target = wrap_half_fs((df_hz as i32) * 10_000 + *phase_err_1e4, FS_1E4);

    let m = if let Some(lm) = hold_m {
        lm
    } else {
        let lo_1e4 = -(m0 as i32) * step_1e4;
        let hi_1e4 = (255 - m0 as i32) * step_1e4;
        let want = if target < lo_1e4 {
            let alt = target + FS_1E4;
            let d_lo = (lo_1e4 - target).abs();
            let d_hi = (alt - hi_1e4).abs();
            if d_hi < d_lo { alt } else { target }
        } else if target > hi_1e4 {
            let alt = target - FS_1E4;
            let d_hi = (target - hi_1e4).abs();
            let d_lo = (lo_1e4 - alt).abs();
            if d_lo < d_hi { alt } else { target }
        } else {
            target
        };
        let dm = (want + if want >= 0 { step_1e4 / 2 } else { -step_1e4 / 2 }) / step_1e4;
        (m0 as i32 + dm).clamp(0, 255) as u8
    };

    let realized = (m as i32 - m0 as i32) * step_1e4;
    *phase_err_1e4 = wrap_half_fs(target - realized, FS_1E4);
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn struct_size_stays_compact() {
        // Must stay well under the legacy 1,328 B PolarOla128 static buffer.
        assert!(
            core::mem::size_of::<PolarPhysDpd>() <= 768,
            "PolarPhysDpd grew to {} B",
            core::mem::size_of::<PolarPhysDpd>()
        );
    }

    #[test]
    fn linear_bpf_6k_passes_voice_band_and_blocks_upper_alias_band() {
        let measure = |f_hz: f32| -> f32 {
            let mut d = PolarPhysDpd::new_zeroed();
            d.reset(PolarMode::Linear, PolarProfile::W1Lab, true, 0, 155, 155);
            let mut sum_sq = 0.0f32;
            let mut cnt = 0usize;
            for n in 0..160usize {
                let pcm = (18_000.0
                    * (2.0 * core::f32::consts::PI * f_hz * (n as f32) / 6000.0).sin())
                    as i16;
                let y = d.linear_bpf_6k(pcm);
                if n >= 64 {
                    sum_sq += y * y;
                    cnt += 1;
                }
            }
            sqrt_f32(2.0 * sum_sq / (cnt as f32)) / 18_000.0
        };
        let g700 = measure(700.0);
        let g900 = measure(900.0);
        let g1900 = measure(1900.0);
        let g2750 = measure(2750.0);
        let g2900 = measure(2900.0);
        assert!((g700 - 1.0).abs() < 0.02, "g700={g700}");
        assert!((g900 - 1.0).abs() < 0.02, "g900={g900}");
        assert!((g1900 - 1.0).abs() < 0.02, "g1900={g1900}");
        assert!((g900 - g700).abs() < 0.01, "700/900 tilt too large: {g700} vs {g900}");
        assert!(g2750 < 0.005, "2750 Hz alias band leaked: {g2750}");
        assert!(g2900 < 0.005, "2900 Hz alias band leaked: {g2900}");
    }

    #[test]
    fn cusb31_passes_usb_rejects_lsb() {
        let mut bi = [0.0f32; 32];
        let mut bq = [0.0f32; 32];
        let mut measure = |f_hz: f32| -> f32 {
            bi.fill(0.0);
            bq.fill(0.0);
            let mut pos = 0usize;
            let mut sum_sq = 0.0f32;
            for n in 0..120usize {
                let ph = 2.0 * core::f32::consts::PI * f_hz * (n as f32) / 6000.0;
                bi[pos] = ph.cos();
                bq[pos] = ph.sin();
                let c = (pos + 32 - 15) & 31;
                let mut fi = bi[c] * CESSB_USB31[0].0;
                let mut fq = bq[c] * CESSB_USB31[0].0;
                for k in 1..=15usize {
                    let (hr, hi_c) = CESSB_USB31[k];
                    let im = bi[(c + 32 - k) & 31];
                    let qm = bq[(c + 32 - k) & 31];
                    let ip = bi[(c + k) & 31];
                    let qp = bq[(c + k) & 31];
                    fi += hr * (im + ip) - hi_c * (qm - qp);
                    fq += hr * (qm + qp) + hi_c * (im - ip);
                }
                pos = (pos + 1) & 31;
                if n >= 60 {
                    sum_sq += fi * fi + fq * fq;
                }
            }
            sqrt_f32(sum_sq / 60.0)
        };
        let pass = measure(1350.0);
        let rej = measure(-1350.0);
        assert!((pass - 1.0).abs() < 0.05, "pass gain {pass}");
        assert!(rej < 0.005, "image leakage too high: {rej}");
    }

    #[test]
    fn phys_dpd_linear_and_dx_tone_accuracy_and_cap_safety() {
        for &profile in &[PolarProfile::W1Lab, PolarProfile::Midpoint] {
            for &mode in &[PolarMode::Linear, PolarMode::DxVoice] {
                for &usb in &[true, false] {
                    for &(cap_pa, high_pa) in &[(155u8, 155u8), (130, 155), (108, 155), (0, 155)] {
                        let mut d = PolarPhysDpd::new_zeroed();
                        d.reset(mode, profile, usb, 0, cap_pa, high_pa);
                        let max12 = u16::from(cap_pa) << 4;
                        let mut sum_df = 0.0f64;
                        let mut cnt = 0usize;
                        for n in 0..400usize {
                            let pcm = (18_000.0
                                * (2.0 * core::f32::consts::PI * 1000.0 * (n as f32) / 6000.0).sin())
                                as i16;
                            for sub in 0..2 {
                                let (pa12, df, muted) = d.step_pcm(pcm, sub == 1);
                                assert!(pa12 <= max12, "PA ceiling exceeded: {pa12} > {max12}");
                                if cap_pa == 0 {
                                    assert_eq!(pa12, 0);
                                }
                                if n >= 120 {
                                    if cap_pa > 0 {
                                        assert!(!muted);
                                    }
                                    sum_df += df as f64;
                                    cnt += 1;
                                }
                            }
                        }
                        let mean_df = sum_df / (cnt as f64);
                        let want = if usb { 1000.0 } else { -1000.0 };
                        assert!(
                            (mean_df - want).abs() < 2.5,
                            "{profile:?} {mode:?} usb={usb} cap={cap_pa} mean_df={mean_df} want={want}"
                        );
                        assert!(d.level() > 100, "live mic meter should track active tone");
                    }
                }
            }
        }
    }

    #[test]
    fn absolute_voltage_ampm_twin_scales_with_power_and_respects_cap() {
        for &profile in &[PolarProfile::W1Lab, PolarProfile::Midpoint] {
            let mut d_hi = PolarPhysDpd::new_zeroed();
            let mut d_lo = PolarPhysDpd::new_zeroed();
            d_hi.reset(PolarMode::Linear, profile, true, 0, 155, 155);
            d_lo.reset(PolarMode::Linear, profile, true, 0, 100, 155);
            assert!((d_lo.u_cap() - 100.0 / 155.0).abs() < 1e-4);

            // At steady 50% envelope, Low-power DAC2 stays well above the MOSFET turn-on knee (~1150 Q12)
            // while remaining strictly <= 100 << 4 = 1600 and proportional to cap_pa.
            let mut pa_lo_last = 0u16;
            let mut pa_hi_last = 0u16;
            for n in 0..300usize {
                let pcm = (14_000.0 * (2.0 * core::f32::consts::PI * 1000.0 * (n as f32) / 6000.0).sin()) as i16;
                for sub in 0..2 {
                    let (plo, _, _) = d_lo.step_pcm(pcm, sub == 1);
                    let (phi, _, _) = d_hi.step_pcm(pcm, sub == 1);
                    assert!(plo <= 100u16 << 4);
                    assert!(phi <= 155u16 << 4);
                    pa_lo_last = plo;
                    pa_hi_last = phi;
                }
            }
            assert!(pa_lo_last >= 1100 && pa_lo_last <= (100u16 << 4), "pa_lo_last={pa_lo_last}");
            assert!(pa_hi_last > pa_lo_last, "High power must exceed Low power: {pa_hi_last} vs {pa_lo_last}");
        }
    }

    #[test]
    fn reg40_12k_exp8_step_shift_and_180_deg_conservation() {
        let slope = 3612u16;
        let step_1e4 = polar_exp8_step_1e4(slope);
        // Exact reconciled silicon law: 22.5678 Hz/LSB (within 0.001 Hz/LSB of both W1LAB & rt950-5)
        assert!((step_1e4 - 225_678).abs() <= 20, "step_1e4={step_1e4}");
        // At m0 = 128: (256 + 128) * 22.5678 = 8,666.0 Hz -> 867 * 10 Hz
        assert_eq!(polar_exp8_shift_10hz(128, slope), 867);
        // Keyed satellite Doppler retune invariant: PLL frequency moves by exact Doppler delta, never +8.67 kHz.
        let f0 = 14_592_000u32; // 145.92000 MHz (2m linear transponder uplink)
        let pll0 = polar_exp8_pll_freq(f0, 128, slope);
        assert_eq!(f0 - pll0, 867);
        for delta in [-40i32, -15, 1, 15, 30, 300] {
            let f_next = (f0 as i32 + delta) as u32;
            let pll_next = polar_exp8_pll_freq(f_next, 128, slope);
            assert_eq!(pll_next as i32 - pll0 as i32, delta, "Doppler step {delta} broke PLL shift invariant");
        }

        let mut err = 0i32;
        let step_hz = (step_1e4 as f64) / 10_000.0;
        let mut total_deg = 0.0f64;
        for k in 0..12 {
            let df = if k == 0 { 6000i16 } else { 0i16 };
            let m = polar_reg40_step_12k_exp8(df, 128, slope, &mut err, None);
            let hz = (m as i32 - 128) as f64 * step_hz;
            total_deg += hz * 360.0 / 12_000.0;
        }
        let wrapped = ((total_deg + 180.0).rem_euclid(360.0)) - 180.0;
        assert!(wrapped.abs() > 179.0 || (180.0 - wrapped.abs()) < 1.0, "total_deg={total_deg}");
    }

    #[test]
    fn halfband_2x_interpolates_smoothly_without_sample_swap() {
        let mut d = PolarPhysDpd::new_zeroed();
        d.reset(PolarMode::Linear, PolarProfile::W1Lab, true, 0, 155, 155);
        let mut max_err = 0.0f32;
        for n in 0..40usize {
            let x_in = 16_000.0 * (2.0 * core::f32::consts::PI * 1000.0 * (n as f32) / 6000.0).sin();
            let (ye, _) = d.halfband_step(false, x_in, 0.0);
            let (yo, _) = d.halfband_step(true, 0.0, 0.0);
            if n >= 10 {
                let want_e = 16_000.0 * (2.0 * core::f32::consts::PI * 1000.0 * ((n as f32) - 4.0) / 6000.0).sin();
                let want_o = 16_000.0 * (2.0 * core::f32::consts::PI * 1000.0 * ((n as f32) - 3.5) / 6000.0).sin();
                max_err = max_err.max((ye - want_e).abs()).max((yo - want_o).abs());
            }
        }
        assert!(max_err < 120.0, "halfband interpolation error too high: {max_err}");
    }

    #[test]
    fn hf_polar_linear_cap_preserves_trimmed_and_clamps_untrimmed_250() {
        // Factory-trimmed HF High values (W1LAB, rt950-3/4/5, K2LAB) remain 100% untouched.
        let trimmed: [(u32, u8); 8] = [
            (2_120_000, 145), // 15m
            (2_495_000, 145), // 12m
            (2_840_000, 155), // 10m
            (3_200_000, 172),
            (3_700_000, 186),
            (4_200_000, 165),
            (4_700_000, 145),
            (5_012_500, 110), // 6m
        ];
        for (f, d) in trimmed {
            assert_eq!(polar_hf_linear_cap(f, d), d, "trimmed unit altered at {f}");
            // Lower Mid/Low power values are never raised above factory cal.
            assert_eq!(polar_hf_linear_cap(f, 100), 100);
            assert_eq!(polar_hf_linear_cap(f, 0), 0);
        }
        // Untrimmed 250-cal batches (NQ6N, rt950-6) and 17m (18 MHz) clamp to linear ceiling.
        assert_eq!(polar_hf_linear_cap(1_813_000, 250), 155); // 17m
        assert_eq!(polar_hf_linear_cap(2_120_000, 250), 145); // 15m
        assert_eq!(polar_hf_linear_cap(2_840_000, 250), 155); // 10m
        assert_eq!(polar_hf_linear_cap(5_012_500, 250), 110); // 6m High
        assert_eq!(polar_hf_linear_cap(5_012_500, 150), 110); // 6m Mid on untrimmed unit
        // VHF / UHF untouched (2m / 70cm).
        assert_eq!(polar_hf_linear_cap(14_420_000, 224), 224);
        assert_eq!(polar_hf_linear_cap(43_210_000, 250), 250);
        // Hard invariant: never exceeds factory cal across any frequency or value.
        for mhz in [18u32, 21, 24, 28, 35, 50, 62, 144, 435] {
            for d in [0u8, 60, 100, 145, 150, 155, 200, 250] {
                assert!(polar_hf_linear_cap(mhz * 100_000, d) <= d);
            }
        }
    }
}

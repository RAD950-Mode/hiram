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
static W1LAB_INV_AMAM_Q12: [u16; 33] = [
       0,  268,  535,  803, 1070, 1338, 1459, 1577,
    1901, 2186, 2380, 2511, 2681, 2978, 3092, 3180,
    3266, 3341, 3412, 3479, 3544, 3603, 3656, 3709,
    3759, 3803, 3845, 3880, 3914, 3946, 3980, 4016,
    4095,
];

/// 33-point W1LAB measured static AM-PM LUT (`u_filt` in `0.0..=1.0` -> PA phase shift in radians).
static W1LAB_AMPM_RAD: [f32; 33] = [
    0.36386, 0.36386, 0.36386, 0.36386, 0.36386, 0.36386,
    0.36386, 0.39270, 0.47365, 0.57400, 0.68030, 0.83793,
    1.01763, 1.10588, 1.10306, 1.01966, 0.82324, 0.59513,
    0.40747, 0.26343, 0.16030, 0.08670, 0.03167, -0.01143,
    -0.04086, -0.05551, -0.06206, -0.06334, -0.05795, -0.04803,
    -0.03253, -0.01323, 0.00000,
];

/// 33-point dual-radio (`W1LAB` + `rt950-5`) midpoint inverse AM-AM LUT (`0..=4095`).
static MID_INV_AMAM_Q12: [u16; 33] = [
       0,  300,  600,  900, 1199, 1479, 1603, 1852,
    1951, 2231, 2340, 2439, 2636, 2748, 2835, 3079,
    3168, 3250, 3323, 3394, 3459, 3526, 3592, 3648,
    3703, 3756, 3805, 3852, 3897, 3941, 3983, 4030,
    4095,
];

/// 33-point dual-radio (`W1LAB` + `rt950-5`) midpoint static AM-PM LUT (radians).
static MID_AMPM_RAD: [f32; 33] = [
    0.57825, 0.57825, 0.57825, 0.57825, 0.57825, 0.57825,
    0.57815, 0.58186, 0.60420, 0.66400, 0.76418, 0.88991,
    1.01127, 1.07198, 0.98150, 0.73974, 0.48544, 0.29324,
    0.15234, 0.05928, 0.00222, -0.03345, -0.05798, -0.07664,
    -0.08953, -0.09776, -0.10121, -0.09708, -0.08560, -0.06810,
    -0.04489, -0.02094, 0.00000,
];

static PROFILE_W1LAB: ProfileParams = ProfileParams {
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

static PROFILE_MIDPOINT: ProfileParams = ProfileParams {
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
static HILBERT6_ODD: [f32; 8] = [
    0.628_286_9, 0.188_925_0, 0.090_313_0, 0.045_488_5,
    0.021_240_9, 0.008_175_2, 0.002_028_0, 0.000_000_0,
];

/// 47-tap Blackman Hilbert odd taps at 12 kHz (`k = 1, 3, ..., 23`).
static HILBERT12_ODD: [f32; 12] = [
    0.631_766_4, 0.198_033_3, 0.104_931_8, 0.061_984_0,
    0.037_163_2, 0.021_695_2, 0.011_992_7, 0.006_104_5,
    0.002_743_6, 0.000_991_6, 0.000_209_0, 0.000_000_0,
];

/// 31-tap linear-phase Kaiser(4.5) real voice BPF `[240..2400 Hz]` at 6 kHz (`k = 0..=15`, symmetric).
/// Flat `±0.03 dB` across `700..1900 Hz` and `-55..-80 dB` across `2700..3000 Hz` to prevent Half-Band
/// upsampler aliasing on live handheld mic speech without altering frozen V5 two-tone response.
static LINEAR_BPF31: [f32; 16] = [
     0.718_937_7,  0.106_832_6, -0.219_794_3,  0.026_067_2,
    -0.098_628_1, -0.048_249_5, -0.015_646_9, -0.055_780_9,
     0.001_005_6, -0.022_028_3, -0.006_978_5,  0.001_859_7,
    -0.006_265_3,  0.004_090_4, -0.000_504_1,  0.000_712_5,
];

/// 15-tap Half-Band 2x upsampler odd symmetric taps (6 kHz -> 12 kHz, Kaiser beta=5.5).
static HB15_ODD: [f32; 4] = [0.604_547_7, -0.131_632_1, 0.029_580_9, -0.002_128_6];

/// 4-stage IIR All-Pass phase disperser banks `(a1, r^2)` at 6 kHz:
/// - `0` (V12A default): `[260, 480, 860, 1480 Hz]` — lowers vowel glottal crest factor by 0.5-0.7 dB
///   across both male & female voices with cleaner outer skirts and preferred listening quality.
/// - `1` (V11 classic): `[420, 760, 1280, 1950 Hz]` — v0.9.18 reference bank.
/// - `2` (Gentle): `[420, 850, 1450, 2050 Hz, r=0.68..0.70]` — lightest phase dispersion.
static AP4_V12A_COEFFS: [(f32, f32); 4] = [
    (-1.618_113_1, 0.705_600_0),
    (-1.489_721_4, 0.722_500_0),
    (-1.043_528_3, 0.705_600_0),
    (-0.034_345_6, 0.672_400_0),
];

static AP4_V11_COEFFS: [(f32, f32); 4] = [
    (-1.447_723_3, 0.640_000_0),
    (-1.147_447_9, 0.672_400_0),
    (-0.374_495_4, 0.672_400_0),
    ( 0.726_384_8, 0.640_000_0),
];

static AP4_GENTLE_COEFFS: [(f32, f32); 4] = [
    (-1.230_564_8, 0.462_400_0),
    (-0.881_048_5, 0.490_000_0),
    (-0.073_270_3, 0.490_000_0),
    ( 0.740_709_1, 0.462_400_0),
];

/// Personal SSB voice processing parameters (persisted in Hiram `RAD950_CFG`, never factory flash).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SsbVoiceCfg {
    /// All-pass phase dispersion bank: `0` = V12A (default), `1` = V11, `2` = Gentle.
    pub ap_prof: u8,
    /// Pre-EQ voice curve: `0` = Flat (300 Hz HPF), `1` = Presence (+3 dB @ 1.75 kHz), `2` = Bass-Cut (380 Hz HPF + +2.5 dB).
    pub eq_prof: u8,
    /// CESSB+ compression drive: `0` = Normal (2.2x / 0.50), `1` = Mild (1.6x / 0.58), `2` = DX (2.8x / 0.42).
    pub drive_prof: u8,
    /// High/Mid DX Voice `REG_30[3]` RF null blanking: `0` = Smart (default), `1` = Gentle, `2` = Off.
    /// Always disabled automatically on QRP Low (`u_cap < 0.80`) and in `Linear` mode.
    pub blank_prof: u8,
}

impl SsbVoiceCfg {
    pub const DEFAULT: Self = Self { ap_prof: 0, eq_prof: 0, drive_prof: 0, blank_prof: 0 };

    #[inline]
    pub const fn pack(self) -> u8 {
        (self.ap_prof & 3)
            | ((self.eq_prof & 3) << 2)
            | ((self.drive_prof & 3) << 4)
            | ((self.blank_prof & 3) << 6)
    }

    #[inline]
    pub const fn unpack(b: u8) -> Self {
        let ap = b & 3;
        let eq = (b >> 2) & 3;
        let dr = (b >> 4) & 3;
        let bl = (b >> 6) & 3;
        Self {
            ap_prof: if ap > 2 { 0 } else { ap },
            eq_prof: if eq > 2 { 0 } else { eq },
            drive_prof: if dr > 2 { 0 } else { dr },
            blank_prof: if bl > 2 { 0 } else { bl },
        }
    }
}

/// Result of a 2-pass onboard PA self-calibration (`0.87 s` fundamental + `0.87 s` 2nd-harmonic
/// spare-BK4829 `REG_67` staircase, strictly within factory PA calibration).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SsbPaCalResult {
    /// Measured MOSFET conduction / AM-PM knee in 8-bit `DAC2` codes (`30..=110`).
    pub dac_knee: u8,
    /// Measured fundamental `+2.5 dB` PA turn-on in 8-bit `DAC2` codes.
    pub dac_on: u8,
    /// Linear PA ceiling in 8-bit `DAC2` codes (strictly `<= sweep_cap` and HF linear ceiling).
    pub cap_lin: u8,
    /// Measured fundamental active dynamic range in tenths of dB (e.g. `170` = `17.0 dB`).
    pub span_db10: u16,
    /// Confidence score (`0` = rejected, `1` = OK, `2` = High).
    pub confidence: u8,
}

/// Result of a 5-second Zero-RF (`0 mW`) Personal Voice Setup recording.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SsbVoiceResult {
    pub mic_gain: u8,
    pub gate: u8,
    pub cfg: SsbVoiceCfg,
    /// Measured post-dispersion speech crest factor in tenths of dB (e.g. `64` = `6.4 dB`).
    pub crest_db10: u8,
    /// Measured voice-to-room-noise SNR in dB (`0..=60`).
    pub snr_db: u8,
    /// `true` when enough active speech was heard to trust the profile.
    pub ok: bool,
}

/// Number of per-band onboard PA calibration slots stored in `RAD950_CFG` (`17/15/12m`, `10m`, `6m`, `2m`, `70cm`).
pub const SSB_PA_BANDS: usize = 5;

/// Map a transmit frequency (`Freq10`, 10 Hz units) to its onboard PA calibration band slot (`0..5`).
#[inline]
pub const fn ssb_pa_band_idx(freq_10hz: u32) -> Option<usize> {
    let mhz = freq_10hz / 100_000;
    if mhz >= 18 && mhz < 26 {
        Some(0) // 17m / 15m / 12m
    } else if mhz >= 26 && mhz < 38 {
        Some(1) // 10m
    } else if mhz >= 45 && mhz < 64 {
        Some(2) // 6m
    } else if mhz >= 130 && mhz < 180 {
        Some(3) // 2m
    } else if mhz >= 400 && mhz < 480 {
        Some(4) // 70cm
    } else {
        None
    }
}

/// Compute a smooth linear QRP Low-power `DAC2` ceiling from the unit's measured `dac_knee`,
/// lifting units whose factory `Low` (`100`) sits on the Gate-Drain Miller shelf (`dac_knee + 60`,
/// e.g. `60 -> 120`, still ~6 dB below Mid `150`) while staying strictly below Mid (`<= cal_mid - 15`)
/// and never modifying uncalibrated (`dac_knee == 0`) or low-threshold units.
#[inline]
pub const fn polar_low_linear_floor(cal_low: u8, cal_mid: u8, dac_knee: u8) -> u8 {
    if dac_knee == 0 || cal_low == 0 || cal_mid <= cal_low {
        return cal_low;
    }
    let max_low = if cal_mid > cal_low.saturating_add(15) {
        cal_mid - 15
    } else {
        cal_mid
    };
    let want = dac_knee.saturating_add(60);
    if want <= cal_low {
        cal_low
    } else if want > max_low {
        max_low
    } else {
        want
    }
}

/// 31-tap flat-passband Kaiser(3.5) complex USB bandpass filter `[225..2475 Hz]` @ 6 kHz
/// (`k = 0..=15`; conjugate symmetric `h[-k] = conj(h[+k])`, `-49.8 dB` image stopband).
static CESSB_USB31: [(f32, f32); 16] = [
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

    // 6 kHz input HPF + optional voice EQ shelf + 4-stage All-Pass state (DX Voice mode)
    hpf_x1: f32,
    hpf_x2: f32,
    hpf_y1: f32,
    hpf_y2: f32,
    eq_x1: f32,
    eq_x2: f32,
    eq_y1: f32,
    eq_y2: f32,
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
    // Delayed envelope ring (`0..=255`) + last twin output for High/Mid DX Voice `REG_30[3]` Smart-Blank
    env_ring: [u8; 32],
    last_u_est: f32,
    /// Per-unit calibrated MOSFET knee shift relative to W1LAB reference (`-0.18..=+0.18`).
    knee_delta_u: f32,
    /// Active personal voice configuration (`ap_prof`, `eq_prof`, `drive_prof`, `blank_prof`).
    voice_cfg: SsbVoiceCfg,
    /// Active lookahead coherent blanking state (`0` = idle, `1` = adaptive Hold kick, `2` = coherent sub-floor exit).
    plan_kind: u8,
    plan_rem: u8,
    plan_m1: u8,
    plan_refrac: u8,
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
            eq_x1: 0.0,
            eq_x2: 0.0,
            eq_y1: 0.0,
            eq_y2: 0.0,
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
            env_ring: [0; 32],
            last_u_est: 0.0,
            knee_delta_u: 0.0,
            voice_cfg: SsbVoiceCfg::DEFAULT,
            plan_kind: 0,
            plan_rem: 0,
            plan_m1: 128,
            plan_refrac: 0,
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
        self.eq_x1 = 0.0;
        self.eq_x2 = 0.0;
        self.eq_y1 = 0.0;
        self.eq_y2 = 0.0;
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
        self.env_ring.fill(0);
        self.last_u_est = 0.0;
        self.knee_delta_u = 0.0;
        self.voice_cfg = SsbVoiceCfg::DEFAULT;
        self.plan_kind = 0;
        self.plan_rem = 0;
        self.plan_m1 = 128;
        self.plan_refrac = 0;
    }

    /// Reset transient coherent blanking plan state (e.g. when entering pause mute).
    #[inline]
    pub fn reset_blank_plan(&mut self) {
        self.plan_kind = 0;
        self.plan_rem = 0;
        self.plan_refrac = 0;
    }

    /// Apply per-radio onboard PA knee calibration (`dac_knee == 0` keeps W1LAB factory reference)
    /// and personal voice profile (`ap_prof`, `eq_prof`, `drive_prof`).
    #[inline]
    pub fn set_cal(&mut self, dac_knee: u8, voice: SsbVoiceCfg) {
        self.voice_cfg = voice;
        if dac_knee >= 25 && dac_knee <= 120 && self.high_pa >= 80 {
            let u_actual = (dac_knee as f32) / (self.high_pa as f32);
            // W1LAB reference knee is ~60 / 155 = 0.3871
            self.knee_delta_u = (u_actual - 0.3871).clamp(-0.18, 0.18);
        } else {
            self.knee_delta_u = 0.0;
        }
    }

    /// Current smoothed voice-activity envelope (`0..=255`) for the live RTSSB TX mic meter.
    #[inline]
    pub fn level(&self) -> u8 {
        (self.vox * 255.0).clamp(0.0, 255.0) as u8
    }

    /// Scan `env_ring[cur + j]` for `j in lo..=hi`, returning `true` if any sample satisfies `< thr`
    /// (`want_lt == true`) or `>= thr` (`want_lt == false`). Reuses the existing 22-tick `PA5` delay ring.
    #[inline(never)]
    fn env_scan(&self, cur: usize, lo: i32, hi: i32, thr: u8, want_lt: bool) -> bool {
        let mut j = lo;
        while j <= hi {
            let e = self.env_ring[((cur as i32 + j) & 31) as usize];
            if if want_lt { e < thr } else { e >= thr } {
                return true;
            }
            j += 1;
        }
        false
    }

    /// Evaluate an `L`-tick predictive phase-coherent `Hold` blanking plan in `i32` (`1e-2 Hz`),
    /// returning `(m_kick, err_1e2, exc_from_m_post)`.
    #[inline(never)]
    fn eval_hold_plan(
        &self,
        cur: usize,
        l_ticks: u8,
        df_comp: i16,
        last_m: u8,
        m0: u8,
        step_1e2: i32,
        phase_err_1e4: i32,
    ) -> (u8, i32, u8) {
        let li = l_ticks as i32;
        let df_post = (self.df_ring[((cur as i32 + li) & 31) as usize] as i32) * 25;
        let m_post = (m0 as i32 + df_post / step_1e2).clamp(0, 255) as u8;
        let mut sum_1e2 = (phase_err_1e4 / 100) + (df_comp as i32) * 100;
        let mut j = 1;
        while j <= li {
            sum_1e2 += (self.df_ring[((cur as i32 + j) & 31) as usize] as i32) * 25;
            j += 1;
        }
        let phi_need = wrap_half_fs_1e2(sum_1e2 - (last_m as i32 - m0 as i32) * step_1e2);
        let (m_kick, err) = choose_optimal_kick_1e2(phi_need, l_ticks, m0, step_1e2, m_post);
        (m_kick, err, m_kick.abs_diff(m_post))
    }

    /// Zero-latency predictive phase-coherent `REG_30[3]` + `REG_40` blanking scheduler (strictly
    /// `<= 1` SPI write per `83.3 us` tick, reusing the existing 22-tick `PA5` delay rings).
    ///
    /// Active ONLY in `PolarMode::DxVoice` at High/Mid power (`u_cap >= 0.80`):
    /// - `blank_prof == 0` (`Smart`, default): `H3` Coherent Hybrid (adaptive `2–3` tick phase-reversal
    ///   `Hold` + hysteresis-bridged relative-VOX sub-floor mute + 2-tick phase-aligned unblank exit).
    /// - `blank_prof == 1` (`Gentle`): `H6` Soft-Edge Coherent Hybrid (amplitude-gated sub-floor entry
    ///   `pa_est <= -11.7 dB`, 2-tick early coherent exit, 6-tick/3-bridge anti-chatter filter).
    /// - `blank_prof >= 2` (`Off`), `Linear` mode, or QRP Low (`u_cap < 0.80`): always `(false, None)`.
    ///
    /// Returns `(want_blank, force_m)`:
    /// - If `want_blank != cur_blank`: caller toggles `REG_30[3]` and holds `last_m`.
    /// - Else if `Some(fm)`: caller forces `REG_40 = fm` (0 SPI writes if unchanged) and tracks phase.
    /// - Else: caller runs normal closed-loop `polar_reg40_step_12k_exp8`.
    #[inline(never)]
    pub fn step_blank_plan(
        &mut self,
        df_comp: i16,
        cur_blank: bool,
        last_m: u8,
        m0: u8,
        slope_1e4: u16,
        phase_err_1e4: i32,
    ) -> (bool, Option<u8>) {
        if self.mode != PolarMode::DxVoice || self.u_cap < 0.80 || self.voice_cfg.blank_prof >= 2 {
            self.reset_blank_plan();
            return (false, None);
        }
        if self.plan_refrac > 0 {
            self.plan_refrac -= 1;
        }
        if self.plan_kind != 0 {
            self.plan_rem -= 1;
            if self.plan_rem > 0 {
                return (true, Some(self.plan_m1));
            }
            self.plan_kind = 0;
            return (false, None);
        }

        let delay = if matches!(self.profile, PolarProfile::Midpoint) { 20 } else { 22 };
        let cur = (self.df_pos + 32 - 1 - delay) & 31;
        let vox_u8 = ((self.vox * 255.0) as u32).clamp(13, 255) as u8;
        let step_1e2 = (polar_exp8_step_1e4(slope_1e4) + 50) / 100;

        // `0` = Smart (`H3`: min=3, bridge=2, exit_off=2); `1` = Gentle (`H6`: min=6, bridge=3, soft-edge)
        let soft = self.voice_cfg.blank_prof == 1;
        let (vm, hi, sub_min, sub_bridge): (u16, u16, i32, i32) = if soft {
            (77, 46, 6, 3)
        } else {
            (72, 41, 3, 2)
        };
        let sub_thr = ((((vox_u8 as u16) * vm) >> 8).min(hi)) as u8;
        let u_u8 = ((self.last_u_est * 255.0) as i32).clamp(0, 255);
        let pa_est = if u_u8 <= 88 { 36 } else { 36 + (((u_u8 - 88) * 131) >> 7).min(219) };

        // 1. Inside sub-floor mute: look ahead for sustained bright return -> 2-tick coherent pre-parked exit
        if cur_blank {
            let exit_off = if soft { 4 } else { 2 };
            if !self.env_scan(cur, exit_off, exit_off + sub_bridge, sub_thr, true) {
                let df2 = (self.df_ring[(cur + 2) & 31] as i32) * 25;
                let m_post = (m0 as i32 + df2 / step_1e2).clamp(0, 255) as u8;
                let phi_sum = (phase_err_1e4 / 100)
                    + (df_comp as i32) * 100
                    + (self.df_ring[(cur + 1) & 31] as i32) * 25;
                let phi_need = wrap_half_fs_1e2(phi_sum - (m_post as i32 - m0 as i32) * step_1e2);
                let (m_kick, _) = choose_optimal_kick_1e2(phi_need, 1, m0, step_1e2, m_post);
                self.plan_kind = 2;
                self.plan_rem = 2;
                self.plan_m1 = m_post;
                return (true, Some(m_kick));
            }
            return (self.env_scan(cur, 0, sub_bridge, sub_thr, true), None);
        }

        // 2. Sustained sub-floor entry (suppressed until PA5 decays <= -11.7 dB in Gentle/H6 soft-edge mode)
        if (!soft || pa_est <= 66) && !self.env_scan(cur, 0, sub_min - 1, sub_thr, false) {
            return (true, None);
        }

        // 3. Predictive phase-reversal / complex zero-crossing detector centered at `off = +1`
        if self.plan_refrac == 0 {
            let e_0 = self.env_ring[(cur + 1) & 31];
            let max_env = (((vox_u8 as u16) * 108) >> 8) as u8;
            if e_0 <= self.env_ring[cur]
                && e_0 <= self.env_ring[(cur + 2) & 31]
                && e_0 < self.env_ring[(cur + 31) & 31].max(self.env_ring[(cur + 3) & 31])
                && e_0 <= max_env
            {
                let f_base = (self.df_ring[(cur + 29) & 31] as i32
                    + self.df_ring[(cur + 30) & 31] as i32
                    + self.df_ring[(cur + 4) & 31] as i32
                    + self.df_ring[(cur + 5) & 31] as i32)
                    >> 2;
                let mut sum_q2 = 0i32;
                let mut peak_q2 = 0i32;
                let mut j = -1i32;
                while j <= 3 {
                    let d = (self.df_ring[((cur as i32 + j) & 31) as usize] as i32) - f_base;
                    sum_q2 += d;
                    peak_q2 = peak_q2.max(d.abs());
                    j += 1;
                }
                let mut rem = sum_q2 % 48_000;
                if rem > 24_000 {
                    rem -= 48_000;
                } else if rem < -24_000 {
                    rem += 48_000;
                }
                let adphi = (rem.abs() * 3) / 400;
                let pa_lag = pa_est - e_0 as i32;

                if vox_u8 >= 36
                    && (adphi >= 55 || peak_q2 >= 4800)
                    && pa_lag >= 41
                    && !(e_0 > 51 && adphi < 110)
                {
                    let (m3, _, _) =
                        self.eval_hold_plan(cur, 3, df_comp, last_m, m0, step_1e2, phase_err_1e4);
                    let (m2, err2, exc2) =
                        self.eval_hold_plan(cur, 2, df_comp, last_m, m0, step_1e2, phase_err_1e4);
                    let (chosen_l, chosen_m) = if err2 <= 33_333 && exc2 <= 55 {
                        (2u8, m2)
                    } else {
                        (3u8, m3)
                    };
                    self.plan_kind = 1;
                    self.plan_rem = chosen_l;
                    self.plan_m1 = chosen_m;
                    self.plan_refrac = 6;
                    return (true, None);
                }
            }
        }
        (false, None)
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

    /// 6 kHz DX Voice front-end: HPF (+ optional presence/bass-cut EQ) + 4-stage All-Pass + Hilbert
    /// + Soft-Knee CESSB + 31-tap USB FIR.
    #[inline]
    fn dx_voice_6k(&mut self, pcm: i16) -> (f32, f32) {
        const CEIL: f32 = 27_000.0;

        // 1. 2nd-order HPF (`300 Hz` standard, or `380 Hz` for Bass-Cut profile)
        let (b0, b1, b2, a1, a2) = if self.voice_cfg.eq_prof == 2 {
            (0.754_254_6f32, -1.508_509_2f32, 0.754_254_6f32, -1.447_178_0f32, 0.569_840_4f32)
        } else {
            (0.772_321_5f32, -1.544_643_0f32, 0.772_321_5f32, -1.491_517_8f32, 0.597_768_2f32)
        };
        let x0 = pcm as f32;
        let mut y = b0 * x0 + b1 * self.hpf_x1 + b2 * self.hpf_x2 - a1 * self.hpf_y1 - a2 * self.hpf_y2;
        self.hpf_x2 = self.hpf_x1;
        self.hpf_x1 = x0;
        self.hpf_y2 = self.hpf_y1;
        self.hpf_y1 = y;

        // Optional presence high-shelf (`1`: +3.0 dB @ 1.75 kHz, `2`: +2.5 dB @ 1.75 kHz)
        if self.voice_cfg.eq_prof != 0 {
            let (eb0, eb1, eb2, ea1, ea2) = if self.voice_cfg.eq_prof == 1 {
                (1.157_382_2f32, 0.241_063_8f32, 0.207_463_3f32, 0.405_166_4f32, 0.200_742_9f32)
            } else {
                (1.129_521_9f32, 0.254_058_6f32, 0.203_913_1f32, 0.389_037_7f32, 0.198_455_8f32)
            };
            let ey = eb0 * y + eb1 * self.eq_x1 + eb2 * self.eq_x2 - ea1 * self.eq_y1 - ea2 * self.eq_y2;
            self.eq_x2 = self.eq_x1;
            self.eq_x1 = y;
            self.eq_y2 = self.eq_y1;
            self.eq_y1 = ey;
            y = ey;
        }

        // 2. 4-stage IIR All-Pass Phase Disperser (V12A default cuts speech crest ~2.5-3.5 dB with zero IMD)
        let ap_tbl = match self.voice_cfg.ap_prof {
            1 => &AP4_V11_COEFFS,
            2 => &AP4_GENTLE_COEFFS,
            _ => &AP4_V12A_COEFFS,
        };
        for s in 0..4usize {
            let (ap_a1, r2) = ap_tbl[s];
            let out = r2 * y + ap_a1 * self.ap_x1[s] + self.ap_x2[s] - ap_a1 * self.ap_y1[s] - r2 * self.ap_y2[s];
            self.ap_x2[s] = self.ap_x1[s];
            self.ap_x1[s] = y;
            self.ap_y2[s] = self.ap_y1[s];
            self.ap_y1[s] = out;
            y = out;
        }

        // 3. Analytic signal via 31-tap Blackman Hilbert
        let (hi, hq) = self.hilbert_6k(y);

        // 4. Soft-knee analytic complex limiter (zero opposite-sideband foldback)
        let (drive, knee_ratio) = match self.voice_cfg.drive_prof {
            1 => (1.6f32, 0.58f32),
            2 => (2.8f32, 0.42f32),
            _ => (2.2f32, 0.50f32),
        };
        let di = hi * drive;
        let dq = hq * drive;
        let m = sqrt_f32(di * di + dq * dq);
        let knee = knee_ratio * CEIL;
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
            let u_lut = interp_u16_33(p.inv_amam_q12, env_01);
            // Smooth per-unit MOSFET knee shift (preserves exact u=1.0 peak ceiling)
            let u_raw = if self.knee_delta_u != 0.0 && u_lut > 0.0 {
                (u_lut + self.knee_delta_u * (1.0 - u_lut)).clamp(0.0, 1.0)
            } else {
                u_lut
            };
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
        self.last_u_est = u_est;

        // Phase delay alignment matching PA5 group delay (0.25 Hz Q2 precision)
        self.df_ring[self.df_pos] = (df_hz * 4.0).clamp(-32_767.0, 32_767.0) as i16;
        self.env_ring[self.df_pos] = (env_01 * 255.0).clamp(0.0, 255.0) as u8;
        let read_idx = (self.df_pos + 32 - p.delay_ticks) & 31;
        let mut df_out = (self.df_ring[read_idx] as f32) * 0.25;
        self.df_pos = (self.df_pos + 1) & 31;

        // Active AM-PM predistortion driven by true-voltage 3-pole twin (shifted to unit's measured knee)
        let u_pm = if self.knee_delta_u != 0.0 {
            (u_est - self.knee_delta_u * (1.0 - u_est)).clamp(0.0, 1.0)
        } else {
            u_est
        };
        let pm_rad = interp_f32_33(p.ampm_rad, u_pm);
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

/// Clamp an HF Polar EER SSB `DAC2` ceiling strictly at or below both the radio's own factory
/// calibration `cal_dac` and the HF PA linear envelope ceiling (`18..=63 MHz`). Matches
/// factory-trimmed RT-950 Pro units (`W1LAB`, `rt950-3/4/5`, `K2LAB`) with zero count reduction,
/// while preventing untrimmed all-`250` factory HF batches and `17m` (`18 MHz`) from saturating
/// the PA MOSFET against the drain rail. Leaves VHF/UHF (`>= 64 MHz`), non-polar modes, and
/// factory-trimmed HF units completely untouched.
#[inline]
pub const fn polar_hf_linear_cap(freq_10hz: u32, cal_dac: u8) -> u8 {
    let mhz = freq_10hz / 100_000;
    let ceil = match mhz {
        18..=19 => 155, // 17m (untrimmed 250 on all units)
        20..=24 => 145, // 15m / 12m
        25..=29 => 155, // 10m
        30..=34 => 172,
        35..=39 => 190,
        40..=44 => 165,
        45..=49 => 145,
        50..=54 => 110, // 6m
        55..=59 => 105,
        60..=63 => 155,
        _ => return cal_dac,
    };
    if cal_dac > ceil { ceil } else { cal_dac }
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

/// 32-bit wrap into `(-600_000, +600_000]` (`±180°` at `12 kHz` in `1e-2 Hz`).
#[inline]
const fn wrap_half_fs_1e2(x: i32) -> i32 {
    const FS: i32 = 1_200_000;
    const HALF: i32 = 600_000;
    let mut r = x % FS;
    if r > HALF {
        r -= FS;
    } else if r <= -HALF {
        r += FS;
    }
    r
}

/// Choose optimal constant `REG_40` mantissa `m_kick` in `0..=255` held for `k_ticks` ticks
/// minimizing wrapped residual phase error from `phi_need_1e2` (`1e-2 Hz`), checking windings `-1, 0, +1`.
#[inline(never)]
fn choose_optimal_kick_1e2(
    phi_need_1e2: i32,
    k_ticks: u8,
    m0: u8,
    step_1e2: i32,
    m_pref: u8,
) -> (u8, i32) {
    let denom = (k_ticks as i32) * step_1e2;
    let mut best_err = i32::MAX;
    let mut best_m = m_pref;
    let mut tot = phi_need_1e2 - 1_200_000;
    let mut i = 0u8;
    while i < 3 {
        let dm = (tot + if tot >= 0 { denom >> 1 } else { -(denom >> 1) }) / denom;
        let m_c = (m0 as i32 + dm).clamp(0, 255) as u8;
        let realized = (k_ticks as i32) * (m_c as i32 - m0 as i32) * step_1e2;
        let err = wrap_half_fs_1e2(phi_need_1e2 - realized).abs();
        if err < best_err.saturating_sub(50)
            || ((err - best_err).abs() <= 50 && m_c.abs_diff(m_pref) < best_m.abs_diff(m_pref))
        {
            best_err = err;
            best_m = m_c;
        }
        tot += 1_200_000;
        i += 1;
    }
    (best_m, best_err)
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

/// Pure-Rust onboard PA self-calibration estimator.
///
/// Consumes 32 fundamental (`f1_rssi`) and 32 2nd-harmonic (`h2_rssi`) spare-BK4829 `REG_67 & 0x1FF`
/// readings (`0.5 dB/LSB`) taken across a uniform `0..=sweep_cap` `DAC2` staircase. Rejects noisy,
/// flat, or contradictory captures (`None`) so bad measurements never overwrite a valid profile.
pub fn estimate_pa_cal(
    f1_rssi: &[u16; 32],
    h2_rssi: &[u16; 32],
    sweep_cap: u8,
    freq_10hz: u32,
) -> Option<SsbPaCalResult> {
    if sweep_cap < 80 {
        return None;
    }
    let dac_at = |k: usize| -> u8 { ((k as u32 * sweep_cap as u32 + 15) / 31).min(sweep_cap as u32) as u8 };

    // 1. Establish quiet baseline floor from the first 6 steps (k = 0..6, strictly sub-threshold).
    let mut f1_base = [0u16; 6];
    let mut h2_base = [0u16; 6];
    f1_base.copy_from_slice(&f1_rssi[..6]);
    h2_base.copy_from_slice(&h2_rssi[..6]);
    f1_base.sort_unstable();
    h2_base.sort_unstable();
    let f1_floor = f1_base[2] as i32;
    let h2_floor = h2_base[2] as i32;
    // Reject if the sub-threshold floor itself fluctuates wildly (> 4 dB = 8 half-dB LSBs).
    if (f1_base[5] as i32 - f1_base[0] as i32) > 8 {
        return None;
    }

    // 2. Active dynamic range check on fundamental (`>= 8.0 dB` = `16` half-dB LSBs required).
    let f1_top = (f1_rssi[30] as i32 + f1_rssi[31] as i32) / 2;
    let f1_span = f1_top - f1_floor;
    if f1_span < 16 {
        return None;
    }
    let h2_max = h2_rssi.iter().copied().max().unwrap_or(0) as i32;
    let h2_span = h2_max - h2_floor;

    // 3. Locate fundamental +2.5 dB (+5 LSB) turn-on step (`k >= 6`).
    let mut k_on = None;
    for k in 6..31usize {
        if (f1_rssi[k] as i32) >= f1_floor + 5 {
            k_on = Some(k);
            break;
        }
    }
    let k_on = k_on?;
    let dac_on = dac_at(k_on);

    // 4. Locate steepest 2nd-harmonic conduction cliff (pinpoints MOSFET knee & AM-PM peak to +-2 DAC!).
    // Fall back to fundamental steepest jump only if H2 coupling is weak (< 4 dB), lowering confidence.
    let (dac_knee, confidence) = if h2_span >= 8 {
        let mut best_k = k_on;
        let mut best_d = -1i32;
        for k in 6..26usize {
            let d = h2_rssi[k] as i32 - h2_rssi[k - 1] as i32;
            if d > best_d {
                best_d = d;
                best_k = k;
            }
        }
        let dk = dac_at(best_k);
        // Cross-check H2 knee against fundamental turn-on: must agree within 25 DAC codes!
        let diff = (dac_on as i32 - dk as i32).abs();
        if diff > 25 {
            return None;
        }
        let conf = if h2_span >= 16 && f1_span >= 24 { 2 } else { 1 };
        (dk, conf)
    } else {
        // Fundamental-only estimate: PA knee sits ~5 DAC codes below +2.5 dB fundamental turn-on.
        (dac_on.saturating_sub(5), 1)
    };

    if dac_knee < 25 || dac_knee > 120 {
        return None;
    }

    // 5. Rail-compression check on fundamental curve: find the highest step that still gains >= 1.0 dB
    // over the step 3 slots below it (~10% DAC span), then clamp strictly <= polar_hf_linear_cap.
    let mut k_lin = 31usize;
    if sweep_cap > 165 {
        for k in (k_on + 4)..32usize {
            if k >= 3 && (f1_rssi[k] as i32 - f1_rssi[k - 3] as i32) <= 1 {
                k_lin = k.saturating_sub(2);
                break;
            }
        }
    }
    let raw_cap_lin = dac_at(k_lin).max(dac_knee.saturating_add(45)).min(sweep_cap);
    let cap_lin = polar_hf_linear_cap(freq_10hz, raw_cap_lin).min(sweep_cap);

    Some(SsbPaCalResult {
        dac_knee,
        dac_on,
        cap_lin,
        span_db10: (f1_span as u16) * 5, // half-dB -> tenths of dB
        confidence,
    })
}

/// Real-time 6 kHz Zero-RF (`0 mW`) Personal Voice Setup streaming analyzer (~340 B state).
///
/// Phase 1 (`0..6,000` samples = `1.0 s`): measures quiet room noise floor for optimal Noise Gate.
/// Phase 2 (`6,000..30,000` samples = `4.0 s`): measures active speech RMS, 99th-percentile peak,
/// 3-band spectral tilt (low/mid/high), and runs a real-time 3-bank All-Pass crest shootout
/// (`V12A`, `V11`, `Gentle`) to recommend personalized `mic_gain`, `gate`, `ap_prof`, `eq_prof`,
/// and `drive_prof` without transmitting any RF.
pub struct VoiceSetupAnalyzer {
    samples: u32,
    // Quiet phase (1.0 s) accumulators (10 ms = 60-sample blocks)
    blk_sum_sq: f32,
    blk_n: u16,
    noise_sum_rms: f32,
    noise_max_rms: f32,
    noise_blks: u16,
    // Active speech phase (4.0 s) accumulators
    act_blks: u16,
    act_rms_sum: f32,
    act_rms_max: f32,
    // 3-band spectral tilt (1-pole LPFs at 450 Hz and 1400 Hz)
    lp450: f32,
    lp1400: f32,
    e_low: f32,
    e_mid: f32,
    e_high: f32,
    // Parallel 3-bank 4-stage All-Pass crest shootout (`[V12A, V11, Gentle]`)
    ap_x1: [[f32; 4]; 3],
    ap_x2: [[f32; 4]; 3],
    ap_y1: [[f32; 4]; 3],
    ap_y2: [[f32; 4]; 3],
    ap_sq: [f32; 3],
    ap_blk_pk: [f32; 3],
    ap_pk_sum: [f32; 3],
}

impl VoiceSetupAnalyzer {
    pub const QUIET_SAMPLES: u32 = 6_000; // 1.0 s @ 6 kHz
    pub const TOTAL_SAMPLES: u32 = 30_000; // 5.0 s @ 6 kHz

    pub const fn new() -> Self {
        Self {
            samples: 0,
            blk_sum_sq: 0.0,
            blk_n: 0,
            noise_sum_rms: 0.0,
            noise_max_rms: 0.0,
            noise_blks: 0,
            act_blks: 0,
            act_rms_sum: 0.0,
            act_rms_max: 0.0,
            lp450: 0.0,
            lp1400: 0.0,
            e_low: 0.0,
            e_mid: 0.0,
            e_high: 0.0,
            ap_x1: [[0.0; 4]; 3],
            ap_x2: [[0.0; 4]; 3],
            ap_y1: [[0.0; 4]; 3],
            ap_y2: [[0.0; 4]; 3],
            ap_sq: [0.0; 3],
            ap_blk_pk: [0.0; 3],
            ap_pk_sum: [0.0; 3],
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Current progress `(phase: 0=quiet, 1=speak, pct: 0..=100)`.
    #[inline]
    pub fn progress(&self) -> (u8, u8) {
        let phase = if self.samples < Self::QUIET_SAMPLES { 0 } else { 1 };
        let pct = ((self.samples.min(Self::TOTAL_SAMPLES) * 100) / Self::TOTAL_SAMPLES) as u8;
        (phase, pct)
    }

    /// Feed one 6 kHz live microphone PCM sample (scaled at neutral gain `x10`).
    #[inline]
    pub fn push(&mut self, pcm: i16) {
        if self.samples >= Self::TOTAL_SAMPLES {
            return;
        }
        let x = pcm as f32;
        self.samples += 1;
        self.blk_sum_sq += x * x;
        self.blk_n += 1;

        if self.samples > Self::QUIET_SAMPLES {
            // 3-band spectral split (1-pole LPF @ 450 Hz and 1400 Hz)
            const A450: f32 = 0.375_771_6;
            const A1400: f32 = 0.769_170_6;
            self.lp450 += A450 * (x - self.lp450);
            self.lp1400 += A1400 * (x - self.lp1400);
            let low = self.lp450;
            let mid = self.lp1400 - self.lp450;
            let hi = x - self.lp1400;
            self.e_low += low * low;
            self.e_mid += mid * mid;
            self.e_high += hi * hi;

            // Parallel 3-bank All-Pass dispersion shootout
            let banks: [&[(f32, f32); 4]; 3] = [&AP4_V12A_COEFFS, &AP4_V11_COEFFS, &AP4_GENTLE_COEFFS];
            for b in 0..3usize {
                let mut y = x;
                for s in 0..4usize {
                    let (a1, r2) = banks[b][s];
                    let out = r2 * y + a1 * self.ap_x1[b][s] + self.ap_x2[b][s]
                        - a1 * self.ap_y1[b][s]
                        - r2 * self.ap_y2[b][s];
                    self.ap_x2[b][s] = self.ap_x1[b][s];
                    self.ap_x1[b][s] = y;
                    self.ap_y2[b][s] = self.ap_y1[b][s];
                    self.ap_y1[b][s] = out;
                    y = out;
                }
                let ay = if y < 0.0 { -y } else { y };
                if ay > self.ap_blk_pk[b] {
                    self.ap_blk_pk[b] = ay;
                }
                self.ap_sq[b] += y * y;
            }
        }

        // Summarize every 10 ms (60 samples @ 6 kHz)
        if self.blk_n >= 60 {
            let rms = sqrt_f32(self.blk_sum_sq * (1.0 / 60.0));
            if self.samples <= Self::QUIET_SAMPLES {
                // Skip first 100 ms settling transient
                if self.samples > 600 {
                    self.noise_sum_rms += rms;
                    if rms > self.noise_max_rms {
                        self.noise_max_rms = rms;
                    }
                    self.noise_blks += 1;
                }
            } else {
                let noise_floor = if self.noise_blks > 0 {
                    self.noise_sum_rms / (self.noise_blks as f32)
                } else {
                    100.0
                };
                // Active speech frame: >= 2.2x quiet room noise AND >= 350 LSB
                let thresh = (noise_floor * 2.2).max(350.0);
                if rms >= thresh {
                    self.act_blks += 1;
                    self.act_rms_sum += rms;
                    if rms > self.act_rms_max {
                        self.act_rms_max = rms;
                    }
                    for b in 0..3usize {
                        self.ap_pk_sum[b] += self.ap_blk_pk[b];
                    }
                }
            }
            self.blk_sum_sq = 0.0;
            self.blk_n = 0;
            self.ap_blk_pk = [0.0; 3];
        }
    }

    /// Finalize the 5-second Zero-RF Voice Setup and return the recommended profile.
    pub fn finish(&self) -> SsbVoiceResult {
        // Require at least 0.40 s (40 active 10 ms frames) of detected speech.
        if self.act_blks < 40 {
            return SsbVoiceResult {
                mic_gain: 10,
                gate: 12,
                cfg: SsbVoiceCfg::DEFAULT,
                crest_db10: 0,
                snr_db: 0,
                ok: false,
            };
        }
        let noise_rms = if self.noise_blks > 0 {
            (self.noise_sum_rms / (self.noise_blks as f32)).max(20.0)
        } else {
            100.0
        };
        let act_rms = self.act_rms_sum / (self.act_blks as f32);

        // 1. Optimal Mic Gain (`x10` baseline targets active RMS ~ 4,800; quantized to even steps 4..=20).
        let raw_gain = (10.0 * (4_800.0 / act_rms.max(200.0))).clamp(4.0, 20.0);
        let mic_gain = (((raw_gain + 1.0) as u8) & !1).clamp(4, 20);
        let gain_scale = (mic_gain as f32) * 0.1;

        // 2. Optimal Noise Gate (safely above scaled room noise floor, quantized 4..=24).
        let scaled_noise = (self.noise_max_rms.max(noise_rms * 1.6)) * gain_scale;
        let gate_f = (scaled_noise / 28_000.0) * 255.0 * 1.25;
        let gate = (((gate_f + 1.0) as u8) & !1).clamp(6, 24);

        // 3. Voice-to-noise SNR in dB (`20 * log10(act_rms / noise_rms)` approximated cleanly).
        let ratio = (act_rms / noise_rms).clamp(1.0, 1000.0);
        let snr_db = (20.0 * approx_log10(ratio)).clamp(0.0, 60.0) as u8;

        // 4. 3-band spectral balance -> EQ profile (`0=Flat`, `1=Presence`, `2=Bass-Cut`).
        let e_tot = (self.e_low + self.e_mid + self.e_high).max(1.0);
        let low_frac = self.e_low / e_tot;
        let hi_frac = self.e_high / e_tot;
        let eq_prof = if low_frac > 0.56 {
            2 // Bass-Cut (boomy / close proximity mic)
        } else if hi_frac < 0.14 {
            1 // Presence (+3 dB @ 1.75 kHz for dark/muffled mic or voice)
        } else {
            0 // Flat natural timbre
        };

        // 5. All-Pass crest shootout: pick the bank with the lowest peak-to-RMS ratio on this voice!
        let mut best_ap = 0u8;
        let mut best_crest = 100.0f32;
        let n_speech = (Self::TOTAL_SAMPLES - Self::QUIET_SAMPLES) as f32;
        for b in 0..3usize {
            let rms_b = sqrt_f32((self.ap_sq[b] / n_speech).max(1.0));
            let avg_pk_b = self.ap_pk_sum[b] / (self.act_blks as f32);
            // Scale by active duty factor so quiet gaps don't bias RMS
            let duty = (self.act_blks as f32 * 60.0 / n_speech).clamp(0.1, 1.0);
            let act_rms_b = rms_b / sqrt_f32(duty);
            let cf = (avg_pk_b / act_rms_b.max(1.0)).clamp(1.0, 16.0);
            // Slight 1.5% tie-break preference for V12A (index 0)
            let score = if b == 0 { cf * 0.985 } else { cf };
            if score < best_crest {
                best_crest = score;
                best_ap = b as u8;
            }
        }
        let crest_db = (20.0 * approx_log10(best_crest.max(1.0))).clamp(2.0, 20.0);
        // 6. CESSB drive from crest factor: dynamic/peaky voices -> Normal/DX, already-dense voices -> Mild.
        let drive_prof = if crest_db >= 11.5 {
            2 // DX (2.8x / 0.42)
        } else if crest_db <= 7.2 {
            1 // Mild (1.6x / 0.58)
        } else {
            0 // Normal (2.2x / 0.50)
        };

        SsbVoiceResult {
            mic_gain,
            gate,
            cfg: SsbVoiceCfg { ap_prof: best_ap, eq_prof, drive_prof, blank_prof: 0 },
            crest_db10: (crest_db * 10.0 + 0.5) as u8,
            snr_db,
            ok: true,
        }
    }
}

#[inline]
fn approx_log10(x: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    // IEEE-754 exponent + 2nd-order mantissa poly: accurate to < 0.02 dB across [1..1000]
    let bits = x.to_bits();
    let exp = ((bits >> 23) as i32) - 127;
    let m = f32::from_bits((bits & 0x007F_FFFF) | 0x3F80_0000); // [1.0, 2.0)
    let t = (m - 1.0) / (m + 1.0);
    let ln_m = 2.0 * t * (1.0 + t * t * (1.0 / 3.0 + t * t * 0.2));
    ((exp as f32) * core::f32::consts::LN_2 + ln_m) * core::f32::consts::LOG10_E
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

    #[test]
    fn onboard_pa_cal_estimator_matches_k2lab_10m_and_6m_silicon_data() {
        // Real K2LAB 10m (28.400 MHz, cap=155) captured spare-BK4829 REG_67 arrays:
        let f1_10m: [u16; 32] = [
            180, 180, 180, 180, 180, 180, 180, 180, 180, 180, 180, 180, 180, 180, 183, 185,
            185, 185, 188, 192, 193, 197, 200, 202, 204, 205, 207, 209, 211, 211, 212, 214,
        ];
        let h2_10m: [u16; 32] = [
            131, 130, 130, 130, 130, 130, 130, 130, 130, 130, 130, 130, 137, 157, 164, 171,
            176, 179, 181, 183, 183, 185, 185, 185, 185, 187, 187, 187, 187, 187, 188, 188,
        ];
        let res10 = estimate_pa_cal(&f1_10m, &h2_10m, 155, 2_840_000).expect("10m cal should pass");
        assert_eq!(res10.dac_knee, 65);
        assert_eq!(res10.dac_on, 75);
        assert_eq!(res10.cap_lin, 155);
        assert_eq!(res10.confidence, 2);
        // Low-power Miller-plateau floor lifts K2LAB 100 -> 125 (knee 65 + 60) / 120 (knee 60 + 60),
        // staying strictly below Mid (`<= cal_mid - 15 = 135`)!
        assert_eq!(polar_low_linear_floor(100, 150, res10.dac_knee), 125);
        assert_eq!(polar_low_linear_floor(100, 150, 60), 120);
        // Low-threshold radio (knee=38) keeps Low 100 untouched
        assert_eq!(polar_low_linear_floor(100, 150, 38), 100);
        // Narrow Mid-Low margin respects `cal_mid - 15`
        assert_eq!(polar_low_linear_floor(100, 120, 90), 105);

        // Real K2LAB 6m (50.150 MHz, cap=110) captured spare-BK4829 REG_67 arrays:
        let f1_6m: [u16; 32] = [
            156, 156, 156, 156, 156, 156, 156, 156, 156, 156, 156, 156, 156, 157, 160, 164,
            168, 172, 175, 177, 179, 180, 181, 183, 185, 187, 188, 189, 190, 191, 191, 192,
        ];
        let h2_6m: [u16; 32] = [
            180, 180, 180, 180, 180, 180, 180, 180, 180, 180, 180, 180, 180, 180, 182, 184,
            185, 187, 188, 190, 191, 192, 192, 191, 190, 191, 191, 192, 193, 193, 193, 193,
        ];
        let res6 = estimate_pa_cal(&f1_6m, &h2_6m, 110, 5_015_000).expect("6m cal should pass");
        assert_eq!(res6.dac_knee, 50);
        assert_eq!(res6.cap_lin, 110);

        // Reject flat/disconnected antenna/noisy measurements cleanly
        let flat = [180u16; 32];
        assert!(estimate_pa_cal(&flat, &flat, 155, 2_840_000).is_none());
    }

    #[test]
    fn zero_rf_voice_setup_analyzer_recommends_gain_gate_and_eq() {
        // 1) Silence-only capture must reject cleanly (`ok == false`).
        let mut a_sil = VoiceSetupAnalyzer::new();
        for _ in 0..VoiceSetupAnalyzer::TOTAL_SAMPLES {
            a_sil.push(25);
        }
        assert!(!a_sil.finish().ok);

        // 2) Quiet boomy voice (300 Hz heavy, ~2400 RMS -> needs higher mic gain + Bass-Cut EQ).
        let mut a_boom = VoiceSetupAnalyzer::new();
        for n in 0..VoiceSetupAnalyzer::TOTAL_SAMPLES {
            let s = if n < VoiceSetupAnalyzer::QUIET_SAMPLES {
                if (n & 1) == 0 { 80 } else { -80 }
            } else {
                let t = n as f32 / 6000.0;
                (3400.0 * (2.0 * core::f32::consts::PI * 260.0 * t).sin()
                    + 500.0 * (2.0 * core::f32::consts::PI * 900.0 * t).sin()) as i16
            };
            a_boom.push(s);
        }
        let r_boom = a_boom.finish();
        assert!(r_boom.ok);
        assert!(r_boom.mic_gain >= 16, "quiet voice should boost gain: {:?}", r_boom);
        assert_eq!(r_boom.cfg.eq_prof, 2, "boomy voice should choose Bass-Cut: {:?}", r_boom);
        assert!(r_boom.snr_db >= 20);

        // 3) Balanced normal-level voice (~4800 RMS with mid+high formants -> gain ~10, Flat EQ).
        let mut a_bal = VoiceSetupAnalyzer::new();
        for n in 0..VoiceSetupAnalyzer::TOTAL_SAMPLES {
            let s = if n < VoiceSetupAnalyzer::QUIET_SAMPLES {
                if (n & 1) == 0 { 60 } else { -60 }
            } else {
                let t = n as f32 / 6000.0;
                (3800.0 * (2.0 * core::f32::consts::PI * 700.0 * t).sin()
                    + 3800.0 * (2.0 * core::f32::consts::PI * 1900.0 * t).sin()) as i16
            };
            a_bal.push(s);
        }
        let r_bal = a_bal.finish();
        assert!(r_bal.ok);
        assert!(r_bal.mic_gain >= 8 && r_bal.mic_gain <= 14, "normal voice gain: {:?}", r_bal);
        assert_eq!(r_bal.cfg.eq_prof, 0, "balanced voice should stay Flat: {:?}", r_bal);
        assert!(core::mem::size_of::<VoiceSetupAnalyzer>() <= 512);
    }

    #[test]
    fn voice_cfg_blank_prof_roundtrip_and_power_mode_guards() {
        for ap in 0..=2u8 {
            for eq in 0..=2u8 {
                for dr in 0..=2u8 {
                    for bl in 0..=2u8 {
                        let c = SsbVoiceCfg { ap_prof: ap, eq_prof: eq, drive_prof: dr, blank_prof: bl };
                        assert_eq!(SsbVoiceCfg::unpack(c.pack()), c);
                    }
                }
            }
        }
        // Invalid top bits fall back safely to 0 (Smart)
        assert_eq!(SsbVoiceCfg::unpack(0xC0).blank_prof, 0);

        let run_blank_count = |mode: PolarMode, usb: bool, cap: u8, bl: u8| -> (usize, i32) {
            let mut d = PolarPhysDpd::new_zeroed();
            d.reset(mode, PolarProfile::W1Lab, usb, 0, cap, 155);
            d.set_cal(60, SsbVoiceCfg { blank_prof: bl, ..SsbVoiceCfg::DEFAULT });
            let mut cur_b = false;
            let mut last_m = 128u8;
            let mut err = 0i32;
            let mut n_blank = 0usize;
            for n in 0..3600usize {
                let t = (n >> 1) as f32 / 6000.0;
                let s = (11_000.0 * (2.0 * core::f32::consts::PI * 700.0 * t).sin()
                    + 11_000.0 * (2.0 * core::f32::consts::PI * 1900.0 * t).sin()) as i16;
                let (_, df_comp, muted) = d.step_pcm(s, (n & 1) != 0);
                let mut spi_used = false;
                let mut force_m = None;
                if !muted {
                    let (wb, fm) = d.step_blank_plan(df_comp, cur_b, last_m, 128, 3612, err);
                    if wb != cur_b {
                        cur_b = wb;
                        spi_used = true;
                    } else {
                        force_m = fm;
                    }
                } else {
                    cur_b = false;
                    d.reset_blank_plan();
                }
                let hold = if spi_used { Some(last_m) } else { force_m };
                let m = polar_reg40_step_12k_exp8(df_comp, 128, 3612, &mut err, hold);
                if !spi_used {
                    last_m = m;
                }
                if n >= 600 && cur_b {
                    n_blank += 1;
                }
            }
            (n_blank, err)
        };

        let (hi_smart_usb, err_usb) = run_blank_count(PolarMode::DxVoice, true, 155, 0);
        let (hi_smart_lsb, err_lsb) = run_blank_count(PolarMode::DxVoice, false, 155, 0);
        let (hi_gentle, _) = run_blank_count(PolarMode::DxVoice, true, 155, 1);
        let (hi_off, _) = run_blank_count(PolarMode::DxVoice, true, 155, 2);
        let (low_smart, _) = run_blank_count(PolarMode::DxVoice, true, 120, 0);
        let (lin_smart, _) = run_blank_count(PolarMode::Linear, true, 155, 0);

        assert!(hi_smart_usb > 550 && hi_smart_usb < 1000, "High DX Smart (H3): {hi_smart_usb}");
        assert!(hi_smart_lsb > 500 && hi_smart_lsb < 1000, "High DX Smart LSB: {hi_smart_lsb}");
        assert!(hi_gentle > 550 && hi_gentle < 1000, "High DX Gentle (H6): {hi_gentle}");
        assert!(err_usb.abs() <= 60_000_000 && err_lsb.abs() <= 60_000_000);
        assert_eq!(hi_off, 0, "Off must never blank");
        assert_eq!(low_smart, 0, "QRP Low (u_cap < 0.80) must never blank");
        assert_eq!(lin_smart, 0, "Linear mode must never blank");
    }
}

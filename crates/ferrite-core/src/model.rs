//! The radio this build is for: the facts that differ between the radios Ferrite runs on, in one place.
//!
//! A build is for one radio. The `radio-rm08` feature (turned on only by the top-level binaries) picks the RM-08;
//! without it the build is for the RT-950 Pro. Code that needs one of these facts reads [`MODEL`]; it doesn't test
//! the feature itself. The radio feature may only be tested here, in `ferrite_ui::panel`, the firmware's `board/`,
//! the key maps and the screens' face modules (`ferrite-checks`: `radio_cfg_stays_in_its_places`).

/// One radio's fixed facts.
pub struct Model {
    /// The name people know it by.
    pub name: &'static str,
    /// A short lower-case name for paths: the simulator's output and golden folders.
    pub slug: &'static str,
    /// The radio on the link (1 = RT-950 Pro, 2 = RM-08): the last byte of the link's `HELLO` answer on every radio
    /// but the RT-950 Pro, whose answer ends at the lists generation as it always has (no byte there means id 1).
    pub id: u8,
    /// The model tag the stock bootloader and updater check, at image offsets 0x3E0 and 0x7E0.
    pub tag: [u8; 16],
    /// Where the stock bootloader starts the app: the image's first byte in MCU flash.
    pub app_base: u32,
    /// The end of the MCU's flash: 1 MB on the RT-950 Pro; 960 KB on the RM-08, whose size register says so, whose
    /// bootloader writes nothing at or past it, and where a read past it faults (bench, Dec 7, 2026).
    pub flash_end: u32,
    /// The MCU's DEBUG_IDCODE (the power-on self-test's MCU check, `chipid`): the RT-950 Pro's AT32F403AVGT7; the
    /// RM-08's reads 0x700544D8, an AT32F403A-family ID not in Artery's table (960 KB of flash; bench, Dec 7, 2026).
    pub mcu_pid: u32,
    /// The screen, width x height in pixels as the radio is used.
    pub screen: (u16, u16),
    /// The ST7789's MADCTL byte for that orientation (stock's: 0xC0 portrait on the RT-950 Pro, 0x60 landscape on
    /// the RM-08).
    pub madctl: u8,
    /// What powers it: a battery (a percentage, a low warning, a transmit cut-off) or a fixed supply (volts).
    pub supply: Supply,
}

/// The RT-950 Pro: a 12 KB bootloader, a 240 x 320 portrait screen.
#[cfg(not(feature = "radio-rm08"))]
pub const MODEL: Model = Model {
    name: "RT-950 Pro",
    slug: "rt950",
    id: 1,
    tag: *b"RT-950      \0\0\0\0",
    app_base: 0x0800_3000,
    flash_end: 0x0810_0000,
    mcu_pid: 0x7005_0344,
    screen: (240, 320),
    madctl: 0xC0,
    supply: Supply::Battery2S,
};

/// The RM-08 (also sold as the BT-C8000): a 16 KB bootloader with its own USB stack, a 320 x 240 landscape screen
/// (stock V0.14, ~/Code/rm08/FINDINGS.md).
#[cfg(feature = "radio-rm08")]
pub const MODEL: Model = Model {
    name: "RM-08",
    slug: "rm08",
    id: 2,
    tag: *b"C8000       \0\0\0\0",
    app_base: 0x0800_4000,
    flash_end: 0x080F_0000,
    mcu_pid: 0x7005_44D8,
    screen: (320, 240),
    madctl: 0x60,
    // Stock reads the supply on PA1 through a divider (analysis/pinmap.md). PA1 is a low-voltage detector, full scale at
    // about 12.3 V ([`SUPPLY_UV_PER_COUNT`]): stock shows no number, it compares PA1's top 8 bits with seven factory
    // thresholds (SPI 0xF200; the bench radio's 191 202 208 216 222 239 255, about 9.4-11.7 V). Amber below about
    // 11.7 V (its 239), red below about 10.6 V (its 216), as agreed Dec 7, 2026 (FEEDBACK.md item 6). Reading the
    // radio's own thresholds from SPI is a later step.
    supply: Supply::Fixed13v8 { amber_mv: 11_700, red_mv: 10_600 },
};

// The app starts inside the flash, which ends on a 64 KB boundary at most at 1 MB.
const _: () = assert!(MODEL.app_base < MODEL.flash_end && MODEL.flash_end <= 0x0810_0000 && MODEL.flash_end & 0xFFFF == 0);

/// What powers a radio.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Supply {
    /// A 2S Li-ion pack (the RT-950 Pro): a percentage on the calibrated gauge ([`crate::battery`]), the low
    /// warning and the transmit cut-off.
    Battery2S,
    /// A 13.8 V supply (the RM-08, a mobile: a car, a power supply or a 12 V battery box): its volts, shown in the
    /// normal colour above `amber_mv`, amber at or below it, red under `red_mv`. No percentage, charge or cut-off.
    Fixed13v8 { amber_mv: u16, red_mv: u16 },
}

/// Receive audio over the link (LINK-13.4: `AUDIO`, the cable's only): the RT-950 Pro's cable. The RM-08's link runs
/// over USB HID (one 57-byte report each 2 ms, ~28 KB/s, shared with every other answer) and its stream isn't sized
/// or tested there yet, so it isn't offered: no `AUDIO` cap in `HELLO`, `AUDIO` refused. A constant, so a check of it
/// folds away.
pub const LINK_AUDIO: bool = MODEL.id == 1;

/// The way back to stock over the link (`STOCK_RESTORE`, BACKUP-7): the RT-950 Pro's Ferrite writes the backup back
/// and resets into its bootloader. On the RM-08 a reset switches the radio off (its power hold drops), and Ferrite
/// started again would set up its storage over the restored data, so its way back is the restorer image over USB
/// instead (BACKUP-16): `STOCK_RESTORE` is refused there. A constant, so a check of it folds away.
pub const LINK_STOCK_RESTORE: bool = MODEL.id == 1;

/// TX-48, dry only: transmit on this radio runs dry, always: Dry TX can't be turned off, and nothing that keys reaches the
/// radio (the transmit enable and the TX path selects never go high, no chip enters transmit: `ferrite_radio::dry`,
/// the firmware's GPIO and chip bus). The RM-08: its PA drive is DAC2 as on the RT-950 (stock V0.14 writes the
/// calibration's value at key-up, 0x0801FF4A), but until its keying is measured on the bench the whole transmit flow
/// runs (PTT, sequencer, screens, timeouts) with no RF: TX enable, the TX selects and the chips' TX bits held off as
/// well as the drive. A constant, so a check of it folds away.
// Dec 15, 2026: Alex asked for the RM-08's full transmit build ("not the dry one"). Its calibration sector reads in
// the RT-950's layout (the same curves, windows and HF rows; CAL-6.1 locks a band whose curve doesn't pass: on the
// bench radio UHF (9 points of 13) and 220 (blank)), and TX enable PE6 follows the TX select (`tasks::radio::hw`).
// Dec 23, 2026: on again in the RM-08's screen test build (`dry-only`, tools/mkbinx.sh tx-ui) alone: the PC presses its
// keys for hours, so it must not be able to key the radio.
pub const DRY_ONLY: bool = cfg!(feature = "dry-only");

/// No Low Power Mode (PWR-24): a mobile on its 13.8 V supply has nothing to save (Alex, Dec 15, 2026: "the rm08
/// should NOT have a low power mode"; Auto had entered it on a supply dip at transmit). 0 7 7 2 and 0 7 7 3 are
/// greyed and the mode never comes in. A constant, so the checks fold away.
pub const NO_LPM: bool = MODEL.id == 2;

/// WATCH-2.2 (ferrite#600): both bands' receive paths on together while a kept slot C has one chip and a slot the other.
/// The RT-950 Pro's reception was measured unchanged with both on (Dec 28, 2026; its front ends are in
/// `research/rf-schematic.md`). The RM-08 has the same two selects (PB0, PE12) but no schematic, a third receive path
/// (PB2) and no such measurement: its watch keeps taking turns.
pub const BOTH_BANDS: bool = MODEL.id == 1;

/// The Bluetooth module's UART runs at 115200 from power-on and has no speed unlock (the RM-08's): `BAUD` is refused
/// on Bluetooth, so a host never writes the BT513's unlock to it (LINK-15.1).
pub const BT_ONE_RATE: bool = MODEL.id == 2;

/// The crossband repeater's highest power (XB-3; 0 Low, 1 Mid): Mid on the RT-950 Pro, as stock; the RM-08 repeats on
/// Low only (Alex, Dec 23, 2026).
pub const XB_TOP_POWER: u8 = if MODEL.id == 2 { 0 } else { 1 };

/// UART4 is the hand mic's line (3-byte replies), not the programming cable: its receive ring stays small.
pub const MIC_ON_UART4: bool = MODEL.id == 2;

/// KEY-24: a step of the channel knob as its decoder gives it (pins A before B, `keypad::Encoder`), as +1 for a click
/// clockwise. The RM-08's knob turns the other way round from the RT-950 Pro's on the same two pins: five clicks
/// clockwise took a VFO five steps down (measured on a radio, Dec 27, 2026). Its hand mic's knob comes as codes and
/// was right (`mic::decode`).
pub const fn knob_step(decoded: i8) -> i8 {
    if MODEL.id == 2 { -decoded } else { decoded }
}

/// TX-52 doesn't apply: a Console session on the cable doesn't hold the radio's own PTT off. The RM-08's cable is its
/// shielded USB-C (Alex, Dec 15, 2026), not the RT-950's programming lead on the mic jack; the TX-52 lock there is
/// against the lead's RF pick-up. A constant, so the check folds away.
pub const CABLE_KEYS: bool = MODEL.id == 2;

/// The screen light is on or off, never dimmed (DISP-16 on the RM-08, decided Dec 9, 2026): its PWM, at any duty
/// short of full, is heard as noise in the RM-08's receiver. Stock V0.14 only ever switches PC6 (0x08018614). Full
/// on is a steady pin (no edges), so the light is full or dark, and 0 7 4 2 (Brightness) is greyed.
pub const NO_DIMMING: bool = MODEL.id == 2;

/// No keypad light (DISP-22): the RM-08 has none (`board::HAS_KEYPAD_LIGHT`), so 0 7 4 5 is greyed.
pub const NO_KEYPAD_LIGHT: bool = MODEL.id == 2;

/// The main stack is tight (the RM-08: 96 KB of RAM, ~24 KB of stack under the Radio and DSP tasks' interrupts, which
/// ran out under the USB sound card's stream, Dec 9, 2026): the screen's bands are half size (`ferrite_ui::canvas`).
pub const SMALL_STACK: bool = MODEL.id == 2;

/// This radio runs on a fixed supply ([`Supply::Fixed13v8`]): volts where the RT-950 shows its battery. A constant,
/// so a check of it folds away.
pub const FIXED_SUPPLY: bool = matches!(MODEL.supply, Supply::Fixed13v8 { .. });

impl Supply {
    /// The supply's colour for `mv`: 0 normal, 1 amber, 2 red (a battery's is [`crate::battery::tier`]).
    #[inline(always)]
    pub const fn tier(self, mv: u16) -> u8 {
        match self {
            Supply::Fixed13v8 { red_mv, .. } if mv < red_mv => 2,
            Supply::Fixed13v8 { amber_mv, .. } if mv <= amber_mv => 1,
            _ => 0,
        }
    }
}

/// `mv` in tenths of a volt, rounded: 13.8 V is 138 (at most 254: 255 is "no reading" where it is kept in a byte).
/// [`SUPPLY_ABOVE`] is 254, [`DV_ABOVE`]: above any level a setting can hold.
#[inline(always)]
pub const fn decivolts(mv: u16) -> u8 {
    let d = (mv as u32 + 50) / 100;
    if d > 254 { 254 } else { d as u8 }
}

/// A fixed supply's volts per count of the 12-bit PA1 reading, in microvolts. Measured on the bench (Dec 7, 2026): a
/// metered 12.302 V supply reads 4084 on average (4095 at its peaks; VREFINT 1503, VDDA about 3.27 V), 12302 mV /
/// 4084 counts. So PA1 reaches full scale at about 12.3 V: on the RM-08 it is a low-voltage detector, not a
/// voltmeter (stock shows no number; it compares the top 8 bits with seven factory thresholds in SPI 0xF200). A
/// 13.8 V supply reads full scale: [`SUPPLY_TOP_RAW`].
pub const SUPPLY_UV_PER_COUNT: u32 = 3_012;

/// PA1 at or above this is at full scale: the supply is at or above the top of the measurable range (about 12.3 V,
/// [`SUPPLY_TOP_MV`]), and its volts aren't known. The firmware stores [`SUPPLY_ABOVE`] as the supply's mV then.
pub const SUPPLY_TOP_RAW: u16 = 4_080;
/// The supply's mV at [`SUPPLY_TOP_RAW`]: the top of the measurable range.
pub const SUPPLY_TOP_MV: u16 = supply_mv(SUPPLY_TOP_RAW);
/// The supply's mV while PA1 is at full scale ([`SUPPLY_TOP_RAW`]): above the range, above any level (Low Power
/// Mode's Auto below, the amber and red tiers). Shown as the supply's icon or "OK (above 12.3 V)", never as volts.
pub const SUPPLY_ABOVE: u16 = u16::MAX;
/// [`SUPPLY_ABOVE`] in tenths of a volt ([`decivolts`]), where the supply is kept in a byte (the status bar).
pub const DV_ABOVE: u8 = decivolts(SUPPLY_ABOVE);

/// The supply is above the measurable range ([`SUPPLY_ABOVE`]).
#[inline(always)]
pub const fn supply_above(mv: u16) -> bool {
    FIXED_SUPPLY && mv == SUPPLY_ABOVE
}

/// A fixed supply in mV from the 12-bit PA1 reading ([`SUPPLY_UV_PER_COUNT`]), before the user trim.
pub const fn supply_mv(adc: u16) -> u16 {
    let mv = adc as u32 * SUPPLY_UV_PER_COUNT / 1000;
    if mv > u16::MAX as u32 { u16::MAX } else { mv as u16 }
}

/// A fixed supply's key-up check from the raw PA1 reading (the RM-08): refused only below its red level; PA1 at full
/// scale ([`SUPPLY_TOP_RAW`]) is above the measurable range, so above every level. (The battery gauge's window, a 2S
/// pack's cut-off to about 9 V, refused every key-up on the RM-08's 13.8 V as "battery low", Dec 10, 2026.)
pub const fn supply_tx_ok(adc: u16) -> bool {
    adc >= SUPPLY_TOP_RAW || MODEL.supply.tier(supply_mv(adc)) < 2
}

#[cfg(test)]
mod tests {
    use super::*;

    /// KEY-24: clockwise is up. What each radio's decoder gives for a clockwise click, as measured, comes out +1.
    #[test]
    fn a_clockwise_click_is_up() {
        let clockwise = if MODEL.id == 2 { -1 } else { 1 };
        assert_eq!((knob_step(clockwise), knob_step(-clockwise), knob_step(0)), (1, -1, 0));
    }

    /// The tag is 12 printable characters padded with spaces, then four zero bytes, as stock writes it.
    #[test]
    fn tag_is_stock_shaped() {
        assert!(MODEL.tag[..12].iter().all(|b| b.is_ascii_graphic() || *b == b' '));
        assert_eq!(MODEL.tag[12..], [0; 4]);
    }

    /// The app starts on a 4 KB boundary past the bootloader, inside the chip's 1 MB of flash.
    #[test]
    fn app_base_is_inside_flash() {
        assert_eq!(MODEL.app_base % 0x1000, 0);
        assert!((0x0800_1000..0x0810_0000).contains(&MODEL.app_base));
    }

    /// A fixed supply: normal above amber, amber at it and down to red, red under it; tenths of a volt round.
    /// The RM-08's key-up check: its 13.8 V (PA1 at full scale) and anything down to the red level key; below red is
    /// refused. (The battery window refused 13.8 V, Dec 10, 2026.)
    #[test]
    fn supply_keys_up_above_red() {
        if !FIXED_SUPPLY {
            return;
        }
        assert!(supply_tx_ok(SUPPLY_TOP_RAW) && supply_tx_ok(4095), "13.8 V, above the range");
        let raw_at = |mv: u32| (mv * 1000 / SUPPLY_UV_PER_COUNT) as u16;
        assert!(supply_tx_ok(raw_at(12_000)) && supply_tx_ok(raw_at(11_000)), "amber still keys");
        assert!(!supply_tx_ok(raw_at(10_000)), "below red: refused");
    }

    #[test]
    fn supply_tiers() {
        let s = Supply::Fixed13v8 { amber_mv: 11_500, red_mv: 11_000 };
        assert_eq!(s.tier(SUPPLY_ABOVE), 0, "above the range: the normal colour");
        assert_eq!(DV_ABOVE, 254);
        assert_eq!([13_800, 11_501, 11_500, 11_000, 10_999].map(|mv| s.tier(mv)), [0, 0, 1, 1, 2]);
        assert_eq!(Supply::Battery2S.tier(5_000), 0);
        assert_eq!([decivolts(13_800), decivolts(11_449), decivolts(11_450), decivolts(60_000)], [138, 114, 115, 254]);
        assert_eq!(FIXED_SUPPLY, MODEL.id == 2);
    }

    /// The supply's scale, measured (`SUPPLY_UV_PER_COUNT`): the bench's 12.302 V reads 4084; full scale
    /// (`SUPPLY_TOP_RAW`) is about 12.3 V; stock's 239 and 216 thresholds (8 bits) near the amber and red levels.
    #[test]
    fn supply_scale() {
        assert_eq!(supply_mv(4084), 12_301);
        assert_eq!(SUPPLY_TOP_MV, 12_288);
        assert_eq!(supply_mv(239 << 4), 11_517);
        assert_eq!(supply_mv(216 << 4), 10_409);
        assert_eq!(supply_mv(0), 0);
        assert!(!supply_above(12_288) && supply_above(SUPPLY_ABOVE) == FIXED_SUPPLY);
    }
}

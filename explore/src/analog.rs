//! ADC1, single software-started conversions of PA0, PA1, PA2, the temperature sensor and VREFINT (the firmware's
//! `hal::adc` reads through the audio module, which this image leaves out).
use crate::hal::gpio::{pin, Mode, GPIOA};
use crate::hal::regs::*;
use crate::hal::{modify, rd, time, wr};

pub const PA0: u32 = 0;
pub const PA1: u32 = 1;
pub const PA2: u32 = 2;
pub const TEMP: u32 = 16;
pub const VREF: u32 = 17;

pub fn init() {
    for n in 0..3 {
        pin(GPIOA, n).config(Mode::Analog);
    }
    modify(CRM_CFG, CRM_CFG_ADCDIV_MASK, crate::hal::clock::tree().adc_div_code() << 14);
    modify(CRM_APB2EN, 0, CRM_APB2_ADC1);
    wr(ADC_CTRL1, 0);
    wr(ADC_SPT1, 0x00FF_FFFF); // 239.5 cycles: high-impedance dividers, and the sensor's 17 us
    wr(ADC_SPT2, 0x3FFF_FFFF);
    wr(ADC_OSQ1, 0); // one conversion per sequence
    wr(ADC_CTRL2, ADC_CTRL2_ADCEN | ADC_CTRL2_OCTEN | ADC_CTRL2_OCTESEL_SW | ADC_CTRL2_ITSRVEN);
    time::delay_us(20);
    modify(ADC_CTRL2, 0, ADC_CTRL2_ADCALINIT);
    while rd(ADC_CTRL2) & ADC_CTRL2_ADCALINIT != 0 {}
    modify(ADC_CTRL2, 0, ADC_CTRL2_ADCAL);
    while rd(ADC_CTRL2) & ADC_CTRL2_ADCAL != 0 {}
}

/// One 12-bit conversion; 0 if the ADC doesn't finish within about 10 ms.
pub fn read(ch: u32) -> u16 {
    wr(ADC_OSQ3, ch);
    modify(ADC_CTRL2, 0, ADC_CTRL2_OCSWTRG);
    let t0 = time::cycles();
    while rd(ADC_STS) & ADC_STS_OCCE == 0 {
        if time::cycles().wrapping_sub(t0) > 80_000 {
            return 0;
        }
    }
    (rd(ADC_ODT) & 0xFFF) as u16
}

pub fn avg(ch: u32, n: u32) -> u16 {
    let s: u32 = (0..n).map(|_| read(ch) as u32).sum();
    ((s + n / 2) / n) as u16
}

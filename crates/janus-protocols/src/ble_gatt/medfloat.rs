//! Bluetooth GSS IEEE 11073 decimal encodings; not IEEE 754.
use super::GattValue;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MedFloatSpecial {
    NotANumber,
    PositiveInfinity,
    NegativeInfinity,
    NotAtResolution,
    Reserved,
    Unknown,
    MeasurementUnsuccessful,
    Overrun,
}

pub(super) fn sfloat(raw: u16) -> GattValue {
    let special = match raw {
        0x07ff => Some(MedFloatSpecial::NotANumber),
        0x07fe => Some(MedFloatSpecial::PositiveInfinity),
        0x0802 => Some(MedFloatSpecial::NegativeInfinity),
        0x0800 => Some(MedFloatSpecial::NotAtResolution),
        0x0801 => Some(MedFloatSpecial::Reserved),
        _ => None,
    };
    if let Some(s) = special {
        return GattValue::Unavailable(s);
    }
    let mantissa = ((raw << 4) as i16) >> 4;
    let exponent = (raw as i16) >> 12;
    GattValue::Number(f64::from(mantissa) * 10f64.powi(i32::from(exponent)))
}
pub(super) fn float(raw: u32) -> GattValue {
    let special = match raw {
        0x007fffff => Some(MedFloatSpecial::NotANumber),
        0x007ffffe => Some(MedFloatSpecial::PositiveInfinity),
        0x00800002 => Some(MedFloatSpecial::NegativeInfinity),
        0x00800000 => Some(MedFloatSpecial::NotAtResolution),
        0x00800001 => Some(MedFloatSpecial::Reserved),
        _ => None,
    };
    if let Some(s) = special {
        return GattValue::Unavailable(s);
    }
    let mantissa = ((raw << 8) as i32) >> 8;
    let exponent = (raw as i32) >> 24;
    GattValue::Number(f64::from(mantissa) * 10f64.powi(exponent))
}

//! Binary layouts from the Bluetooth SIG service specifications (BAS 1.1,
//! HRS 1.0, DIS 1.2, HTS 1.0, PLXS 1.0.1, BLS 1.1.1) and GSS.
//! Reserved flag bits are ignored as required for these characteristics; any
//! additional unrecognized payload bytes are rejected, not guessed.
use super::*;

fn bit(flags: u8, index: u8) -> bool {
    flags & (1 << index) != 0
}
fn text(r: &mut GattRecord, name: &str, value: String) {
    r.add(name, GattValue::Text(value), None)
}
fn timestamp(r: &mut GattRecord, c: &mut Cursor<'_>) -> Result<(), GattError> {
    text(r, "device_date_time", c.date_time()?);
    Ok(())
}
fn heart(r: &mut GattRecord, c: &mut Cursor<'_>) -> Result<(), GattError> {
    let flags = c.u8()?;
    let bpm = if bit(flags, 0) {
        c.u16()?
    } else {
        u16::from(c.u8()?)
    };
    r.uint("heart_rate_bpm", bpm, Some("bpm"));
    r.boolean("sensor_contact_supported", bit(flags, 2));
    if bit(flags, 2) {
        r.boolean("sensor_contact_detected", bit(flags, 1))
    }
    if bit(flags, 3) {
        r.uint("energy_expended_kj", c.u16()?, Some("kJ"))
    }
    if bit(flags, 4) {
        if c.0.len() < 2 {
            return Err(GattError::Truncated);
        }
        let mut i = 0;
        while !c.0.is_empty() {
            let rr = c.u16()?;
            r.number(
                &format!("rr_interval_ms[{i}]"),
                f64::from(rr) * 1000.0 / 1024.0,
                Some("ms"),
            );
            i += 1;
        }
    }
    Ok(())
}
fn temperature(r: &mut GattRecord, c: &mut Cursor<'_>) -> Result<(), GattError> {
    let flags = c.u8()?;
    let (field, unit) = if bit(flags, 0) {
        ("temperature_f", "°F")
    } else {
        ("temperature_c", "°C")
    };
    r.medical(field, c.float()?, unit);
    if bit(flags, 1) {
        timestamp(r, c)?;
    }
    if bit(flags, 2) {
        r.uint("temperature_type", c.u8()?, None);
    }
    Ok(())
}
fn pulse_pair(r: &mut GattRecord, c: &mut Cursor<'_>, suffix: &str) -> Result<(), GattError> {
    r.medical(&format!("spo2_percent{suffix}"), c.sf()?, "%");
    r.medical(&format!("pulse_rate_bpm{suffix}"), c.sf()?, "bpm");
    Ok(())
}
fn pulse_ox(r: &mut GattRecord, c: &mut Cursor<'_>, spot: bool) -> Result<(), GattError> {
    let flags = c.u8()?;
    pulse_pair(r, c, "")?;
    if spot {
        if bit(flags, 0) {
            timestamp(r, c)?;
        }
        if bit(flags, 1) {
            r.uint("measurement_status", c.u16()?, None);
        }
        if bit(flags, 2) {
            r.uint("device_sensor_status", c.u24()?, None);
        }
        if bit(flags, 3) {
            r.medical("pulse_amplitude_index", c.sf()?, "%");
        }
        r.boolean("device_clock_not_set", bit(flags, 4));
    } else {
        if bit(flags, 0) {
            pulse_pair(r, c, "_fast")?;
        }
        if bit(flags, 1) {
            pulse_pair(r, c, "_slow")?;
        }
        if bit(flags, 2) {
            r.uint("measurement_status", c.u16()?, None);
        }
        if bit(flags, 3) {
            r.uint("device_sensor_status", c.u24()?, None);
        }
        if bit(flags, 4) {
            r.medical("pulse_amplitude_index", c.sf()?, "%");
        }
    }
    Ok(())
}
fn pressure(r: &mut GattRecord, c: &mut Cursor<'_>, intermediate: bool) -> Result<(), GattError> {
    let flags = c.u8()?;
    let unit = if bit(flags, 0) { "kPa" } else { "mmHg" };
    let suffix = if bit(flags, 0) { "kpa" } else { "mmhg" };
    let first = c.sf()?;
    let second = c.sf()?;
    let third = c.sf()?;
    if intermediate {
        // Legacy 2A36 shares the three-SFLOAT compound with 2A35.
        // Only the first is current cuff pressure; the other two must be NaN.
        let nan = GattValue::Unavailable(MedFloatSpecial::NotANumber);
        if second != nan || third != nan {
            return Err(GattError::InvalidValue);
        }
        r.medical(&format!("cuff_pressure_{suffix}"), first, unit);
    } else {
        r.medical(&format!("systolic_{suffix}"), first, unit);
        r.medical(&format!("diastolic_{suffix}"), second, unit);
        r.medical(&format!("mean_arterial_pressure_{suffix}"), third, unit);
    }
    if bit(flags, 1) {
        timestamp(r, c)?;
    }
    if bit(flags, 2) {
        r.medical("pulse_rate_bpm", c.sf()?, "bpm");
    }
    if bit(flags, 3) {
        r.uint("user_id", c.u8()?, None);
    }
    if bit(flags, 4) {
        r.uint("measurement_status", c.u16()?, None);
    }
    Ok(())
}

pub(super) fn decode(r: &mut GattRecord, value: &[u8]) -> Result<(), GattError> {
    let mut c = Cursor(value);
    match (r.service, r.characteristic) {
        (0x180f, 0x2a19) => {
            let level = c.u8()?;
            if level > 100 {
                return Err(GattError::InvalidValue);
            }
            r.uint("battery_level_percent", level, Some("%"));
        }
        (0x180d, 0x2a37) => heart(r, &mut c)?,
        (0x180d, 0x2a38) => r.uint("body_sensor_location", c.u8()?, None),
        (0x180a, 0x2a23) => {
            // The 40-bit manufacturer identifier precedes the 24-bit OUI.
            let [a, b, d, e, f] = c.take()?;
            r.uint(
                "manufacturer_identifier",
                u64::from_le_bytes([a, b, d, e, f, 0, 0, 0]),
                None,
            );
            r.uint("organizationally_unique_identifier", c.u24()?, None);
        }
        (0x180a, 0x2a24..=0x2a29) => {
            let field = match r.characteristic {
                0x2a24 => "model_number",
                0x2a25 => "serial_number",
                0x2a26 => "firmware_revision",
                0x2a27 => "hardware_revision",
                0x2a28 => "software_revision",
                _ => "manufacturer_name",
            };
            let decoded = std::str::from_utf8(value).map_err(|_| GattError::InvalidUtf8)?;
            text(r, field, decoded.to_owned());
            c.0 = &[];
        }
        (0x180a, 0x2a50) => {
            let source = c.u8()?;
            if !matches!(source, 1 | 2) {
                return Err(GattError::InvalidValue);
            }
            r.uint("vendor_id_source", source, None);
            r.uint("vendor_id", c.u16()?, None);
            r.uint("product_id", c.u16()?, None);
            r.uint("product_version", c.u16()?, None);
        }
        (0x1809, 0x2a1c | 0x2a1e) => temperature(r, &mut c)?,
        (0x1809, 0x2a1d) => r.uint("temperature_type", c.u8()?, None),
        (0x1809, 0x2a21) => r.uint("measurement_interval_s", c.u16()?, Some("s")),
        (0x1822, 0x2a5e | 0x2a5f) => pulse_ox(r, &mut c, r.characteristic == 0x2a5e)?,
        (0x1810, 0x2a35 | 0x2a36) => pressure(r, &mut c, r.characteristic == 0x2a36)?,
        (0x1810, 0x2a49) => r.uint("blood_pressure_feature", c.u16()?, None),
        (0x181a, 0x2a6d) => r.number("pressure_pa", f64::from(c.u32()?) / 10.0, Some("Pa")),
        (0x181a, 0x2a6e) => {
            let raw = c.u16()?;
            if raw == 0x8000 {
                r.medical(
                    "temperature_c",
                    GattValue::Unavailable(MedFloatSpecial::Unknown),
                    "°C",
                );
            } else {
                let signed = raw as i16;
                if signed < -27315 {
                    return Err(GattError::InvalidValue);
                }
                r.number("temperature_c", f64::from(signed) / 100.0, Some("°C"));
            }
        }
        (0x181a, 0x2a6f) => {
            let raw = c.u16()?;
            if raw == 0xffff {
                r.medical(
                    "humidity_percent",
                    GattValue::Unavailable(MedFloatSpecial::Unknown),
                    "%",
                );
            } else {
                if raw > 10000 {
                    return Err(GattError::InvalidValue);
                }
                r.number("humidity_percent", f64::from(raw) / 100.0, Some("%"));
            }
        }
        // Kept in lockstep with CHARACTERISTICS; never interpret unknown values.
        _ => return Err(GattError::InvalidValue),
    }
    c.finish()
}

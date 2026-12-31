//! Additional passive health, fitness and clock values from Bluetooth SIG
//! GSS 2026-12-18, WSS 1.0.1, GLS 1.0.1, CTS 1.0, CSC 1.0 and PLXS 1.0.1.
//! Every value is decoded independently; no RACP, control point, clock update,
//! cross-record joining or inferred speed/clinical classification.
use super::*;

fn bit(flags: u8, n: u8) -> bool {
    flags & (1 << n) != 0
}
fn scaled(value: GattValue, factor: f64) -> GattValue {
    match value {
        GattValue::Number(v) => GattValue::Number(v * factor),
        other => other,
    }
}
fn known_date(c: &mut Cursor<'_>) -> Result<String, GattError> {
    // WSS and GLS require actual year/month/day, unlike Current Time.
    let value = c.take::<7>()?;
    if (value[0] == 0 && value[1] == 0) || value[2] == 0 || value[3] == 0 {
        return Err(GattError::InvalidValue);
    }
    Cursor(&value).date_time()
}
fn text(r: &mut GattRecord, key: &str, value: String) {
    r.add(key, GattValue::Text(value), None);
}
fn unavailable(r: &mut GattRecord, key: &str, reason: MedFloatSpecial, unit: Option<&'static str>) {
    r.add(key, GattValue::Unavailable(reason), unit);
}
fn weight(r: &mut GattRecord, c: &mut Cursor<'_>) -> Result<(), GattError> {
    let flags = c.u8()?;
    let imperial = bit(flags, 0);
    let raw = c.u16()?;
    let (name, unit, factor) = if imperial {
        ("weight_lb", "lb", 0.01)
    } else {
        ("weight_kg", "kg", 0.005)
    };
    if raw == 0xffff {
        if bit(flags, 3) {
            return Err(GattError::InvalidValue);
        }
        unavailable(
            r,
            name,
            MedFloatSpecial::MeasurementUnsuccessful,
            Some(unit),
        );
    } else {
        r.number(name, f64::from(raw) * factor, Some(unit));
    }
    if bit(flags, 1) {
        text(r, "device_date_time", known_date(c)?);
    }
    if bit(flags, 2) {
        let id = c.u8()?;
        if id == 0xff {
            unavailable(r, "user_id", MedFloatSpecial::Unknown, None)
        } else {
            r.uint("user_id", id, None)
        }
    }
    if bit(flags, 3) {
        r.number("bmi", f64::from(c.u16()?) / 10., Some("kg/m²"));
        let raw = c.u16()?;
        let (name, unit, factor) = if imperial {
            ("height_in", "in", 0.1)
        } else {
            ("height_m", "m", 0.001)
        };
        r.number(name, f64::from(raw) * factor, Some(unit));
    }
    Ok(())
}
fn rsc(r: &mut GattRecord, c: &mut Cursor<'_>) -> Result<(), GattError> {
    let flags = c.u8()?;
    r.number(
        "instantaneous_speed_m_s",
        f64::from(c.u16()?) / 256.,
        Some("m/s"),
    );
    r.uint("instantaneous_cadence_per_min", c.u8()?, Some("1/min"));
    if bit(flags, 0) {
        r.number("stride_length_m", f64::from(c.u16()?) / 100., Some("m"));
    }
    if bit(flags, 1) {
        r.number("total_distance_m", f64::from(c.u32()?) / 10., Some("m"));
    }
    // If the optional status feature is not supported, this bit is fixed 0.
    // Preserve the wire bit without claiming that 0 proves walking.
    r.boolean("walking_running_status_flag", bit(flags, 2));
    Ok(())
}
fn csc(r: &mut GattRecord, c: &mut Cursor<'_>) -> Result<(), GattError> {
    let flags = c.u8()?;
    if flags & 3 == 0 {
        return Err(GattError::InvalidValue);
    }
    if bit(flags, 0) {
        r.uint("cumulative_wheel_revolutions", c.u32()?, None);
        r.number(
            "last_wheel_event_time_s",
            f64::from(c.u16()?) / 1024.,
            Some("s"),
        );
    }
    if bit(flags, 1) {
        r.uint("cumulative_crank_revolutions", c.u16()?, None);
        r.number(
            "last_crank_event_time_s",
            f64::from(c.u16()?) / 1024.,
            Some("s"),
        );
    }
    Ok(())
}
fn current_time(r: &mut GattRecord, c: &mut Cursor<'_>) -> Result<(), GattError> {
    text(r, "device_local_date_time", c.date_time()?);
    let dow = c.u8()?;
    if dow > 7 {
        return Err(GattError::InvalidValue);
    }
    if dow == 0 {
        unavailable(r, "day_of_week", MedFloatSpecial::Unknown, None)
    } else {
        r.uint("day_of_week", dow, None)
    }
    r.number("fraction_s", f64::from(c.u8()?) / 256., Some("s"));
    r.uint("adjustment_reason_flags", c.u8()?, None);
    Ok(())
}
fn glucose(r: &mut GattRecord, c: &mut Cursor<'_>) -> Result<(), GattError> {
    let flags = c.u8()?;
    r.uint("sequence_number", c.u16()?, None);
    text(r, "base_date_time", known_date(c)?);
    if bit(flags, 0) {
        r.add(
            "time_offset_min",
            GattValue::Signed(i64::from(c.u16()? as i16)),
            Some("min"),
        );
    }
    if bit(flags, 1) {
        let (name, unit, factor) = if bit(flags, 2) {
            ("glucose_mmol_l", "mmol/L", 1e3)
        } else {
            ("glucose_mg_dl", "mg/dL", 1e5)
        };
        r.medical(name, scaled(c.sf()?, factor), unit);
        let combined = c.u8()?;
        r.uint("sample_type", combined & 15, None);
        let location = combined >> 4;
        if location == 15 {
            unavailable(r, "sample_location", MedFloatSpecial::Unknown, None)
        } else {
            r.uint("sample_location", location, None)
        }
    }
    if bit(flags, 3) {
        r.uint("sensor_status_annunciation", c.u16()?, None);
    }
    r.boolean("context_follows", bit(flags, 4));
    Ok(())
}
fn glucose_context(r: &mut GattRecord, c: &mut Cursor<'_>) -> Result<(), GattError> {
    let flags = c.u8()?;
    if flags & 0xdf == 0 {
        return Err(GattError::InvalidValue);
    }
    r.uint("sequence_number", c.u16()?, None);
    if bit(flags, 7) {
        r.uint("extended_flags", c.u8()?, None);
    }
    if bit(flags, 0) {
        r.uint("carbohydrate_id", c.u8()?, None);
        r.medical("carbohydrate_kg", c.sf()?, "kg");
    }
    if bit(flags, 1) {
        r.uint("meal", c.u8()?, None);
    }
    if bit(flags, 2) {
        let combined = c.u8()?;
        for (name, code) in [("tester", combined & 15), ("health", combined >> 4)] {
            if code == 15 {
                unavailable(r, name, MedFloatSpecial::Unknown, None)
            } else {
                r.uint(name, code, None)
            }
        }
    }
    if bit(flags, 3) {
        let duration = c.u16()?;
        if duration == 0xffff {
            unavailable(
                r,
                "exercise_duration_s",
                MedFloatSpecial::Overrun,
                Some("s"),
            )
        } else {
            r.uint("exercise_duration_s", duration, Some("s"))
        }
        let intensity = c.u8()?;
        if intensity > 100 {
            return Err(GattError::InvalidValue);
        }
        r.uint("exercise_intensity_percent", intensity, Some("%"));
    }
    if bit(flags, 4) {
        r.uint("medication_id", c.u8()?, None);
        let (name, unit, factor) = if bit(flags, 5) {
            ("medication_ml", "mL", 1e3)
        } else {
            ("medication_mg", "mg", 1e6)
        };
        r.medical(name, scaled(c.sf()?, factor), unit);
    }
    if bit(flags, 6) {
        r.medical("hba1c_percent", c.sf()?, "%");
    }
    Ok(())
}
fn plx_features(r: &mut GattRecord, c: &mut Cursor<'_>) -> Result<(), GattError> {
    let features = c.u16()?;
    r.uint("supported_features", features, None);
    if features & 1 != 0 {
        r.uint("measurement_status_support", c.u16()?, None);
    }
    if features & 2 != 0 {
        r.uint("device_sensor_status_support", c.u24()?, None);
    }
    Ok(())
}
pub(super) fn decode(r: &mut GattRecord, c: &mut Cursor<'_>) -> Result<(), GattError> {
    match (r.service, r.characteristic) {
        (0x181d, 0x2a9d) => weight(r, c)?,
        (0x181d, 0x2a9e) => r.uint("weight_scale_feature", c.u32()?, None),
        (0x1814, 0x2a53) => rsc(r, c)?,
        (0x1814, 0x2a54) => r.uint("rsc_feature", c.u16()?, None),
        (0x1816, 0x2a5b) => csc(r, c)?,
        (0x1816, 0x2a5c) => r.uint("csc_feature", c.u16()?, None),
        (0x1805, 0x2a2b) => current_time(r, c)?,
        (0x1808, 0x2a18) => glucose(r, c)?,
        (0x1808, 0x2a34) => glucose_context(r, c)?,
        (0x1808, 0x2a51) => r.uint("glucose_feature", c.u16()?, None),
        (0x1822, 0x2a60) => plx_features(r, c)?,
        _ => return Err(GattError::InvalidValue),
    }
    Ok(())
}

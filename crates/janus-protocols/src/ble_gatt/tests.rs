use super::*;

fn get(s: u16, c: u16, v: &[u8]) -> GattRecord {
    decode(uuid16(s), uuid16(c), v).unwrap().unwrap()
}
fn field<'a>(r: &'a GattRecord, n: &str) -> &'a GattValue {
    &r.fields
        .iter()
        .find(|f| f.name == format!("gatt.{:04x}.{:04x}.{n}", r.service, r.characteristic))
        .unwrap()
        .value
}
fn absent(r: &GattRecord, n: &str) -> bool {
    !r.fields.iter().any(|f| f.name.ends_with(&format!(".{n}")))
}
fn malformed(s: u16, c: u16, v: &[u8]) -> bool {
    decode(uuid16(s), uuid16(c), v).is_err()
}
#[test]
fn battery_and_exact_uuid() {
    assert_eq!(
        field(&get(0x180f, 0x2a19, &[100]), "battery_level_percent"),
        &GattValue::Unsigned(100)
    );
    assert_eq!(
        field(&get(0x180f, 0x2a19, &[0]), "battery_level_percent"),
        &GattValue::Unsigned(0)
    );
    assert!(malformed(0x180f, 0x2a19, &[101]));
    for (s, c) in [
        (uuid16(0x180a), uuid16(0x2a19)),
        (uuid16(0x180f) ^ 1, uuid16(0x2a19)),
        (uuid16(0x180f), uuid16(0x2a19) | (1 << 112)),
        (uuid16(0x180f), uuid16(0x2a99)),
    ] {
        assert_eq!(decode(s, c, &[0]), Ok(None));
    }
    assert!(malformed(0x180f, 0x2a19, &[]));
    assert!(malformed(0x180f, 0x2a19, &[0, 0]));
}
#[test]
fn heart_rate_flags_and_rr_in_wire_order() {
    let r = get(0x180d, 0x2a37, &[0x1e, 72, 10, 0, 0, 4, 0, 2]);
    assert_eq!(field(&r, "heart_rate_bpm"), &GattValue::Unsigned(72));
    assert_eq!(field(&r, "energy_expended_kj"), &GattValue::Unsigned(10));
    assert_eq!(field(&r, "sensor_contact_detected"), &GattValue::Bool(true));
    assert_eq!(field(&r, "rr_interval_ms[0]"), &GattValue::Number(1000.));
    assert_eq!(field(&r, "rr_interval_ms[1]"), &GattValue::Number(500.));
    let r = get(0x180d, 0x2a37, &[0xe3, 0x2c, 1]); // RFU ignored, unsupported contact omitted
    assert_eq!(field(&r, "heart_rate_bpm"), &GattValue::Unsigned(300));
    assert!(absent(&r, "sensor_contact_detected"));
    assert!(malformed(0x180d, 0x2a37, &[0x10, 72]));
    assert!(malformed(0x180d, 0x2a37, &[0x10, 72, 1]));
    assert!(malformed(0x180d, 0x2a37, &[0, 72, 0]));
    for flags in 0u8..32 {
        let mut v = vec![flags, 72];
        if flags & 1 != 0 {
            v.push(0);
        }
        if flags & 8 != 0 {
            v.extend([0, 0]);
        }
        if flags & 16 != 0 {
            v.extend([0, 4]);
        }
        assert!(
            decode(uuid16(0x180d), uuid16(0x2a37), &v)
                .unwrap()
                .is_some()
        );
        for n in 0..v.len() {
            assert!(malformed(0x180d, 0x2a37, &v[..n]));
        }
    }
}
#[test]
fn dis_text_ids_and_utf8() {
    assert_eq!(
        field(&get(0x180a, 0x2a24, "Test μ".as_bytes()), "model_number"),
        &GattValue::Text("Test μ".into())
    );
    assert!(malformed(0x180a, 0x2a24, &[0xff]));
    let r = get(0x180a, 0x2a23, &[1, 2, 3, 4, 5, 6, 7, 8]);
    assert_eq!(
        field(&r, "manufacturer_identifier"),
        &GattValue::Unsigned(0x0504030201)
    );
    assert_eq!(
        field(&r, "organizationally_unique_identifier"),
        &GattValue::Unsigned(0x080706)
    );
    let r = get(0x180a, 0x2a50, &[2, 0x34, 0x12, 0x78, 0x56, 0, 1]);
    assert_eq!(field(&r, "vendor_id"), &GattValue::Unsigned(0x1234));
    assert_eq!(field(&r, "product_version"), &GattValue::Unsigned(0x0100));
    assert!(malformed(0x180a, 0x2a50, &[0, 0, 0, 0, 0, 0, 0]));
}
#[test]
fn health_thermometer_decimal_and_optional_fields() {
    let r = get(0x1809, 0x2a1c, &[0, 0x72, 1, 0, 0xff]);
    assert_eq!(field(&r, "temperature_c"), &GattValue::Number(37.));
    let r = get(
        0x1809,
        0x2a1e,
        &[7, 98, 0, 0, 0, 0xe9, 7, 12, 31, 23, 59, 58, 2],
    );
    assert_eq!(field(&r, "temperature_f"), &GattValue::Number(98.));
    assert_eq!(
        field(&r, "device_date_time"),
        &GattValue::Text("2025-12-31T23:59:58".into())
    );
    assert_eq!(field(&r, "temperature_type"), &GattValue::Unsigned(2));
    for flags in 0..8 {
        let mut v = vec![flags, 37, 0, 0, 0];
        if flags & 2 != 0 {
            v.extend([0xe9, 7, 12, 31, 23, 59, 58]);
        }
        if flags & 4 != 0 {
            v.push(2);
        }
        get(0x1809, 0x2a1c, &v);
        for n in 0..v.len() {
            assert!(malformed(0x1809, 0x2a1c, &v[..n]));
        }
    }
}
#[test]
fn medical_float_signed_exponents_and_special_values() {
    assert_eq!(medfloat::sfloat(0xff9c), GattValue::Number(-10.));
    assert_eq!(medfloat::sfloat(0x1002), GattValue::Number(20.));
    assert_eq!(medfloat::float(0xffffff9c), GattValue::Number(-10.));
    for (s, f, v) in [
        (0x07ff, 0x007fffff, MedFloatSpecial::NotANumber),
        (0x07fe, 0x007ffffe, MedFloatSpecial::PositiveInfinity),
        (0x0802, 0x00800002, MedFloatSpecial::NegativeInfinity),
        (0x0800, 0x00800000, MedFloatSpecial::NotAtResolution),
        (0x0801, 0x00800001, MedFloatSpecial::Reserved),
    ] {
        assert_eq!(medfloat::sfloat(s), GattValue::Unavailable(v));
        assert_eq!(medfloat::float(f), GattValue::Unavailable(v));
    }
}
#[test]
fn pulse_ox_optional_fields_and_status() {
    let r = get(0x1822, 0x2a5f, &[0, 98, 0, 72, 0]);
    assert_eq!(field(&r, "spo2_percent"), &GattValue::Number(98.));
    assert_eq!(field(&r, "pulse_rate_bpm"), &GattValue::Number(72.));
    for flags in 0u8..32 {
        for spot in [false, true] {
            let mut v = vec![flags, 98, 0, 72, 0];
            if spot {
                if flags & 1 != 0 {
                    v.extend([0xe9, 7, 12, 31, 23, 59, 58]);
                }
                if flags & 2 != 0 {
                    v.extend([1, 2]);
                }
                if flags & 4 != 0 {
                    v.extend([1, 2, 3]);
                }
                if flags & 8 != 0 {
                    v.extend([5, 0]);
                }
            } else {
                if flags & 1 != 0 {
                    v.extend([99, 0, 73, 0]);
                }
                if flags & 2 != 0 {
                    v.extend([97, 0, 71, 0]);
                }
                if flags & 4 != 0 {
                    v.extend([1, 2]);
                }
                if flags & 8 != 0 {
                    v.extend([1, 2, 3]);
                }
                if flags & 16 != 0 {
                    v.extend([5, 0]);
                }
            }
            let char = if spot { 0x2a5e } else { 0x2a5f };
            let r = get(0x1822, char, &v);
            if spot {
                assert_eq!(
                    field(&r, "device_clock_not_set"),
                    &GattValue::Bool(flags & 16 != 0)
                );
            }
            for n in 0..v.len() {
                assert!(malformed(0x1822, char, &v[..n]));
            }
            v.push(0);
            assert!(malformed(0x1822, char, &v));
        }
    }
}
#[test]
fn blood_pressure_compound_and_legacy_intermediate() {
    let r = get(0x1810, 0x2a35, &[0, 120, 0, 80, 0, 93, 0]);
    assert_eq!(field(&r, "systolic_mmhg"), &GattValue::Number(120.));
    assert_eq!(
        field(&r, "mean_arterial_pressure_mmhg"),
        &GattValue::Number(93.)
    );
    let r = get(0x1810, 0x2a36, &[1, 15, 0, 0xff, 7, 0xff, 7]);
    assert_eq!(field(&r, "cuff_pressure_kpa"), &GattValue::Number(15.));
    assert!(malformed(0x1810, 0x2a36, &[1, 15, 0]));
    assert!(malformed(0x1810, 0x2a36, &[1, 15, 0, 0, 0, 0xff, 7]));
    for flags in 0u8..32 {
        let mut v = vec![flags, 120, 0, 80, 0, 93, 0];
        if flags & 2 != 0 {
            v.extend([0xe9, 7, 12, 31, 23, 59, 58]);
        }
        if flags & 4 != 0 {
            v.extend([72, 0]);
        }
        if flags & 8 != 0 {
            v.push(1);
        }
        if flags & 16 != 0 {
            v.extend([1, 0]);
        }
        get(0x1810, 0x2a35, &v);
        for n in 0..v.len() {
            assert!(malformed(0x1810, 0x2a35, &v[..n]));
        }
    }
}
#[test]
fn environmental_scaling_and_missing_not_zero() {
    assert_eq!(
        field(&get(0x181a, 0x2a6e, &[0x9c, 0xff]), "temperature_c"),
        &GattValue::Number(-1.)
    );
    assert_eq!(
        field(&get(0x181a, 0x2a6f, &[0x88, 0x13]), "humidity_percent"),
        &GattValue::Number(50.)
    );
    assert_eq!(
        field(&get(0x181a, 0x2a6d, &[0x02, 0x76, 0x0f, 0]), "pressure_pa"),
        &GattValue::Number(101325.)
    );
    assert_eq!(
        field(&get(0x181a, 0x2a6e, &[0, 0x80]), "temperature_c"),
        &GattValue::Unavailable(MedFloatSpecial::Unknown)
    );
    assert_eq!(
        field(&get(0x181a, 0x2a6f, &[0xff, 0xff]), "humidity_percent"),
        &GattValue::Unavailable(MedFloatSpecial::Unknown)
    );
    assert!(malformed(0x181a, 0x2a6f, &[0x11, 0x27]));
}
#[test]
fn bounded_and_arbitrary_input_never_panics() {
    let mut seed = 0x12345678u32;
    for info in CHARACTERISTICS {
        assert!(characteristic_info(uuid16(info.service), uuid16(info.characteristic)).is_some());
        assert_eq!(
            decode(uuid16(info.service), uuid16(info.characteristic), &[0; 513]),
            Err(GattError::TooLong)
        );
        for n in 0..=512 {
            let bytes = (0..n)
                .map(|_| {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    (seed >> 24) as u8
                })
                .collect::<Vec<_>>();
            if let Ok(Some(r)) = decode(uuid16(info.service), uuid16(info.characteristic), &bytes) {
                assert!(r.fields.len() <= 260);
                for f in r.fields {
                    if let GattValue::Number(v) = f.value {
                        assert!(v.is_finite());
                    }
                }
            }
        }
    }
}

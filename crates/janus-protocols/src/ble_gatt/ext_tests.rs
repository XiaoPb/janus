use super::*;
const DATE: [u8; 7] = [0xe9, 7, 12, 31, 23, 59, 58];
fn read(s: u16, c: u16, v: &[u8]) -> GattRecord {
    decode(uuid16(s), uuid16(c), v).unwrap().unwrap()
}
fn bad(s: u16, c: u16, v: &[u8]) -> bool {
    decode(uuid16(s), uuid16(c), v).is_err()
}
fn get<'a>(r: &'a GattRecord, n: &str) -> &'a GattField {
    r.fields
        .iter()
        .find(|x| x.name == format!("gatt.{:04x}.{:04x}.{n}", r.service, r.characteristic))
        .unwrap()
}
fn num(r: &GattRecord, n: &str, v: f64, unit: &str) {
    let f = get(r, n);
    let GattValue::Number(n) = f.value else {
        panic!("{f:?}")
    };
    assert!((n - v).abs() < 1e-8, "{n} != {v}");
    assert_eq!(f.unit, Some(unit));
}
fn lengths(s: u16, c: u16, v: &[u8]) {
    read(s, c, v);
    for n in 0..v.len() {
        assert!(
            bad(s, c, &v[..n]),
            "accepted truncation {s:04x}/{c:04x} {n} of {}",
            v.len()
        );
    }
    let mut extra = v.to_vec();
    extra.push(0);
    assert!(bad(s, c, &extra));
}
#[test]
fn weight_scale_all_flags_units_and_missing() {
    for flags in 0u8..16 {
        let mut v = vec![flags, 0xb0, 0x36]; // 14000 -> 70 kg or 140 lb
        if flags & 2 != 0 {
            v.extend(DATE);
        }
        if flags & 4 != 0 {
            v.push(2);
        }
        if flags & 8 != 0 {
            v.extend([225, 0, 0xd6, 6]);
        }
        lengths(0x181d, 0x2a9d, &v);
        let r = read(0x181d, 0x2a9d, &v);
        if flags & 1 != 0 {
            num(&r, "weight_lb", 140., "lb");
        } else {
            num(&r, "weight_kg", 70., "kg");
        }
        if flags & 8 != 0 {
            num(&r, "bmi", 22.5, "kg/m²");
            if flags & 1 != 0 {
                num(&r, "height_in", 175., "in");
            } else {
                num(&r, "height_m", 1.75, "m");
            }
        }
    }
    let r = read(0x181d, 0x2a9d, &[4, 0xff, 0xff, 0xff]);
    assert_eq!(
        get(&r, "weight_kg").value,
        GattValue::Unavailable(MedFloatSpecial::MeasurementUnsuccessful)
    );
    assert_eq!(
        get(&r, "user_id").value,
        GattValue::Unavailable(MedFloatSpecial::Unknown)
    );
    assert!(bad(0x181d, 0x2a9d, &[8, 0xff, 0xff, 1, 0, 1, 0]));
    let mut v = vec![2, 1, 0];
    v.extend([0; 7]);
    assert!(bad(0x181d, 0x2a9d, &v));
    lengths(0x181d, 0x2a9e, &[0x83, 1, 0, 0]);
}
#[test]
fn running_cycling_counter_precision_and_options() {
    for flags in 0..8 {
        let mut v = vec![flags, 0x80, 2, 120]; // 2.5 m/s
        if flags & 1 != 0 {
            v.extend([125, 0]);
        }
        if flags & 2 != 0 {
            v.extend(1234u32.to_le_bytes());
        }
        lengths(0x1814, 0x2a53, &v);
        let r = read(0x1814, 0x2a53, &v);
        num(&r, "instantaneous_speed_m_s", 2.5, "m/s");
        assert_eq!(
            get(&r, "instantaneous_cadence_per_min").value,
            GattValue::Unsigned(120)
        );
        if flags & 1 != 0 {
            num(&r, "stride_length_m", 1.25, "m");
        }
        if flags & 2 != 0 {
            num(&r, "total_distance_m", 123.4, "m");
        }
        assert_eq!(
            get(&r, "walking_running_status_flag").value,
            GattValue::Bool(flags & 4 != 0)
        );
    }
    for flags in 1..4 {
        let mut v = vec![flags];
        if flags & 1 != 0 {
            v.extend(0xffffffffu32.to_le_bytes());
            v.extend([0, 4]);
        }
        if flags & 2 != 0 {
            v.extend([0xff, 0xff, 0, 2]);
        }
        lengths(0x1816, 0x2a5b, &v);
        let r = read(0x1816, 0x2a5b, &v);
        if flags & 1 != 0 {
            assert_eq!(
                get(&r, "cumulative_wheel_revolutions").value,
                GattValue::Unsigned(0xffffffff)
            );
            num(&r, "last_wheel_event_time_s", 1., "s");
        }
        if flags & 2 != 0 {
            assert_eq!(
                get(&r, "cumulative_crank_revolutions").value,
                GattValue::Unsigned(65535)
            );
            num(&r, "last_crank_event_time_s", 0.5, "s");
        }
    }
    assert!(bad(0x1816, 0x2a5b, &[0]));
    lengths(0x1814, 0x2a54, &[0x1f, 0]);
    lengths(0x1816, 0x2a5c, &[7, 0]);
}
#[test]
fn current_time_preserves_local_calendar_and_fraction() {
    let mut v = DATE.to_vec();
    v.extend([3, 128, 0x0f]);
    lengths(0x1805, 0x2a2b, &v);
    let r = read(0x1805, 0x2a2b, &v);
    assert_eq!(
        get(&r, "device_local_date_time").value,
        GattValue::Text("2025-12-31T23:59:58".into())
    );
    num(&r, "fraction_s", 0.5, "s");
    assert_eq!(get(&r, "day_of_week").value, GattValue::Unsigned(3));
    v[7] = 8;
    assert!(bad(0x1805, 0x2a2b, &v));
    let r = read(0x1805, 0x2a2b, &[0; 10]);
    assert_eq!(
        get(&r, "day_of_week").value,
        GattValue::Unavailable(MedFloatSpecial::Unknown)
    );
}
#[test]
fn glucose_all_flags_scale_offset_and_context_separate() {
    for flags in 0..32 {
        let mut v = vec![flags, 0x34, 0x12];
        v.extend(DATE);
        if flags & 1 != 0 {
            v.extend((-60i16).to_le_bytes());
        }
        if flags & 2 != 0 {
            // 100mg/dL=0.001kg/L or 5.5mmol/L=0.0055mol/L.
            if flags & 4 == 0 {
                v.extend([100, 0xb0]);
            } else {
                v.extend([55, 0xc0]);
            }
            v.push(0x21);
        }
        if flags & 8 != 0 {
            v.extend([1, 0]);
        }
        lengths(0x1808, 0x2a18, &v);
        let r = read(0x1808, 0x2a18, &v);
        if flags & 1 != 0 {
            assert_eq!(get(&r, "time_offset_min").value, GattValue::Signed(-60));
        }
        if flags & 2 != 0 {
            if flags & 4 == 0 {
                num(&r, "glucose_mg_dl", 100., "mg/dL");
            } else {
                num(&r, "glucose_mmol_l", 5.5, "mmol/L");
            }
            assert_eq!(get(&r, "sample_type").value, GattValue::Unsigned(1));
            assert_eq!(get(&r, "sample_location").value, GattValue::Unsigned(2));
        }
        assert_eq!(
            get(&r, "context_follows").value,
            GattValue::Bool(flags & 16 != 0)
        );
    }
    let mut v = vec![2, 0, 0];
    v.extend(DATE);
    v.extend([0xff, 7, 0xf1]);
    let r = read(0x1808, 0x2a18, &v);
    assert_eq!(
        get(&r, "glucose_mg_dl").value,
        GattValue::Unavailable(MedFloatSpecial::NotANumber)
    );
    assert_eq!(
        get(&r, "sample_location").value,
        GattValue::Unavailable(MedFloatSpecial::Unknown)
    );
    v[3..10].fill(0);
    assert!(bad(0x1808, 0x2a18, &v));
    lengths(0x1808, 0x2a51, &[0xff, 7]);
}
#[test]
fn glucose_context_all_flags_and_medical_specials() {
    for flags in 0u8..=255 {
        if flags & 0xdf == 0 {
            assert!(bad(0x1808, 0x2a34, &[flags, 0, 0]));
            continue;
        }
        let mut v = vec![flags, 0x34, 0x12];
        if flags & 128 != 0 {
            v.push(0);
        }
        if flags & 1 != 0 {
            v.extend([1, 50, 0xd0]);
        } // 0.05 kg
        if flags & 2 != 0 {
            v.push(2);
        }
        if flags & 4 != 0 {
            v.push(0x51);
        }
        if flags & 8 != 0 {
            v.extend([0xff, 0xff, 50]);
        }
        if flags & 16 != 0 {
            v.extend([1, 5, if flags & 32 == 0 { 0xa0 } else { 0xd0 }]);
        }
        if flags & 64 != 0 {
            v.extend([55, 0xf0]);
        }
        lengths(0x1808, 0x2a34, &v);
        let r = read(0x1808, 0x2a34, &v);
        if flags & 1 != 0 {
            num(&r, "carbohydrate_kg", 0.05, "kg");
        }
        if flags & 8 != 0 {
            assert_eq!(
                get(&r, "exercise_duration_s").value,
                GattValue::Unavailable(MedFloatSpecial::Overrun)
            );
        }
        if flags & 16 != 0 {
            if flags & 32 == 0 {
                num(&r, "medication_mg", 5., "mg");
            } else {
                num(&r, "medication_ml", 5., "mL");
            }
        }
        if flags & 64 != 0 {
            num(&r, "hba1c_percent", 5.5, "%");
        }
    }
    assert!(bad(0x1808, 0x2a34, &[8, 0, 0, 1, 0, 101]));
}
#[test]
fn plx_features_and_registry() {
    for flags in 0u8..4 {
        let mut v = vec![flags, 0];
        if flags & 1 != 0 {
            v.extend([0x34, 0x12]);
        }
        if flags & 2 != 0 {
            v.extend([0x56, 0x34, 0x12]);
        }
        lengths(0x1822, 0x2a60, &v);
        let r = read(0x1822, 0x2a60, &v);
        if flags & 1 != 0 {
            assert_eq!(
                get(&r, "measurement_status_support").value,
                GattValue::Unsigned(0x1234)
            );
        }
        if flags & 2 != 0 {
            assert_eq!(
                get(&r, "device_sensor_status_support").value,
                GattValue::Unsigned(0x123456)
            );
        }
    }
    assert_eq!(CHARACTERISTICS.len(), 34);
    for &(s, c) in &[
        (0x1808, 0x2a52),
        (0x1814, 0x2a55),
        (0x1816, 0x2a55),
        (0x1805, 0x2a18),
    ] {
        assert_eq!(decode(uuid16(s), uuid16(c), &[0]), Ok(None)); // no control points
    }
}
